//! Notices to attendees and invitees (the PHP `Notifier`, `RecipientResolver`,
//! `EventNotification` and its nine subclasses).
//!
//! A notice is queued per recipient, once the transaction that caused it commits. The worker
//! checks again that it still applies (the PHP `shouldSend`), renders it in the recipient's
//! locale and hands it to the bound [`DeliversEventNotices`]; the default sends mail.

use std::fmt::Write as _;

use std::sync::Arc;

use laravel::mail::{Mailable, Message};
use laravel::queue::{Queueable, job};
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use package_toolkit_for_rust_laravel::translation;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::EventsConfig;
use crate::enums::{EventPhase, InvitationStatus, RsvpStatus};
use crate::error::EventsError;
use crate::hosts::{Hosts, host_key};
use crate::models::{Event, EventInvitation, Rsvp};
use crate::{NAMESPACE, time};

/// The notice types (`events.notifications.types`).
pub const NOTICE_TYPES: [&str; 9] = [
    "invited",
    "confirmed",
    "waitlist_promoted",
    "reminder",
    "updated",
    "postponed",
    "rescheduled",
    "cancelled",
    "moved_online",
];

/// The extra values a notice carries (the PHP `$data`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticeData {
    /// The invitation token, encrypted while queued (`invited`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// The organizer's message (`invited`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The fields that changed (`updated`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<String>,
    /// Why (`postponed`, `rescheduled`, `cancelled`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The start before a reschedule, ISO-8601 (`rescheduled`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_starts_at: Option<String>,
    /// The reminder offset (`reminder`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<String>,
}

/// A notice's button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NoticeAction {
    /// The button text.
    pub text: String,
    /// The link.
    pub url: String,
}

/// A rendered notice: the PHP `MailMessage` content plus the `toArray` payload.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EventNotice {
    /// The type (`confirmed`, …).
    #[serde(rename = "type")]
    pub kind: String,
    /// Who it goes to.
    #[serde(skip)]
    pub recipient: ModelRef,
    /// The recipient's address, when it has one.
    #[serde(skip)]
    pub email: Option<String>,
    /// The subject.
    pub subject: String,
    /// The greeting.
    pub greeting: String,
    /// The lines.
    pub lines: Vec<String>,
    /// The button.
    pub action: Option<NoticeAction>,
    /// The data payload (the PHP `toArray`): `type`, `event` and the type's own keys.
    pub payload: Value,
}

impl EventNotice {
    /// The HTML body.
    #[must_use]
    pub fn html(&self) -> String {
        let mut html = String::from(
            "<!DOCTYPE html><html><body style=\"font-family:-apple-system,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:#2d3748;\">",
        );
        let _ = write!(html, "<h1 style=\"font-size:18px;\">{}</h1>", escape(&self.greeting));
        for line in &self.lines {
            let _ = write!(html, "<p>{}</p>", escape(line));
        }
        if let Some(action) = &self.action {
            let _ = write!(
                html,
                "<p><a href=\"{}\" style=\"display:inline-block;padding:8px 18px;background:#2d3748;color:#fff;border-radius:4px;text-decoration:none;\">{}</a></p>",
                escape(&action.url),
                escape(&action.text)
            );
        }
        html.push_str("</body></html>");
        html
    }

    /// The text body.
    #[must_use]
    pub fn text(&self) -> String {
        let mut lines = vec![self.greeting.clone()];
        lines.extend(self.lines.iter().cloned());
        if let Some(action) = &self.action {
            lines.push(format!("{}: {}", action.text, action.url));
        }
        lines.join("\n\n")
    }
}

impl Mailable for EventNotice {
    fn build(&self) -> laravel::Result<Message> {
        Ok(Message::new()
            .subject(self.subject.clone())
            .html(self.html())
            .text(self.text()))
    }
}

fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#039;"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Delivers a rendered notice (the PHP notification channels). Bind yours with
/// `app.swap_as(Arc::new(Sms) as Arc<dyn DeliversEventNotices>)` to send through another
/// channel, or store the `payload` (the PHP `database` channel); the default mails it.
#[async_trait]
pub trait DeliversEventNotices: Send + Sync {
    /// Sends `notice`.
    async fn deliver(&self, notice: &EventNotice) -> Result<(), EventsError>;
}

/// The default channel: mail to the recipient's address; none sends nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct MailNotices;

