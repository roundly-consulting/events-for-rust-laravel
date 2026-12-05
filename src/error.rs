//! The package's errors (the PHP `EventsException` family): each carries the PHP error code, HTTP
//! status and translated message.

use std::fmt;

use package_toolkit_for_rust_laravel::config::ConfigError;
use package_toolkit_for_rust_laravel::translation;

use crate::NAMESPACE;

/// A translated line of `events::messages`: its key and replacements, translated when shown (the
/// PHP `Messages::get`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// The key under `events::messages.`, such as `schedule_too_long`.
    pub key: &'static str,
    /// The replacements.
    pub replace: Vec<(&'static str, String)>,
}

impl Message {
    /// A message without replacements.
    #[must_use]
    pub const fn new(key: &'static str) -> Self {
        Self {
            key,
            replace: Vec::new(),
        }
    }

    /// A message with replacements.
    #[must_use]
    pub fn with(key: &'static str, replace: &[(&'static str, &str)]) -> Self {
        Self {
            key,
            replace: replace
                .iter()
                .map(|(name, value)| (*name, (*value).to_owned()))
                .collect(),
        }
    }

    /// The message in the current locale.
    #[must_use]
    pub fn text(&self) -> String {
        let key = format!("{NAMESPACE}::messages.{}", self.key);
        let replace: Vec<(&str, &str)> = self
            .replace
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        translation::trans_with(&key, &replace)
    }
}

impl fmt::Display for Message {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text())
    }
}

/// Why a check-in was refused (the PHP `CheckInRefusedException::reason()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckInRefusal {
    /// The code belongs to another event.
    WrongEvent,
    /// The attendee is not going.
    NotGoing,
    /// The event is not on (draft, postponed, cancelled, completed).
    EventNotActive,
    /// Outside the check-in window.
    OutsideWindow,
}

impl CheckInRefusal {
    /// The wire value (`wrong_event`, …).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WrongEvent => "wrong_event",
            Self::NotGoing => "not_going",
            Self::EventNotActive => "event_not_active",
            Self::OutsideWindow => "outside_window",
        }
    }
}

