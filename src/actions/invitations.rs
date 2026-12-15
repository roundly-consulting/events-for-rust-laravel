//! Invitations (the PHP `Actions/Invitations`, `SendDraftInvitationsAction` and
//! `InvitationTokens`).

use crate::keys::EventId;
use package_toolkit_for_rust_laravel::config::Secret;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use super::split;
use crate::codes;
use crate::data::RsvpRequest;
use crate::enums::{EventPhase, InvitationStatus, RsvpResponse, RsvpStatus, Visibility};
use crate::error::{EventsError, Message};
use crate::events::{InvitationAccepted, InvitationDeclined, InvitationRevoked, InvitationSent};
use crate::hosts::{Hosts, host_key};
use crate::models::{Event, EventInvitation, Rsvp};
use crate::seats::{self, RsvpDraft, SeatBook, SeatChange};
use crate::{lifecycle, time};

/// The longest organizer message (characters).
pub const MESSAGE_MAX: usize = 1000;

/// A new invitation, with its plain token (shown once; only its hash is stored).
#[derive(Debug, Clone)]
pub struct SentInvitation {
    /// The invitation.
    pub invitation: EventInvitation,
    /// The token the invitee answers with.
    pub token: Secret,
}

/// The live invitation a token opens (the PHP `InvitationTokens::invitation`): pending or
/// accepted, on an event that isn't trashed and hasn't started (a postponed one has no expiry).
pub(crate) async fn by_token(token: &str) -> Result<(EventInvitation, Event), EventsError> {
    let hash = codes::token_hash(token).ok_or_else(EventsError::invalid_invitation)?;
    let invitation = EventInvitation::query()
        .filter(EventInvitation::token_hash.eq(hash))
        .first()
        .await?
        .ok_or_else(EventsError::invalid_invitation)?;
    let event = Event::query()
        .find(invitation.event_id)
        .await?
        .ok_or_else(EventsError::invalid_invitation)?;
    let live = matches!(
        invitation.status,
        InvitationStatus::Pending | InvitationStatus::Accepted
    );
    let expires = (lifecycle::phase_of(event.status.as_deref())? != EventPhase::Postponed).then_some(event.starts_at);
    if event.trashed() || !live || expires.is_some_and(|expires| time::now() >= expires) {
        return Err(EventsError::invalid_invitation());
    }
    Ok((invitation, event))
}

/// Invites someone, or re-invites them with a fresh token (the PHP `SendInvitationAction`). A
/// draft's invitations go out when it is published.
#[derive(Debug, Clone, Copy, Default)]
pub struct SendInvitation;

impl SendInvitation {
    /// Invites `invitee`.
    ///
    /// # Errors
    ///
    /// `invalid_event` (`invitation_message_too_long`), `event_not_found`, `event_trashed`.
    pub async fn execute(
        &self,
        event: &Event,
        invitee: &ModelRef,
        message: Option<&str>,
        actor: Option<&ModelRef>,
    ) -> Result<SentInvitation, EventsError> {
        let invitee_id = host_key(invitee)?;
        let (invited_by_type, invited_by_id) = split(actor)?;
        if message.is_some_and(|message| message.chars().count() > MESSAGE_MAX) {
            return Err(EventsError::event_with(
                "invitation_message_too_long",
                &[("max", &MESSAGE_MAX.to_string())],
            ));
        }
        let (id, invitee, message) = (event.id, invitee.clone(), message.map(str::to_owned));
        seats::transaction(async move || {
            seats::lock_event(id, false).await?;
            let token = codes::issue_token()?;
            let hash = codes::token_hash(&token);
            let current = EventInvitation::query()
                .filter(EventInvitation::event_id.eq(id))
                .filter(EventInvitation::invitee_type.eq(invitee.kind.clone()))
                .filter(EventInvitation::invitee_id.eq(invitee_id))
                .lock_for_update()
                .first()
                .await?;
            let invitation = match current {
                Some(mut invitation) => {
                    let accepted = invitation.status == InvitationStatus::Accepted;
                    let mut update = invitation
                        .update()
                        .token_hash(hash.clone())
                        .message(message.clone())
                        .invited_by_type(invited_by_type.clone())
                        .invited_by_id(invited_by_id);
                    if !accepted {
                        update = update
                            .status(InvitationStatus::Pending)
                            .responded_at(None::<laravel::time::Timestamp>);
                    }
                    update.await?;
                    invitation
                }
                None => {
                    EventInvitation::create()
                        .event_id(id)
                        .invitee_type(invitee.kind.clone())
                        .invitee_id(invitee_id)
                        .status(InvitationStatus::Pending)
                        .token_hash(hash.clone())
                        .message(message.clone())
                        .invited_by_type(invited_by_type.clone())
                        .invited_by_id(invited_by_id)
                        .await?
                }
            };
            InvitationSent {
                invitation: invitation.clone(),
                token: Secret::new(token.clone()),
                message: message.clone(),
            }
            .dispatch()
            .await?;
            Ok(SentInvitation {
                invitation,
                token: Secret::new(token),
            })
        })
        .await
    }
}

/// Issues fresh tokens for a draft's pending invitations once it is published, and sends them
/// (the PHP `SendDraftInvitationsAction`).
pub(crate) async fn send_drafts(event: EventId) -> Result<usize, EventsError> {
    seats::transaction(async move || {
        seats::lock_event(event, false).await?;
        let pending = EventInvitation::query()
            .filter(EventInvitation::event_id.eq(event))
            .filter(EventInvitation::status.eq(InvitationStatus::Pending))
            .order_by(EventInvitation::id.asc())
            .lock_for_update()
            .get()
            .await?;
        let count = pending.len();
        for mut invitation in pending {
            let token = codes::issue_token()?;
            invitation.update().token_hash(codes::token_hash(&token)).await?;
            let message = invitation.message.clone();
            InvitationSent {
                invitation,
                token: Secret::new(token),
                message,
            }
            .dispatch()
            .await?;
        }
        Ok(count)
    })
    .await
}