#[async_trait]
impl DeliversEventNotices for MailNotices {
    async fn deliver(&self, notice: &EventNotice) -> Result<(), EventsError> {
        if let Some(email) = &notice.email {
            laravel::mail::to(email.as_str()).send(notice.clone()).await?;
        }
        Ok(())
    }
}

async fn channel() -> Arc<dyn DeliversEventNotices> {
    if laravel::context::Context::current().is_some()
        && let Ok(channel) = package_toolkit_for_rust_laravel::app::resolve::<dyn DeliversEventNotices>().await
    {
        return Arc::from(channel);
    }
    Arc::new(MailNotices)
}

/// The default audience of a notice type.
fn default_audience(kind: &str) -> &'static [RsvpStatus] {
    use RsvpStatus::{Going, Held, Interested, Waitlisted};
    match kind {
        "updated" | "moved_online" => &[Going, Held],
        "postponed" | "rescheduled" | "cancelled" => &[Going, Held, Waitlisted, Interested],
        _ => &[Going],
    }
}

/// The statuses a notice type goes to (the PHP `RecipientResolver::statuses`).
#[must_use]
pub fn statuses(kind: &str) -> Vec<RsvpStatus> {
    EventsConfig::current().audience(kind, default_audience(kind))
}

/// The attendees a notice goes to (the PHP `RecipientResolver::audience`): the type's statuses
/// (plus the holds a cancellation released), registered host types that can see the event, not
/// the actor unless `notify_actor`, each once.
pub(crate) async fn audience(
    kind: &str,
    event: &Event,
    actor: Option<&ModelRef>,
    released: &[i64],
) -> Result<Vec<ModelRef>, EventsError> {
    let statuses = statuses(kind);
    let rsvps = Rsvp::query()
        .filter(Rsvp::event_id.eq(event.id))
        .order_by(Rsvp::id.asc())
        .get()
        .await?;
    let released_too = kind == "cancelled" && statuses.contains(&RsvpStatus::Held) && !released.is_empty();
    let notify_actor = EventsConfig::current().notify_actor;
    let hosts = Hosts::current().await;
    let mut out: Vec<ModelRef> = Vec::new();
    for rsvp in rsvps {
        let wanted = statuses.contains(&rsvp.status)
            || (released_too && rsvp.status == RsvpStatus::Expired && released.contains(&rsvp.id));
        if !wanted {
            continue;
        }
        let attendee = rsvp.attendee();
        if out.contains(&attendee) || (actor == Some(&attendee) && !notify_actor) {
            continue;
        }
        if hosts.load_attendee(&attendee).await?.is_none() {
            continue;
        }
        if crate::policy::can_view(event, Some(&attendee)).await? {
            out.push(attendee);
        }
    }
    Ok(out)
}

/// Queues a notice to each recipient that is a registered attendee type (the PHP
/// `Notifier::send`). Returns how many it queued.
pub(crate) async fn send(
    kind: &str,
    event: &Event,
    recipients: &[ModelRef],
    rsvp: Option<i64>,
    data: NoticeData,
) -> Result<usize, EventsError> {
    if !EventsConfig::current().notice_enabled(kind) {
        return Ok(0);
    }
    let hosts = Hosts::current().await;
    let mut data = data;
    if let Some(token) = &data.token {
        data.token = Some(laravel::crypt::encrypt_string(token)?);
    }
    let queue = EventsConfig::current().notifications_queue.trim().to_owned();
    let mut count = 0;
    for recipient in recipients {
        if !hosts.is_attendee_type(&recipient.kind) || host_key(recipient).is_err() {
            continue;
        }
        let job = SendEventNoticeJob {
            kind: kind.to_owned(),
            event_id: event.id,
            rsvp_id: rsvp,
            recipient_type: recipient.kind.clone(),
            recipient_id: host_key(recipient)?,
            data: data.clone(),
        };
        let pending = job.dispatch();
        let outcome = if queue.is_empty() {
            pending.await
        } else {
            pending.on_queue(queue.clone()).await
        };
        match outcome {
            Ok(_) => count += 1,
            // One recipient's queue failure doesn't stop the rest; it's reported, as PHP's
            // `Notifier::send` reports it.
            Err(error) => laravel::report(error),
        }
    }
    Ok(count)
}

