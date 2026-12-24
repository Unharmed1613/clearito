mod common;

use common::{DAY, MINUTE, N1, Phone, Server, at_once, b64, hex};
use serde_json::{Value, json};

#[test]
fn register_and_log_in() {
    let s = Server::start();
    let phone = s.new_account(N1);
    let answer = s.log_in(&phone).ok();
    // The phone compares this with its own clock, so it is the real time, not that of the test.
    let real = clearito_server::Clock::real();
    assert!(
        (real - answer["time"].as_i64().unwrap()).abs() < 10,
        "{answer}"
    );
    let status = json!({ "findable": false, "pin": false, "pin_locked": false, "wait_over": false, "packages_left": 0,
                         "address_known": true });
    assert_eq!(s.status(&phone), status);
    s.call(
        "PUT",
        "/account/findable",
        &s.token(&phone),
        json!({ "findable": true }),
    )
    .ok();
    assert_eq!(s.status(&phone)["findable"], true);
    s.call("POST", "/account/opened", &s.token(&phone), json!({}))
        .ok();
    for token in ["", "00", &"0".repeat(64)] {
        s.call("GET", "/account", token, Value::Null)
            .fails(401, "session_invalid");
    }
}

#[test]
fn one_account_per_number() {
    let s = Server::start();
    let phone = s.new_account(N1);
    let found = s.confirm(N1);
    assert_eq!(
        found["existing"],
        json!({ "account": hex(&phone.account), "pin": "none", "wait_over": false })
    );
    let ticket = found["ticket"].as_str().unwrap();
    s.register(&Phone::new(), ticket, "new", None)
        .fails(409, "mode_mismatch");
    // Recovering needs the known id, starting over needs another one.
    s.register(&Phone::new(), ticket, "recover", None)
        .fails(409, "mode_mismatch");
    s.register(&phone.successor(), ticket, "replace", None)
        .fails(409, "mode_mismatch");
    let unused = s.ticket(common::N2);
    s.register(&Phone::new(), &unused, "recover", None)
        .fails(409, "mode_mismatch");
    s.register(&Phone::new(), &unused, "replace", None)
        .fails(409, "mode_mismatch");
    // The id of somebody else's account.
    s.register(&phone.successor(), &unused, "new", None)
        .fails(409, "mode_mismatch");
    s.log_in(&phone).ok();
}

#[test]
fn repeated_registration_is_harmless() {
    let s = Server::start();
    let mut phone = Phone::new();
    for mode in ["new", "recover", "replace"] {
        phone = if mode == "recover" {
            phone.successor()
        } else {
            Phone::new()
        };
        let ticket = s.ticket(N1);
        for _ in 0..3 {
            s.register(&phone, &ticket, mode, None).ok();
        }
        s.log_in(&phone).ok();
    }
}

#[test]
fn recover_replaces_the_device() {
    let s = Server::start();
    let (old, friend) = (s.new_account(N1), s.new_account(common::N2));
    s.call(
        "PUT",
        "/account/findable",
        &s.token(&old),
        json!({ "findable": true }),
    )
    .ok();
    s.store_packages(&old, &[b"p"], Some(b"last")).ok();
    s.send(&friend, &old, b"waiting").ok();
    let old_session = s.token(&old);

    let new = old.successor();
    s.register(&new, &s.ticket(N1), "recover", None).ok();
    s.log_in(&old).fails(403, "replaced");
    s.call("GET", "/queue", &old_session, Value::Null)
        .fails(401, "session_invalid");
    let status = s.status(&new);
    assert_eq!(
        (&status["findable"], &status["packages_left"]),
        (&json!(true), &json!(0))
    );
    assert!(s.waiting(&new).is_empty());
    s.take(&friend, &new).fails(404, "unreachable");
    assert!(!s.send(&friend, &old, b"too late").body["error"].is_null());
}

#[test]
fn replace_creates_a_fresh_account() {
    let s = Server::start();
    let old = s.new_account(N1);
    s.call(
        "PUT",
        "/account/findable",
        &s.token(&old),
        json!({ "findable": true }),
    )
    .ok();
    let new = Phone::new();
    s.register(&new, &s.ticket(N1), "replace", None).ok();
    s.log_in(&old).fails(410, "deleted");
    assert_eq!(s.status(&new)["findable"], false);
    assert_eq!(s.existing(N1)["account"], hex(&new.account));
    s.take(&new, &old).fails(410, "deleted");
}

#[test]
fn other_tickets_lapse() {
    let s = Server::start();
    let (first, second) = (s.ticket(N1), s.ticket(N1));
    s.register(&Phone::new(), &first, "new", None).ok();
    s.register(&Phone::new(), &second, "replace", None)
        .fails(403, "ticket_invalid");
}

