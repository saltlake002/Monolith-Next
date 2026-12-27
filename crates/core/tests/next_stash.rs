use smooth_core::stash::{is_shot, ShotOffers};
use smooth_core::stash::{Picture, Sort, Stash, StashKind};
use std::time::{Duration, Instant};

#[test]
fn screenshot_offer_rejects_until_the_window_started_at_acceptance() {
    let now = Instant::now();
    let at = |ms| now + Duration::from_millis(ms);
    let mut offers = ShotOffers::default();
    assert!(offers.accept(7, now));
    assert!(!offers.accept(7, at(1249)));
    assert!(offers.recent(at(4999)), "a rejection must not restart the recent window");
    assert!(!offers.recent(at(5000)));
    assert!(offers.accept(7, at(1250)), "1249 ms after acceptance is still inside the window");
}

#[test]
fn screenshot_offer_tracks_each_accepted_capture_once() {
    let now = Instant::now();
    let at = |ms| now + Duration::from_millis(ms);
    let mut offers = ShotOffers::default();
    assert!(offers.accept(7, now));
    assert!(offers.accept(8, at(1)), "a different capture is not swallowed by the window");
    assert!(!offers.accept(8, at(1)), "a duplicate notification has no second feedback");
    assert!(!offers.accept(8, at(1250)));
    assert!(offers.accept(8, at(1251)), "1250 ms after the new capture is accepted");
}

#[test]
fn screenshot_offer_recent_window_is_empty_until_an_acceptance() {
    let now = Instant::now();
    let at = |ms| now + Duration::from_millis(ms);
    assert!(!ShotOffers::default().recent(now));
    let mut offers = ShotOffers::default();
    assert!(offers.accept(1, now));
    assert!(offers.recent(at(4999)));
    assert!(!offers.recent(at(5000)));
}

#[test]
fn is_shot_matches_external_screenshot_and_helper_programs() {
    let cases = [
        (r"C:\Program Files\PixPin\PixPin.EXE", None, true),
        (r"C:\Program Files\WindowsApps\Microsoft.ScreenSketch\SnippingTool\SnippingTool.exe", None, true),
        ("msedge.exe", Some(1), false),
        ("chrome.exe", Some(60), false),
    ];
    for (program, keys, expected) in cases {
        assert_eq!(is_shot(program, keys), expected, "program={program:?}, keys={keys:?}");
    }

    for helper in ["", r"C:\Windows\explorer.exe", r"C:\Windows\System32\csrss.exe", r"C:\Windows\System32\svchost.exe", "dllhost.exe", "ShellExperienceHost.exe", "ApplicationFrameHost.exe"] {
        assert!(is_shot(helper, Some(60)), "helper={helper:?} at 60 seconds");
        assert!(!is_shot(helper, Some(61)), "helper={helper:?} at 61 seconds");
        assert!(!is_shot(helper, None), "helper={helper:?} without keys");
    }
}

#[test]
fn legacy_image_json_gets_a_fresh_id_without_hiding_the_old_item() {
    let legacy = r#"{"items":[{"id":7,"at":5,"pinned":true,"kind":{"Image":"old.png"}}],"next":7}"#;
    let mut stash: Stash = serde_json::from_str(legacy).expect("legacy JSON");
    let old = stash.get(7).expect("legacy item");
    assert_eq!(old.id, 7);
    assert!(old.pinned);
    assert_eq!(old.picture, None);
    assert!(matches!(&old.kind, StashKind::Image(name) if name == "old.png"));

    assert!(stash.push(StashKind::Text("fresh text".into()), 6, None).is_empty());
    assert_eq!(stash.items[0].id, 8);
    assert_ne!(stash.items[0].id, 7);

    let json = serde_json::to_string(&stash).expect("serialize stash");
    let reread: Stash = serde_json::from_str(&json).expect("reread stash");
    let old = reread.get(7).expect("legacy item after round trip");
    assert_eq!((old.id, old.pinned, old.picture), (7, true, None));
    assert!(matches!(&old.kind, StashKind::Image(name) if name == "old.png"));
    assert!(reread.get(8).is_some_and(|item| matches!(&item.kind, StashKind::Text(text) if text == "fresh text")));
}

#[test]
fn pushing_the_same_image_updates_metadata_but_keeps_identity_pin_and_shot() {
    let mut stash = Stash::default();
    let first = Picture { w: 320, h: 200, bytes: 1111, shot: true };
    assert!(stash.push(StashKind::Image("same.png".into()), 5, Some(first)).is_empty());
    let id = stash.items[0].id;
    stash.items[0].pinned = true;

    let updated = Picture { w: 1920, h: 1080, bytes: 4444, shot: false };
    let gone = stash.push(StashKind::Image("same.png".into()), 9, Some(updated));
    assert!(gone.is_empty(), "a repeated image must not report files for deletion");
    assert_eq!(stash.items.len(), 1);
    let same = stash.get(id).expect("same item");
    assert_eq!(same.id, id);
    assert!(same.pinned);
    assert_eq!(same.at, 9);
    let picture = same.picture.expect("updated picture metadata");
    assert!(picture.shot, "a screenshot flag must survive a shot=false update");
    assert_eq!((picture.w, picture.h, picture.bytes), (1920, 1080, 4444));
}