/// Queues a notice about an RSVP to its attendee.
pub(crate) async fn send_to_rsvp(kind: &str, rsvp: &Rsvp) -> Result<usize, EventsError> {
    let Some(event) = Event::query().find(rsvp.event_id).await? else {
        return Ok(0);
    };
    send(kind, &event, &[rsvp.attendee()], Some(rsvp.id), NoticeData::default()).await
}

/// Whether a notice still applies when it goes out (the PHP `RecipientResolver::stillApplies`).
async fn still_applies(
    kind: &str,
    event: &Event,
    recipient: &ModelRef,
    data: &NoticeData,
) -> Result<bool, EventsError> {
    if event.trashed() || !crate::policy::can_view(event, Some(recipient)).await? {
        return Ok(false);
    }
    let Ok(id) = host_key(recipient) else {
        return Ok(false);
    };
    if kind == "invited" {
        let query = EventInvitation::query()
            .filter(EventInvitation::event_id.eq(event.id))
            .filter(EventInvitation::invitee_type.eq(recipient.kind.clone()))
            .filter(EventInvitation::invitee_id.eq(id));
        let Some(token) = &data.token else {
            return Ok(query
                .filter(EventInvitation::status.eq(InvitationStatus::Pending))
                .exists()
                .await?);
        };
        let Some(hash) = crate::codes::token_hash(token) else {
            return Ok(false);
        };
        return Ok(query
            .filter(
                laravel::db::col("status")
                    .is_in([InvitationStatus::Pending.as_str(), InvitationStatus::Accepted.as_str()]),
            )
            .filter(EventInvitation::token_hash.eq(hash))
            .exists()
            .await?);
    }
    let status = Rsvp::query()
        .filter(Rsvp::event_id.eq(event.id))
        .filter(Rsvp::attendee_type.eq(recipient.kind.clone()))
        .filter(Rsvp::attendee_id.eq(id))
        .first()
        .await?
        .map(|rsvp| rsvp.status);
    Ok(match kind {
        "confirmed" => status == Some(RsvpStatus::Going),
        "waitlist_promoted" => matches!(status, Some(RsvpStatus::Going | RsvpStatus::Held)),
        "reminder" => {
            let phase = crate::lifecycle::phase_of(event.status.as_deref())?;
            status == Some(RsvpStatus::Going)
                && matches!(phase, EventPhase::Scheduled | EventPhase::Rescheduled)
                && anchor(event) > time::now()
        }
        "cancelled" => status.is_some_and(|status| status == RsvpStatus::Expired || statuses(kind).contains(&status)),
        _ => status.is_some_and(|status| statuses(kind).contains(&status)),
    })
}

/// What reminders count back from.
pub(crate) fn anchor(event: &Event) -> Timestamp {
    time::reminder_anchor(
        event.starts_at,
        event.all_day,
        event.starts_on,
        &event.timezone,
        EventsConfig::current().all_day_at(),
    )
}

const EN_MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const SK_MONTHS: [&str; 12] = [
    "januára",
    "februára",
    "marca",
    "apríla",
    "mája",
    "júna",
    "júla",
    "augusta",
    "septembra",
    "októbra",
    "novembra",
    "decembra",
];

/// An instant on the event's wall clock, as the notices print it (the PHP
/// `EventNotification::when`: Carbon's `LL` for all-day events, else `LLL` (`LL LT` in Slovak)
/// and the zone abbreviation).
#[must_use]
pub fn when(instant: Timestamp, timezone: &str, all_day: bool, locale: &str) -> String {
    let zone = time::zone(timezone);
    let local = instant.to_zoned_datetime(zone.clone());
    let month = usize::try_from(local.month() - 1).unwrap_or(0);
    let slovak = locale.starts_with("sk");
    let date = if slovak {
        format!(
            "{:02}. {} {}",
            local.day(),
            SK_MONTHS.get(month).unwrap_or(&""),
            local.year()
        )
    } else {
        format!(
            "{} {}, {}",
            EN_MONTHS.get(month).unwrap_or(&""),
            local.day(),
            local.year()
        )
    };
    if all_day {
        return date;
    }
    let abbreviation = zone.to_offset_info(instant).abbreviation().to_owned();
    if slovak {
        // Carbon's Slovak `LT` is `HH:mm`.
        return format!("{date} {:02}:{:02} {abbreviation}", local.hour(), local.minute());
    }
    let hour = match local.hour() % 12 {
        0 => 12,
        hour => hour,
    };
    let meridiem = if local.hour() < 12 { "AM" } else { "PM" };
    format!("{date} {hour}:{:02} {meridiem} {abbreviation}", local.minute())
}

