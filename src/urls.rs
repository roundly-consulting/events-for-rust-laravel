//! Links into the host's front end (the PHP `EventUrls`, `TemplateEventUrls`, `OnlineUrls` and
//! `CheckInQr`).

use std::fmt::Write as _;
use std::sync::Arc;

use package_toolkit_for_rust_laravel::reference::ModelRef;
use qr_for_rust_laravel::{QrOptions, Sensitivity, Svg};

use crate::config::EventsConfig;
use crate::enums::Visibility;
use crate::error::EventsError;
use crate::models::{Event, Rsvp};

/// Where an event, an invitation and an RSVP live in the host's front end (the PHP
/// `EventUrls`). Bind yours with `app.swap_as(Arc::new(MyUrls) as Arc<dyn EventUrls>)`; the
/// default fills the `EVENTS_URLS_*` templates.
pub trait EventUrls: Send + Sync {
    /// The event's page.
    fn event(&self, event: &Event) -> Option<String>;

    /// The page that answers an invitation.
    fn invitation(&self, token: &str) -> Option<String>;

    /// The attendee's ticket page.
    fn rsvp(&self, rsvp: &Rsvp, event: &Event) -> Option<String>;
}

/// The default links: the `{uuid}`, `{slug}`, `{token}`, `{rsvp}` and `{locale}` templates of
/// `EVENTS_URLS_*` (the PHP `TemplateEventUrls`). An event that isn't public uses the link
/// template, or the page template when it doesn't need a slug.
#[derive(Debug, Clone, Copy, Default)]
pub struct TemplateEventUrls;

impl EventUrls for TemplateEventUrls {
    fn event(&self, event: &Event) -> Option<String> {
        let config = EventsConfig::current();
        let page = EventsConfig::template(&config.event_url);
        let template = if event.visibility == Visibility::Public {
            page
        } else {
            EventsConfig::template(&config.event_link_url)
                .or_else(|| page.filter(|template| !template.contains("{slug}")))
        }?;
        let slug = event.slug_text().unwrap_or_default();
        if template.contains("{slug}") && slug.is_empty() {
            return None;
        }
        Some(fill(
            &template,
            &[
                ("{uuid}", &event.uuid.to_string()),
                ("{slug}", &slug),
                ("{locale}", &package_toolkit_for_rust_laravel::locale::current()),
            ],
        ))
    }

    fn invitation(&self, token: &str) -> Option<String> {
        let template = EventsConfig::template(&EventsConfig::current().invitation_url)?;
        Some(fill(
            &template,
            &[
                ("{token}", token),
                ("{locale}", &package_toolkit_for_rust_laravel::locale::current()),
            ],
        ))
    }

    fn rsvp(&self, rsvp: &Rsvp, event: &Event) -> Option<String> {
        let template = EventsConfig::template(&EventsConfig::current().rsvp_url)?;
        Some(fill(
            &template,
            &[
                ("{uuid}", &event.uuid.to_string()),
                ("{rsvp}", &rsvp.id.to_string()),
                ("{locale}", &package_toolkit_for_rust_laravel::locale::current()),
            ],
        ))
    }
}

/// Replaces each placeholder once, left to right, with the raw-URL-encoded value (PHP `strtr`
/// with `rawurlencode`).
fn fill(template: &str, pairs: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    'scan: while !rest.is_empty() {
        for (placeholder, value) in pairs {
            if let Some(after) = rest.strip_prefix(placeholder) {
                out.push_str(&raw_url_encode(value));
                rest = after;
                continue 'scan;
            }
        }
        let mut chars = rest.chars();
        if let Some(character) = chars.next() {
            out.push(character);
        }
        rest = chars.as_str();
    }
    out
}

/// PHP's `rawurlencode`: RFC 3986, keeping `A-Z a-z 0-9 - _ . ~`.
#[must_use]
pub fn raw_url_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// The bound links (the host's, or the templates).
pub(crate) async fn urls() -> Arc<dyn EventUrls> {
    if laravel::context::Context::current().is_some()
        && let Ok(urls) = package_toolkit_for_rust_laravel::app::resolve::<dyn EventUrls>().await
    {
        return Arc::from(urls);
    }
    Arc::new(TemplateEventUrls)
}

/// The join link, for a viewer the policy shows it to (the PHP `OnlineUrls::for`).
pub(crate) async fn online_url_for(event: &Event, viewer: Option<&ModelRef>) -> Result<Option<String>, EventsError> {
    let Some(url) = event.online_url_text() else {
        return Ok(None);
    };
    if viewer.is_none() {
        return Ok(None);
    }
    Ok(crate::policy::allows("view_online_url", viewer, Some(event))
        .await?
        .then_some(url))
}

/// The check-in QR of an RSVP: its code, inside the `EVENTS_CHECK_IN_URL` template when set,
/// marked secret so it is never cached (the PHP `CheckInQr::render`). `None` without a code.
///
/// # Errors
///
/// When the QR can't be drawn with `options`.
pub async fn check_in_qr(rsvp: &Rsvp, options: Option<&QrOptions>) -> Result<Option<Svg>, EventsError> {
    let Some(code) = rsvp.check_in_code_text() else {
        return Ok(None);
    };
    let text = EventsConfig::current()
        .check_in_url()
        .map_or_else(|| code.clone(), |template| template.replace("{code}", &code));
    let mut pending = qr_for_rust_laravel::qr().text(text).sensitivity(Sensitivity::Secret);
    if let Some(options) = options {
        pending = pending
            .with_options(options)
            .map_err(|error| EventsError::usage(error.to_string()))?
            .sensitivity(Sensitivity::Secret);
    }
    pending
        .svg()
        .await
        .map(Some)
        .map_err(|error| EventsError::usage(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_encodes_like_rawurlencode() {
        assert_eq!(
            fill(
                "https://x.test/{locale}/e/{slug}?t={token}",
                &[("{slug}", "a b/č"), ("{token}", "x~y"), ("{locale}", "sk")]
            ),
            "https://x.test/sk/e/a%20b%2F%C4%8D?t=x~y"
        );
        assert_eq!(fill("{slug}{slug}", &[("{slug}", "{slug}")]), "%7Bslug%7D%7Bslug%7D");
    }
}
