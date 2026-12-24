//! Which numbers from an address book belong to an account.

mod common;

use common::{DAY, N1, N2, N3, Phone, Reply, Server};
use rusqlite::Connection;
use serde_json::{Value, json};

fn find(s: &Server, by: &Phone, numbers: &[String]) -> Reply {
    s.call(
        "POST",
        "/contacts/match",
        &s.token(by),
        json!({ "numbers": numbers }),
    )
}

fn set_findable(s: &Server, phone: &Phone, findable: bool) {
    let body = json!({ "findable": findable });
    s.call("PUT", "/account/findable", &s.token(phone), body)
        .ok();
}

fn owned(numbers: &[&str]) -> Vec<String> {
    numbers.iter().map(|n| n.to_string()).collect()
}

/// Test numbers, of which `from` is the first.
fn many(from: usize, n: usize) -> Vec<String> {
    (from..from + n).map(|i| format!("+49171{i:07}")).collect()
}

fn matches(numbers: &[(&str, &Phone)]) -> Value {
    let found = numbers.iter();
    let found = found.map(|(n, p)| json!({ "number": n, "account": common::hex(&p.account) }));
    json!({ "matches": found.collect::<Vec<_>>() })
}

#[test]
fn finds_only_findable_accounts() {
    let s = Server::start();
    let (a, b, c) = (s.new_account(N1), s.new_account(N2), s.new_account(N3));
    set_findable(&s, &c, true);
    let numbers = owned(&[N2, N3, "+49 171 3920099"]);
    assert_eq!(find(&s, &a, &numbers).ok(), matches(&[(N3, &c)]));
    set_findable(&s, &b, true);
    set_findable(&s, &c, false);
    assert_eq!(find(&s, &a, &numbers).ok(), matches(&[(N2, &b)]));
    assert_eq!(find(&s, &a, &[]).ok(), matches(&[]));
}

#[test]
fn own_number_is_no_match() {
    let s = Server::start();
    let a = s.new_account(N1);
    set_findable(&s, &a, true);
    assert_eq!(find(&s, &a, &owned(&[N1])).ok(), matches(&[]));
}

#[test]
fn spellings_and_duplicates() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    set_findable(&s, &b, true);
    let numbers = owned(&[
        "0171 3920002",
        "+491713920002",
        "0171 3920002",
        "030 123456",
        "x",
        "",
    ]);
    let found = find(&s, &a, &numbers).ok();
    assert_eq!(
        found,
        matches(&[("0171 3920002", &b), ("+491713920002", &b)])
    );
    // Counted once, so 2999 others are still possible.
    find(&s, &a, &many(4_000_000, 2999)).ok();
    find(&s, &a, &many(5_000_000, 1)).fails(429, "too_many_numbers");
}

#[test]
fn daily_limit() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    set_findable(&s, &b, true);
    find(&s, &a, &many(4_000_000, 3000)).ok();
    let refused = find(&s, &a, &owned(&[N2])).fails(429, "too_many_numbers");
    assert_eq!(refused["retry_after"], DAY);
    s.clock.advance(DAY - 1);
    find(&s, &a, &owned(&[N2])).fails(429, "too_many_numbers");
    s.clock.advance(1);
    assert_eq!(find(&s, &a, &owned(&[N2])).ok(), matches(&[(N2, &b)]));
    // Everybody has a limit of their own.
    find(&s, &b, &many(4_000_000, 3000)).ok();
}

#[test]
fn monthly_limit() {
    // 2027-01-10
    let s = Server::start();
    let a = s.new_account(N1);
    for day in 0..3 {
        find(&s, &a, &many(4_000_000 + day * 3000, 3000)).ok();
        s.clock.advance(DAY);
    }
    let s = s.restart();
    let refused = find(&s, &a, &many(5_000_000, 1001)).fails(429, "too_many_numbers");
    // It is 2027-01-13 12:00.
    assert_eq!(refused["retry_after"], 18 * DAY + DAY / 2);
    // Nothing of a refused list is counted.
    find(&s, &a, &many(5_000_000, 1000)).ok();
    find(&s, &a, &many(6_000_000, 1)).fails(429, "too_many_numbers");
    s.clock.advance(18 * DAY + DAY / 2);
    find(&s, &a, &many(5_000_000, 3000)).ok();
    let db = Connection::open(s.data("konten.sqlite")).unwrap();
    let sql = "SELECT matched_numbers FROM accounts WHERE account = ?1";
    let used: u32 = db.query_row(sql, [a.account], |r| r.get(0)).unwrap();
    assert_eq!(used, 3000);
}

#[test]
fn too_large_list() {
    let s = Server::start();
    let a = s.new_account(N1);
    find(&s, &a, &many(4_000_000, 3001)).fails(400, "too_large");
    // Address books contain long spellings.
    let spelled: Vec<_> = (0..3000)
        .map(|i| format!("+49 (0) 171 / {:03} - {:04}", 400, i))
        .collect();
    find(&s, &a, &spelled).ok();
}

#[test]
fn needs_a_login() {
    let s = Server::start();
    let body = json!({ "numbers": [N1] });
    s.post("/contacts/match", body)
        .fails(401, "session_invalid");
}
