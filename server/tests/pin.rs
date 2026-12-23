mod common;

use common::{DAY, N1, N2, PIN, Phone, Reply, Server, at_once, hex};
use serde_json::{Value, json};

const WRONG: &str = "000000";

fn with_pin(s: &Server, number: &str) -> Phone {
    let phone = s.new_account(number);
    s.set_pin(&phone, None, Some(PIN)).ok();
    phone
}

fn wait(s: &Server, number: &str) -> Reply {
    s.post("/wait", json!({ "ticket": s.ticket(number) }))
}

/// Moves the account of `phone` to `number`, which also stops a takeover.
fn change_number(s: &Server, phone: &Phone, number: &str, pin: Option<&str>) -> Reply {
    let mut body = json!({ "ticket": s.ticket(number), "delete_existing": false });
    if let Some(pin) = pin {
        body["pin"] = pin.into();
    }
    s.call("PUT", "/account/number", &s.token(phone), body)
}

fn lock_from_outside(s: &Server, phone: &Phone, number: &str) {
    for _ in 0..5 {
        s.register(
            &phone.successor(),
            &s.ticket(number),
            "recover",
            Some(WRONG),
        )
        .fails(403, "pin_wrong");
    }
}

#[test]
fn pin_is_needed_to_recover() {
    let s = Server::start();
    let old = with_pin(&s, N1);
    assert_eq!(s.status(&old)["pin"], true);
    let (new, found) = (old.successor(), s.confirm(N1));
    assert_eq!(found["existing"]["pin"], "required");
    let ticket = found["ticket"].as_str().unwrap();
    s.register(&new, ticket, "recover", None)
        .fails(403, "pin_required");
    assert_eq!(
        s.register(&new, ticket, "recover", Some(WRONG))
            .fails(403, "pin_wrong")["left"],
        4
    );
    s.log_in(&old).ok();
    s.register(&new, ticket, "recover", Some(PIN)).ok();
    s.log_in(&old).fails(403, "replaced");
    assert_eq!(s.existing(N1)["pin"], "required", "the PIN stays");
}

#[test]
fn pin_is_needed_to_replace() {
    let s = Server::start();
    let old = with_pin(&s, N1);
    let (new, ticket) = (Phone::new(), s.ticket(N1));
    s.register(&new, &ticket, "replace", None)
        .fails(403, "pin_required");
    s.register(&new, &ticket, "replace", Some(WRONG))
        .fails(403, "pin_wrong");
    s.log_in(&old).ok();
    s.register(&new, &ticket, "replace", Some(PIN)).ok();
    s.log_in(&old).fails(410, "deleted");
    assert_eq!(s.existing(N1)["pin"], "none");
}

#[test]
fn pin_format_is_checked() {
    let s = Server::start();
    let phone = s.new_account(N1);
    for bad in ["12345", "1234567890123", "12345a", "", "١٢٣٤٥٦"] {
        s.set_pin(&phone, None, Some(bad)).fails(400, "pin_format");
    }
    s.set_pin(&phone, None, Some("123456789012")).ok();
    s.set_pin(&phone, None, Some(PIN))
        .fails(403, "pin_required");
    s.set_pin(&phone, Some(WRONG), Some(PIN))
        .fails(403, "pin_wrong");
    s.set_pin(&phone, Some("123456789012"), Some(PIN)).ok();
    s.set_pin(&phone, Some(PIN), None).ok();
    assert_eq!(s.status(&phone)["pin"], false);
}

#[test]
fn locked_after_five() {
    let s = Server::start();
    let old = with_pin(&s, N1);
    let (new, ticket) = (old.successor(), s.ticket(N1));
    for left in (0..5).rev() {
        let error = s
            .register(&new, &ticket, "recover", Some(WRONG))
            .fails(403, "pin_wrong");
        assert_eq!(error["left"], left);
    }
    s.register(&new, &ticket, "recover", Some(PIN))
        .fails(403, "pin_locked");
    assert_eq!(s.existing(N1)["pin"], "locked");
    // Attempts on the phone itself are counted separately.
    assert_eq!(s.status(&old)["pin_locked"], false);
    for _ in 0..5 {
        s.set_pin(&old, Some(WRONG), None).fails(403, "pin_wrong");
    }
    s.set_pin(&old, Some(PIN), None).fails(403, "pin_locked");
    assert_eq!(s.status(&old)["pin_locked"], true);
}

#[test]
fn right_pin_resets_the_counter() {
    let s = Server::start();
    let phone = with_pin(&s, N1);
    for _ in 0..3 {
        for _ in 0..4 {
            s.set_pin(&phone, Some(WRONG), Some(PIN))
                .fails(403, "pin_wrong");
        }
        s.set_pin(&phone, Some(PIN), Some(PIN)).ok();
    }
}

