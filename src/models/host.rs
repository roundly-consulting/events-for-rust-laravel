use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use super::Event;

/// A co-host (`event_hosts`): a person or team who manages an event with its organizer.
#[model(table = "event_hosts", morph = "event_host")]
pub struct EventHost {
    /// The key.
    pub id: i64,
    /// The event.
    pub event_id: crate::keys::EventId,
    /// The host's alias.
    #[serde(skip)]
    pub host_type: String,
    /// The host's key.
    pub host_id: crate::keys::HostKey,
    /// Who added the host (alias).
    #[serde(skip)]
    pub added_by_type: Option<String>,
    /// Who added the host (key).
    pub added_by_id: Option<crate::keys::HostKey>,
    /// When the host was added.
    pub created_at: Option<Timestamp>,
    /// The event.
    #[belongs_to]
    #[serde(skip)]
    pub event: BelongsTo<Event>,
}

impl EventHost {
    /// The host.
    #[must_use]
    pub fn host(&self) -> ModelRef {
        ModelRef::new(self.host_type.clone(), crate::keys::host_ref(&self.host_id))
    }

    /// Who added the host.
    #[must_use]
    pub fn added_by(&self) -> Option<ModelRef> {
        match (&self.added_by_type, self.added_by_id) {
            (Some(kind), Some(id)) => Some(ModelRef::new(kind.clone(), crate::keys::host_ref(&id))),
            _ => None,
        }
    }
}

/// The factory of [`EventHost`]; name the host with [`host`](EventHostFactory::host).
#[factory(EventHost)]
pub struct EventHostFactory;

impl EventHostFactory {
    fn definition(_fake: &mut Faker) -> impl IntoCreate<EventHost> {
        create!(EventHost {
            event: Event::factory(),
            host_type: "user",
            host_id: crate::keys::placeholder_host(),
            created_at: Some(crate::time::now()),
        })
    }

    /// The host `host`.
    #[must_use]
    pub fn host(self, host: &ModelRef) -> Self {
        let kind = host.kind.clone();
        let id = crate::keys::host(&host.id).unwrap_or_else(crate::keys::placeholder_host);
        self.state(move |row, _| row.host_type(&kind).host_id(id))
    }
}
