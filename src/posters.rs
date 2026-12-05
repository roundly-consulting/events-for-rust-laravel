//! The poster (the PHP `Posters`): the first media in the configured bucket.

use media_library_for_rust_laravel::Media;
use media_library_for_rust_laravel::ModelMedia;

use crate::config::EventsConfig;
use crate::models::Event;

/// The event's poster, `None` without one (or when media-library isn't reachable).
pub(crate) async fn of(event: &Event) -> Option<Media> {
    let bucket = EventsConfig::current().poster_bucket;
    ModelMedia::new(event.reference()).first(&bucket).await.ok().flatten()
}

/// The poster's URL in `variant` (`""` the original; a variant not generated yet falls back to
/// the original), else the configured fallback URL.
pub(crate) async fn url(event: &Event, variant: &str) -> Option<String> {
    let Some(poster) = of(event).await else {
        return EventsConfig::current().poster_fallback();
    };
    let variant = if !variant.is_empty() && !poster.has_generated_variant(variant) {
        ""
    } else {
        variant
    };
    let library = media_library_for_rust_laravel::media_library().await.ok()?;
    library.url(&poster, variant).await.ok().filter(|url| !url.is_empty())
}