/// Everything the package can fail with.
#[derive(Debug, Clone, thiserror::Error, laravel::errors::Status)]
pub enum EventsError {
    /// No such event (`event_not_found`).
    #[error("{0}")]
    #[status(404)]
    EventNotFound(Message),
    /// No such venue (`venue_not_found`).
    #[error("{0}")]
    #[status(404)]
    VenueNotFound(Message),
    /// No such ticket type (`tier_not_found`).
    #[error("{0}")]
    #[status(404)]
    TierNotFound(Message),
    /// No such RSVP, or no RSVP holds a payment reference (`rsvp_not_found`).
    #[error("{0}")]
    #[status(404)]
    RsvpNotFound(Message),
    /// The event is deleted (`event_trashed`).
    #[error("{0}")]
    #[status(409)]
    EventTrashed(Message),
    /// An invalid event attribute (`invalid_event`).
    #[error("{0}")]
    #[status(422)]
    InvalidEvent(Message),
    /// A poster media-library refused: wrong type or size, or an unknown or expired draft
    /// (`invalid_poster`).
    #[error("{0}")]
    #[status(422)]
    InvalidPoster(Message),
    /// An invalid schedule (`invalid_schedule`).
    #[error("{0}")]
    #[status(422)]
    InvalidSchedule(Message),
    /// An invalid venue (`invalid_venue`).
    #[error("{0}")]
    #[status(422)]
    InvalidVenue(Message),
    /// The venue still has events (`venue_in_use`).
    #[error("{0}")]
    #[status(422)]
    VenueInUse(Message),
    /// An invalid ticket type (`invalid_tier`).
    #[error("{0}")]
    #[status(422)]
    InvalidTier(Message),
    /// A ticket type key is taken (`tier_key_taken`).
    #[error("{0}")]
    #[status(422)]
    TierKeyTaken(Message),
    /// The ticket type is in use (`tier_in_use`).
    #[error("{0}")]
    #[status(422)]
    TierInUse(Message),
    /// A ticket type is needed (`tier_required`).
    #[error("{0}")]
    #[status(422)]
    TierRequired(Message),
    /// The ticket type is not on sale (`tier_not_on_sale`).
    #[error("{0}")]
    #[status(409)]
    TierNotOnSale(Message),
    /// The ticket type is sold out (`tier_sold_out`).
    #[error("{0}")]
    #[status(409)]
    TierSoldOut(Message),
    /// The event is full (`event_full`).
    #[error("{0}")]
    #[status(409)]
    EventFull(Message),
    /// The party size is out of range (`invalid_guest_count`).
    #[error("{0}")]
    #[status(422)]
    InvalidGuestCount(Message),
    /// The event takes no RSVPs now (`rsvp_closed`).
    #[error("{0}")]
    #[status(409)]
    RsvpClosed(Message),
    /// An RSVP can't move that way (`invalid_rsvp_transition`).
    #[error("{0}")]
    #[status(409)]
    InvalidRsvpTransition(Message),
    /// The payment hold lapsed (`hold_expired`).
    #[error("{0}")]
    #[status(409)]
    HoldExpired(Message),
    /// The event is by invitation only (`invitation_required`).
    #[error("{0}")]
    #[status(403)]
    InvitationRequired(Message),
    /// The invitation token is not valid (`invalid_invitation`).
    #[error("{0}")]
    #[status(404)]
    InvalidInvitation(Message),
    /// The check-in code is not valid (`invalid_code`).
    #[error("{0}")]
    #[status(404)]
    InvalidCode(Message),
    /// A check-in was refused (`check_in_refused`).
    #[error("{}", Message::new(match .0 {
        CheckInRefusal::WrongEvent => "check_in_refused.wrong_event",
        CheckInRefusal::NotGoing => "check_in_refused.not_going",
        CheckInRefusal::EventNotActive => "check_in_refused.event_not_active",
        CheckInRefusal::OutsideWindow => "check_in_refused.outside_window",
    }))]
    #[status(409)]
    CheckInRefused(CheckInRefusal),
    /// The organizer may not be used (`invalid_organizer`).
    #[error("{0}")]
    #[status(422)]
    InvalidOrganizer(Message),
    /// The lifecycle has no such transition (`unknown_transition`).
    #[error("{0}")]
    #[status(422)]
    UnknownTransition(Message),
    /// The lifecycle refused the transition (`transition_denied`, 422).
    #[error("{}", Message::new("transition_denied"))]
    #[status(422)]
    TransitionDenied {
        /// The denial codes.
        denials: Vec<String>,
    },
    /// The lifecycle refused the transition until later (`transition_denied`, 429).
    #[error("{}", Message::new("transition_denied"))]
    #[status(429)]
    TransitionThrottled {
        /// The denial codes.
        denials: Vec<String>,
        /// Seconds until a retry may pass.
        retry_after: i64,
    },
    /// An unknown alias or dangling reference (`unknown_alias`).
    #[error("{0}")]
    #[status(422)]
    UnknownAlias(Message),
    /// An invalid query filter (`invalid_query`, 422).
    #[error("{0}")]
    #[status(422)]
    InvalidQuery(Message),
    /// A sort that needs another filter (`invalid_query`, 400).
    #[error("{0}")]
    #[status(400)]
    BadQuery(Message),
    /// The action is not allowed (`forbidden`).
    #[error("{0}")]
    #[status(403)]
    Forbidden(Message),
    /// A tag failure surfaced by the tags package.
    #[error("{0}")]
    #[status(422)]
    Tags(String, &'static str),
    /// The configuration is invalid.
    #[error("{0}")]
    #[status(500)]
    InvalidConfiguration(ConfigError),
    /// The configured lifecycle can't run events (the PHP `InvalidEventLifecycleException`).
    #[error("The lifecycle configured for events ({definition}) cannot run events: {reason}")]
    #[status(500)]
    InvalidLifecycle {
        /// The definition's name.
        definition: String,
        /// What is wrong with it.
        reason: String,
    },
    /// A host model or type isn't registered with the provider.
    #[error("{0}")]
    #[status(500)]
    Usage(String),
    /// A database or framework failure.
    #[error("{0}")]
    #[status(500)]
    Framework(laravel::Error),
}

impl From<laravel::Error> for EventsError {
    fn from(error: laravel::Error) -> Self {
        Self::lift(error)
    }
}

impl From<ConfigError> for EventsError {
    fn from(error: ConfigError) -> Self {
        Self::InvalidConfiguration(error)
    }
}

