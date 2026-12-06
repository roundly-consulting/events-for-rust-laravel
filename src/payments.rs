//! Paid admission: the host's payment collector and the payment request (the PHP
//! `CollectsAdmissionPayment`, `NoPaymentCollector`, `RequestAdmissionPaymentAction` and
//! `RequestAdmissionPaymentJob`).

use std::sync::Arc;

use laravel::queue::{Queueable, job};
use money_for_rust_laravel::Money;
use package_toolkit_for_rust_laravel::async_trait;

use crate::data::PaymentRequest;
use crate::enums::RsvpStatus;
use crate::error::EventsError;
use crate::events::{RsvpHeld, RsvpPaymentRequestDiscarded, RsvpPaymentRequestFailed};
use crate::models::Rsvp;

/// Starts a payment for a held seat (the PHP `CollectsAdmissionPayment`): a checkout session, a
/// payment intent. Bind yours with
/// `app.swap_as(Arc::new(Stripe) as Arc<dyn CollectsAdmissionPayment>)`; confirm the payment from
/// its webhook with `events().rsvps().confirm_payment(reference).await?`.
#[async_trait]
pub trait CollectsAdmissionPayment: Send + Sync {
    /// The payment request, or `None` to collect another way.
    async fn request(&self, rsvp: &Rsvp, amount: &Money) -> Result<Option<PaymentRequest>, EventsError>;
}

/// The default collector: no online payment; a manager confirms the seat.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoPaymentCollector;

#[async_trait]
impl CollectsAdmissionPayment for NoPaymentCollector {
    async fn request(&self, _rsvp: &Rsvp, _amount: &Money) -> Result<Option<PaymentRequest>, EventsError> {
        Ok(None)
    }
}

async fn collector() -> Arc<dyn CollectsAdmissionPayment> {
    if laravel::context::Context::current().is_some()
        && let Ok(collector) = package_toolkit_for_rust_laravel::app::resolve::<dyn CollectsAdmissionPayment>().await
    {
        return Arc::from(collector);
    }
    Arc::new(NoPaymentCollector)
}

/// Whether the host bound its own collector.
pub(crate) async fn collector_bound() -> bool {
    laravel::context::Context::current().is_some()
        && package_toolkit_for_rust_laravel::app::resolve::<dyn CollectsAdmissionPayment>()
            .await
            .is_ok()
}

/// Asks the collector for a held seat's payment once (the PHP `RequestAdmissionPaymentAction`):
/// a stored request is returned as it is; a request that comes back for a hold that changed in
/// the meantime is discarded.
pub(crate) async fn request(rsvp: i64) -> Result<Option<PaymentRequest>, EventsError> {
    let rsvp = Rsvp::query()
        .find(rsvp)
        .await?
        .ok_or_else(EventsError::not_found_rsvp)?;
    if rsvp.status != RsvpStatus::Held {
        return Err(EventsError::rsvp_transition("rsvp_not_held"));
    }
    if let Some(reference) = &rsvp.payment_reference {
        return Ok(Some(PaymentRequest {
            reference: reference.clone(),
            url: rsvp.payment_url.clone(),
            expires_at: rsvp.held_until,
        }));
    }
    let Some(amount) = rsvp.amount_money() else {
        return Ok(None);
    };
    let hold_key = rsvp.hold_key.clone();
    let request = match collector().await.request(&rsvp, &amount).await {
        Ok(request) => request,
        Err(error) => {
            RsvpPaymentRequestFailed {
                rsvp: rsvp.clone(),
                error: error.to_string(),
            }
            .dispatch()
            .await?;
            return Err(error);
        }
    };
    let mut current = rsvp.clone();
    if let Some(request) = &request {
        let (stored, fresh) = store(&rsvp, request, hold_key).await?;
        if let Some(fresh) = fresh {
            current = fresh;
        }
        if !stored {
            RsvpPaymentRequestDiscarded {
                rsvp: current,
                payment_request: request.clone(),
            }
            .dispatch()
            .await?;
            return Ok(None);
        }
    }
    RsvpHeld {
        rsvp: current,
        amount,
        payment_request: request.clone(),
    }
    .dispatch()
    .await?;
    Ok(request)
}

async fn store(
    rsvp: &Rsvp,
    request: &PaymentRequest,
    hold_key: Option<String>,
) -> Result<(bool, Option<Rsvp>), EventsError> {
    let (event, id) = (rsvp.event_id, rsvp.id);
    let request = request.clone();
    crate::seats::transaction(async move || {
        crate::seats::lock_event(event, true).await?;
        let Some(mut current) = Rsvp::query().filter(Rsvp::id.eq(id)).lock_for_update().first().await? else {
            return Ok((false, None));
        };
        if current.status != RsvpStatus::Held || current.hold_key != hold_key {
            return Ok((false, Some(current)));
        }
        if let Some(reference) = &current.payment_reference {
            let same = *reference == request.reference;
            return Ok((same, Some(current)));
        }
        let held_until = match (request.expires_at, current.held_until) {
            (Some(expires), Some(held)) if expires < held => Some(expires),
            (_, held) => held,
        };
        current
            .update()
            .payment_reference(Some(request.reference.clone()))
            .payment_url(request.url.clone())
            .held_until(held_until)
            .await?;
        Ok((true, Some(current)))
    })
    .await
}

/// Asks for a held seat's payment on a worker (the PHP `RequestAdmissionPaymentJob`); a
/// promotion also tells the attendee. It carries the RSVP's key only.
#[derive(Debug, Clone, Queueable)]
pub struct RequestAdmissionPaymentJob {
    /// The RSVP.
    pub rsvp_id: i64,
    /// Whether a waitlist promotion made the hold.
    pub promotion: bool,
}

#[job]
impl RequestAdmissionPaymentJob {
    async fn handle(self) -> laravel::Result<()> {
        let Some(rsvp) = Rsvp::query().find(self.rsvp_id).await? else {
            return Ok(());
        };
        if rsvp.status != RsvpStatus::Held {
            return Ok(());
        }
        // Through the manager, as the PHP job asks, so the fake records it.
        if rsvp.payment_reference.is_none()
            && let Err(error) = crate::events().rsvps().request_payment(&rsvp).await
        {
            laravel::report(crate::error::framework(error));
        }
        if self.promotion
            && let Some(rsvp) = Rsvp::query().find(self.rsvp_id).await?
            && rsvp.status == RsvpStatus::Held
        {
            crate::notices::send_to_rsvp("waitlist_promoted", &rsvp).await?;
        }
        Ok(())
    }
}

/// Queues the payment request (after the commit, as jobs dispatched in a transaction are).
pub(crate) async fn request_after_commit(rsvp: i64, promotion: bool) -> Result<(), EventsError> {
    RequestAdmissionPaymentJob {
        rsvp_id: rsvp,
        promotion,
    }
    .dispatch()
    .await?;
    Ok(())
}