#[test]
fn parallel_guesses_count() {
    let s = Server::start();
    let old = with_pin(&s, N1);
    let (new, ticket) = (old.successor(), s.ticket(N1));
    let replies = at_once(20, |_| s.register(&new, &ticket, "recover", Some(WRONG)));
    let count = |error: &str| replies.iter().filter(|r| r.body["error"] == error).count();
    assert_eq!(
        (count("pin_wrong"), count("pin_locked")),
        (5, 15),
        "{replies:?}"
    );
}

#[test]
fn owner_can_stop_after_attacker_locked_pin() {
    let s = Server::start();
    let owner = with_pin(&s, N1);
    lock_from_outside(&s, &owner, N1);
    let until = wait(&s, N1).ok()["wait_until"].as_i64().unwrap();
    assert_eq!(until, s.clock.now() + 7 * DAY);
    assert_eq!(s.status(&owner)["wait_until"], until);
    change_number(&s, &owner, N1, Some(PIN)).ok();
    assert_eq!(s.status(&owner)["wait_until"], Value::Null);
    assert_eq!(s.existing(N1)["pin"], "required", "counter starts again");
    s.clock.advance(8 * DAY);
    let ticket = s.ticket(N1);
    s.register(&owner.successor(), &ticket, "recover", None)
        .fails(403, "pin_required");
}

#[test]
fn wait_lasts_seven_days() {
    let s = Server::start();
    let old = with_pin(&s, N1);
    s.new_account(N2);
    wait(&s, N2).fails(409, "no_pin");
    s.post("/wait", json!({ "ticket": s.ticket(common::N3) }))
        .fails(409, "no_pin");
    s.post("/wait", json!({ "ticket": "made up" }))
        .fails(403, "ticket_invalid");
    wait(&s, N1).ok();
    s.clock.advance(7 * DAY - 1);
    let (new, ticket) = (old.successor(), s.ticket(N1));
    s.register(&new, &ticket, "recover", None)
        .fails(403, "pin_required");
    s.clock.advance(1);
    assert_eq!(s.existing(N1)["wait_over"], true);
    s.register(&new, &ticket, "recover", None).ok();
    assert_eq!(
        s.existing(N1),
        json!({ "account": hex(&old.account), "pin": "none", "wait_over": false })
    );
}

#[test]
fn second_wait_does_not_extend() {
    let s = Server::start();
    with_pin(&s, N1);
    let first = wait(&s, N1).ok();
    s.clock.advance(3 * DAY);
    assert_eq!(wait(&s, N1).ok(), first);
    s.clock.advance(5 * DAY);
    assert_eq!(wait(&s, N1).ok(), first, "already over, still valid");
}

#[test]
fn expired_wait_lapses() {
    let s = Server::start();
    let old = with_pin(&s, N1);
    let first = wait(&s, N1).ok();
    s.clock.advance(14 * DAY - 1);
    assert_eq!(s.existing(N1)["wait_over"], true);
    s.clock.advance(1);
    let found = s.confirm(N1);
    assert_eq!(
        found["existing"],
        json!({ "account": hex(&old.account), "pin": "required", "wait_over": false })
    );
    let ticket = found["ticket"].as_str().unwrap();
    s.register(&old.successor(), ticket, "recover", None)
        .fails(403, "pin_required");
    assert_ne!(wait(&s, N1).ok(), first);
}

#[test]
fn stopping_needs_the_pin() {
    let s = Server::start();
    let owner = with_pin(&s, N1);
    let until = wait(&s, N1).ok()["wait_until"].clone();
    change_number(&s, &owner, N1, None).fails(403, "pin_required");
    change_number(&s, &owner, N1, Some(WRONG)).fails(403, "pin_wrong");
    assert_eq!(s.status(&owner)["wait_until"], until);
    // Also when it is over: whoever holds the number must not be locked out for ever.
    s.clock.advance(7 * DAY);
    change_number(&s, &owner, N1, None).fails(403, "pin_required");
}

#[test]
fn pin_change_does_not_stop_the_wait() {
    let s = Server::start();
    let owner = with_pin(&s, N1);
    let until = wait(&s, N1).ok()["wait_until"].clone();
    s.set_pin(&owner, Some(PIN), Some("111222")).ok();
    s.set_pin(&owner, Some("111222"), None).ok();
    s.set_pin(&owner, None, Some(PIN)).ok();
    assert_eq!(s.status(&owner)["wait_until"], until);
}

#[test]
fn stop_with_new_number_frees_the_old_one() {
    let s = Server::start();
    let owner = with_pin(&s, N1);
    wait(&s, N1).ok();
    let attacker = s.ticket(N1);
    change_number(&s, &owner, N2, Some(PIN)).ok();
    s.register(&Phone::new(), &attacker, "new", None)
        .fails(403, "ticket_invalid");
    assert_eq!(s.existing(N1), Value::Null);
    let found = s.existing(N2);
    assert_eq!(
        (&found["account"], &found["wait_until"]),
        (&json!(hex(&owner.account)), &Value::Null)
    );
    s.new_account(N1);
}