impl From<laravel::db::sqlx::Error> for EventsError {
    fn from(error: laravel::db::sqlx::Error) -> Self {
        Self::Framework(laravel::Error::from(error))
    }
}

impl EventsError {
    /// The error as it is, when a framework error wraps one.
    #[must_use]
    pub fn lift(error: laravel::Error) -> Self {
        error.downcast_ref::<Self>().cloned().unwrap_or(Self::Framework(error))
    }

    /// The PHP `errorCode()`.
    #[must_use]
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::EventNotFound(_) => "event_not_found",
            Self::VenueNotFound(_) => "venue_not_found",
            Self::TierNotFound(_) => "tier_not_found",
            Self::RsvpNotFound(_) => "rsvp_not_found",
            Self::EventTrashed(_) => "event_trashed",
            Self::InvalidEvent(_) => "invalid_event",
            Self::InvalidPoster(_) => "invalid_poster",
            Self::InvalidSchedule(_) => "invalid_schedule",
            Self::InvalidVenue(_) => "invalid_venue",
            Self::VenueInUse(_) => "venue_in_use",
            Self::InvalidTier(_) => "invalid_tier",
            Self::TierKeyTaken(_) => "tier_key_taken",
            Self::TierInUse(_) => "tier_in_use",
            Self::TierRequired(_) => "tier_required",
            Self::TierNotOnSale(_) => "tier_not_on_sale",
            Self::TierSoldOut(_) => "tier_sold_out",
            Self::EventFull(_) => "event_full",
            Self::InvalidGuestCount(_) => "invalid_guest_count",
            Self::RsvpClosed(_) => "rsvp_closed",
            Self::InvalidRsvpTransition(_) => "invalid_rsvp_transition",
            Self::HoldExpired(_) => "hold_expired",
            Self::InvitationRequired(_) => "invitation_required",
            Self::InvalidInvitation(_) => "invalid_invitation",
            Self::InvalidCode(_) => "invalid_code",
            Self::CheckInRefused(_) => "check_in_refused",
            Self::InvalidOrganizer(_) => "invalid_organizer",
            Self::UnknownTransition(_) => "unknown_transition",
            Self::TransitionDenied { .. } | Self::TransitionThrottled { .. } => "transition_denied",
            Self::UnknownAlias(_) => "unknown_alias",
            Self::InvalidQuery(_) | Self::BadQuery(_) => "invalid_query",
            Self::Forbidden(_) => "forbidden",
            Self::Tags(_, code) => code,
            Self::InvalidConfiguration(_) | Self::InvalidLifecycle { .. } | Self::Usage(_) => "invalid_configuration",
            Self::Framework(_) => "server_error",
        }
    }

    /// The PHP `status()`.
    #[must_use]
    pub fn status(&self) -> u16 {
        match self {
            Self::EventNotFound(_)
            | Self::VenueNotFound(_)
            | Self::TierNotFound(_)
            | Self::RsvpNotFound(_)
            | Self::InvalidInvitation(_)
            | Self::InvalidCode(_) => 404,
            Self::EventTrashed(_)
            | Self::TierNotOnSale(_)
            | Self::TierSoldOut(_)
            | Self::EventFull(_)
            | Self::RsvpClosed(_)
            | Self::InvalidRsvpTransition(_)
            | Self::HoldExpired(_)
            | Self::CheckInRefused(_) => 409,
            Self::InvitationRequired(_) | Self::Forbidden(_) => 403,
            Self::TransitionThrottled { .. } => 429,
            Self::BadQuery(_) => 400,
            Self::InvalidConfiguration(_) | Self::InvalidLifecycle { .. } | Self::Usage(_) | Self::Framework(_) => 500,
            _ => 422,
        }
    }

    /// The denial codes of a refused transition (the PHP `denials()`).
    #[must_use]
    pub fn denials(&self) -> &[String] {
        match self {
            Self::TransitionDenied { denials } | Self::TransitionThrottled { denials, .. } => denials,
            _ => &[],
        }
    }

    /// The reason of a refused check-in (the PHP `reason()`).
    #[must_use]
    pub fn check_in_refusal(&self) -> Option<CheckInRefusal> {
        match self {
            Self::CheckInRefused(reason) => Some(*reason),
            _ => None,
        }
    }

    /// Whether a client sees the message as is: every package error, never a server failure.
    #[must_use]
    pub fn is_client_error(&self) -> bool {
        self.status() < 500
    }

    pub(crate) fn not_found_event() -> Self {
        Self::EventNotFound(Message::new("event_not_found"))
    }
    pub(crate) fn not_found_venue() -> Self {
        Self::VenueNotFound(Message::new("venue_not_found"))
    }
    pub(crate) fn not_found_tier() -> Self {
        Self::TierNotFound(Message::new("tier_not_found"))
    }
    pub(crate) fn not_found_rsvp() -> Self {
        Self::RsvpNotFound(Message::new("rsvp_not_found"))
    }
    pub(crate) fn unknown_reference() -> Self {
        Self::RsvpNotFound(Message::new("rsvp_reference_not_found"))
    }
    pub(crate) fn trashed() -> Self {
        Self::EventTrashed(Message::new("event_trashed"))
    }
    pub(crate) fn event(key: &'static str) -> Self {
        Self::InvalidEvent(Message::new(key))
    }
    pub(crate) fn event_with(key: &'static str, replace: &[(&'static str, &str)]) -> Self {
        Self::InvalidEvent(Message::with(key, replace))
    }
    pub(crate) fn schedule(key: &'static str) -> Self {
        Self::InvalidSchedule(Message::new(key))
    }
    pub(crate) fn schedule_with(key: &'static str, replace: &[(&'static str, &str)]) -> Self {
        Self::InvalidSchedule(Message::with(key, replace))
    }
    pub(crate) fn venue(key: &'static str) -> Self {
        Self::InvalidVenue(Message::new(key))
    }
    pub(crate) fn venue_with(key: &'static str, replace: &[(&'static str, &str)]) -> Self {
        Self::InvalidVenue(Message::with(key, replace))
    }
    pub(crate) fn tier(key: &'static str) -> Self {
        Self::InvalidTier(Message::new(key))
    }
    pub(crate) fn tier_with(key: &'static str, replace: &[(&'static str, &str)]) -> Self {
        Self::InvalidTier(Message::with(key, replace))
    }
    pub(crate) fn tier_key_taken(key: &'static str, value: &str) -> Self {
        Self::TierKeyTaken(Message::with(key, &[("key", value)]))
    }
    pub(crate) fn rsvp_transition(key: &'static str) -> Self {
        Self::InvalidRsvpTransition(Message::new(key))
    }
    pub(crate) fn rsvp_closed(key: &'static str) -> Self {
        Self::RsvpClosed(Message::new(key))
    }
    pub(crate) fn guest_count(min: i64, max: i64) -> Self {
        Self::InvalidGuestCount(Message::with(
            "guest_count_out_of_range",
            &[("min", &min.to_string()), ("max", &max.to_string())],
        ))
    }
    pub(crate) fn forbidden() -> Self {
        Self::Forbidden(Message::new("forbidden"))
    }
    pub(crate) fn unknown_alias() -> Self {
        Self::UnknownAlias(Message::new("unknown_alias"))
    }
    pub(crate) fn invalid_invitation() -> Self {
        Self::InvalidInvitation(Message::new("invalid_invitation"))
    }
    pub(crate) fn invalid_code() -> Self {
        Self::InvalidCode(Message::new("invalid_code"))
    }
    pub(crate) fn usage(message: impl Into<String>) -> Self {
        Self::Usage(message.into())
    }
}

