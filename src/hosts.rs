//! Host models: who organizes, co-hosts and attends events (the PHP `Organizer` contract with the
//! `OrganizesEvents` / `AttendsEvents` traits and the `events.organizers` / `events.attendees`
//! alias maps).
//!
//! Register each host type on the provider with its alias, the name the JSON API carries:
//!
//! ```ignore
//! EventsServiceProvider::new()
//!     .organizer::<User>("user")
//!     .organizer::<Team>("team")
//!     .attendee::<User>("user")
//! ```
//!
//! Every host type is [`SoftDeletable`]: a trashed organizer or attendee is hidden where PHP's
//! `morphTo` hides it (calendars, structured data, notices, invitations, the JSON API), and kept
//! where PHP reads past the scope (check-in, the orphan repair).

use std::collections::BTreeMap;
use std::future::Future;
use std::marker::PhantomData;
use std::sync::Arc;

use laravel::model::Model;
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::database::{SoftDeletable, query, query_without_trashed};
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde::Serialize;

use crate::error::EventsError;
use crate::keys::{self, HostKey};

/// A host model that organizes or co-hosts events: a user, a team, an organization (the PHP
/// `Organizer` contract with the `OrganizesEvents` defaults).
///
/// A host says whether it soft-deletes once, on [`SoftDeletable`] (`impl SoftDeletable for Team {}`
/// when it doesn't).
pub trait Organizer: Model<Key = HostKey> + Serialize + SoftDeletable {
    /// The name calendars and structured data show (the `name` column, else the key).
    fn event_organizer_name(&self) -> String {
        column_text(self, "name").unwrap_or_else(|| Self::META.key.get(self).to_string())
    }

    /// The organizer's page, for structured data.
    fn event_organizer_url(&self) -> Option<String> {
        None
    }

    /// The organizer's mail address, for a calendar entry's `ORGANIZER` (none by default, as
    /// the PHP twin without `eventOrganizerEmail()`).
    fn event_organizer_email(&self) -> Option<String> {
        None
    }

    /// Whether `user` manages events on this organizer's behalf (by default: it is the user).
    fn allows_event_management_by(&self, user: &ModelRef) -> impl Future<Output = laravel::Result<bool>> + Send {
        let me = ModelRef::new(Self::META.morph, keys::host_ref(Self::META.key.get(self)));
        let user = user.clone();
        async move { Ok(me == user) }
    }

    /// The keys of the organizers of this type `user` manages (the PHP
    /// `scopeManagingEventsFor`): by default the user itself when it is one.
    fn managing_events_for(user: &ModelRef) -> impl Future<Output = laravel::Result<Vec<HostKey>>> + Send {
        let own = match (keys::host(&user.id), user.kind == Self::META.morph) {
            (Some(id), true) => vec![id],
            _ => Vec::new(),
        };
        async move { Ok(own) }
    }
}

/// A host model that attends events (the PHP `AttendsEvents` trait): its deletion releases its
/// RSVPs and its notices go to its mail address. A soft-deleted one keeps its RSVPs and still
/// checks in, but gets no notices; declare the column on [`SoftDeletable`].
pub trait Attendee: Model<Key = HostKey> + Serialize + SoftDeletable {
    /// The name on guest lists (the `name` column).
    fn event_attendee_name(&self) -> Option<String> {
        column_text(self, "name")
    }

    /// The address notices go to (the `email` column; none sends no mail).
    fn event_attendee_email(&self) -> Option<String> {
        column_text(self, "email")
    }

    /// The locale notices use (none: the application's).
    fn event_attendee_locale(&self) -> Option<String> {
        column_text(self, "locale")
    }

    /// Whether it signs in (the PHP `Authenticatable`): then only it answers its own
    /// invitations. Turn it off for guests, contacts and other records that never sign in.
    fn event_attendee_signs_in(&self) -> bool {
        true
    }
}