#[test]
fn number_change_keeps_keys() {
    let s = Server::start();
    let phone = s.new_account(N1);
    s.store_packages(&phone, &[b"p"], None).ok();
    let session = s.token(&phone);
    change_number(&s, &phone, N2, None).ok();
    s.log_in(&phone).ok();
    let status = s.call("GET", "/account", &session, Value::Null).ok();
    assert_eq!(status["packages_left"], 1);
}

#[test]
fn number_in_use_needs_confirmation_and_its_pin() {
    let s = Server::start();
    let (mover, other) = (with_pin(&s, N1), with_pin(&s, N2));
    change_number(&s, &mover, N2, Some(PIN)).fails(409, "number_in_use");
    let ticket = s.ticket(N2);
    let change = |existing_pin: Option<&str>| {
        let mut body = json!({ "ticket": ticket, "pin": PIN, "delete_existing": true });
        if let Some(pin) = existing_pin {
            body["existing_pin"] = pin.into();
        }
        s.call("PUT", "/account/number", &s.token(&mover), body)
    };
    change(None).fails(403, "existing_pin_required");
    assert_eq!(
        change(Some(WRONG)).fails(403, "existing_pin_wrong")["left"],
        4
    );
    s.log_in(&other).ok();
    change(Some(PIN)).ok();
    s.log_in(&other).fails(410, "deleted");
    assert_eq!(s.existing(N2)["account"], hex(&mover.account));
    assert_eq!(s.existing(N1), Value::Null);

    let locked = with_pin(&s, N1);
    lock_from_outside(&s, &locked, N1);
    let body =
        json!({ "ticket": s.ticket(N1), "pin": PIN, "delete_existing": true, "existing_pin": PIN });
    s.call("PUT", "/account/number", &s.token(&mover), body)
        .fails(403, "existing_pin_locked");
}

#[test]
fn forgotten_pin_can_be_removed_after_wait() {
    let s = Server::start();
    let phone = with_pin(&s, N1);
    wait(&s, N1).ok();
    s.set_pin(&phone, None, None).fails(403, "pin_required");
    s.clock.advance(7 * DAY);
    s.set_pin(&phone, None, Some("111222"))
        .fails(403, "pin_required");
    s.set_pin(&phone, None, None).ok();
    let status = s.status(&phone);
    assert_eq!(
        (&status["pin"], &status["wait_until"], &status["wait_over"]),
        (&json!(false), &Value::Null, &json!(false))
    );
    s.set_pin(&phone, None, Some("111222")).ok();
}

#[test]
fn pin_hash_needs_the_secret() {
    let s = Server::start();
    let phone = with_pin(&s, N1);
    let file = s.dir.path().join("secrets");
    let secrets = std::fs::read_to_string(&file).unwrap();
    let changed: String = secrets
        .lines()
        .map(|line| match line.strip_prefix("pin_key=") {
            Some(key) => format!("pin_key={}\n", key.chars().rev().collect::<String>()),
            None => format!("{line}\n"),
        })
        .collect();
    assert_ne!(changed, secrets);
    let s = s.restart();
    s.set_pin(&phone, Some(PIN), Some(PIN)).ok();
    std::fs::write(&file, changed).unwrap();
    let s = s.restart();
    s.set_pin(&phone, Some(PIN), Some(PIN))
        .fails(403, "pin_wrong");
}

/// Calculating the hash takes long enough for the account to move to another phone meanwhile.
#[test]
fn a_replaced_phone_changes_nothing_any_more() {
    for _ in 0..10 {
        let s = Server::start();
        let old = s.new_account(N1);
        let (token, ticket) = (s.token(&old), s.ticket(N1));
        let replies = at_once(2, |i| match i {
            0 => s.call("PUT", "/account/pin", &token, json!({ "new": PIN })),
            _ => {
                std::thread::sleep(std::time::Duration::from_millis(5));
                s.register(&old.successor(), &ticket, "recover", None)
            }
        });
        let worked = replies.iter().filter(|r| r.status == 204).count();
        assert_eq!(worked, 1, "{replies:?}");
    }
}

#[test]
fn what_cannot_be_a_pin_costs_no_attempt() {
    let s = Server::start();
    let phone = with_pin(&s, N1);
    for _ in 0..6 {
        s.set_pin(&phone, Some(""), None).fails(403, "pin_required");
        s.set_pin(&phone, Some("12345"), None)
            .fails(400, "pin_format");
    }
    s.set_pin(&phone, Some(PIN), None).ok();
}
