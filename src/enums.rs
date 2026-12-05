//! The package's closed sets, with the PHP twin's values and translated labels.

use enums_for_rust_laravel::Helpers;
use laravel::prelude::*;
use serde::{Deserialize, Serialize};

macro_rules! php_enum {
    (
        $(#[$meta:meta])*
        $name:ident, $labels:literal, { $( $(#[$vmeta:meta])* $variant:ident = $value:literal ),+ $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Enum, Helpers)]
        #[serde(rename_all = "snake_case")]
        #[helpers(translated_labels = $labels)]
        pub enum $name {
            $( $(#[$vmeta])* #[serde(rename = $value)] $variant ),+
        }

        impl $name {
            /// Every case, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The PHP value.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $value),+
                }
            }

            /// The case with the PHP value `value`.
            #[must_use]
            pub fn from_value(value: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|case| case.as_str() == value)
            }

            /// The translated label (`events::enums.*`).
            #[must_use]
            pub fn label_text(self) -> String {
                package_toolkit_for_rust_laravel::translation::trans(&format!(
                    "{}.{}",
                    $labels,
                    self.as_str()
                ))
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(self.as_str())
            }
        }
    };
}

php_enum!(
    /// How people attend.
    AttendanceMode, "events::enums.attendance_mode", {
        /// At a venue.
        Offline = "offline",
        /// Through a link.
        Online = "online",
        /// Both.
        Mixed = "mixed",
    }
);

impl AttendanceMode {
    /// The schema.org attendance mode URL.
    #[must_use]
    pub const fn schema_org(self) -> &'static str {
        match self {
            Self::Offline => "https://schema.org/OfflineEventAttendanceMode",
            Self::Online => "https://schema.org/OnlineEventAttendanceMode",
            Self::Mixed => "https://schema.org/MixedEventAttendanceMode",
        }
    }
}

php_enum!(
    /// How an attendee was checked in.
    CheckInMethod, "events::enums.check_in_method", {
        /// A scanned code.
        Code = "code",
        /// By hand.
        Manual = "manual",
    }
);

php_enum!(
    /// The phase of an event, whatever lifecycle it runs.
    EventPhase, "events::enums.event_phase", {
        /// Not published.
        Draft = "draft",
        /// Published and on.
        Scheduled = "scheduled",
        /// Postponed without a new date.
        Postponed = "postponed",
        /// On at a new date.
        Rescheduled = "rescheduled",
        /// Called off.
        Cancelled = "cancelled",
        /// Over.
        Completed = "completed",
    }
);

impl EventPhase {
    /// Cancelled or completed.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Cancelled | Self::Completed)
    }

    /// Scheduled or rescheduled: the event is on.
    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Scheduled | Self::Rescheduled)
    }

    /// Anything but a draft.
    #[must_use]
    pub const fn is_published(self) -> bool {
        !matches!(self, Self::Draft)
    }
}

php_enum!(
    /// The states of the default event lifecycle.
    EventStatus, "events::enums.event_status", {
        /// Not published.
        Draft = "draft",
        /// Published and on.
        Scheduled = "scheduled",
        /// Postponed.
        Postponed = "postponed",
        /// On at a new date.
        Rescheduled = "rescheduled",
        /// Called off.
        Cancelled = "cancelled",
        /// Over.
        Completed = "completed",
    }
);

impl EventStatus {
    /// The phase of the state.
    #[must_use]
    pub const fn phase(self) -> EventPhase {
        match self {
            Self::Draft => EventPhase::Draft,
            Self::Scheduled => EventPhase::Scheduled,
            Self::Postponed => EventPhase::Postponed,
            Self::Rescheduled => EventPhase::Rescheduled,
            Self::Cancelled => EventPhase::Cancelled,
            Self::Completed => EventPhase::Completed,
        }
    }

    /// The badge colour.
    #[must_use]
    pub const fn color(self) -> &'static str {
        match self {
            Self::Draft => "gray",
            Self::Scheduled => "green",
            Self::Postponed => "amber",
            Self::Rescheduled => "blue",
            Self::Cancelled => "red",
            Self::Completed => "zinc",
        }
    }
}

impl lifecycle_for_rust_laravel::StateEnum for EventStatus {}

php_enum!(
    /// The lifecycle verbs the package calls.
    EventVerb, "events::enums.event_verb", {
        /// Publish.
        Publish = "publish",
        /// Back to draft.
        Unpublish = "unpublish",
        /// Postpone.
        Postpone = "postpone",
        /// Reschedule.
        Reschedule = "reschedule",
        /// Cancel.
        Cancel = "cancel",
        /// Complete.
        Complete = "complete",
    }
);

php_enum!(
    /// Who sees the guest list.
    #[derive(Default)]
    GuestList, "events::enums.guest_list", {
        /// Managers only.
        #[default]
        Hidden = "hidden",
        /// Going attendees too.
        Attendees = "attendees",
        /// Everyone who sees the event.
        Public = "public",
    }
);

php_enum!(
    /// An invitation's state.
    InvitationStatus, "events::enums.invitation_status", {
        /// Sent, no answer.
        Pending = "pending",
        /// Accepted.
        Accepted = "accepted",
        /// Declined.
        Declined = "declined",
        /// Taken back.
        Revoked = "revoked",
    }
);

