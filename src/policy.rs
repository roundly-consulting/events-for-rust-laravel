//! Who may do what (the PHP `EventPolicy`, `VenuePolicy`, `EventManagers`, `EventVisibility` and
//! `EventAuthorization`).
//!
//! The package's policies decide unless the host's [`EventsGate`] does: its
//! [`event`](EventsGate::event) / [`venue`](EventsGate::venue) answers replace a policy ability
//! (the PHP gate's own policy or ability wins the same way), and its
//! [`allows`](EventsGate::allows) answers the configured abilities (`events.admin`, the create
//! and venue abilities).

use std::sync::Arc;

use laravel::db::col;
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::config::EventsConfig;
use crate::enums::{EventPhase, GuestList, InvitationStatus, RsvpStatus, Visibility};
use crate::error::EventsError;
use crate::hosts::{Hosts, host_key};
use crate::models::{Event, EventHost, EventInvitation, Rsvp, Venue};

/// The host's authorization (the PHP gate): abilities by name, and overrides of the package's
/// event and venue policies. Bind it with `app.swap_as(Arc::new(MyGate) as Arc<dyn EventsGate>)`.
#[async_trait]
pub trait EventsGate: Send + Sync {
    /// Whether `user` holds the named ability (`events.admin`, `events.create`, …). Denies by
    /// default.
    async fn allows(&self, _ability: &str, _user: &ModelRef) -> bool {
        false
    }

    /// The host's own answer for an event ability (`update`, `rsvp`, `view_online_url`, …), or
    /// `None` for the package policy's. `event` is `None` for `create`.
    async fn event(&self, _ability: &str, _user: Option<&ModelRef>, _event: Option<&Event>) -> Option<bool> {
        None
    }

    /// The host's own answer for a venue ability, or `None` for the package policy's.
    async fn venue(&self, _ability: &str, _user: Option<&ModelRef>, _venue: Option<&Venue>) -> Option<bool> {
        None
    }
}

/// The default gate: no named ability is held; the package policies decide.
#[derive(Debug, Clone, Copy, Default)]
pub struct PolicyGate;

#[async_trait]
impl EventsGate for PolicyGate {}

async fn gate() -> Arc<dyn EventsGate> {
    if laravel::context::Context::current().is_some()
        && let Ok(gate) = package_toolkit_for_rust_laravel::app::resolve::<dyn EventsGate>().await
    {
        return Arc::from(gate);
    }
    Arc::new(PolicyGate)
}

async fn holds(ability: Option<&str>, user: &ModelRef) -> bool {
    match ability {
        Some(ability) => gate().await.allows(ability, user).await,
        None => false,
    }
}

/// Whether `user` holds the admin ability (`events.abilities.admin`).
pub async fn is_admin(user: Option<&ModelRef>) -> bool {
    let Some(user) = user else {
        return false;
    };
    let config = EventsConfig::current();
    holds(EventsConfig::ability(&config.ability_admin), user).await
}

/// Whether `organizer`, a model the caller names, lets `user` manage its events (the PHP
/// `modelAllows` of a given instance, trashed or not).
pub(crate) async fn model_allows(organizer: &ModelRef, user: &ModelRef) -> Result<bool, EventsError> {
    let hosts = Hosts::current().await;
    match hosts.load_organizer_with_trashed(organizer).await? {
        Some(loaded) => Ok(loaded.allows(user).await?),
        None => Ok(normalized(organizer) == normalized(user)),
    }
}

/// Whether the organizer a row points at (an event's organizer, a co-host, a venue's owner) lets
/// `user` manage: PHP loads it through `morphTo`, so a registered organizer whose row is gone or
/// trashed allows no one (`modelAllows(null)`); an unregistered type is the user itself
/// (`$organizer->is($user)`).
pub(crate) async fn related_allows(organizer: &ModelRef, user: &ModelRef) -> Result<bool, EventsError> {
    let hosts = Hosts::current().await;
    match hosts.load_organizer(organizer).await? {
        Some(loaded) => Ok(loaded.allows(user).await?),
        None if hosts.is_organizer(organizer) => Ok(false),
        None => Ok(normalized(organizer) == normalized(user)),
    }
}

fn normalized(reference: &ModelRef) -> (String, Option<crate::keys::HostKey>) {
    (reference.kind.clone(), host_key(reference).ok())
}

/// Whether `user` is an admin or its organizer allows it (`manage_hosts`, `transfer`).
pub async fn organizer_allows(event: &Event, user: Option<&ModelRef>) -> Result<bool, EventsError> {
    let Some(user) = user else {
        return Ok(false);
    };
    Ok(is_admin(Some(user)).await || related_allows(&event.organizer(), user).await?)
}