fn column_text<M: Serialize>(model: &M, column: &str) -> Option<String> {
    let value = serde_json::to_value(model).ok()?;
    value
        .get(column)
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .filter(|text| !text.trim().is_empty())
}

/// A loaded organizer, erased.
#[async_trait]
pub(crate) trait LoadedOrganizer: Send + Sync {
    fn name(&self) -> String;
    fn url(&self) -> Option<String>;
    fn email(&self) -> Option<String>;
    async fn allows(&self, user: &ModelRef) -> laravel::Result<bool>;
}

/// A loaded attendee, erased.
pub(crate) trait LoadedAttendee: Send + Sync {
    fn email(&self) -> Option<String>;
    fn locale(&self) -> Option<String>;
    fn signs_in(&self) -> bool;
}

#[async_trait]
pub(crate) trait OrganizerType: Send + Sync {
    fn morph(&self) -> &'static str;
    async fn find(&self, id: HostKey, with_trashed: bool) -> laravel::Result<Option<Box<dyn LoadedOrganizer>>>;
    async fn managing(&self, user: &ModelRef) -> laravel::Result<Vec<HostKey>>;
}

#[async_trait]
pub(crate) trait AttendeeType: Send + Sync {
    fn morph(&self) -> &'static str;
    async fn find(&self, id: HostKey, with_trashed: bool) -> laravel::Result<Option<Box<dyn LoadedAttendee>>>;
}

struct OrganizerOf<M>(PhantomData<fn() -> M>);
struct AttendeeOf<M>(PhantomData<fn() -> M>);
struct OrganizerRow<M>(M);
struct AttendeeRow<M>(M);

#[async_trait]
impl<M: Organizer> LoadedOrganizer for OrganizerRow<M> {
    fn name(&self) -> String {
        self.0.event_organizer_name()
    }

    fn url(&self) -> Option<String> {
        self.0.event_organizer_url()
    }

    fn email(&self) -> Option<String> {
        self.0.event_organizer_email()
    }

    async fn allows(&self, user: &ModelRef) -> laravel::Result<bool> {
        self.0.allows_event_management_by(user).await
    }
}

impl<M: Attendee> LoadedAttendee for AttendeeRow<M> {
    fn email(&self) -> Option<String> {
        self.0.event_attendee_email()
    }

    fn locale(&self) -> Option<String> {
        self.0.event_attendee_locale()
    }

    fn signs_in(&self) -> bool {
        self.0.event_attendee_signs_in()
    }
}

#[async_trait]
impl<M: Organizer> OrganizerType for OrganizerOf<M> {
    fn morph(&self) -> &'static str {
        M::META.morph
    }

    async fn find(&self, id: HostKey, with_trashed: bool) -> laravel::Result<Option<Box<dyn LoadedOrganizer>>> {
        let rows = if with_trashed {
            query::<M>()
        } else {
            query_without_trashed::<M>()
        };
        Ok(rows
            .find(id)
            .await?
            .map(|row| Box::new(OrganizerRow(row)) as Box<dyn LoadedOrganizer>))
    }

    async fn managing(&self, user: &ModelRef) -> laravel::Result<Vec<HostKey>> {
        M::managing_events_for(user).await
    }
}

#[async_trait]
impl<M: Attendee> AttendeeType for AttendeeOf<M> {
    fn morph(&self) -> &'static str {
        M::META.morph
    }

    async fn find(&self, id: HostKey, with_trashed: bool) -> laravel::Result<Option<Box<dyn LoadedAttendee>>> {
        let rows = if with_trashed {
            query::<M>()
        } else {
            query_without_trashed::<M>()
        };
        Ok(rows
            .find(id)
            .await?
            .map(|row| Box::new(AttendeeRow(row)) as Box<dyn LoadedAttendee>))
    }
}

/// The registered host types, by alias (in the container).
#[derive(Clone, Default)]
pub struct Hosts {
    pub(crate) organizers: BTreeMap<String, Arc<dyn OrganizerType>>,
    pub(crate) attendees: BTreeMap<String, Arc<dyn AttendeeType>>,
}