php_enum!(
    /// What a person answers.
    RsvpResponse, "events::enums.rsvp_response", {
        /// Going.
        Going = "going",
        /// Interested.
        Interested = "interested",
        /// Not going.
        NotGoing = "not_going",
    }
);

php_enum!(
    /// An RSVP's state.
    RsvpStatus, "events::enums.rsvp_status", {
        /// Going, seats taken.
        Going = "going",
        /// Seats held while a payment completes.
        Held = "held",
        /// On the waitlist.
        Waitlisted = "waitlisted",
        /// Interested.
        Interested = "interested",
        /// Not going.
        NotGoing = "not_going",
        /// A hold lapsed.
        Expired = "expired",
    }
);

impl RsvpStatus {
    /// Going or held: the RSVP occupies seats.
    #[must_use]
    pub const fn takes_seats(self) -> bool {
        matches!(self, Self::Going | Self::Held)
    }

    /// The badge colour.
    #[must_use]
    pub const fn color(self) -> &'static str {
        match self {
            Self::Going => "green",
            Self::Held => "amber",
            Self::Waitlisted => "orange",
            Self::Interested => "sky",
            Self::NotGoing => "gray",
            Self::Expired => "zinc",
        }
    }
}

php_enum!(
    /// Who sees an event.
    Visibility, "events::enums.visibility", {
        /// Listed, everyone.
        Public = "public",
        /// Everyone with the link, not listed.
        Unlisted = "unlisted",
        /// Managers, hosts, invitees and attendees only.
        Private = "private",
    }
);

php_enum!(
    /// How serious a doctor finding is.
    FindingSeverity, "events::enums.finding_severity", {
        /// Broken.
        Error = "error",
        /// Worth a look.
        Warning = "warning",
    }
);

php_enum!(
    /// The two tag types the package defines.
    EventTagType, "events::tags", {
        /// The one category per event.
        Category = "events:category",
        /// Free labels.
        Label = "events:label",
    }
);

php_enum!(
    /// Every write the API funnels through, as the fake records it.
    EventOperation, "events::enums.event_operation", {
        /// Create an event.
        Create = "create",
        /// Update an event.
        Update = "update",
        /// Delete an event.
        Delete = "delete",
        /// Restore an event.
        Restore = "restore",
        /// Publish.
        Publish = "publish",
        /// Unpublish.
        Unpublish = "unpublish",
        /// Postpone.
        Postpone = "postpone",
        /// Reschedule.
        Reschedule = "reschedule",
        /// Cancel.
        Cancel = "cancel",
        /// Complete.
        Complete = "complete",
        /// A named transition.
        Transition = "transition",
        /// Move online.
        MoveOnline = "move_online",
        /// Transfer the organizer.
        TransferOrganizer = "transfer_organizer",
        /// Set or clear the poster.
        SetPoster = "set_poster",
        /// Set the category.
        Categorize = "categorize",
        /// Attach labels.
        AttachLabels = "attach_labels",
        /// Detach labels.
        DetachLabels = "detach_labels",
        /// Sync labels.
        SyncLabels = "sync_labels",
        /// Create a venue.
        CreateVenue = "create_venue",
        /// Update a venue.
        UpdateVenue = "update_venue",
        /// Delete a venue.
        DeleteVenue = "delete_venue",
        /// Restore a venue.
        RestoreVenue = "restore_venue",
        /// Geocode a venue.
        GeocodeVenue = "geocode_venue",
        /// Create a ticket type.
        CreateTier = "create_tier",
        /// Update a ticket type.
        UpdateTier = "update_tier",
        /// Delete a ticket type.
        DeleteTier = "delete_tier",
        /// Restore a ticket type.
        RestoreTier = "restore_tier",
        /// Reorder ticket types.
        ReorderTiers = "reorder_tiers",
        /// Respond to an event.
        Rsvp = "rsvp",
        /// Add an attendee.
        AddAttendee = "add_attendee",
        /// Remove an attendee.
        RemoveAttendee = "remove_attendee",
        /// Change a ticket type.
        ChangeTier = "change_tier",
        /// Change a party size.
        ChangeGuests = "change_guests",
        /// Confirm an RSVP.
        ConfirmRsvp = "confirm_rsvp",
        /// Confirm a payment.
        ConfirmPayment = "confirm_payment",
        /// Release a hold.
        ReleaseHold = "release_hold",
        /// Request a payment.
        RequestPayment = "request_payment",
        /// Promote from the waitlist.
        PromoteWaitlist = "promote_waitlist",
        /// Rotate a check-in code.
        RotateCode = "rotate_code",
        /// Forget an attendee.
        ForgetAttendee = "forget_attendee",
        /// Check in by code.
        CheckIn = "check_in",
        /// Check in by hand.
        ManualCheckIn = "manual_check_in",
        /// Undo a check-in.
        UndoCheckIn = "undo_check_in",
        /// Add a co-host.
        AddCoHost = "add_co_host",
        /// Remove a co-host.
        RemoveCoHost = "remove_co_host",
        /// Send an invitation.
        SendInvitation = "send_invitation",
        /// Revoke an invitation.
        RevokeInvitation = "revoke_invitation",
        /// Answer an invitation.
        RespondToInvitation = "respond_to_invitation",
        /// Sweep.
        Sweep = "sweep",
        /// Repair.
        Repair = "repair",
    }
);
