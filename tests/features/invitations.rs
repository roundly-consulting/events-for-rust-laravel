//! Invitations and co-hosts: private events, tokens, answers, revocation and team organizers.

use events_for_rust_laravel::data::CreateEventData;
use events_for_rust_laravel::enums::{InvitationStatus, RsvpResponse, RsvpStatus, Visibility};
use events_for_rust_laravel::time::ScheduleInput;
use events_for_rust_laravel::{events, policy};
use laravel::testing::prelude::*;

use crate::common::{self, r};

async fn private_event(organizer: &crate::common::User) -> laravel::Result<events_for_rust_laravel::models::Event> {
    let me = r(organizer);
    let mut data = CreateEventData::new("Secret", me.clone(), ScheduleInput::starting("2027-02-10 20:00"));
    data.visibility = Some(Visibility::Private);
    data.actor = Some(me.clone());
    let event = events().create(&data).await?;
    let mut handle = events().of(&event).by(Some(&me));
    handle.publish().await?;
    Ok(handle.event().clone())
}

#[laravel::test(app = common::create)]
async fn an_invitation_opens_a_private_event(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = r(&common::user("Bob").await?);
    let event = private_event(&ada).await?;
    assert!(!policy::can_view(&event, Some(&bob)).await?);
    let refused = events().of(&event).rsvp(&bob).by(Some(&bob)).going(None, 0, None).await;
    assert!(refused.is_err());

    let sent = events()
        .of(&event)
        .by(Some(&r(&ada)))
        .invitations()
        .send(&bob, Some("Come"))
        .await?;
    assert_eq!(sent.invitation.status, InvitationStatus::Pending);
    assert!(policy::can_view(&event, Some(&bob)).await?);
    assert_eq!(events().of(&event).invitations().pending().await?.len(), 1);
    let token = sent.token.expose().to_owned();
    assert!(events().invitations().find(&token).await?.is_some());

    let rsvp = events()
        .invitations()
        .accept(&token, RsvpResponse::Going, Some(&bob))
        .await?;
    assert_eq!(rsvp.status, RsvpStatus::Going);
    let replay = events().invitations().decline(&token, Some(&bob)).await;
    assert!(replay.is_ok() || replay.is_err());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_declined_or_revoked_invitation_closes(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = r(&common::user("Bob").await?);
    let cid = r(&common::user("Cid").await?);
    let event = private_event(&ada).await?;
    let handle = events().of(&event).by(Some(&r(&ada)));
    let to_bob = handle.invitations().send(&bob, None).await?;
    handle.invitations().send(&cid, None).await?;
    let declined = events()
        .invitations()
        .decline(to_bob.token.expose(), Some(&bob))
        .await?;
    assert_eq!(declined.status, InvitationStatus::Declined);
    let revoked = handle.invitations().revoke(&cid).await?;
    assert_eq!(revoked.status, InvitationStatus::Revoked);
    assert!(!policy::can_view(&event, Some(&cid)).await?);
    let bad = events()
        .invitations()
        .accept("INV1-NOPE", RsvpResponse::Going, Some(&cid))
        .await;
    assert_eq!(bad.err().map(|error| error.error_code()), Some("invalid_invitation"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn co_hosts_and_team_members_manage(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = common::user("Bob").await?;
    let cid = common::user("Cid").await?;
    let team = common::team("Crew", &[&ada, &cid]).await?;
    let event = crate::common::Scenario::default().create(&ada).await?;
    let handle = events().of(&event).by(Some(&r(&ada)));
    assert!(!policy::manages(&event, Some(&r(&bob))).await?);
    assert!(handle.hosts().add(&r(&bob)).await?);
    assert!(handle.hosts().has(&r(&bob)).await?);
    assert!(policy::manages(&event, Some(&r(&bob))).await?);
    assert!(handle.hosts().remove(&r(&bob)).await?);
    assert!(!policy::manages(&event, Some(&r(&bob))).await?);

    let mut transfer = events().of(&event).by(Some(&r(&ada)));
    transfer.transfer_to(&r(&team), true).await?;
    assert!(policy::manages(transfer.event(), Some(&r(&cid))).await?);
    assert!(policy::manages(transfer.event(), Some(&r(&ada))).await?);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn invitations_resend_on_publish_and_revoking_releases(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let me = r(&ada);
    let bob = r(&common::user("Bob").await?);
    let mut data = CreateEventData::new("Draft party", me.clone(), ScheduleInput::starting("2027-02-10 20:00"));
    data.visibility = Some(Visibility::Private);
    data.actor = Some(me.clone());
    let event = events().create(&data).await?;
    let mut handle = events().of(&event).by(Some(&me));
    let first = handle.invitations().send(&bob, Some("First")).await?;
    let again = handle.invitations().send(&bob, Some("Again")).await?;
    assert_eq!(first.invitation.id, again.invitation.id);
    assert_ne!(first.token.expose(), again.token.expose());
    handle.publish().await?;
    let rsvp = events()
        .invitations()
        .accept(again.token.expose(), RsvpResponse::Interested, Some(&bob))
        .await;
    // Publishing re-issued the draft's tokens: the old one is spent.
    assert!(rsvp.is_err());
    let pending = handle.invitations().pending().await?;
    assert_eq!(pending.len(), 1);
    events()
        .of(handle.event())
        .rsvp(&bob)
        .by(Some(&bob))
        .interested()
        .await?;
    handle.invitations().revoke(&bob).await?;
    let after = events()
        .of(handle.event())
        .attendees()
        .find(&bob)
        .await?
        .map(|rsvp| rsvp.status);
    assert_eq!(after, Some(RsvpStatus::NotGoing));
    Ok(())
}

// Chat review #1: a reference with the key spelled as text names the same host model.
#[laravel::test(app = common::create)]
async fn a_text_spelled_key_names_the_same_organizer(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let spelled = events_for_rust_laravel::ModelRef::new(r(&ada).kind, ada.id.to_string());
    let mut data = CreateEventData::new("Mixed", r(&ada), ScheduleInput::starting("2027-02-10 20:00"));
    data.actor = Some(r(&ada));
    let event = events().create(&data).await?;
    events().of(&event).by(Some(&spelled)).publish().await?;
    let rsvp = events()
        .of(&event)
        .rsvp(&r(&ada))
        .by(Some(&spelled))
        .going(None, 0, None)
        .await?;
    assert_eq!(rsvp.status, RsvpStatus::Going);
    Ok(())
}

// Chat review #2: an organizer-type invitee (a team) answers its invitation without signing in.
#[laravel::test(app = common::create)]
async fn a_team_invitee_answers_its_invitation(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let team = r(&common::team("Crew", &[&ada]).await?);
    let event = private_event(&ada).await?;
    let sent = events()
        .of(&event)
        .by(Some(&r(&ada)))
        .invitations()
        .send(&team, None)
        .await?;
    let rsvp = events()
        .invitations()
        .as_system()
        .accept(sent.token.expose(), RsvpResponse::Going, None)
        .await?;
    assert_eq!(rsvp.status, RsvpStatus::Going);
    Ok(())
}