#[test]
fn clear_keeps_pinned_items_and_only_reports_removed_standalone_images() {
    let mut stash = Stash::default();
    assert!(stash.push(StashKind::Text("pinned text".into()), 1, None).is_empty());
    let text_id = stash.items[0].id;
    stash.items[0].pinned = true;

    let picture = Picture { w: 100, h: 80, bytes: 500, shot: false };
    assert!(stash.push(StashKind::Image("kept.png".into()), 2, Some(picture)).is_empty());
    let image_id = stash.items[0].id;
    stash.items[0].pinned = true;

    let files = StashKind::Files(vec![r"C:\fictional\photo.PNG".into(), r"C:\fictional\notes.txt".into()]);
    assert!(stash.push(files, 3, None).is_empty());
    assert!(stash.push(StashKind::Image("removed.png".into()), 4, Some(picture)).is_empty());

    let gone = stash.clear();
    assert_eq!(gone, vec!["removed.png".to_owned()]);
    assert!(stash.get(text_id).is_some_and(|item| item.pinned));
    assert!(stash.get(image_id).is_some_and(|item| item.pinned));
    assert_eq!(stash.items.len(), 2);
    assert!(stash.items.iter().all(|item| matches!(item.kind, StashKind::Text(_) | StashKind::Image(_))));

    assert!(stash.clear().is_empty());
    assert_eq!(stash.items.len(), 2);
    assert!(stash.remove(9999).is_empty());
}

#[test]
fn find_orders_english_samples_by_pin_and_recency() {
    let mut stash = Stash::default();
    assert!(stash.push(StashKind::Text("alpha beta report".into()), 10, None).is_empty());
    assert!(stash.push(StashKind::Text("alpha gamma report".into()), 20, None).is_empty());
    assert!(stash.push(StashKind::Files(vec![r"C:\fictional\notes.txt".into()]), 30, None).is_empty());
    let picture = Picture { w: 800, h: 600, bytes: 2048, shot: false };
    assert!(stash.push(StashKind::Image("fake-image.png".into()), 40, Some(picture)).is_empty());
    assert!(stash.push(StashKind::Text("beta delta memo".into()), 50, None).is_empty());
    let files = StashKind::Files(vec![r"C:\fictional\album\photo.png".into(), r"C:\fictional\readme.txt".into()]);
    assert!(stash.push(files, 60, None).is_empty());
    for item in &mut stash.items {
        if item.id == 1 || item.id == 2 {
            item.pinned = true;
        }
    }

    assert_eq!(stash.find("", Sort::All), vec![2, 1, 6, 5, 4, 3]);
    assert_eq!(stash.find("alpha", Sort::All), vec![2, 1]);
    assert_eq!(stash.find("beta report", Sort::All), vec![1]);
    assert_eq!(stash.find("", Sort::Pictures), vec![6, 4]);
    assert_eq!(stash.find("", Sort::Files), vec![6, 3]);
}

#[test]
fn find_intersects_chinese_terms_without_switching_locale() {
    let mut stash = Stash::default();
    assert!(stash.push(StashKind::Text("会议纪要 项目进度".into()), 10, None).is_empty());
    assert!(stash.push(StashKind::Text("会议纪要 预算审批".into()), 20, None).is_empty());
    let files = StashKind::Files(vec![r"C:\虚构\海报.PNG".into(), r"C:\虚构\说明.txt".into()]);
    assert!(stash.push(files, 30, None).is_empty());
    let picture = Picture { w: 800, h: 600, bytes: 2048, shot: true };
    assert!(stash.push(StashKind::Image("虚构截图.png".into()), 40, Some(picture)).is_empty());
    assert!(stash.push(StashKind::Text("项目预算 补充说明".into()), 50, None).is_empty());
    for item in &mut stash.items {
        if item.id == 1 || item.id == 2 {
            item.pinned = true;
        }
    }

    assert_eq!(stash.find("", Sort::All), vec![2, 1, 5, 4, 3]);
    assert_eq!(stash.find("会议 预算", Sort::All), vec![2]);
    assert_eq!(stash.find("项目 预算", Sort::All), vec![5]);
    assert_eq!(stash.find("会议", Sort::All), vec![2, 1]);
    assert_eq!(stash.find("", Sort::Pictures), vec![4, 3]);
    assert_eq!(stash.find("", Sort::Files), vec![3]);
}