/// Withdraws an invitation; on a private event the invitee's waitlist entry, hold or interest
/// goes too (the PHP `RevokeInvitationAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RevokeInvitation;

impl RevokeInvitation {
    /// Revokes `invitee`'s invitation.
    ///
    /// # Errors
    ///
    /// `invalid_invitation` when there is none, `event_not_found`, `event_trashed`.
    pub async fn execute(
        &self,
        event: &Event,
        invitee: &ModelRef,
        actor: Option<&ModelRef>,
    ) -> Result<EventInvitation, EventsError> {
        let invitee_id = host_key(invitee).map_err(|_| EventsError::invalid_invitation())?;
        let (id, invitee, actor) = (event.id, invitee.clone(), actor.cloned());
        seats::transaction(async move || {
            let mut book = SeatBook::open(id, false).await?;
            let mut invitation = EventInvitation::query()
                .filter(EventInvitation::event_id.eq(id))
                .filter(EventInvitation::invitee_type.eq(invitee.kind.clone()))
                .filter(EventInvitation::invitee_id.eq(invitee_id))
                .lock_for_update()
                .first()
                .await?
                .ok_or_else(EventsError::invalid_invitation)?;
            invitation
                .update()
                .status(InvitationStatus::Revoked)
                .token_hash(None::<String>)
                .await?;
            if book.event.visibility == Visibility::Private
                && let Some(rsvp) = seats::rsvp_of(id, &invitee).await?
                && matches!(
                    rsvp.status,
                    RsvpStatus::Interested | RsvpStatus::Waitlisted | RsvpStatus::Held
                )
            {
                let (guests, tier) = (rsvp.guests, rsvp.tier_id);
                let mut draft = RsvpDraft::of(rsvp);
                seats::apply(
                    &mut book,
                    &mut draft,
                    RsvpStatus::NotGoing,
                    guests,
                    tier,
                    actor.as_ref(),
                    SeatChange::default(),
                )
                .await?;
                seats::auto_promote(&mut book, None, false).await?;
            }
            InvitationRevoked {
                invitation: invitation.clone(),
                actor: actor.clone(),
            }
            .dispatch()
            .await?;
            Ok(invitation)
        })
        .await
    }
}

/// Answers an invitation by its token, as the invitee (the PHP `RespondToInvitationAction`).
/// An invitee that signs in may answer only for itself unless `system`.
#[derive(Debug, Clone, Copy, Default)]
pub struct RespondToInvitation;

impl RespondToInvitation {
    /// Answers with `response`; returns the RSVP.
    ///
    /// # Errors
    ///
    /// `invalid_invitation`, and the RSVP's errors (`event_full`, `rsvp_closed`, …).
    pub async fn execute(
        &self,
        token: &str,
        response: RsvpResponse,
        by: Option<&ModelRef>,
        system: bool,
    ) -> Result<Rsvp, EventsError> {
        let (invitation, event) = by_token(token).await?;
        let invitee = invitation.invitee();
        let hosts = Hosts::current().await;
        // PHP loads the invitee by its morph: an organizer type (a team) may be invited too, and
        // as it isn't an account it answers without signing in. Only a missing row is invalid.
        let signs_in = if hosts.is_attendee_type(&invitee.kind) {
            hosts
                .load_attendee(&invitee)
                .await?
                .ok_or_else(EventsError::invalid_invitation)?
                .signs_in()
        } else {
            hosts
                .load_organizer(&invitee)
                .await?
                .ok_or_else(EventsError::invalid_invitation)?;
            false
        };
        if signs_in && !system && by != Some(&invitee) {
            return Err(EventsError::InvalidInvitation(Message::new("not_the_invitee")));
        }
        let (event_id, invitation_id, hash) = (event.id, invitation.id, invitation.token_hash.clone());
        let (rsvp, invitation, before_key) = seats::transaction(async move || {
            let mut book = SeatBook::open(event_id, false).await?;
            let current = EventInvitation::query()
                .filter(EventInvitation::id.eq(invitation_id))
                .lock_for_update()
                .first()
                .await?;
            let Some(mut current) = current.filter(|current| {
                matches!(current.status, InvitationStatus::Pending | InvitationStatus::Accepted)
                    && current.token_hash == hash
            }) else {
                return Err(EventsError::invalid_invitation());
            };
            let before_key = seats::rsvp_of(event_id, &invitee).await?.and_then(|rsvp| rsvp.hold_key);
            let rsvp = seats::respond(&mut book, &RsvpRequest::new(invitee.clone(), response)).await?;
            let status = if response == RsvpResponse::NotGoing {
                InvitationStatus::Declined
            } else {
                InvitationStatus::Accepted
            };
            current
                .update()
                .status(status)
                .responded_at(Some(time::now()))
                .token_hash(None::<String>)
                .await?;
            Ok((rsvp, current, before_key))
        })
        .await?;
        let rsvp = super::rsvps::request_payment_after_commit(rsvp, before_key.as_deref()).await?;
        if response == RsvpResponse::NotGoing {
            InvitationDeclined { invitation }.dispatch().await?;
        } else {
            InvitationAccepted {
                invitation,
                rsvp: rsvp.clone(),
            }
            .dispatch()
            .await?;
        }
        Ok(rsvp)
    }
}
