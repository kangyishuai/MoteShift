//! Synthetic adapter traces. These do not assert that an OS provides a fence.
use moteshift_core::input::{Binding, Edge, Isolation, Lease, Panel, Route};
const REMOTE: Binding = Binding {
    device: 1,
    epoch: 3,
};
const FULL: Isolation = Isolation {
    navigation: true,
    confirm: true,
    exit: true,
    through_release: true,
};

#[test]
fn association_is_not_product_matching() {
    assert!(REMOTE.accepts_voice(&[Some(REMOTE)]));
    let other = Binding {
        device: 2,
        ..REMOTE
    };
    let earlier = Binding { epoch: 2, ..REMOTE };
    for list in [
        vec![],
        vec![None],
        vec![Some(other)],
        vec![Some(earlier)],
        vec![Some(REMOTE), Some(other)],
        vec![Some(REMOTE), None],
    ] {
        assert!(!REMOTE.accepts_voice(&list));
    }
}

#[test]
fn proof_is_all_or_nothing_and_cannot_steal_an_existing_key() {
    for bits in 0..16 {
        let mut panel = Panel::new(REMOTE);
        let proof = Isolation {
            navigation: bits & 1 != 0,
            confirm: bits & 2 != 0,
            exit: bits & 4 != 0,
            through_release: bits & 8 != 0,
        };
        assert_eq!(panel.open(proof), bits == 15);
        if bits < 15 {
            assert_eq!(panel.edge(REMOTE, Edge::Down), Route::Native);
            assert!(!panel.open(FULL));
            assert_eq!(panel.edge(REMOTE, Edge::Up), Route::Native);
            assert!(panel.open(FULL));
        }
    }
}

#[test]
fn stale_repeat_after_focus_loss_and_release_never_reaches_background() {
    let keyboard = Binding {
        device: 8,
        ..REMOTE
    };
    let mut panel = Panel::new(REMOTE);
    assert!(panel.open(FULL));
    assert_eq!(panel.edge(REMOTE, Edge::Down), Route::Panel);
    assert_eq!(panel.edge(REMOTE, Edge::Down), Route::Suppress);
    panel.invalidate();
    assert_eq!(panel.edge(keyboard, Edge::Down), Route::Native);
    assert_eq!(panel.edge(REMOTE, Edge::Repeat), Route::Suppress);
    assert_eq!(panel.edge(REMOTE, Edge::Up), Route::Suppress);
    assert_eq!(panel.edge(REMOTE, Edge::Repeat), Route::Suppress);
    assert_eq!(panel.edge(keyboard, Edge::Up), Route::Native);
    assert_eq!(panel.edge(REMOTE, Edge::Down), Route::Native);
}

#[test]
fn expiration_is_exclusive_and_releases_only_our_own_action_once() {
    let mut lease = Lease::new(3);
    assert!(lease.begin(3, 1, 0, 5000));
    assert!(!lease.renew(2, 1, 1, 30, 1000));
    assert!(lease.renew(3, 1, 1, 100, 2000));
    assert!(!lease.renew(3, 1, 1, 399, 2000));
    assert!(!lease.renew(3, 1, 2, 400, 2000));
    assert_eq!(lease.tick(399), None);
    assert_eq!(lease.tick(400), Some(1));
    assert_eq!(lease.tick(401), None);
    assert!(!lease.begin(3, 1, 402, 900));
    assert!(!lease.begin(3, 2, 402, 401));
    assert!(!lease.begin(3, 2, 403, 1200));
    assert!(lease.begin(3, 3, 404, 1200));
    assert!(!lease.release(3, 1));
    assert!(!lease.release(4, 3));
    assert!(lease.release(3, 3));
    assert!(!lease.release(3, 3));
}
#[test]
fn a_rejected_or_already_released_press_cannot_be_replayed() {
    let mut lease = Lease::new(4);
    assert!(lease.begin(4, 1, 1, 900));
    assert!(!lease.begin(4, 2, 2, 900));
    assert!(!lease.release(4, 3));
    assert!(lease.release(4, 1));
    for id in 1..=3 {
        assert!(!lease.begin(4, id, 3, 900));
    }
    assert!(lease.begin(4, 4, 4, 900));
}

#[test]
fn both_shortcut_edges_must_agree_for_every_origin_and_privacy_setting() {
    use moteshift_core::input::{Opening, Origin, opening};
    let origins = [
        Origin::Unknown,
        Origin::Private,
        Origin::App(1),
        Origin::App(2),
    ];
    let mut count = 0;
    for restricted in [false, true] {
        for down in origins {
            for up in origins {
                let result = opening(down, up, restricted);
                if [down, up].contains(&Origin::Private) {
                    assert_eq!(result, Opening::Private);
                } else if let Origin::App(id) = down
                    && up == down
                {
                    assert_eq!(result, Opening::Profile(id));
                } else {
                    assert_eq!(
                        result,
                        if restricted {
                            Opening::Suppress
                        } else {
                            Opening::General
                        }
                    );
                }
                count += 1;
            }
        }
    }
    assert_eq!(count, 32);
}