/// Whether `user` manages `event`: an admin, its organizer's manager or a co-host's (the PHP
/// `EventManagers::allows`).
pub async fn manages(event: &Event, user: Option<&ModelRef>) -> Result<bool, EventsError> {
    let Some(user) = user else {
        return Ok(false);
    };
    if organizer_allows(event, Some(user)).await? {
        return Ok(true);
    }
    let hosts = EventHost::query()
        .filter(EventHost::event_id.eq(event.id))
        .get()
        .await?;
    for host in hosts {
        if related_allows(&host.host(), user).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The event's phase.
pub(crate) fn phase(event: &Event) -> Result<EventPhase, EventsError> {
    crate::lifecycle::phase_of(event.status.as_deref())
}

const ACTIVE_RSVPS: [RsvpStatus; 4] = [
    RsvpStatus::Going,
    RsvpStatus::Held,
    RsvpStatus::Waitlisted,
    RsvpStatus::Interested,
];

/// The statuses that admit an attendee to a private event.
pub(crate) fn active_rsvp_statuses() -> Vec<&'static str> {
    ACTIVE_RSVPS.iter().map(|status| status.as_str()).collect()
}

/// Whether `viewer` holds a live invitation or an active RSVP.
pub async fn is_invited_or_attending(event: &Event, viewer: Option<&ModelRef>) -> Result<bool, EventsError> {
    let Some(viewer) = viewer else {
        return Ok(false);
    };
    let Ok(id) = host_key(viewer) else {
        return Ok(false);
    };
    let invited = EventInvitation::query()
        .filter(EventInvitation::event_id.eq(event.id))
        .filter(EventInvitation::invitee_type.eq(viewer.kind.clone()))
        .filter(EventInvitation::invitee_id.eq(id))
        .filter(col("status").is_in([InvitationStatus::Pending.as_str(), InvitationStatus::Accepted.as_str()]))
        .exists()
        .await?;
    if invited {
        return Ok(true);
    }
    Ok(Rsvp::query()
        .filter(Rsvp::event_id.eq(event.id))
        .filter(Rsvp::attendee_type.eq(viewer.kind.clone()))
        .filter(Rsvp::attendee_id.eq(id))
        .filter(col("status").is_in(active_rsvp_statuses()))
        .exists()
        .await?)
}

/// Whether `viewer` may see the event (a direct link counts for unlisted ones).
pub async fn can_view(event: &Event, viewer: Option<&ModelRef>) -> Result<bool, EventsError> {
    if manages(event, viewer).await? {
        return Ok(true);
    }
    if phase(event)? == EventPhase::Draft {
        return Ok(false);
    }
    Ok(event.visibility != Visibility::Private || is_invited_or_attending(event, viewer).await?)
}

/// Whether `viewer` finds the event without a link (listings, feeds, slugs).
pub async fn can_view_without_link(event: &Event, viewer: Option<&ModelRef>) -> Result<bool, EventsError> {
    if manages(event, viewer).await? {
        return Ok(true);
    }
    if phase(event)? == EventPhase::Draft {
        return Ok(false);
    }
    Ok(event.visibility == Visibility::Public || is_invited_or_attending(event, viewer).await?)
}

async fn is_going(event: &Event, user: Option<&ModelRef>) -> Result<bool, EventsError> {
    let Some(user) = user else {
        return Ok(false);
    };
    let Ok(id) = host_key(user) else {
        return Ok(false);
    };
    Ok(Rsvp::query()
        .filter(Rsvp::event_id.eq(event.id))
        .filter(Rsvp::attendee_type.eq(user.kind.clone()))
        .filter(Rsvp::attendee_id.eq(id))
        .filter(Rsvp::status.eq(RsvpStatus::Going))
        .exists()
        .await?)
}

/// The package's event policy (the PHP `EventPolicy`), without the host gate.
///
/// # Errors
///
/// On a database failure or a broken lifecycle.
pub async fn policy(ability: &str, user: Option<&ModelRef>, event: Option<&Event>) -> Result<bool, EventsError> {
    let Some(event) = event else {
        return Ok(match ability {
            "view_any" => true,
            "create" => match user {
                None => false,
                Some(user) => {
                    let config = EventsConfig::current();
                    match EventsConfig::ability(&config.ability_create) {
                        None => true,
                        Some(ability) => gate().await.allows(ability, user).await,
                    }
                }
            },
            _ => false,
        });
    };
    match ability {
        "view_any" => Ok(true),
        "view" => can_view(event, user).await,
        "update" | "delete" | "restore" | "publish" | "unpublish" | "postpone" | "reschedule" | "cancel"
        | "complete" | "transition" | "move_online" | "manage_tiers" | "invite" | "manage_attendees" | "check_in"
        | "view_waitlist" | "view_interested" => manages(event, user).await,
        "manage_hosts" | "transfer" => organizer_allows(event, user).await,
        "rsvp" => {
            if user.is_none() || !can_view(event, user).await? {
                return Ok(false);
            }
            let phase = phase(event)?;
            if phase == EventPhase::Draft {
                return manages(event, user).await;
            }
            if phase.is_terminal() {
                return Ok(false);
            }
            Ok(event.visibility != Visibility::Private
                || manages(event, user).await?
                || is_invited_or_attending(event, user).await?)
        }
        "view_attendees" => {
            if manages(event, user).await? {
                return Ok(true);
            }
            match event.guest_list {
                GuestList::Public => can_view(event, user).await,
                GuestList::Attendees => is_going(event, user).await,
                GuestList::Hidden => Ok(false),
            }
        }
        "view_counts" => Ok(manages(event, user).await? || (event.show_counts && can_view(event, user).await?)),
        "view_online_url" => Ok(manages(event, user).await? || is_going(event, user).await?),
        _ => Ok(false),
    }
}

/// Whether `user` may `ability` the event: the host gate's answer, else the package policy's.
///
/// # Errors
///
/// On a database failure or a broken lifecycle.
pub async fn allows(ability: &str, user: Option<&ModelRef>, event: Option<&Event>) -> Result<bool, EventsError> {
    if let Some(answer) = gate().await.event(ability, user, event).await {
        return Ok(answer);
    }
    policy(ability, user, event).await
}

/// Refuses an actor the ability (a call without an actor is trusted code and passes).
///
/// # Errors
///
/// [`EventsError::Forbidden`] when the actor may not.
pub async fn authorize(actor: Option<&ModelRef>, ability: &str, event: Option<&Event>) -> Result<(), EventsError> {
    let Some(actor) = actor else {
        return Ok(());
    };
    if allows(ability, Some(actor), event).await? {
        Ok(())
    } else {
        Err(EventsError::forbidden())
    }
}

/// The package's venue policy (the PHP `VenuePolicy`).
///
/// # Errors
///
/// On a database failure.
pub async fn venue_policy(ability: &str, user: Option<&ModelRef>, venue: Option<&Venue>) -> Result<bool, EventsError> {
    let config = EventsConfig::current();
    match ability {
        "view_any" | "view" => Ok(true),
        "create" => Ok(match user {
            None => false,
            Some(user) => match EventsConfig::ability(&config.ability_venues) {
                None => true,
                Some(ability) => gate().await.allows(ability, user).await,
            },
        }),
        "manage_shared" => manage_shared(user).await,
        "update" | "delete" | "restore" | "geocode" => {
            let (Some(user), Some(venue)) = (user, venue) else {
                return Ok(false);
            };
            if is_admin(Some(user)).await {
                return Ok(true);
            }
            // PHP's `$venue->owner` is `null` for an owner row that is gone or trashed: the venue
            // is managed as a shared one then.
            let hosts = Hosts::current().await;
            match venue.owner() {
                Some(owner) if !hosts.is_organizer(&owner) || hosts.load_organizer(&owner).await?.is_some() => {
                    related_allows(&owner, user).await
                }
                _ => manage_shared(Some(user)).await,
            }
        }
        _ => Ok(false),
    }
}

async fn manage_shared(user: Option<&ModelRef>) -> Result<bool, EventsError> {
    let Some(user) = user else {
        return Ok(false);
    };
    if is_admin(Some(user)).await {
        return Ok(true);
    }
    let config = EventsConfig::current();
    Ok(holds(EventsConfig::ability(&config.ability_shared_venues), user).await)
}

/// Whether `user` may `ability` the venue: the host gate's answer, else the package policy's.
///
/// # Errors
///
/// On a database failure.
pub async fn allows_venue(ability: &str, user: Option<&ModelRef>, venue: Option<&Venue>) -> Result<bool, EventsError> {
    if let Some(answer) = gate().await.venue(ability, user, venue).await {
        return Ok(answer);
    }
    venue_policy(ability, user, venue).await
}

/// Refuses an actor a venue ability.
///
/// # Errors
///
/// [`EventsError::Forbidden`] when the actor may not.
pub async fn authorize_venue(
    actor: Option<&ModelRef>,
    ability: &str,
    venue: Option<&Venue>,
) -> Result<(), EventsError> {
    let Some(actor) = actor else {
        return Ok(());
    };
    if allows_venue(ability, Some(actor), venue).await? {
        Ok(())
    } else {
        Err(EventsError::forbidden())
    }
}
