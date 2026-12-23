mod common;

use clearito_server::Settings;
use common::{DAY, MINUTE, N1, N2, Phone, Server};
use serde_json::{Value, json};

fn wrong(code: &str) -> String {
    let next = (code.parse::<u32>().unwrap() + 1) % 1_000_000;
    format!("{next:06}")
}

#[test]
fn answer_does_not_reveal_accounts() {
    let s = Server::start();
    s.new_account(N1);
    let (with, without) = (s.request_code(N1), s.request_code(N2));
    assert_eq!(
        (with.status, &with.body),
        (204, &Value::String(String::new()))
    );
    assert_eq!(with, without);
    let failed = |n| s.check(n, &wrong(&s.last_code(n)));
    assert_eq!(failed(N1), failed(N2));
    assert_ne!(s.existing(N1), Value::Null);
    assert_eq!(s.existing(N2), Value::Null);
}

#[test]
fn code_works_once_correct() {
    let s = Server::start();
    s.request_code(N1).ok();
    let code = s.last_code(N1);
    assert!(
        code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()),
        "{code}"
    );
    // Any spelling of the number is the same number.
    let answer = s.check("0171/3920001", &code).ok();
    assert_eq!(answer["existing"], Value::Null);
    assert!(answer["ticket"].as_str().unwrap().len() >= 32);
    s.check(N1, &code).fails(410, "code_expired");
    s.check(N2, &code).fails(410, "code_expired");
}

#[test]
fn five_wrong_attempts_kill_the_code() {
    let s = Server::start();
    s.request_code(N1).ok();
    let code = s.last_code(N1);
    for left in (0..5).rev() {
        assert_eq!(
            s.check(N1, &wrong(&code)).fails(403, "code_wrong")["left"],
            left
        );
    }
    s.check(N1, &code).fails(410, "code_expired");
}

#[test]
fn code_expires_after_ten_minutes() {
    let s = Server::start();
    s.request_code(N1).ok();
    s.request_code(N2).ok();
    s.clock.advance(10 * MINUTE - 1);
    s.check(N1, &s.last_code(N1)).ok();
    s.clock.advance(1);
    s.check(N2, &s.last_code(N2)).fails(410, "code_expired");
}

#[test]
fn new_code_replaces_old() {
    let s = Server::start();
    s.request_code(N1).ok();
    let old = s.last_code(N1);
    while s.last_code(N1) == old {
        s.request_code(N1).ok();
    }
    s.check(N1, &old).fails(403, "code_wrong");
    s.check(N1, &s.last_code(N1)).ok();
}

#[test]
fn limits_per_number() {
    let s = Server::with(Settings::default());
    for _ in 0..3 {
        s.request_code(N1).ok();
        s.clock.advance(MINUTE);
    }
    let error = s.request_code(N1).fails(429, "too_many_codes");
    assert_eq!(error["retry_after"], 57 * MINUTE);
    s.request_code(N2).ok();
    s.clock.advance(57 * MINUTE);
    s.request_code(N1).ok();
    s.clock.advance(60 * MINUTE);
    s.request_code(N1).ok();
    s.clock.advance(60 * MINUTE);
    // Five within a day. The first one was sent three hours ago.
    let error = s.request_code(N1).fails(429, "too_many_codes");
    assert_eq!(error["retry_after"], DAY - 180 * MINUTE);
    s.clock.advance(DAY - 180 * MINUTE);
    s.request_code(N1).ok();
}

#[test]
fn only_german_mobiles() {
    let s = Server::start();
    for number in ["030 1234567", "+43 664 1234567", "", "hello"] {
        s.request_code(number).fails(400, "number_not_supported");
        s.check(number, "123456").fails(400, "number_not_supported");
    }
    assert!(s.sms.0.lock().unwrap().is_empty());
}

#[test]
fn ticket_expires() {
    let s = Server::start();
    let ticket = s.ticket(N1);
    s.clock.advance(30 * MINUTE - 1);
    let phone = Phone::new();
    s.register(&phone, &ticket, "new", None).ok();
    s.clock.advance(1);
    s.register(&phone, &ticket, "new", None)
        .fails(403, "ticket_invalid");
    s.register(&Phone::new(), "made up", "new", None)
        .fails(403, "ticket_invalid");
}

#[test]
fn malformed_requests_get_the_usual_error() {
    let s = Server::start();
    s.post("/codes", json!({ "nummer": N1 }))
        .fails(400, "bad_request");
    s.raw("POST", "/codes", "", b"{".to_vec())
        .fails(400, "bad_request");
    s.raw("POST", "/codes", "", vec![b' '; 65 * 1024])
        .fails(400, "too_large");
    s.post("/nothing", json!({})).fails(404, "not_found");
    assert!(
        !s.post("/codes", json!({ "number": 1713920001 }))
            .body
            .to_string()
            .contains("3920001")
    );
}
