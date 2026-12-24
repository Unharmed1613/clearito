//! How others reach a device: envelope key, delivery key and the queue without a login.

mod common;

use common::{DAY, N1, N2, N3, Phone, Server, b64, hex, padded, unb64};
use rusqlite::Connection;
use serde_json::{Value, json};

/// The same phone with other keys.
fn changed(phone: &Phone) -> Phone {
    let new = Phone::new();
    Phone {
        envelope_key: new.envelope_key,
        delivery_key: new.delivery_key,
        ..phone.clone()
    }
}

fn address(s: &Server, by: &Phone, of: &Phone) -> common::Reply {
    let path = format!("/address/{}", hex(&of.account));
    s.call("GET", &path, &s.token(by), Value::Null)
}

#[test]
fn delivery_needs_no_login() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    s.deliver(&a, &a.delivery_key, b"hello").ok();
    assert_eq!(s.waiting(&a)[0].1, b"hello");
    let found = address(&s, &b, &a).ok();
    assert_eq!(
        found,
        json!({ "device": hex(&a.device), "record": b64(&a.record), "envelope_key": b64(&a.envelope_key) })
    );
}

#[test]
fn wrong_key_is_refused() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    s.deliver(&a, &b.delivery_key, b"x")
        .fails(403, "delivery_key_invalid");
    for bad in [&[][..], &a.delivery_key[1..], &[0; 33]] {
        s.deliver(&a, bad, b"x").fails(400, "bad_request");
    }
    s.deliver(&Phone::new(), &a.delivery_key, b"x")
        .fails(404, "unreachable");
    assert!(s.waiting(&a).is_empty());
}

#[test]
fn previous_key_lasts_seven_days() {
    let s = Server::start();
    let old = s.new_account(N1);
    let new = changed(&old);
    s.set_address(&new, true).ok();
    s.clock.advance(7 * DAY - 1);
    s.app.clean_up().unwrap();
    s.deliver(&old, &old.delivery_key, b"old").ok();
    s.deliver(&old, &new.delivery_key, b"new").ok();
    s.clock.advance(3601);
    s.deliver(&old, &old.delivery_key, b"x")
        .fails(403, "delivery_key_invalid");
    s.app.clean_up().unwrap();
    s.deliver(&old, &new.delivery_key, b"new").ok();
    let db = Connection::open(s.data("warteschlange.sqlite")).unwrap();
    let sql = "SELECT count(*) FROM addresses WHERE previous_hash IS NOT NULL OR previous_until IS NOT NULL";
    assert_eq!(db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap(), 0);
}

#[test]
fn blocking_ends_the_old_key_at_once() {
    let s = Server::start();
    let first = s.new_account(N1);
    let second = changed(&first);
    s.set_address(&second, true).ok();
    let third = changed(&first);
    s.set_address(&third, false).ok();
    for old in [&first, &second] {
        s.deliver(&first, &old.delivery_key, b"x")
            .fails(403, "delivery_key_invalid");
    }
    s.deliver(&first, &third.delivery_key, b"x").ok();
}

#[test]
fn repeated_upload_keeps_the_previous_key() {
    let s = Server::start();
    let old = s.new_account(N1);
    let new = changed(&old);
    for _ in 0..3 {
        s.set_address(&new, true).ok();
    }
    s.deliver(&old, &old.delivery_key, b"x").ok();
    s.deliver(&old, &new.delivery_key, b"x").ok();
}

#[test]
fn login_or_key_but_not_both() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    let path = format!("/queue/{}", hex(&a.device));
    let (bearer, key) = (format!("Bearer {}", s.token(&b)), b64(&a.delivery_key));
    let (login, key) = (("Authorization", &bearer[..]), ("Delivery-Key", &key[..]));
    let post = |headers: &[(&str, &str)]| s.with_headers("POST", &path, headers, padded(b"x"));
    post(&[login, key]).fails(400, "bad_request");
    post(&[]).fails(400, "bad_request");
    post(&[("Authorization", "Bearer 00")]).fails(401, "session_invalid");
    post(&[login]).ok();
    post(&[key]).ok();
}

#[test]
fn only_envelope_sizes() {
    let s = Server::start();
    let a = s.new_account(N1);
    let path = format!("/queue/{}", hex(&a.device));
    let key = b64(&a.delivery_key);
    let post = |size| s.with_headers("POST", &path, &[("Delivery-Key", &key)], vec![1; size]);
    for size in [4096, 8192, 16384, 32768] {
        post(size).ok();
        post(size - 1).fails(400, "bad_request");
        post(size + 1).fails(400, "bad_request");
    }
    post(0).fails(400, "bad_request");
    post(65536).fails(400, "bad_request");
    assert_eq!(s.waiting(&a).len(), 4);

    let mut large = changed(&a);
    large.envelope_key = vec![1; 8192];
    s.set_address(&large, true).ok();
    large.envelope_key.push(1);
    s.set_address(&large, true).fails(400, "too_large");
}

#[test]
fn thirty_requests_a_day() {
    let s = Server::start();
    let (a, b, c) = (s.new_account(N1), s.new_account(N2), s.new_account(N3));
    s.send(&b, &a, b"first").ok();
    s.clock.advance(3600);
    for _ in 1..30 {
        s.send(&b, &a, b"x").ok();
    }
    let error = s.send(&b, &c, b"x").fails(429, "too_many_requests");
    assert_eq!(error["retry_after"], DAY - 3600);
    s.deliver(&a, &a.delivery_key, b"x").ok();
    s.send(&c, &a, b"x").ok();
    s.clock.advance(DAY - 3600);
    s.send(&b, &a, b"x").ok();
    s.send(&b, &a, b"x").fails(429, "too_many_requests");
}

