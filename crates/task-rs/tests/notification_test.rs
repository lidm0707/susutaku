//! Notification model: kind/status round-trips and summary clipping.

use task_rs::{
    NOTIFICATION_SUMMARY_MAX_CHARS, NotificationKind, NotificationNew, NotificationStatus,
};

#[test]
fn kind_and_status_round_trip() {
    for kind in [NotificationKind::CardRun, NotificationKind::RoutineRun] {
        assert_eq!(NotificationKind::parse(kind.as_str()), Some(kind));
    }
    for status in [NotificationStatus::Ok, NotificationStatus::Failed] {
        assert_eq!(NotificationStatus::parse(status.as_str()), Some(status));
    }
    assert_eq!(NotificationKind::parse("chat"), None);
    assert_eq!(NotificationStatus::parse("needs_approval"), None);
    assert_eq!(NotificationStatus::from_ok(true), NotificationStatus::Ok);
    assert_eq!(
        NotificationStatus::from_ok(false),
        NotificationStatus::Failed
    );
}

#[test]
fn constructors_set_ids_and_clip_summary() {
    let long = "é".repeat(NOTIFICATION_SUMMARY_MAX_CHARS * 2);
    let card = NotificationNew::card_run(7, "build site", true, &long);
    assert_eq!(card.kind, NotificationKind::CardRun);
    assert_eq!((card.card_id, card.routine_id), (Some(7), None));
    assert_eq!(card.status, NotificationStatus::Ok);
    assert_eq!(card.summary.chars().count(), NOTIFICATION_SUMMARY_MAX_CHARS);

    let routine = NotificationNew::routine_run(3, "nightly", false, "  boom \n");
    assert_eq!(routine.kind, NotificationKind::RoutineRun);
    assert_eq!((routine.card_id, routine.routine_id), (None, Some(3)));
    assert_eq!(routine.status, NotificationStatus::Failed);
    assert_eq!(routine.summary, "boom");
}
