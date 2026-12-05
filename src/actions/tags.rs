//! The category and the labels (the PHP `Actions/Tags`), through the tags package.

use package_toolkit_for_rust_laravel::reference::ModelRef;
use tags_for_rust_laravel::TagsError;
use tags_for_rust_laravel::data::{TagChanges, TagInput, TagSelection};
use translatable_for_rust_laravel::TranslatableApi;

use super::events::{CATEGORY, LABEL};
use crate::error::EventsError;
use crate::events::EventUpdated;
use crate::models::Event;
use crate::seats;

/// The events error for a tags failure: its message and code (`tag_not_found`,
/// `tag_limit_exceeded`, `invalid_tag`).
#[allow(clippy::needless_pass_by_value)] // Used as a `map_err` callback.
pub(crate) fn tag_error(error: TagsError) -> EventsError {
    let code = match error.status() {
        404 => "tag_not_found",
        _ if error.to_string().to_lowercase().contains("limit") => "tag_limit_exceeded",
        _ => "invalid_tag",
    };
    EventsError::Tags(error.to_string(), code)
}

/// The names a selection gives, for the fake's records.
pub(crate) fn names(tags: &[TagInput]) -> Vec<String> {
    tags.iter()
        .filter_map(|tag| match tag {
            TagInput::Name(name) => Some(name.clone()),
            TagInput::Key(key) => Some(format!("{key:?}")),
            TagInput::Tag(tag) => crate::input::translatable().translate(&tag.name),
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Write {
    Attach,
    Detach,
    Sync,
}

async fn write(
    event: &Event,
    tags: &[TagInput],
    tag_type: &'static str,
    how: Write,
    field: &'static str,
    actor: Option<&ModelRef>,
    silent: bool,
) -> Result<TagChanges, EventsError> {
    let (id, tags, actor) = (event.id, tags.to_vec(), actor.cloned());
    seats::transaction(async move || {
        let event = seats::lock_event(id, false).await?;
        let manager = tags_for_rust_laravel::tags().await.map_err(tag_error)?;
        let selection = TagSelection::of(tags.clone());
        let changes = match how {
            Write::Attach => manager.attach(&event, selection, Some(tag_type)).await,
            Write::Detach => manager.detach(&event, selection, Some(tag_type)).await,
            Write::Sync => manager.sync(&event, selection, Some(tag_type)).await,
        }
        .map_err(tag_error)?;
        if !changes.attached.is_empty() || !changes.detached.is_empty() {
            EventUpdated {
                event,
                changed: vec![field.to_owned()],
                actor: actor.clone(),
                silent,
            }
            .dispatch()
            .await?;
        }
        Ok(changes)
    })
    .await
}

/// Sets the event's one category, or clears it (the PHP `CategorizeEventAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct CategorizeEvent;

impl CategorizeEvent {
    /// Sets `category` (`None` clears it).
    ///
    /// # Errors
    ///
    /// A tags failure, `event_not_found`, `event_trashed`.
    pub async fn execute(
        &self,
        event: &Event,
        category: Option<&TagInput>,
        actor: Option<&ModelRef>,
        silent: bool,
    ) -> Result<TagChanges, EventsError> {
        let tags: Vec<TagInput> = category.cloned().into_iter().collect();
        write(event, &tags, CATEGORY, Write::Sync, "category", actor, silent).await
    }
}

/// Adds labels (the PHP `AttachLabelsAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct AttachLabels;

impl AttachLabels {
    /// Adds `labels`.
    ///
    /// # Errors
    ///
    /// A tags failure, `event_not_found`, `event_trashed`.
    pub async fn execute(
        &self,
        event: &Event,
        labels: &[TagInput],
        actor: Option<&ModelRef>,
        silent: bool,
    ) -> Result<TagChanges, EventsError> {
        write(event, labels, LABEL, Write::Attach, "labels", actor, silent).await
    }
}

/// Removes labels (the PHP `DetachLabelsAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct DetachLabels;

impl DetachLabels {
    /// Removes `labels`.
    ///
    /// # Errors
    ///
    /// A tags failure, `event_not_found`, `event_trashed`.
    pub async fn execute(
        &self,
        event: &Event,
        labels: &[TagInput],
        actor: Option<&ModelRef>,
        silent: bool,
    ) -> Result<TagChanges, EventsError> {
        write(event, labels, LABEL, Write::Detach, "labels", actor, silent).await
    }
}

/// Replaces the labels (the PHP `SyncLabelsAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct SyncLabels;

impl SyncLabels {
    /// Leaves exactly `labels`.
    ///
    /// # Errors
    ///
    /// A tags failure, `event_not_found`, `event_trashed`.
    pub async fn execute(
        &self,
        event: &Event,
        labels: &[TagInput],
        actor: Option<&ModelRef>,
        silent: bool,
    ) -> Result<TagChanges, EventsError> {
        write(event, labels, LABEL, Write::Sync, "labels", actor, silent).await
    }
}

/// The event's tags of one type.
pub(crate) async fn of_type(event: &Event, tag_type: &str) -> Result<Vec<tags_for_rust_laravel::Tag>, EventsError> {
    tags_for_rust_laravel::tags()
        .await
        .map_err(tag_error)?
        .for_model(event)
        .map_err(tag_error)?
        .of(tag_type)
        .await
        .map_err(tag_error)
}