fn line(locale: &str, key: &str, replace: &[(&str, &str)]) -> String {
    translation::trans_in(locale, &format!("{NAMESPACE}::notifications.{key}"), replace)
}

/// What a notice needs beyond its type and event.
#[derive(Debug, Clone, Default)]
pub struct NoticeContext {
    /// The RSVP it concerns.
    pub rsvp: Option<Rsvp>,
    /// The extra values (the token already decrypted).
    pub data: NoticeData,
    /// The join link the recipient may see.
    pub online_url: Option<String>,
    /// The event page.
    pub event_url: Option<String>,
    /// The invitation page.
    pub invitation_url: Option<String>,
    /// The ticket page.
    pub rsvp_url: Option<String>,
}

/// Renders a notice in `locale` (the PHP `toMail` and `toArray`).
// One arm per notice kind, as the PHP notifications.
#[allow(clippy::too_many_lines)]
#[must_use]
pub fn render(kind: &str, event: &Event, recipient: &ModelRef, context: &NoticeContext, locale: &str) -> EventNotice {
    package_toolkit_for_rust_laravel::locale::using(locale, || {
        let title = event.title_text();
        let when_text = when(event.starts_at, &event.timezone, event.all_day, locale);
        let typed = |key: &str, extra: &[(&str, &str)]| {
            let mut replace = vec![("title", title.as_str()), ("when", when_text.as_str())];
            replace.extend_from_slice(extra);
            line(locale, &format!("{kind}.{key}"), &replace)
        };
        let data = &context.data;
        let reason = data.reason.as_deref().filter(|reason| !reason.is_empty());
        let reason_line = reason.map(|reason| line(locale, "reason", &[("reason", reason)]));
        let join_line = context
            .online_url
            .as_deref()
            .map(|url| line(locale, "join", &[("url", url)]));
        let mut lines = vec![typed("body", &[])];
        let mut action = context.event_url.clone().map(|url| NoticeAction {
            text: line(locale, "view_event", &[]),
            url,
        });
        let mut payload = json!({});
        match kind {
            "invited" => {
                if let Some(message) = data.message.as_deref().filter(|message| !message.is_empty()) {
                    lines.push(line(locale, "invited.message", &[("message", message)]));
                }
                if let Some(url) = context.invitation_url.clone() {
                    action = Some(NoticeAction {
                        text: line(locale, "invited.action", &[]),
                        url,
                    });
                }
                payload = json!({ "message": data.message });
            }
            "confirmed" => {
                if let Some(rsvp) = &context.rsvp {
                    if rsvp.guests > 0 {
                        let count = rsvp.guests.to_string();
                        lines.push(translation::choice_in(
                            locale,
                            &format!("{NAMESPACE}::notifications.confirmed.guests"),
                            rsvp.guests,
                            &[("count", count.as_str())],
                        ));
                    }
                    if let Some(code) = rsvp.check_in_code_text() {
                        lines.push(typed("code", &[("code", code.as_str())]));
                    }
                }
                if let Some(url) = context.rsvp_url.clone() {
                    action = Some(NoticeAction {
                        text: line(locale, "confirmed.action", &[]),
                        url,
                    });
                }
                payload = json!({ "rsvp": context.rsvp.as_ref().map(|rsvp| json!({
                    "id": rsvp.id, "status": rsvp.status.as_str(), "guests": rsvp.guests,
                })) });
            }
            "waitlist_promoted" => {
                let held = context.rsvp.as_ref().filter(|rsvp| rsvp.is_held());
                if let Some(until) = held.and_then(|rsvp| rsvp.held_until) {
                    let until = when(until, &event.timezone, event.all_day, locale);
                    lines.push(typed("held", &[("until", until.as_str())]));
                }
                if let Some(url) = held.and_then(|rsvp| rsvp.payment_url.clone()) {
                    action = Some(NoticeAction {
                        text: line(locale, "waitlist_promoted.pay", &[]),
                        url,
                    });
                }
                payload = json!({ "rsvp": context.rsvp.as_ref().map(|rsvp| json!({
                    "id": rsvp.id, "status": rsvp.status.as_str(),
                })) });
            }
            "reminder" => {
                lines.extend(join_line);
                payload = json!({ "offset": data.offset });
            }
            "updated" => {
                if data.changed.iter().any(|field| field == "online_url") {
                    lines.extend(join_line);
                }
                payload = json!({ "changed": data.changed });
            }
            "moved_online" => lines.extend(join_line),
            "postponed" | "cancelled" => {
                lines.extend(reason_line);
                payload = json!({ "reason": data.reason });
            }
            "rescheduled" => {
                if let Some(previous) = data
                    .previous_starts_at
                    .as_deref()
                    .and_then(|previous| previous.parse::<Timestamp>().ok())
                {
                    let previous = when(previous, &event.timezone, event.all_day, locale);
                    lines.push(typed("previous", &[("previous", previous.as_str())]));
                }
                lines.extend(reason_line);
                payload = json!({ "previous_starts_at": data.previous_starts_at, "reason": data.reason });
            }
            _ => {}
        }
        let mut full = json!({
            "type": kind,
            "event": {
                "id": event.uuid.to_string(),
                "title": title,
                "starts_at": time::iso_in(event.starts_at, &event.timezone),
                "timezone": event.timezone,
                "all_day": event.all_day,
            },
        });
        if let (Some(full), Value::Object(extra)) = (full.as_object_mut(), payload) {
            full.extend(extra);
        }
        EventNotice {
            kind: kind.to_owned(),
            recipient: recipient.clone(),
            email: None,
            subject: typed("subject", &[]),
            greeting: typed("greeting", &[]),
            lines,
            action,
            payload: full,
        }
    })
}