#[test]
fn nonce_works_once() {
    let s = Server::start();
    let phone = s.new_account(N1);
    let nonce = || {
        s.post("/challenge", json!({})).ok()["nonce"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let used = nonce();
    s.log_in_with(&phone, &used).ok();
    s.log_in_with(&phone, &used).fails(403, "signature_wrong");
    s.log_in_with(&phone, &b64(&[7; 32]))
        .fails(403, "signature_wrong");
    let late = nonce();
    s.clock.advance(2 * MINUTE);
    s.log_in_with(&phone, &late).fails(403, "signature_wrong");
}

#[test]
fn signature_of_other_key_is_rejected() {
    let s = Server::start();
    let phone = s.new_account(N1);
    let mut thief = phone.clone();
    thief.key = Phone::new().key;
    s.log_in(&thief).fails(403, "signature_wrong");
    s.log_in(&Phone::new()).fails(404, "unknown");
    // Another device of this account that the server does not know.
    s.log_in(&phone.successor()).fails(403, "replaced");
    let mut mixed = Phone::new();
    mixed.device = phone.device;
    mixed.key = phone.key.clone();
    s.log_in(&mixed).fails(404, "unknown");
}

#[test]
fn session_expires() {
    let s = Server::start();
    let token = s.token(&s.new_account(N1));
    s.clock.advance(60 * MINUTE - 1);
    s.call("GET", "/account", &token, Value::Null).ok();
    s.clock.advance(1);
    s.call("GET", "/account", &token, Value::Null)
        .fails(401, "session_invalid");
}

#[test]
fn delete_removes_everything() {
    let s = Server::start();
    let (phone, friend) = (s.new_account(N1), s.new_account(common::N2));
    s.store_packages(&phone, &[b"p"], Some(b"last")).ok();
    s.send(&friend, &phone, b"waiting").ok();
    let token = s.token(&phone);
    s.call("DELETE", "/account", &token, Value::Null).ok();
    s.call("DELETE", "/account", &token, Value::Null)
        .fails(401, "session_invalid");
    s.log_in(&phone).fails(410, "deleted");
    s.take(&friend, &phone).fails(410, "deleted");
    assert_eq!(s.existing(N1), Value::Null);
    s.new_account(N1);
    let queue = rusqlite::Connection::open(s.data("warteschlange.sqlite")).unwrap();
    for table in ["packages", "queue", "addresses"] {
        let count = format!("SELECT count(*) FROM {table} WHERE device = ?1");
        assert_eq!(
            queue
                .query_row(&count, [phone.device], |r| r.get::<_, i64>(0))
                .unwrap(),
            0,
            "{table}"
        );
    }
}

#[test]
fn deleted_id_stays_dead() {
    let s = Server::start();
    let phone = s.new_account(N1);
    s.call("DELETE", "/account", &s.token(&phone), Value::Null)
        .ok();
    s.register(&phone, &s.ticket(N1), "new", None)
        .fails(409, "mode_mismatch");
    s.clock.advance(14 * DAY - 1);
    s.app.clean_up().unwrap();
    s.log_in(&phone).fails(410, "deleted");
    s.clock.advance(1);
    s.app.clean_up().unwrap();
    s.log_in(&phone).fails(404, "unknown");
}

#[test]
fn two_registrations_at_once() {
    let s = Server::start();
    let tickets: Vec<_> = (0..10).map(|_| s.ticket(N1)).collect();
    let phones: Vec<_> = (0..10).map(|_| Phone::new()).collect();
    let replies = at_once(10, |i| s.register(&phones[i], &tickets[i], "new", None));
    let winners: Vec<_> = (0..10).filter(|i| replies[*i].status == 204).collect();
    assert_eq!(winners.len(), 1, "{replies:?}");
    assert_eq!(s.existing(N1)["account"], hex(&phones[winners[0]].account));
}

#[test]
fn accounts_survive_a_restart() {
    let s = Server::start();
    let phone = s.new_account(N1);
    let token = s.token(&phone);
    let s = s.restart();
    s.call("GET", "/account", &token, Value::Null)
        .fails(401, "session_invalid");
    s.log_in(&phone).ok();
    assert_eq!(s.existing(N1)["account"], hex(&phone.account));
}

#[test]
fn unusable_keys_are_rejected() {
    let s = Server::start();
    let mut phone = Phone::new();
    phone.record = vec![0; 17 * 1024];
    s.register(&phone, &s.ticket(N1), "new", None)
        .fails(400, "too_large");
    let used = s.new_account(N1);
    let mut same_device = Phone::new();
    same_device.device = used.device;
    s.register(&same_device, &s.ticket(common::N2), "new", None)
        .fails(400, "bad_request");
}
