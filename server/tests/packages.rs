mod common;

use common::{DAY, N1, N2, Phone, Server, hex, unb64};
use serde_json::{Value, json};

#[test]
fn queue_keeps_the_order_until_deleted() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    for packet in [b"1", b"2", b"3"] {
        s.send(&b, &a, packet).ok();
    }
    s.send(&a, &b, b"other").ok();
    let packets = || {
        s.waiting(&a)
            .into_iter()
            .map(|(_, p)| p)
            .collect::<Vec<_>>()
    };
    assert_eq!(packets(), [b"1", b"2", b"3"]);
    assert_eq!(packets(), [b"1", b"2", b"3"], "reading does not delete");
    let second = s.waiting(&a)[1].0.clone();
    for _ in 0..2 {
        s.call(
            "DELETE",
            &format!("/queue/{second}"),
            &s.token(&a),
            Value::Null,
        )
        .ok();
    }
    assert_eq!(packets(), [b"1", b"3"]);
}

#[test]
fn each_package_is_handed_out_once_then_the_last_resort() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    s.take(&b, &a).fails(404, "unreachable");
    s.take(&b, &Phone::new()).fails(404, "unreachable");
    assert_eq!(
        s.store_packages(&a, &[b"one", b"two"], Some(b"last")).ok()["left"],
        2
    );
    let take = || s.take(&b, &a).ok();
    let first = take();
    assert_eq!(first["device"], hex(&a.device));
    assert_eq!(unb64(&first["record"]), a.record);
    assert_eq!(unb64(&first["package"]), b"one");
    for expected in [&b"two"[..], b"last", b"last"] {
        assert_eq!(unb64(&take()["package"]), expected);
    }
    s.store_packages(&a, &[b"three"], Some(b"new last")).ok();
    assert_eq!(unb64(&take()["package"]), b"three");
    assert_eq!(unb64(&take()["package"]), b"new last");
    s.store_packages(&a, &[], None).ok();
    assert_eq!(unb64(&take()["package"]), b"new last");
}

#[test]
fn a_package_goes_to_one_person_only() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    let packages: Vec<[u8; 1]> = (0..10).map(|i| [i]).collect();
    let refs: Vec<&[u8]> = packages.iter().map(|p| &p[..]).collect();
    s.store_packages(&a, &refs, None).ok();
    let mut taken = common::at_once(10, |_| unb64(&s.take(&b, &a).ok()["package"]));
    taken.sort();
    assert_eq!(taken, packages);
}

/// Otherwise the connection breaks while the phone is still sending, and it never learns that it
/// has to log in again.
#[test]
fn an_early_refusal_arrives_after_a_large_request() {
    let s = Server::start();
    let packages = vec![0; 1_000_000];
    for _ in 0..50 {
        s.raw("PUT", "/packages", "expired", packages.clone())
            .fails(401, "session_invalid");
    }
}

#[test]
fn packages_need_a_login() {
    let s = Server::start();
    let a = s.new_account(N1);
    s.store_packages(&a, &[b"one"], None).ok();
    let (account, device) = (hex(&a.account), hex(&a.device));
    for (method, path) in [
        ("POST", format!("/packages/{account}/take")),
        ("PUT", "/packages".into()),
        ("POST", format!("/queue/{device}")),
        ("GET", "/queue".into()),
        ("DELETE", format!("/queue/{device}")),
        ("POST", "/account/opened".into()),
        ("PUT", "/account/findable".into()),
        ("PUT", "/account/pin".into()),
        ("PUT", "/account/number".into()),
        ("DELETE", "/account".into()),
    ] {
        s.call(method, &path, "", json!({}))
            .fails(401, "session_invalid");
    }
    assert_eq!(s.status(&a)["packages_left"], 1);
}

#[test]
fn only_own_queue_is_visible() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    s.send(&b, &a, b"for a").ok();
    assert!(s.waiting(&b).is_empty());
    let id = s.waiting(&a)[0].0.clone();
    s.call("DELETE", &format!("/queue/{id}"), &s.token(&b), Value::Null)
        .ok();
    assert_eq!(s.waiting(&a).len(), 1);
    for bad in ["x", &id[1..], &"g".repeat(32)] {
        s.call(
            "DELETE",
            &format!("/queue/{bad}"),
            &s.token(&a),
            Value::Null,
        )
        .fails(400, "bad_request");
    }
    s.send(&a, &Phone::new(), b"nobody")
        .fails(404, "unreachable");
}

#[test]
fn expired_packages_are_not_handed_out() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    s.store_packages(&a, &[b"one"], Some(b"last")).ok();
    s.clock.advance(80 * DAY - 1);
    assert_eq!(s.status(&a)["packages_left"], 1);
    s.clock.advance(3601);
    assert_eq!(s.status(&a)["packages_left"], 0);
    s.take(&b, &a).fails(404, "unreachable");
}

#[test]
fn sizes_are_limited() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    let largest = vec![1; 16 * 1024];
    let too_large = vec![1; 16 * 1024 + 1];
    s.store_packages(&a, &[&largest], Some(&largest)).ok();
    s.store_packages(&a, &[&too_large], None)
        .fails(400, "too_large");
    s.store_packages(&a, &[], Some(&too_large))
        .fails(400, "too_large");
    s.store_packages(&a, &[&b"p"[..]; 99], None).ok();
    s.store_packages(&a, &[b"p"], None).fails(409, "too_many");
    assert_eq!(s.status(&a)["packages_left"], 100);
    s.send(&b, &a, &vec![1; 64 * 1024]).ok();
    s.send(&b, &a, &vec![1; 64 * 1024 + 1])
        .fails(400, "too_large");
}