/// Sends one notice to one recipient (the PHP queued `EventNotification`). It carries keys, the
/// type and the extra values; the invitation token is encrypted.
#[derive(Debug, Clone, Queueable)]
pub struct SendEventNoticeJob {
    /// The type.
    pub kind: String,
    /// The event.
    pub event_id: crate::keys::EventId,
    /// The RSVP it concerns.
    pub rsvp_id: Option<i64>,
    /// The recipient's morph type.
    pub recipient_type: String,
    /// The recipient's key.
    pub recipient_id: crate::keys::HostKey,
    /// The extra values.
    pub data: NoticeData,
}

#[job]
impl SendEventNoticeJob {
    async fn handle(self) -> laravel::Result<()> {
        deliver(self).await.map_err(crate::error::framework)
    }
}

async fn deliver(job: SendEventNoticeJob) -> Result<(), EventsError> {
    let Some(event) = Event::query().find(job.event_id).await? else {
        return Ok(());
    };
    let recipient = ModelRef::new(job.recipient_type.clone(), crate::keys::host_ref(&job.recipient_id));
    let hosts = Hosts::current().await;
    let Some(attendee) = hosts.load_attendee(&recipient).await? else {
        return Ok(());
    };
    let mut data = job.data;
    if let Some(token) = &data.token {
        data.token = Some(laravel::crypt::decrypt_string(token)?);
    }
    if !still_applies(&job.kind, &event, &recipient, &data).await? {
        return Ok(());
    }
    let rsvp = match job.rsvp_id {
        Some(id) => Rsvp::query().find(id).await?,
        None => None,
    };
    let locale = attendee
        .locale()
        .filter(|locale| package_toolkit_for_rust_laravel::locale::is_valid(locale))
        .unwrap_or_else(package_toolkit_for_rust_laravel::locale::current);
    let urls = crate::urls::urls().await;
    let online_url = crate::urls::online_url_for(&event, Some(&recipient)).await?;
    let (event_url, invitation_url, rsvp_url) = package_toolkit_for_rust_laravel::locale::using(&locale, || {
        (
            urls.event(&event),
            data.token.as_deref().and_then(|token| urls.invitation(token)),
            rsvp.as_ref().and_then(|rsvp| urls.rsvp(rsvp, &event)),
        )
    });
    let context = NoticeContext {
        rsvp,
        data,
        online_url,
        event_url,
        invitation_url,
        rsvp_url,
    };
    let mut notice = render(&job.kind, &event, &recipient, &context, &locale);
    notice.email = attendee.email();
    // A failed delivery fails the job, so the queue retries it (and reports the last failure),
    // as PHP's queued notification does.
    channel().await.deliver(&notice).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slovak_time_has_two_digit_hours() {
        // Carbon's Slovak `LT` is `HH:mm`.
        let morning: Timestamp = "2027-02-10T08:00:00Z".parse().unwrap_or_default();
        assert_eq!(
            when(morning, "Europe/Bratislava", false, "sk"),
            "10. februára 2027 09:00 CET"
        );
    }
}
