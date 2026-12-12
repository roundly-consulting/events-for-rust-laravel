use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use super::Event;
use crate::enums::InvitationStatus;

/// An invitation (`event_invitations`): one per invitee and event, with a hashed bearer token for
/// people without an account.
#[model(table = "event_invitations", morph = "event_invitation")]
pub struct EventInvitation {
    /// The key.
    pub id: i64,
    /// The event.
    pub event_id: crate::keys::EventId,
    /// The invitee's alias.
    #[serde(skip)]
    pub invitee_type: String,
    /// The invitee's key.
    pub invitee_id: crate::keys::HostKey,
    /// Who invited (alias).
    #[serde(skip)]
    pub invited_by_type: Option<String>,
    /// Who invited (key).
    pub invited_by_id: Option<crate::keys::HostKey>,
    /// The state.
    pub status: InvitationStatus,
    /// The organizer's message.
    pub message: Option<String>,
    /// The token's SHA-256.
    #[serde(skip)]
    pub token_hash: Option<String>,
    /// When the invitee answered.
    pub responded_at: Option<Timestamp>,
    /// When it was created.
    pub created_at: Option<Timestamp>,
    /// When it last changed.
    pub updated_at: Option<Timestamp>,
    /// The event.
    #[belongs_to]
    #[serde(skip)]
    pub event: BelongsTo<Event>,
}

impl EventInvitation {
    /// The invitee.
    #[must_use]
    pub fn invitee(&self) -> ModelRef {
        ModelRef::new(self.invitee_type.clone(), crate::keys::host_ref(&self.invitee_id))
    }

    /// Who invited.
    #[must_use]
    pub fn invited_by(&self) -> Option<ModelRef> {
        match (&self.invited_by_type, self.invited_by_id) {
            (Some(kind), Some(id)) => Some(ModelRef::new(kind.clone(), crate::keys::host_ref(&id))),
            _ => None,
        }
    }

    /// Pending.
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.status == InvitationStatus::Pending
    }

    /// When the invitation lapses (the PHP `expiresAt()`): the event's start, `None` while the
    /// event is postponed (no date yet) or gone.
    ///
    /// # Errors
    ///
    /// On a database failure, or an event status the lifecycle doesn't know.
    pub async fn expires_at(&self) -> Result<Option<Timestamp>, crate::EventsError> {
        match Event::query().find(self.event_id).await? {
            Some(event) => Self::expiry_of(&event),
            None => Ok(None),
        }
    }

    /// When an invitation to `event` lapses.
    pub(crate) fn expiry_of(event: &Event) -> Result<Option<Timestamp>, crate::EventsError> {
        let phase = crate::lifecycle::phase_of(event.status.as_deref())?;
        Ok((phase != crate::enums::EventPhase::Postponed).then_some(event.starts_at))
    }

    /// Whether the invitation still lets its invitee in: pending or accepted.
    #[must_use]
    pub fn is_live(&self) -> bool {
        matches!(self.status, InvitationStatus::Pending | InvitationStatus::Accepted)
    }
}

/// The factory of [`EventInvitation`]: a pending invitation; name the invitee with
/// [`invitee`](EventInvitationFactory::invitee).
#[factory(EventInvitation)]
pub struct EventInvitationFactory;

impl EventInvitationFactory {
    fn definition(_fake: &mut Faker) -> impl IntoCreate<EventInvitation> {
        create!(EventInvitation {
            event: Event::factory(),
            invitee_type: "user",
            invitee_id: crate::keys::placeholder_host(),
            status: InvitationStatus::Pending,
        })
    }

    /// The invitee `invitee`.
    #[must_use]
    pub fn invitee(self, invitee: &ModelRef) -> Self {
        let kind = invitee.kind.clone();
        let id = crate::keys::host(&invitee.id).unwrap_or_else(crate::keys::placeholder_host);
        self.state(move |row, _| row.invitee_type(&kind).invitee_id(id))
    }

    /// With the status `status`.
    #[must_use]
    pub fn status(self, status: InvitationStatus) -> Self {
        self.state(move |row, _| row.status(status))
    }
}