/// The package error as a framework error, unwrapping a framework error it wrapped.
pub(crate) fn framework(error: EventsError) -> laravel::Error {
    match error {
        EventsError::Framework(inner) => inner,
        other => laravel::Error::from(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::too_many_lines)] // One table, every variant.
    fn every_error_carries_its_php_code_and_status() {
        let m = |key| Message::new(key);
        let all = [
            (EventsError::EventNotFound(m("event_not_found")), "event_not_found", 404),
            (EventsError::VenueNotFound(m("venue_not_found")), "venue_not_found", 404),
            (EventsError::TierNotFound(m("tier_not_found")), "tier_not_found", 404),
            (EventsError::RsvpNotFound(m("rsvp_not_found")), "rsvp_not_found", 404),
            (EventsError::EventTrashed(m("event_trashed")), "event_trashed", 409),
            (EventsError::InvalidEvent(m("x")), "invalid_event", 422),
            (EventsError::InvalidPoster(m("invalid_poster")), "invalid_poster", 422),
            (EventsError::InvalidSchedule(m("x")), "invalid_schedule", 422),
            (EventsError::InvalidVenue(m("x")), "invalid_venue", 422),
            (EventsError::VenueInUse(m("x")), "venue_in_use", 422),
            (EventsError::InvalidTier(m("x")), "invalid_tier", 422),
            (EventsError::TierKeyTaken(m("x")), "tier_key_taken", 422),
            (EventsError::TierInUse(m("x")), "tier_in_use", 422),
            (EventsError::TierRequired(m("x")), "tier_required", 422),
            (EventsError::TierNotOnSale(m("x")), "tier_not_on_sale", 409),
            (EventsError::TierSoldOut(m("x")), "tier_sold_out", 409),
            (EventsError::EventFull(m("x")), "event_full", 409),
            (EventsError::InvalidGuestCount(m("x")), "invalid_guest_count", 422),
            (EventsError::RsvpClosed(m("x")), "rsvp_closed", 409),
            (
                EventsError::InvalidRsvpTransition(m("x")),
                "invalid_rsvp_transition",
                409,
            ),
            (EventsError::HoldExpired(m("x")), "hold_expired", 409),
            (EventsError::InvitationRequired(m("x")), "invitation_required", 403),
            (EventsError::InvalidInvitation(m("x")), "invalid_invitation", 404),
            (EventsError::InvalidCode(m("x")), "invalid_code", 404),
            (
                EventsError::CheckInRefused(CheckInRefusal::OutsideWindow),
                "check_in_refused",
                409,
            ),
            (EventsError::InvalidOrganizer(m("x")), "invalid_organizer", 422),
            (EventsError::UnknownTransition(m("x")), "unknown_transition", 422),
            (
                EventsError::TransitionDenied {
                    denials: vec!["guard".into()],
                },
                "transition_denied",
                422,
            ),
            (
                EventsError::TransitionThrottled {
                    denials: vec![],
                    retry_after: 30,
                },
                "transition_denied",
                429,
            ),
            (EventsError::UnknownAlias(m("x")), "unknown_alias", 422),
            (EventsError::InvalidQuery(m("x")), "invalid_query", 422),
            (EventsError::BadQuery(m("x")), "invalid_query", 400),
            (EventsError::Forbidden(m("x")), "forbidden", 403),
            (EventsError::Tags("bad".into(), "invalid_tag"), "invalid_tag", 422),
            (
                EventsError::InvalidConfiguration(ConfigError::invalid("events.x", "y", "z")),
                "invalid_configuration",
                500,
            ),
            (EventsError::usage("wrong"), "invalid_configuration", 500),
            (
                EventsError::InvalidLifecycle {
                    definition: "x".into(),
                    reason: "y".into(),
                },
                "invalid_configuration",
                500,
            ),
            (EventsError::Framework(laravel::Error::msg("down")), "server_error", 500),
        ];
        for (error, code, status) in all {
            assert_eq!(error.error_code(), code, "{error:?}");
            assert_eq!(error.status(), status, "{error:?}");
            assert_eq!(error.is_client_error(), status < 500, "{error:?}");
            assert!(!error.to_string().is_empty(), "{error:?}");
            assert_eq!(
                error.denials().is_empty(),
                !matches!(&error, EventsError::TransitionDenied { denials } if !denials.is_empty()),
                "{error:?}"
            );
            assert_eq!(
                error.check_in_refusal().is_some(),
                matches!(error, EventsError::CheckInRefused(_)),
                "{error:?}"
            );
        }
        for refusal in [
            CheckInRefusal::WrongEvent,
            CheckInRefusal::NotGoing,
            CheckInRefusal::EventNotActive,
            CheckInRefusal::OutsideWindow,
        ] {
            assert_ne!(refusal.as_str(), "");
        }
        let wrapped = framework(EventsError::Framework(laravel::Error::msg("inner")));
        assert_eq!(wrapped.to_string(), "inner");
        let lifted = EventsError::lift(framework(EventsError::Forbidden(m("forbidden"))));
        assert_eq!(lifted.error_code(), "forbidden");
    }
}