#[test]
fn lookups_are_limited() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    s.store_packages(&a, &[], Some(b"last")).ok();
    for _ in 0..60 {
        address(&s, &b, &a).ok();
        s.take(&b, &a).ok();
    }
    address(&s, &b, &a).fails(429, "too_many_requests");
    s.take(&b, &a).fails(429, "too_many_requests");
    address(&s, &a, &b).ok();
}

#[test]
fn take_needs_an_address() {
    let s = Server::start();
    let (a, b) = (Phone::new(), s.new_account(N2));
    s.register(&a, &s.ticket(N1), "new", None).ok();
    s.store_packages(&a, &[b"one"], None).ok();
    assert_eq!(s.status(&a)["address_known"], false);
    s.take(&b, &a).fails(404, "unreachable");
    address(&s, &b, &a).fails(404, "unreachable");
    s.deliver(&a, &a.delivery_key, b"x")
        .fails(404, "unreachable");
    s.set_address(&a, true).ok();
    assert_eq!(s.status(&a)["address_known"], true);
    // The refused attempt has not used up the only package.
    assert_eq!(unb64(&s.take(&b, &a).ok()["package"]), b"one");
}

#[test]
fn address_goes_with_the_device() {
    let s = Server::start();
    let (old, friend) = (s.new_account(N1), s.new_account(N2));
    let new = old.successor();
    s.register(&new, &s.ticket(N1), "recover", None).ok();
    address(&s, &friend, &old).fails(404, "unreachable");
    s.deliver(&old, &old.delivery_key, b"x")
        .fails(404, "unreachable");
    s.set_address(&new, true).ok();
    assert_eq!(address(&s, &friend, &old).ok()["device"], hex(&new.device));
    s.call("DELETE", "/account", &s.token(&new), Value::Null)
        .ok();
    address(&s, &friend, &old).fails(410, "deleted");
    address(&s, &friend, &Phone::new()).fails(404, "unreachable");
}

/// The files of a server from stage 2 are taken over.
#[test]
fn migration_keeps_accounts() {
    const ACCOUNTS: &str = "
        CREATE TABLE accounts (
            account BLOB PRIMARY KEY, number_hash BLOB NOT NULL UNIQUE,
            findable INTEGER NOT NULL DEFAULT 0, last_used_month INTEGER NOT NULL, pin_hash TEXT,
            failures_outside INTEGER NOT NULL DEFAULT 0, failures_device INTEGER NOT NULL DEFAULT 0,
            wait_started INTEGER
        ) STRICT, WITHOUT ROWID;
        CREATE TABLE devices (
            device BLOB PRIMARY KEY, account BLOB NOT NULL REFERENCES accounts ON DELETE CASCADE,
            login_key BLOB NOT NULL, record BLOB NOT NULL
        ) STRICT, WITHOUT ROWID;
        CREATE INDEX devices_account ON devices (account);
        CREATE TABLE deleted_accounts (account BLOB PRIMARY KEY, until INTEGER NOT NULL) STRICT, WITHOUT ROWID;
        INSERT INTO accounts SELECT account, number_hash, findable, last_used_month, pin_hash,
            failures_outside, failures_device, wait_started FROM new.accounts;
        INSERT INTO devices SELECT * FROM new.devices;";
    const QUEUE: &str = "
        CREATE TABLE packages (
            position INTEGER PRIMARY KEY, device BLOB NOT NULL, last_resort INTEGER NOT NULL,
            package BLOB NOT NULL, expires INTEGER NOT NULL
        ) STRICT;
        CREATE INDEX packages_device ON packages (device);
        CREATE TABLE queue (
            position INTEGER PRIMARY KEY AUTOINCREMENT, device BLOB NOT NULL, id BLOB NOT NULL UNIQUE,
            packet BLOB NOT NULL, expires INTEGER NOT NULL
        ) STRICT;
        CREATE INDEX queue_device ON queue (device);
        INSERT INTO packages SELECT * FROM new.packages;";
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    s.store_packages(&a, &[b"kept"], None).ok();
    let s = s.restart_after(|data| {
        for (file, schema) in [("konten.sqlite", ACCOUNTS), ("warteschlange.sqlite", QUEUE)] {
            let (path, new) = (data.join(file), data.join("new"));
            let db = Connection::open(&path).unwrap();
            db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
                .unwrap();
            drop(db);
            std::fs::rename(&path, &new).unwrap();
            let db = Connection::open(&path).unwrap();
            db.execute("ATTACH ?1 AS new", [new.to_str().unwrap()])
                .unwrap();
            db.execute_batch(schema).unwrap();
            db.execute_batch("DETACH new; PRAGMA user_version = 1;")
                .unwrap();
            std::fs::remove_file(new).unwrap();
        }
    });
    assert_eq!(s.status(&a)["packages_left"], 1);
    assert_eq!(s.status(&a)["address_known"], false);
    s.set_address(&a, true).ok();
    assert_eq!(unb64(&s.take(&b, &a).ok()["package"]), b"kept");
    assert_eq!(s.existing(N1)["account"], hex(&a.account));
}
