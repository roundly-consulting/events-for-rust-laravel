//! The package's own listeners (the PHP `OnEventTransitioning`, `OnEventTransitioned` and
//! `SendEventNotifications`), registered by the provider.

use laravel::container::Registrar;
use laravel::event::Event as Dispatched;
use lifecycle_for_rust_laravel::events::{LifecycleTransitioned, LifecycleTransitioning};

use crate::enums::{EventPhase, RsvpStatus};
use crate::error::{EventsError, framework};
use crate::events::{
    AttendeeConfirmed, AttendeePromoted, EventCancelled, EventMovedOnline, EventPostponed, EventPublished,
    EventRescheduled, EventUpdated, InvitationSent,
};
use crate::models::Event;
use crate::notices::{self, NoticeData};
use crate::{lifecycle, time};

/// The fields an attendee hears about when they change (the PHP `NOTICEABLE`).
const NOTICEABLE: [&str; 7] = [
    "starts_at",
    "ends_at",
    "all_day",
    "timezone",
    "venue_id",
    "online_url",
    "attendance_mode",
];

fn phase(event: &Event) -> Result<EventPhase, EventsError> {
    lifecycle::phase_of(event.status.as_deref())
}

async fn fresh(event: &Event) -> Result<Option<Event>, EventsError> {
    Ok(Event::query().find(event.id).await?)
}

/// Registers the listeners. Transitioning runs inside the transaction (its error rolls it back);
/// transitioned turns the lifecycle's event into the package's, as PHP's `OnEventTransitioned`.
/// The notice listeners (PHP's `SendEventNotifications`) run after the commit and only report
/// their failures.
pub(crate) fn register(app: &mut Registrar) {
    app.events()
        .listen_at_dispatch(
            async |event: Dispatched<LifecycleTransitioning>| -> laravel::Result<()> {
                crate::transitions::transitioning(&event).await.map_err(framework)
            },
        )
        .listen(
            async |event: Dispatched<LifecycleTransitioned>| -> laravel::Result<()> {
                crate::transitions::transitioned(&event).await.map_err(framework)
            },
        )
        .listen(async |sent: Dispatched<InvitationSent>| -> laravel::Result<()> {
            invited(&sent).await.map_or_else(settle, Ok)
        })
        .listen(async |published: Dispatched<EventPublished>| -> laravel::Result<()> {
            crate::actions::invitations::send_drafts(published.event.id)
                .await
                .map(|_| ())
                .map_or_else(settle, Ok)
        })
        .listen(
            async |confirmed: Dispatched<AttendeeConfirmed>| -> laravel::Result<()> {
                notices::send_to_rsvp("confirmed", &confirmed.rsvp)
                    .await
                    .map(|_| ())
                    .map_or_else(settle, Ok)
            },
        )
        .listen(async |promoted: Dispatched<AttendeePromoted>| -> laravel::Result<()> {
            if promoted.rsvp.status == RsvpStatus::Held {
                return Ok(());
            }
            notices::send_to_rsvp("waitlist_promoted", &promoted.rsvp)
                .await
                .map(|_| ())
                .map_or_else(settle, Ok)
        })
        .listen(async |updated: Dispatched<EventUpdated>| -> laravel::Result<()> {
            changed(&updated).await.map_or_else(settle, Ok)
        })
        .listen(async |postponed: Dispatched<EventPostponed>| -> laravel::Result<()> {
            if postponed.silent {
                return Ok(());
            }
            let data = NoticeData {
                reason: postponed.reason.clone(),
                ..NoticeData::default()
            };
            tell("postponed", &postponed.event, postponed.actor.as_ref(), &[], data)
                .await
                .map_or_else(settle, Ok)
        })
        .listen(
            async |rescheduled: Dispatched<EventRescheduled>| -> laravel::Result<()> {
                if rescheduled.silent {
                    return Ok(());
                }
                let data = NoticeData {
                    previous_starts_at: Some(time::iso(rescheduled.previous_starts_at)),
                    reason: rescheduled.reason.clone(),
                    ..NoticeData::default()
                };
                tell("rescheduled", &rescheduled.event, rescheduled.actor.as_ref(), &[], data)
                    .await
                    .map_or_else(settle, Ok)
            },
        )
        .listen(async |cancelled: Dispatched<EventCancelled>| -> laravel::Result<()> {
            if cancelled.silent {
                return Ok(());
            }
            let data = NoticeData {
                reason: cancelled.reason.clone(),
                ..NoticeData::default()
            };
            tell(
                "cancelled",
                &cancelled.event,
                cancelled.actor.as_ref(),
                &cancelled.released_holds,
                data,
            )
            .await
            .map_or_else(settle, Ok)
        })
        .listen(async |moved: Dispatched<EventMovedOnline>| -> laravel::Result<()> {
            if moved.silent {
                return Ok(());
            }
            tell(
                "moved_online",
                &moved.event,
                moved.actor.as_ref(),
                &[],
                NoticeData::default(),
            )
            .await
            .map_or_else(settle, Ok)
        });
}

/// An after-commit listener's failure: the write it follows is already committed, so the error is
/// reported and the caller still gets its result. Failing it would answer an error for a done
/// write, and the client's retry would repeat or be refused.
#[allow(clippy::unnecessary_wraps)] // The listener's own return type.
fn settle(error: EventsError) -> laravel::Result<()> {
    laravel::report(framework(error));
    Ok(())
}

async fn tell(
    kind: &str,
    event: &Event,
    actor: Option<&package_toolkit_for_rust_laravel::reference::ModelRef>,
    released: &[i64],
    data: NoticeData,
) -> Result<(), EventsError> {
    let Some(event) = fresh(event).await? else {
        return Ok(());
    };
    let audience = notices::audience(kind, &event, actor, released).await?;
    notices::send(kind, &event, &audience, None, data).await?;
    Ok(())
}

async fn invited(sent: &InvitationSent) -> Result<(), EventsError> {
    let Some(event) = Event::query().find(sent.invitation.event_id).await? else {
        return Ok(());
    };
    if phase(&event)? == EventPhase::Draft {
        return Ok(());
    }
    let data = NoticeData {
        token: Some(sent.token.expose().to_owned()),
        message: sent.message.clone(),
        ..NoticeData::default()
    };
    notices::send("invited", &event, &[sent.invitation.invitee()], None, data).await?;
    Ok(())
}

async fn changed(updated: &EventUpdated) -> Result<(), EventsError> {
    let changed: Vec<String> = updated
        .changed
        .iter()
        .filter(|field| NOTICEABLE.contains(&field.as_str()))
        .cloned()
        .collect();
    if updated.silent || changed.is_empty() {
        return Ok(());
    }
    let Some(event) = fresh(&updated.event).await? else {
        return Ok(());
    };
    if phase(&event)? == EventPhase::Draft {
        return Ok(());
    }
    let audience = notices::audience("updated", &event, updated.actor.as_ref(), &[]).await?;
    notices::send(
        "updated",
        &event,
        &audience,
        None,
        NoticeData {
            changed,
            ..NoticeData::default()
        },
    )
    .await?;
    Ok(())
}
