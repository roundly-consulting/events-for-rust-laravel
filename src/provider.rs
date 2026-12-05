//! The service provider: config, translations, host models, the lifecycle, migrations, commands,
//! the schedule and the JSON API.

use std::fmt;
use std::sync::Arc;

use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::embed::Embedded;
use laravel::event::Event as Dispatched;
use laravel::foundation::ServiceProvider;
use laravel::model::Deleted;
use package_toolkit_for_rust_laravel::{reference, translation};

use crate::NAMESPACE;
use crate::config::EventsConfig;
use crate::error::EventsError;
use crate::hosts::{Attendee, Hosts, Organizer};
use crate::lifecycle::EventLifecycle;
use crate::policy::{EventsGate, PolicyGate};

static LANG: Embedded = laravel::embed!("resources/lang");

laravel::db::migrations!(fn migrations = "database/migrations");

type Listen = Arc<dyn Fn(&mut Registrar) + Send + Sync>;

/// Registers events. Name the host models in their roles, and register the event with the
/// lifecycle, tags and media-library providers:
///
/// ```ignore
/// providers.add(EventsServiceProvider::new().organizer::<User>("user").attendee::<User>("user"));
/// providers.add(LifecycleServiceProvider::new().subject::<Event>());
/// providers.add(TagsServiceProvider::new().taggable::<Event>("event"));
/// providers.add(MediaLibraryServiceProvider::default().model::<Event>());
/// ```
#[derive(Clone, Default)]
pub struct EventsServiceProvider {
    hosts: Hosts,
    listeners: Vec<Listen>,
    without_routes: bool,
}

impl fmt::Debug for EventsServiceProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EventsServiceProvider")
            .field("hosts", &self.hosts)
            .field("without_routes", &self.without_routes)
            .finish_non_exhaustive()
    }
}

impl EventsServiceProvider {
    /// A provider with no host models yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `M` may organize and co-host events, as `alias` (the PHP `events.organizers`).
    #[must_use]
    pub fn organizer<M: Organizer>(mut self, alias: &str) -> Self {
        self.hosts.organizer::<M>(alias);
        self
    }

    /// `M` may attend events, as `alias` (the PHP `events.attendees`). Deleting one releases its
    /// RSVPs, as the PHP `AttendsEvents` trait does.
    #[must_use]
    pub fn attendee<M: Attendee>(mut self, alias: &str) -> Self {
        self.hosts.attendee::<M>(alias);
        self.listeners.push(Arc::new(|app: &mut Registrar| {
            app.events()
                .listen(async |deleted: Dispatched<Deleted<M>>| -> laravel::Result<()> {
                    let attendee = package_toolkit_for_rust_laravel::reference::ModelRef::of(&deleted.model);
                    crate::events()
                        .forget_attendee(&attendee)
                        .await
                        .map_err(crate::error::framework)?;
                    Ok(())
                });
        }));
        self
    }

    /// Runs events on `definition` instead of [`DefaultEventLifecycle`](crate::DefaultEventLifecycle)
    /// (the PHP `events.lifecycle`). Process-wide: the last provider built wins.
    #[must_use]
    pub fn lifecycle(self, definition: impl EventLifecycle) -> Self {
        crate::lifecycle::install(Arc::new(definition));
        self
    }

    /// Leaves the JSON API out (`EVENTS_ROUTES=false` does too).
    #[must_use]
    pub const fn without_routes(mut self) -> Self {
        self.without_routes = true;
        self
    }
}

impl ServiceProvider for EventsServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        package_toolkit_for_rust_laravel::configure(config, env);
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.discover(env!("CARGO_CRATE_NAME"));
        translation::register(NAMESPACE, &LANG);
        reference::register_default(app);
        app.instance(self.hosts.clone());
        app.instance(crate::lifecycle::TransitionNotes::default());
        app.instance_as(Arc::new(PolicyGate) as Arc<dyn EventsGate>);
        crate::listeners::register(app);
        for listen in &self.listeners {
            listen(app);
        }
        let config = app.config().section::<EventsConfig>().clone();
        if config.run_migrations {
            app.migrations().add(migrations());
        }
    }

    // The trait's method is async; validating the config needs no I/O.
    #[allow(clippy::unused_async_trait_impl)]
    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        app.config()
            .section::<EventsConfig>()
            .validate()
            .map_err(EventsError::InvalidConfiguration)?;
        crate::lifecycle::compiled()?;
        Ok(())
    }
}
