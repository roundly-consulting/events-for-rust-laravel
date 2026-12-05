//! The service provider: config, translations, host models, the lifecycle, migrations, commands,
//! the schedule and the JSON API.

use std::fmt;
use std::sync::Arc;

use laravel::auth::RequestGuard;
use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::embed::Embedded;
use laravel::event::Event as Dispatched;
use laravel::foundation::ServiceProvider;
use laravel::model::Deleted;
use package_toolkit_for_rust_laravel::{reference, translation};

use tags_for_rust_laravel::TagTypeRegistry;

use crate::NAMESPACE;
use crate::actions::events::{CATEGORY, LABEL};
use crate::config::EventsConfig;
use crate::error::EventsError;
use crate::hosts::{Attendee, Hosts, Organizer};
use crate::http::ApiUser;
use crate::lifecycle::EventLifecycle;
use crate::policy::{EventsGate, PolicyGate};

static LANG: Embedded = laravel::embed!("resources/lang");

laravel::db::migrations!(fn migrations = "database/migrations");

type Listen = Arc<dyn Fn(&mut Registrar) + Send + Sync>;
type Mount = Arc<dyn Fn(&mut Registrar, &EventsConfig) + Send + Sync>;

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
    api: Option<Mount>,
    without_routes: bool,
}

impl fmt::Debug for EventsServiceProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EventsServiceProvider")
            .field("hosts", &self.hosts)
            .field("api", &self.api.is_some())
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

    /// Serves the JSON API (with `EVENTS_ROUTES=true`) to users of type `U`, signed in through the
    /// session guard: the routes run in the `web` group under `EVENTS_ROUTES_PREFIX`.
    #[must_use]
    pub fn api<U: ApiUser>(mut self) -> Self {
        self.api = Some(Arc::new(crate::http::register::<U>));
        self
    }

    /// Serves the JSON API (with `EVENTS_ROUTES=true`) to users the request guard `G` finds (API
    /// tokens), stateless.
    #[must_use]
    pub fn api_via<U: ApiUser, G: RequestGuard<User = U>>(mut self) -> Self {
        self.api = Some(Arc::new(crate::http::register_via::<U, G>));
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
        if let Some(mount) = &self.api
            && config.routes_enabled
            && !self.without_routes
        {
            mount(app, &config);
        }
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        app.config()
            .section::<EventsConfig>()
            .validate()
            .map_err(EventsError::InvalidConfiguration)?;
        crate::lifecycle::compiled()?;
        // Without the tags provider there is no registry: `events:doctor` reports the missing types.
        if let Ok(registry) = app.resolve::<TagTypeRegistry>().await {
            define_tag_types(&registry)?;
        }
        Ok(())
    }
}

/// The event's morph name (`#[model(morph = "event")]`): the tag types apply to it.
const EVENT_MORPH: &str = "event";

/// The category tree and the labels, declared in tags-for-rust-laravel (the PHP
/// `defineTagTypes`). A type already defined (a second boot, `TAGS_TYPES`) stays as it is; a host
/// adjusts them with the registry's `extend`.
fn define_tag_types(registry: &TagTypeRegistry) -> Result<(), EventsError> {
    let failed = |error: tags_for_rust_laravel::TagsError| EventsError::Tags(error.to_string(), "invalid_tag_type");
    if !registry.has(CATEGORY) {
        registry
            .define(CATEGORY, |rules| {
                rules
                    .label("events::tags.category")
                    .hierarchical(Some(3))
                    .single()
                    .curated(true)
                    .stable_slugs(true)
                    .global_only(true)
                    .on([EVENT_MORPH])
            })
            .map_err(failed)?;
    }
    if !registry.has(LABEL) {
        // private: a label typed on a private event never surfaces in tags' JSON API.
        registry
            .define(LABEL, |rules| {
                rules
                    .label("events::tags.label")
                    .max(Some(10))
                    .free_form()
                    .private(true)
                    .on([EVENT_MORPH])
            })
            .map_err(failed)?;
    }
    Ok(())
}