impl std::fmt::Debug for Hosts {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Hosts")
            .field("organizers", &self.organizers.keys().collect::<Vec<_>>())
            .field("attendees", &self.attendees.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Hosts {
    pub(crate) fn organizer<M: Organizer>(&mut self, alias: &str) {
        self.organizers
            .insert(alias.to_owned(), Arc::new(OrganizerOf::<M>(PhantomData)));
    }

    pub(crate) fn attendee<M: Attendee>(&mut self, alias: &str) {
        self.attendees
            .insert(alias.to_owned(), Arc::new(AttendeeOf::<M>(PhantomData)));
    }

    /// The registered hosts, or none outside an application.
    pub(crate) async fn current() -> Arc<Self> {
        if laravel::context::Context::current().is_some()
            && let Ok(hosts) = package_toolkit_for_rust_laravel::app::resolve::<Self>().await
        {
            return Arc::new((*hosts).clone());
        }
        Arc::new(Self::default())
    }

    fn organizer_type(&self, morph: &str) -> Option<&Arc<dyn OrganizerType>> {
        self.organizers.values().find(|kind| kind.morph() == morph)
    }

    fn attendee_type(&self, morph: &str) -> Option<&Arc<dyn AttendeeType>> {
        self.attendees.values().find(|kind| kind.morph() == morph)
    }

    /// Whether `reference` is a registered organizer type.
    pub(crate) fn is_organizer_type(&self, morph: &str) -> bool {
        self.organizer_type(morph).is_some()
    }

    pub(crate) fn is_organizer(&self, reference: &ModelRef) -> bool {
        self.organizer_type(&reference.kind).is_some()
    }

    /// The organizer `reference`, loaded; `None` when it is trashed (PHP's `morphTo`).
    pub(crate) async fn load_organizer(
        &self,
        reference: &ModelRef,
    ) -> laravel::Result<Option<Box<dyn LoadedOrganizer>>> {
        self.find_organizer(reference, false).await
    }

    /// The organizer `reference`, loaded, a trashed one included: a model the caller hands over
    /// (PHP passes the instance, whatever its state).
    pub(crate) async fn load_organizer_with_trashed(
        &self,
        reference: &ModelRef,
    ) -> laravel::Result<Option<Box<dyn LoadedOrganizer>>> {
        self.find_organizer(reference, true).await
    }

    async fn find_organizer(
        &self,
        reference: &ModelRef,
        with_trashed: bool,
    ) -> laravel::Result<Option<Box<dyn LoadedOrganizer>>> {
        let (Some(kind), Some(id)) = (self.organizer_type(&reference.kind), keys::host(&reference.id)) else {
            return Ok(None);
        };
        kind.find(id, with_trashed).await
    }

    /// The attendee `reference`, loaded; `None` when it is trashed (PHP's `morphTo`).
    pub(crate) async fn load_attendee(&self, reference: &ModelRef) -> laravel::Result<Option<Box<dyn LoadedAttendee>>> {
        self.find_attendee(reference, false).await
    }

    /// The attendee `reference`, loaded, a trashed one included (PHP's `CheckInWriter::attendee`
    /// and the orphan repair's unscoped `whereNotExists`).
    pub(crate) async fn load_attendee_with_trashed(
        &self,
        reference: &ModelRef,
    ) -> laravel::Result<Option<Box<dyn LoadedAttendee>>> {
        self.find_attendee(reference, true).await
    }

    async fn find_attendee(
        &self,
        reference: &ModelRef,
        with_trashed: bool,
    ) -> laravel::Result<Option<Box<dyn LoadedAttendee>>> {
        let (Some(kind), Some(id)) = (self.attendee_type(&reference.kind), keys::host(&reference.id)) else {
            return Ok(None);
        };
        kind.find(id, with_trashed).await
    }

    /// Whether `morph` is a registered attendee type.
    pub(crate) fn is_attendee_type(&self, morph: &str) -> bool {
        self.attendee_type(morph).is_some()
    }

    /// The alias of a stored morph name, for the wire (the morph itself when unregistered).
    pub(crate) fn organizer_alias(&self, morph: &str) -> String {
        self.organizers
            .iter()
            .find(|(_, kind)| kind.morph() == morph)
            .map_or_else(|| morph.to_owned(), |(alias, _)| alias.clone())
    }

    /// The alias of an attendee morph name.
    pub(crate) fn attendee_alias(&self, morph: &str) -> String {
        self.attendees
            .iter()
            .find(|(_, kind)| kind.morph() == morph)
            .map_or_else(|| morph.to_owned(), |(alias, _)| alias.clone())
    }

    /// The reference an organizer alias and key name (`{type, id}` from the API).
    ///
    /// # Errors
    ///
    /// [`EventsError::UnknownAlias`] for an unregistered alias.
    pub(crate) fn organizer_ref(&self, alias: &str, id: HostKey) -> Result<ModelRef, EventsError> {
        self.organizers
            .get(alias)
            .map(|kind| ModelRef::new(kind.morph(), keys::host_ref(&id)))
            .ok_or_else(EventsError::unknown_alias)
    }

    /// The reference an attendee alias and key name.
    ///
    /// # Errors
    ///
    /// [`EventsError::UnknownAlias`] for an unregistered alias.
    pub(crate) fn attendee_ref(&self, alias: &str, id: HostKey) -> Result<ModelRef, EventsError> {
        self.attendees
            .get(alias)
            .map(|kind| ModelRef::new(kind.morph(), keys::host_ref(&id)))
            .ok_or_else(EventsError::unknown_alias)
    }

    /// Every organizer type's keys `user` manages, by morph name (the PHP
    /// `EventManagers::scope` classes: the organizer types plus the user's own type).
    pub(crate) async fn managed_by(&self, user: &ModelRef) -> laravel::Result<Vec<(String, Vec<HostKey>)>> {
        let mut managed = Vec::new();
        let mut own = false;
        for kind in self.organizers.values() {
            let ids = kind.managing(user).await?;
            own |= kind.morph() == user.kind;
            managed.push((kind.morph().to_owned(), ids));
        }
        if !own && let Some(id) = keys::host(&user.id) {
            managed.push((user.kind.clone(), vec![id]));
        }
        Ok(managed)
    }
}

/// The key of a host reference as the event tables store it (`events.key_type`), canonical
/// spellings only (the PHP `KeyTypes::assertMorphable`).
///
/// # Errors
///
/// [`EventsError::Usage`] for a key of another type or spelling.
pub(crate) fn host_key(reference: &ModelRef) -> Result<HostKey, EventsError> {
    keys::host(&reference.id).ok_or_else(|| {
        EventsError::usage(format!(
            "The {} key \"{}\" isn't a canonical {} key: the event tables store host keys as {} (events.key_type).",
            reference.kind,
            reference.id,
            keys::described(keys::host_key_type()),
            keys::host_key_type()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(not(any(feature = "uuid-keys", feature = "ulid-keys")))]
    fn a_host_key_is_read_canonically() {
        assert_eq!(host_key(&ModelRef::new("user", "5")).ok(), Some(5));
        for spelling in ["05", "+5", " 5", "x"] {
            assert!(host_key(&ModelRef::new("user", spelling)).is_err(), "{spelling}");
        }
    }

    #[test]
    #[cfg(any(feature = "uuid-keys", feature = "ulid-keys"))]
    fn an_integer_host_key_is_refused_by_a_string_build() {
        let error = host_key(&ModelRef::new("user", 5)).err().map(|error| error.to_string());
        assert!(error.is_some_and(|message| message.contains("events.key_type")));
    }
}
