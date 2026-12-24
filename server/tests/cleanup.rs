mod common;

use clearito_wire::{deletion_time, month_of};
use common::{DAY, N1, N2, Server};
use rusqlite::Connection;
use serde_json::{Value, json};

fn rows(db: &Connection, table: &str) -> i64 {
    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

#[test]
fn unused_account_is_deleted_after_three_full_months() {
    let s = Server::start();
    let (idle, active) = (s.new_account(N1), s.new_account(N2));
    let deletion = deletion_time(month_of(s.clock.now()));
    s.clock.advance(deletion - s.clock.now() - 1);
    s.app.clean_up().unwrap();
    s.log_in(&idle).ok();
    s.call("POST", "/account/opened", &s.token(&active), json!({}))
        .ok();
    s.clock.advance(1);
    s.app.clean_up().unwrap();
    s.log_in(&idle).fails(410, "deleted");
    s.log_in(&active).ok();
    assert_eq!(s.existing(N1), Value::Null);
}

#[test]
fn login_alone_does_not_count_as_use() {
    let s = Server::start();
    let phone = s.new_account(N1);
    let deletion = deletion_time(month_of(s.clock.now()));
    while s.clock.now() < deletion - 10 * DAY {
        s.status(&phone);
        s.clock.advance(10 * DAY);
    }
    s.clock.advance(deletion - s.clock.now());
    s.app.clean_up().unwrap();
    s.log_in(&phone).fails(410, "deleted");
}

#[test]
fn leftovers_of_a_crash_are_removed() {
    let s = Server::start();
    let (gone, stays) = (s.new_account(N1), s.new_account(N2));
    for phone in [&gone, &stays] {
        s.store_packages(phone, &[b"p"], Some(b"last")).ok();
        s.send(&stays, phone, b"waiting").ok();
    }
    // The server died after the first of the two files.
    let accounts = Connection::open(s.data("konten.sqlite")).unwrap();
    accounts
        .execute("DELETE FROM devices WHERE device = ?1", [gone.device])
        .unwrap();
    accounts
        .execute("DELETE FROM accounts WHERE account = ?1", [gone.account])
        .unwrap();
    s.take(&stays, &gone).fails(404, "unreachable");
    s.app.clean_up().unwrap();
    let queue = Connection::open(s.data("warteschlange.sqlite")).unwrap();
    let left = ["packages", "queue", "addresses"].map(|table| rows(&queue, table));
    assert_eq!(left, [2, 1, 1]);
    assert_eq!(s.waiting(&stays).len(), 1);
}

#[test]
fn queue_expires_after_seven_days() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    s.send(&b, &a, b"old").ok();
    s.clock.advance(7 * DAY - 1);
    s.app.clean_up().unwrap();
    assert_eq!(s.waiting(&a).len(), 1);
    // Rounded up to the hour, so that the time of delivery is not stored.
    s.clock.advance(3601);
    assert!(s.waiting(&a).is_empty());
    s.app.clean_up().unwrap();
    let queue = Connection::open(s.data("warteschlange.sqlite")).unwrap();
    assert_eq!(rows(&queue, "queue"), 0);
}

#[test]
fn times_are_rounded_to_the_hour() {
    let s = Server::start();
    s.clock.advance(1234);
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    s.store_packages(&a, &[b"p"], None).ok();
    s.send(&b, &a, b"x").ok();
    let queue = Connection::open(s.data("warteschlange.sqlite")).unwrap();
    for table in ["packages", "queue"] {
        let sql = format!("SELECT expires FROM {table}");
        assert_eq!(
            queue.query_row(&sql, [], |r| r.get::<_, i64>(0)).unwrap() % 3600,
            0,
            "{table}"
        );
    }
}
