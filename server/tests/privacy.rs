//! What is left in the files of the server.

mod common;

use common::{DAY, N1, N2, N3, PIN, Phone, Server, hex};
use hmac::{Hmac, KeyInit, Mac};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::Sha256;

fn count(server: &Server, needle: &[u8]) -> Vec<(String, usize)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(server.dir.path().join("data")).unwrap() {
        let path = entry.unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        let n = bytes.windows(needle.len()).filter(|w| *w == needle).count();
        if n > 0 {
            found.push((path.file_name().unwrap().to_str().unwrap().into(), n));
        }
    }
    found
}

#[test]
fn files_contain_no_number_pin_code_or_deleted_account() {
    let s = Server::start();
    let (friend, phone) = (s.new_account(N3), s.new_account(N1));
    let mut secrets = vec![s.last_code(N1), s.last_code(N3)];
    s.set_pin(&phone, None, Some(PIN)).ok();
    s.store_packages(
        &phone,
        &[b"package one", b"package two"],
        Some(b"package last"),
    )
    .ok();
    s.take(&friend, &phone).ok();
    s.send(&friend, &phone, b"a packet").ok();

    let ticket = s.ticket(N2);
    let token = s.token(&phone);
    let body = json!({ "ticket": ticket, "pin": PIN, "delete_existing": false });
    s.call("PUT", "/account/number", &token, body).ok();
    secrets.extend([s.last_code(N2), ticket, token]);

    let ticket = s.ticket(N2);
    s.post("/wait", json!({ "ticket": ticket })).ok();
    let new = Phone {
        account: phone.account,
        ..Phone::new()
    };
    s.register(&new, &ticket, "recover", Some(PIN)).ok();
    s.set_address(&new, true).ok();
    secrets.extend([s.last_code(N2), ticket]);
    s.app.clean_up().unwrap();
    assert!(count(&s, &phone.device).is_empty(), "replaced device");
    assert!(!count(&s, &new.device).is_empty(), "the search works");

    s.call("DELETE", "/account", &s.token(&new), Value::Null)
        .ok();
    s.app.clean_up().unwrap();

    for number in [N1, N2, N3] {
        let digits = number.replace(' ', "")[3..].to_owned();
        secrets.extend([digits.clone(), format!("{} {}", &digits[..3], &digits[3..])]);
    }
    secrets.push(PIN.into());
    for secret in &secrets {
        assert_eq!(count(&s, secret.as_bytes()), [], "{secret}");
    }
    for deleted in [
        &new.device[..],
        &new.record,
        &phone.envelope_key,
        &new.envelope_key,
        b"a packet",
        b"package two",
        b"package last",
    ] {
        assert_eq!(count(&s, deleted), [], "{deleted:?}");
    }
    assert_eq!(count(&s, hex(&phone.account).as_bytes()), []);
    // Only the list of deleted ids knows the account, and only for a while.
    assert_eq!(count(&s, &phone.account), [("konten.sqlite".to_owned(), 1)]);
    s.clock.advance(14 * DAY);
    s.app.clean_up().unwrap();
    assert_eq!(count(&s, &phone.account), []);
}

/// Neither the sender nor the key that lets somebody deliver ends up in a file.
#[test]
fn sender_is_not_stored() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    let traces = || {
        s.app.clean_up().unwrap();
        [&b.account, &b.device].map(|id| count(&s, id))
    };
    let before = traces();
    assert!(
        before.iter().all(|found| !found.is_empty()),
        "the search works"
    );
    s.send(&b, &a, b"with a login").ok();
    s.deliver(&a, &a.delivery_key, b"without").ok();
    assert_eq!(traces(), before);
    assert_eq!(s.waiting(&a).len(), 2);
    assert_eq!(count(&s, &a.delivery_key), []);
}

/// Neither the numbers somebody looked for nor their checksums, which would be just as telling.
#[test]
fn searched_numbers_are_not_stored() {
    let s = Server::start();
    let (a, b) = (s.new_account(N1), s.new_account(N2));
    let findable = json!({ "findable": true });
    s.call("PUT", "/account/findable", &s.token(&b), findable)
        .ok();
    let secrets = std::fs::read_to_string(s.dir.path().join("secrets")).unwrap();
    let key = secrets.lines().find_map(|l| l.strip_prefix("number_key="));
    let key: Vec<u8> = (0..32)
        .map(|i| u8::from_str_radix(&key.unwrap()[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let checksum = |number: &str| {
        let mut mac = Hmac::<Sha256>::new_from_slice(&key).unwrap();
        mac.update(number.replace(' ', "").as_bytes());
        mac.finalize().into_bytes()
    };
    let known = |number: &str| {
        s.app.clean_up().unwrap();
        count(&s, &checksum(number))
    };
    let before = known(N2);
    assert!(!before.is_empty(), "the search works");

    let numbers = json!({ "numbers": [N2, N3, "0171 3920003"] });
    let found = s
        .call("POST", "/contacts/match", &s.token(&a), numbers)
        .ok();
    assert_eq!(found["matches"][0]["account"], hex(&b.account));
    assert_eq!(known(N2), before);
    assert_eq!(known(N3), []);
    for number in ["1713920002", "1713920003", "171 3920003"] {
        assert_eq!(count(&s, number.as_bytes()), []);
    }
}

/// Whoever adds a column has to think about it here.
#[test]
fn nothing_else_is_stored() {
    let s = Server::start();
    let columns = |file: &str| {
        let db = Connection::open(s.data(file)).unwrap();
        let sql = "SELECT m.name || '.' || c.name FROM sqlite_master m, pragma_table_info(m.name) c
                   WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite_%' ORDER BY 1";
        let mut query = db.prepare(sql).unwrap();
        let names = query.query_map([], |r| r.get::<_, String>(0)).unwrap();
        names.collect::<Result<Vec<_>, _>>().unwrap()
    };
    assert_eq!(
        columns("konten.sqlite"),
        [
            "accounts.account",
            "accounts.failures_device",
            "accounts.failures_outside",
            "accounts.findable",
            "accounts.last_used_month",
            "accounts.matched_month",
            "accounts.matched_numbers",
            "accounts.number_hash",
            "accounts.pin_hash",
            "accounts.wait_started",
            "deleted_accounts.account",
            "deleted_accounts.until",
            "devices.account",
            "devices.device",
            "devices.login_key",
            "devices.record",
        ]
    );
    assert_eq!(
        columns("warteschlange.sqlite"),
        [
            "addresses.delivery_hash",
            "addresses.device",
            "addresses.envelope_key",
            "addresses.previous_hash",
            "addresses.previous_until",
            "packages.device",
            "packages.expires",
            "packages.last_resort",
            "packages.package",
            "packages.position",
            "queue.device",
            "queue.expires",
            "queue.id",
            "queue.packet",
            "queue.position",
        ]
    );
}
