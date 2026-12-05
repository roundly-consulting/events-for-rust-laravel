//! Notices: every type renders in English and Slovak, with its payload, mail lines and action.

use events_for_rust_laravel::events;
use events_for_rust_laravel::notices::{NOTICE_TYPES, NoticeContext, NoticeData, render};
use laravel::testing::prelude::*;

use crate::common::{self, Scenario, r};

#[laravel::test(app = common::create)]
async fn every_notice_renders_in_both_languages(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = r(&common::user("Bob").await?);
    let event = Scenario::default().create(&ada).await?;
    let rsvp = events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    let context = NoticeContext {
        rsvp: Some(rsvp),
        data: NoticeData {
            token: Some("INV1-TOKEN".to_owned()),
            message: Some("Come <b>along</b>".to_owned()),
            changed: vec!["starts_at".to_owned(), "venue".to_owned()],
            reason: Some("Storm".to_owned()),
            previous_starts_at: Some("2027-02-09T19:00:00+00:00".to_owned()),
            offset: Some("P1D".to_owned()),
        },
        online_url: Some("https://meet.example.com/x".to_owned()),
        event_url: Some("https://example.com/events/concert".to_owned()),
        invitation_url: Some("https://example.com/invitations/INV1-TOKEN".to_owned()),
        rsvp_url: Some("https://example.com/rsvp".to_owned()),
    };
    for kind in NOTICE_TYPES {
        let en = render(kind, &event, &bob, &context, "en");
        let sk = render(kind, &event, &bob, &context, "sk");
        assert_eq!(en.kind, kind);
        assert!(!en.subject.is_empty() && !en.lines.is_empty(), "{kind}: {en:?}");
        assert_ne!(en.subject, sk.subject, "{kind} is not translated");
        assert!(en.html().contains("Concert"), "{kind}");
        assert!(!en.text().is_empty(), "{kind}");
        assert!(en.payload.is_object(), "{kind}");
        testing_for_rust_laravel::json::assert_no_class_names(&en.payload);
        assert!(!en.html().contains("<b>along</b>"), "{kind} let markup through");
    }
    Ok(())
}
