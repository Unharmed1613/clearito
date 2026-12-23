//! What is left in the files of the server.

mod common;

use common::{DAY, N1, N2, N3, PIN, Phone, Server, hex};
use rusqlite::Connection;
use serde_json::{Value, json};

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
