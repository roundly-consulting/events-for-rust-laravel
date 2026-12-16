//! The sweep and the repair (the PHP `Actions/Maintenance` and `ClaimReminderAction`).

use crate::keys::EventId;
use laravel::db::{col, values};
use laravel::time::Timestamp;

use crate::config::EventsConfig;
use crate::data::{CounterSnapshot, RepairOptions, RepairReport, SweepOptions, SweepResult};
use crate::enums::{EventPhase, RsvpStatus};
use crate::error::EventsError;
use crate::events::RemindersDispatched;
use crate::hosts::Hosts;
use crate::models::{AdmissionTier, Event, ReminderDelivery, Rsvp};
use crate::notices::{self, NoticeData};
use crate::seats::{self, SeatBook};
use crate::{lifecycle, time};

fn to_u64(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

/// Expires lapsed holds, promotes into the freed seats and sends the due reminders (the PHP
/// `SweepEventsAction`; `events:sweep` runs it every minute).
#[derive(Debug, Clone, Copy, Default)]
pub struct SweepEvents;

impl SweepEvents {
    /// Sweeps.
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn execute(&self, options: SweepOptions) -> Result<SweepResult, EventsError> {
        let mut result = SweepResult::default();
        let mut ids: Vec<EventId> = Rsvp::query()
            .filter(Rsvp::status.eq(RsvpStatus::Held))
            .filter(Rsvp::held_until.le(time::now()))
            .order_by(Rsvp::event_id.asc())
            .get()
            .await?
            .into_iter()
            .map(|rsvp| rsvp.event_id)
            .collect();
        ids.dedup();
        if let Some(limit) = options.limit {
            ids.truncate(limit);
        }
        for id in ids {
            if Event::query().find(id).await?.is_none() {
                continue;
            }
            result.events += 1;
            let (expired, promoted) = seats::transaction(async move || {
                let mut book = SeatBook::open(id, true).await?;
                let expired = seats::expire_holds(&mut book, false).await?.len();
                let promoted = seats::auto_promote(&mut book, None, false).await?.len();
                Ok((expired, promoted))
            })
            .await?;
            result.expired_holds += to_u64(expired);
            result.promoted += to_u64(promoted);
        }
        let (reminders, notified) = reminders(options).await?;
        result.reminders = reminders;
        result.notified = notified;
        Ok(result)
    }
}

async fn reminders(options: SweepOptions) -> Result<(u64, u64), EventsError> {
    let config = EventsConfig::current();
    let now = time::now();
    let lateness = config.reminder_max_lateness();
    let statuses = lifecycle::values_in(&[EventPhase::Scheduled, EventPhase::Rescheduled])?;
    let horizon = Timestamp::from_second(now.as_second() + 32 * 86_400).unwrap_or(now);
    let two_days_ago = Timestamp::from_second(now.as_second() - 2 * 86_400).unwrap_or(now);
    let chunk = options.chunk.max(1);
    let (mut reminders, mut notified) = (0_u64, 0_u64);
    let mut after: Option<EventId> = None;
    let mut seen = 0_usize;
    loop {
        let mut page = Event::query()
            .filter(Event::live())
            .filter(col("status").is_in(statuses.clone()))
            .filter(Event::starts_at.gt(now) | (Event::all_day.eq(true) & Event::starts_at.gt(two_days_ago)))
            .filter(Event::starts_at.le(horizon));
        if let Some(after) = after {
            page = page.filter(Event::id.gt(after));
        }
        let events = page
            .order_by(Event::id.asc())
            .limit(u64::try_from(chunk).unwrap_or(u64::MAX))
            .get()
            .await?;
        if events.is_empty() {
            break;
        }
        crate::keys::advanced("events", after.as_ref(), events.iter().map(|event| &event.id))?;
        for event in &events {
            after = Some(event.id);
            if options.limit.is_some_and(|limit| seen >= limit) {
                return Ok((reminders, notified));
            }
            seen += 1;
            let offsets = match event.own_reminders() {
                Some(offsets) => offsets,
                None => config.reminder_offset_list().unwrap_or_default(),
            };
            for offset in offsets {
                if let Some(count) = remind(event, &offset, now, &lateness).await? {
                    reminders += 1;
                    notified += to_u64(count);
                }
            }
        }
    }
    Ok((reminders, notified))
}

async fn remind(
    event: &Event,
    offset: &str,
    now: Timestamp,
    lateness: &time::IsoDuration,
) -> Result<Option<usize>, EventsError> {
    let anchor = notices::anchor(event);
    let Some(due) = time::reminder_due(anchor, &event.timezone, offset) else {
        return Ok(None);
    };
    let announced = match (event.rescheduled_at, event.published_at) {
        (Some(rescheduled), None) => Some(rescheduled),
        (Some(rescheduled), Some(published)) if rescheduled > published => Some(rescheduled),
        (_, published) => published,
    };
    if due > now || anchor <= now || announced.is_some_and(|announced| due < announced) || lateness.add_to(due) < now {
        return Ok(None);
    }
    let inserted = laravel::db::table("event_reminder_deliveries")
        .insert_or_ignore(values! {
            event_id: event.id,
            offset: offset.to_owned(),
            starts_at: event.starts_at,
            recipients: 0_i64,
        })
        .await?;
    if inserted != 1 {
        return Ok(None);
    }
    let audience = notices::audience("reminder", event, None, &[]).await?;
    let count = notices::send(
        "reminder",
        event,
        &audience,
        None,
        NoticeData {
            offset: Some(offset.to_owned()),
            ..NoticeData::default()
        },
    )
    .await?;
    let recipients = i64::try_from(count).unwrap_or(i64::MAX);
    ReminderDelivery::query()
        .filter(ReminderDelivery::event_id.eq(event.id))
        .filter(ReminderDelivery::offset.eq(offset.to_owned()))
        .filter(ReminderDelivery::starts_at.eq(event.starts_at))
        .update()
        .dispatched_at(Some(now))
        .recipients(recipients)
        .await?;
    RemindersDispatched {
        event: event.clone(),
        offset: offset.to_owned(),
        recipients,
    }
    .dispatch()
    .await?;
    Ok(Some(count))
}

/// Recounts every event's counters and releases the RSVPs of deleted attendees (the PHP
/// `RepairEventsAction`; `events:repair`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RepairEvents;

impl RepairEvents {
    /// Repairs, or only reports with `dry_run`.
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn execute(&self, options: RepairOptions) -> Result<RepairReport, EventsError> {
        let mut report = RepairReport {
            dry_run: options.dry_run,
            ..RepairReport::default()
        };
        if options.orphans {
            report.orphans_released = orphans(options.dry_run).await?;
        }
        if options.counts {
            let mut after: Option<EventId> = None;
            loop {
                let mut page = Event::query();
                if let Some(after) = after {
                    page = page.filter(Event::id.gt(after));
                }
                let events = page
                    .order_by(Event::id.asc())
                    .limit(u64::try_from(options.chunk.max(1)).unwrap_or(u64::MAX))
                    .get()
                    .await?;
                if events.is_empty() {
                    break;
                }
                crate::keys::advanced("events", after.as_ref(), events.iter().map(|event| &event.id))?;
                for event in events {
                    after = Some(event.id);
                    report.events_checked += 1;
                    if counts(event.id, options.dry_run).await? {
                        report.counters_fixed += 1;
                    }
                }
            }
        }
        Ok(report)
    }
}

async fn counts(event: EventId, dry_run: bool) -> Result<bool, EventsError> {
    seats::transaction(async move || {
        seats::lock_event(event, true).await?;
        let stored = seats::stored_counters(event).await?;
        let actual: CounterSnapshot = seats::recount(event).await?;
        if stored == actual {
            return Ok(false);
        }
        if !dry_run {
            Event::query()
                .filter(Event::id.eq(event))
                .update_values(values! {
                    seats_taken: actual.seats_taken,
                    going_count: actual.going_count,
                    interested_count: actual.interested_count,
                    waitlist_count: actual.waitlist_count,
                })
                .await?;
            for (tier, seats) in &actual.tier_seats {
                AdmissionTier::query()
                    .filter(AdmissionTier::id.eq(*tier))
                    .update_values(values! { seats_taken: *seats })
                    .await?;
            }
        }
        Ok(true)
    })
    .await
}

/// Releases the RSVPs whose attendee row is gone.
async fn orphans(dry_run: bool) -> Result<u64, EventsError> {
    let hosts = Hosts::current().await;
    let mut pairs: Vec<(String, crate::keys::HostKey)> = Rsvp::query()
        .get()
        .await?
        .into_iter()
        .map(|rsvp| (rsvp.attendee_type, rsvp.attendee_id))
        .collect();
    pairs.sort();
    pairs.dedup();
    let mut released = 0_u64;
    for (kind, id) in pairs {
        if !hosts.is_attendee_type(&kind) {
            continue;
        }
        let attendee =
            package_toolkit_for_rust_laravel::reference::ModelRef::new(kind.clone(), crate::keys::host_ref(&id));
        // A soft-deleted attendee keeps its RSVPs: only a row that is gone is an orphan.
        if hosts.load_attendee_with_trashed(&attendee).await?.is_some() {
            continue;
        }
        released += if dry_run {
            Rsvp::query()
                .filter(Rsvp::attendee_type.eq(kind.clone()))
                .filter(Rsvp::attendee_id.eq(id))
                .count()
                .await?
        } else {
            to_u64(super::rsvps::release_attendee(&attendee).await?)
        };
    }
    Ok(released)
}
