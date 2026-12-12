//! Co-hosts (the PHP `Actions/Hosts` and `WriteCoHostAction`).

use package_toolkit_for_rust_laravel::reference::ModelRef;

use super::split;
use crate::error::EventsError;
use crate::events::{CoHostAdded, CoHostRemoved};
use crate::hosts::host_key;
use crate::models::{Event, EventHost};
use crate::{seats, time};

/// Adds a co-host unless it is the organizer or already one; true when added.
pub(crate) async fn write_co_host(
    event: &Event,
    host: &ModelRef,
    actor: Option<&ModelRef>,
) -> Result<bool, EventsError> {
    let host_id = host_key(host)?;
    let (added_by_type, added_by_id) = split(actor)?;
    if event.organizer_type == host.kind && event.organizer_id == host_id {
        return Ok(false);
    }
    let exists = EventHost::query()
        .filter(EventHost::event_id.eq(event.id))
        .filter(EventHost::host_type.eq(host.kind.clone()))
        .filter(EventHost::host_id.eq(host_id))
        .exists()
        .await?;
    if exists {
        return Ok(false);
    }
    EventHost::create()
        .event_id(event.id)
        .host_type(host.kind.clone())
        .host_id(host_id)
        .added_by_type(added_by_type)
        .added_by_id(added_by_id)
        .created_at(Some(time::now()))
        .await?;
    CoHostAdded {
        event: event.clone(),
        host: host.clone(),
        actor: actor.cloned(),
    }
    .dispatch()
    .await?;
    Ok(true)
}

/// Adds a co-host, who manages the event with the organizer (the PHP `AddCoHostAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct AddCoHost;

impl AddCoHost {
    /// True when `host` was added.
    ///
    /// # Errors
    ///
    /// `event_not_found`, `event_trashed`, `unknown_alias` for a key that isn't one.
    pub async fn execute(&self, event: &Event, host: &ModelRef, actor: Option<&ModelRef>) -> Result<bool, EventsError> {
        let (id, host, actor) = (event.id, host.clone(), actor.cloned());
        seats::transaction(async move || {
            let event = seats::lock_event(id, false).await?;
            write_co_host(&event, &host, actor.as_ref()).await
        })
        .await
    }
}

/// Removes a co-host (the PHP `RemoveCoHostAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RemoveCoHost;

impl RemoveCoHost {
    /// True when `host` was one.
    ///
    /// # Errors
    ///
    /// `event_not_found`, `event_trashed`.
    pub async fn execute(&self, event: &Event, host: &ModelRef, actor: Option<&ModelRef>) -> Result<bool, EventsError> {
        let (id, host, actor) = (event.id, host.clone(), actor.cloned());
        seats::transaction(async move || {
            let event = seats::lock_event(id, false).await?;
            let Ok(host_id) = host_key(&host) else {
                return Ok(false);
            };
            let removed = EventHost::query()
                .filter(EventHost::event_id.eq(id))
                .filter(EventHost::host_type.eq(host.kind.clone()))
                .filter(EventHost::host_id.eq(host_id))
                .delete()
                .await?
                > 0;
            if removed {
                CoHostRemoved {
                    event,
                    host: host.clone(),
                    actor: actor.clone(),
                }
                .dispatch()
                .await?;
            }
            Ok(removed)
        })
        .await
    }
}
