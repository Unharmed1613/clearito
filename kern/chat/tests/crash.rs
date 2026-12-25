//! The process dies between using a key and saving the state. This covers crashes of the app, not
//! a power failure in the middle of a disk write.

mod common;

use std::path::Path;
use std::process::Command;

use clearito_chat::{ChatEngine, ContactState, Event, Packet};
use common::{KEY, Make, NOW, Phone, connected, strangers};

for_all_suites! { crash_while_receiving crash_while_sending crash_while_joining }

const POINTS: [&str; 4] = [
    "after_mls",
    "after_message_insert",
    "before_commit",
    "after_commit",
];

/// Runs one step on the phone's database in a process that dies at `point`.
fn crash(phone: &mut Phone, make: Make, point: &str, step: &[&Path]) {
    let (path, library) = (phone.path(), make().name());
    // Closes the database, as only one process uses it at a time.
    let other = tempfile::tempdir().unwrap();
    phone.chat = ChatEngine::open(&other.path().join("unused.db"), &KEY, make()).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_crash_helper"))
        .arg(library)
        .arg(&path)
        .args(step)
        .env("CLEARITO_CRASH_AT", point)
        .status()
        .unwrap();
    assert!(!status.success(), "did not crash at {point}");
    assert_eq!(
        status.code(),
        None,
        "ended by an error instead of the crash point {point}"
    );
    phone.chat = ChatEngine::open(&path, &KEY, make()).unwrap();
}

/// Receives a packet again after the crash. The server repeats it, because it was never confirmed.
fn receive_again(phone: &mut Phone, packet: &[u8], point: &str) {
    let events = phone.receive(packet).unwrap();
    let duplicate = events.contains(&Event::Duplicate);
    assert_eq!(duplicate, point == "after_commit", "{point}: {events:?}");
}

fn crash_while_receiving(make: Make) {
    for point in POINTS {
        let (mut a, mut b, id) = connected(make);
        // This packet also carries a renewal.
        let packet = a.packet(&id, "important");
        assert!(Packet::decode(&packet).unwrap().renewal.is_some());
        let file = b.dir.path().join("packet");
        std::fs::write(&file, b.envelope(&packet)).unwrap();
        crash(&mut b, make, point, &["receive".as_ref(), &file]);

        receive_again(&mut b, &packet, point);
        assert_eq!(b.texts(&id), ["hello", "hi", "important"], "{point}");
        let next = a.packet(&id, "next");
        b.reads(&next, "next");
        let back = b.packet(&id, "back");
        a.reads(&back, "back");
        assert_eq!(a.chat.round(&id).unwrap(), b.chat.round(&id).unwrap());
    }
}

fn crash_while_joining(make: Make) {
    for point in POINTS {
        let (mut net, mut a, mut b) = strangers(make);
        a.chat.request(&b.account(), None, NOW).unwrap();
        a.step(&mut net, NOW);
        let packet = a.next_packet().unwrap();
        let file = b.dir.path().join("packet");
        std::fs::write(&file, b.envelope(&packet)).unwrap();
        crash(&mut b, make, point, &["receive".as_ref(), &file]);
        let sql = "SELECT count(*) FROM held_requests";
        let held: i64 = b.db().query_row(sql, [], |r| r.get(0)).unwrap();
        assert_eq!(held == 1, point == "after_commit");

        receive_again(&mut b, &packet, point);
        b.work(&mut net, NOW);
        assert_eq!(b.state(&a.account()), ContactState::Incoming, "{point}");
        b.chat.accept(&a.account(), NOW).unwrap();
        let back = b.next_packet().unwrap();
        a.receive(&back).unwrap();
        assert_eq!(a.state(&b.account()), ContactState::Accepted);
    }
}

fn crash_while_sending(make: Make) {
    for point in POINTS {
        let (mut a, mut b, id) = connected(make);
        let (id_file, out) = (a.dir.path().join("id"), a.dir.path().join("out"));
        std::fs::write(&id_file, id).unwrap();
        crash(&mut a, make, point, &["send".as_ref(), &id_file, &out]);
        // The packet never left the process, so no key can have been used for two messages.
        assert!(!out.exists(), "{point}");
        let stored = a.texts(&id).contains(&"sent while crashing".to_owned());
        assert_eq!(stored, point == "after_commit", "{point}");

        let packet = a.packet(&id, "sent again");
        b.reads(&packet, "sent again");
        let back = b.packet(&id, "back");
        a.reads(&back, "back");
        assert_eq!(a.chat.round(&id).unwrap(), b.chat.round(&id).unwrap());
    }
}
