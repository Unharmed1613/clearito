//! Requests, acceptance and what gets lost in between.

mod common;

use clearito_chat::{ChatError, ContactState, Event, Failure, Task};
use common::{DAY, MINUTE, Make, NOW, Net, Phone, friends, impostor, settle, strangers};

for_all_suites! {
    impostor_does_not_replace_a_contact impostor_does_not_answer_a_request impostor_is_not_shown
    request_waits_for_the_server forged_requests_do_not_pile_up
    held_requests_of_a_blocked_contact_are_dropped a_repeated_request_is_held_once request_of_a_deleted_account_is_dropped
    request_and_accept declined_sender_learns_nothing request_can_be_repeated_after_seven_days
    declined_for_seven_days requests_cross requests_cross_and_one_is_lost lost_accept_is_repeated
    lost_confirm_is_harmless restart_at_every_step text_before_acceptance_is_ignored
    other_account_key_cannot_accept older_card_is_ignored name_change_arrives reserved_name_is_hidden
    deleted_account_is_shown stage_2_database_opens repeated_request_reaches_somebody_who_accepted
    at_most_hundred_requests own_name_stays_here accept_is_repeated_ten_times
    a_task_is_locked_until_it_is_released offline_server_is_asked_again_later
}

/// Both see each other as accepted, in the same chat, and can write in both directions.
#[track_caller]
fn assert_connected(a: &mut Phone, b: &mut Phone) {
    let (id_a, id_b) = (a.account(), b.account());
    assert_eq!(
        (a.state(&id_b), b.state(&id_a)),
        (ContactState::Accepted, ContactState::Accepted)
    );
    let chat = a.chat.chat_with(&id_b).unwrap().unwrap();
    assert_eq!(b.chat.chat_with(&id_a).unwrap(), Some(chat));
    for phone in [&*a, &*b] {
        let sql = "SELECT count(*) FROM chats";
        let n: i64 = phone.db().query_row(sql, [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1, "the other chat is deleted");
    }
    for i in 0..2 {
        let p = a.packet(&chat, &format!("a{i}"));
        b.reads(&p, &format!("a{i}"));
        let p = b.packet(&chat, &format!("b{i}"));
        a.reads(&p, &format!("b{i}"));
    }
}

fn changes(phone: &Phone) -> usize {
    phone
        .events
        .iter()
        .filter(|e| **e == Event::ContactsChanged)
        .count()
}

fn request_and_accept(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    assert_eq!(a.state(&b.account()), ContactState::Requested);
    settle(&mut net, &mut a, &mut b, NOW);
    let seen = b.contact(&a.account(), NOW).unwrap();
    assert_eq!(
        (seen.state, seen.name.as_deref()),
        (ContactState::Incoming, Some("Anna"))
    );
    assert_eq!(a.contact(&b.account(), NOW).unwrap().name, None);
    b.chat.accept(&a.account(), NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    for (me, other, name) in [(&a, &b, "Ben"), (&b, &a, "Anna")] {
        let c = me.contact(&other.account(), NOW).unwrap();
        assert_eq!((c.state, c.name.as_deref()), (ContactState::Accepted, Some(name)));
        assert!(!c.verified && !c.new_phone && !c.gone && !c.may_repeat && !c.reserved_name);
    }
    assert_eq!(net.logins, [a.account()], "only the request needed a login");
    // B learns of the request from the lookup, not from an envelope.
    assert_eq!((changes(&a), changes(&b)), (1, 0));
    assert_connected(&mut a, &mut b);
}

fn own_name_stays_here(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), Some("  Benni "), NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    b.chat.accept(&a.account(), NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    let own_name = |a: &Phone| a.contact(&b.account(), NOW).unwrap().own_name;
    assert_eq!(own_name(&a).as_deref(), Some("Benni"));
    assert_eq!(a.contact(&b.account(), NOW).unwrap().name.as_deref(), Some("Ben"));
    a.chat.rename(&b.account(), None).unwrap();
    assert_eq!(own_name(&a), None);
    a.chat.rename(&b.account(), Some("B")).unwrap();
    assert_eq!(own_name(&a).as_deref(), Some("B"));
    assert!(matches!(
        a.chat.rename(&b.account(), Some(" ")),
        Err(ChatError::Name(_))
    ));
    assert!(matches!(
        a.chat.rename(&[0; 16], None),
        Err(ChatError::UnknownContact)
    ));
    assert!(a.chat.next_task(NOW).unwrap().is_none(), "nobody is told");
    // The address book allows longer names than clearito.
    let long = "x".repeat(60);
    a.chat.request(&[7; 16], Some(&long), NOW).unwrap();
    assert_eq!(a.contact(&[7; 16], NOW).unwrap().own_name.unwrap(), long[..40]);
    assert!(a.chat.request(&a.account(), None, NOW).is_err());
}

fn declined_sender_learns_nothing(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    let before = net.deliveries;
    b.chat.decline(&a.account(), NOW).unwrap();
    assert!(b.chat.next_task(NOW).unwrap().is_none());
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!(net.deliveries, before);
    assert_eq!(a.state(&b.account()), ContactState::Requested);
    assert_eq!(b.contact(&a.account(), NOW), None);
    let db = b.db();
    let count = |sql| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(*) FROM chats"), 0);
    assert_eq!(count("SELECT count(*) FROM contacts WHERE name IS NOT NULL"), 0);
}

fn request_can_be_repeated_after_seven_days(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    a.work(&mut net, NOW);
    assert_eq!(net.lose(&b), 1);
    let may_repeat = |a: &Phone, now| a.contact(&b.account(), now).unwrap().may_repeat;
    assert!(!may_repeat(&a, NOW + 7 * DAY - 1));
    a.chat.request(&b.account(), None, NOW + 7 * DAY - 1).unwrap();
    assert!(
        a.chat.next_task(NOW + 7 * DAY - 1).unwrap().is_none(),
        "too early"
    );
    let later = NOW + 7 * DAY;
    assert!(may_repeat(&a, later));
    a.chat.request(&b.account(), None, later).unwrap();
    assert!(!may_repeat(&a, later));
    settle(&mut net, &mut a, &mut b, later);
    assert_eq!(b.state(&a.account()), ContactState::Incoming);
    b.chat.accept(&a.account(), later).unwrap();
    settle(&mut net, &mut a, &mut b, later);
    assert_connected(&mut a, &mut b);
}

/// Lets a phone forget when it asked, as a modified app could.
fn forget_request_time(phone: &Phone) {
    phone
        .db()
        .execute("UPDATE contacts SET requested_at = 0", [])
        .unwrap();
}

fn declined_for_seven_days(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    b.chat.decline(&a.account(), NOW).unwrap();
    for (now, shown) in [
        (NOW + 60, false),
        (NOW + 7 * DAY - 1, false),
        (NOW + 7 * DAY, true),
    ] {
        forget_request_time(&a);
        a.chat.request(&b.account(), None, now).unwrap();
        settle(&mut net, &mut a, &mut b, now);
        assert_eq!(
            b.contact(&a.account(), now).is_some(),
            shown,
            "after {} s",
            now - NOW
        );
        let chats = b
            .db()
            .query_row("SELECT count(*) FROM chats", [], |r| r.get::<_, i64>(0));
        assert_eq!(chats.unwrap(), i64::from(shown));
    }
}

fn requests_cross(make: Make) {
    // Either side can have the smaller chat id.
    for _ in 0..4 {
        let (mut net, mut a, mut b) = strangers(make);
        a.chat.request(&b.account(), None, NOW).unwrap();
        b.chat.request(&a.account(), None, NOW).unwrap();
        while a.step(&mut net, NOW) || b.step(&mut net, NOW) {}
        assert_eq!((net.waiting(&a), net.waiting(&b)), (1, 1));
        settle(&mut net, &mut a, &mut b, NOW);
        assert_connected(&mut a, &mut b);
        assert_eq!(net.logins.len(), 2);
    }
}

fn requests_cross_and_one_is_lost(make: Make) {
    for round in 0..8 {
        let (mut net, mut a, mut b) = strangers(make);
        a.chat.request(&b.account(), None, NOW).unwrap();
        b.chat.request(&a.account(), None, NOW).unwrap();
        while a.step(&mut net, NOW) || b.step(&mut net, NOW) {}
        assert_eq!(net.lose(if round % 2 == 0 { &a } else { &b }), 1);
        settle(&mut net, &mut a, &mut b, NOW);
        assert_connected(&mut a, &mut b);
    }
}

fn lost_accept_is_repeated(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    b.chat.accept(&a.account(), NOW).unwrap();
    b.work(&mut net, NOW);
    assert_eq!(net.lose(&a), 1);
    settle(&mut net, &mut a, &mut b, NOW + 3 * DAY - 1);
    assert_eq!(a.state(&b.account()), ContactState::Requested);
    settle(&mut net, &mut a, &mut b, NOW + 3 * DAY);
    assert_connected(&mut a, &mut b);
    settle(&mut net, &mut a, &mut b, NOW + 10 * DAY);
    assert!(b.chat.next_task(NOW + 10 * DAY).unwrap().is_none());
}

fn lost_confirm_is_harmless(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    b.chat.accept(&a.account(), NOW).unwrap();
    b.work(&mut net, NOW);
    a.work(&mut net, NOW);
    assert_eq!(net.lose(&b), 1);
    let before = (changes(&a), changes(&b));
    settle(&mut net, &mut a, &mut b, NOW + 3 * DAY);
    assert_eq!((changes(&a), changes(&b)), before, "nothing new to see");
    let sent = net.deliveries;
    settle(&mut net, &mut a, &mut b, NOW + 9 * DAY);
    assert_eq!(net.deliveries, sent, "confirmed now");
    assert_connected(&mut a, &mut b);
}

fn accept_is_repeated_ten_times(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    b.chat.accept(&a.account(), NOW).unwrap();
    let mut lost = 0;
    for day in 0..29 {
        b.work(&mut net, NOW + day * DAY);
        lost += net.lose(&a);
    }
    assert_eq!(lost, 10);
    b.db()
        .execute("UPDATE address SET created = created + ?1", [60 * DAY])
        .unwrap();
    for day in 29..58 {
        b.work(&mut net, NOW + day * DAY);
    }
    assert_eq!(net.lose(&a), 0);
}

/// The app is closed before or after it could report that a task is done.
fn restart_at_every_step(make: Make) {
    for reported in [false, true] {
        let (mut net, mut a, mut b) = strangers(make);
        let mut now = NOW;
        a.chat.request(&b.account(), None, now).unwrap();
        let mut work = |a: &mut Phone, b: &mut Phone| {
            for _ in 0..12 {
                now += 6 * MINUTE;
                for phone in [&mut *a, &mut *b] {
                    net.now = now;
                    for envelope in net.fetch(&phone.device()) {
                        // The envelope is deleted from the server only after a restart, so it comes twice.
                        for _ in 0..2 {
                            if let Ok(events) = phone.chat.receive(&envelope, now) {
                                phone.events.extend(events);
                            }
                            phone.reopen();
                        }
                    }
                    if let Some(task) = phone.chat.next_task(now).unwrap() {
                        let answer = net.request(phone, &task);
                        phone.reopen();
                        // Every task is done twice, and only the second time is reported.
                        if reported || phone.dir.path().join("again").exists() {
                            phone.report(task, answer, now);
                            let _ = std::fs::remove_file(phone.dir.path().join("again"));
                        } else {
                            std::fs::write(phone.dir.path().join("again"), "").unwrap();
                        }
                        phone.reopen();
                    }
                }
            }
        };
        work(&mut a, &mut b);
        b.chat.accept(&a.account(), NOW).unwrap();
        work(&mut a, &mut b);
        assert_eq!((changes(&a), changes(&b)), (1, 0), "reported: {reported}");
        assert_connected(&mut a, &mut b);
    }
}

fn text_before_acceptance_is_ignored(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    let chat = a.chat.chat_with(&b.account()).unwrap().unwrap();
    assert!(matches!(a.chat.send(&chat, "x"), Err(ChatError::NotAccepted)));
    assert!(matches!(b.chat.send(&chat, "x"), Err(ChatError::NotAccepted)));
    // A modified app does not care.
    let key: Vec<u8> = b
        .db()
        .query_row("SELECT delivery_key FROM address", [], |r| r.get(0))
        .unwrap();
    a.db()
        .execute("UPDATE contacts SET state = 'accepted', delivery_key = ?1", [key])
        .unwrap();
    let packet = a.packet(&chat, "buy now");
    assert_eq!(b.receive(&packet).unwrap(), [Event::Ignored]);
    assert!(b.texts(&chat).is_empty());
    assert_eq!(b.state(&a.account()), ContactState::Incoming);
}

fn other_account_key_cannot_accept(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    // Somebody else gets hold of the account id, for example the server.
    let mut mallory = Phone::with_account(make, Some(b.account()), "Ben");
    let mut other_net = Net::default();
    settle(&mut other_net, &mut mallory, &mut a, NOW);
    a.chat.address_missing().unwrap();
    settle(&mut other_net, &mut mallory, &mut a, NOW);
    mallory.chat.request(&a.account(), None, NOW).unwrap();
    mallory.work(&mut other_net, NOW);
    assert_eq!(other_net.lose(&a), 1);
    let key: Vec<u8> = a
        .db()
        .query_row("SELECT delivery_key FROM address", [], |r| r.get(0))
        .unwrap();
    mallory
        .db()
        .execute("UPDATE contacts SET state = 'incoming', delivery_key = ?1", [key])
        .unwrap();
    mallory.chat.accept(&a.account(), NOW).unwrap();
    let before = a.contact(&b.account(), NOW);
    mallory.work(&mut other_net, NOW);
    let envelopes = other_net.fetch(&a.device());
    assert_eq!(envelopes.len(), 1);
    assert_eq!(a.chat.receive(&envelopes[0], NOW).unwrap(), [Event::Ignored]);
    assert_eq!(a.contact(&b.account(), NOW), before);
    b.chat.accept(&a.account(), NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    assert_connected(&mut a, &mut b);
}

fn older_card_is_ignored(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    a.chat.set_name("First").unwrap();
    a.work(&mut net, NOW);
    a.chat.set_name("Second").unwrap();
    a.work(&mut net, NOW);
    let mut envelopes = net.fetch(&b.device());
    assert_eq!(envelopes.len(), 2);
    envelopes.reverse();
    for envelope in &envelopes {
        b.chat.receive(envelope, NOW).unwrap();
    }
    assert_eq!(
        b.contact(&a.account(), NOW).unwrap().name.as_deref(),
        Some("Second")
    );
}

fn name_change_arrives(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    let chat = a.chat.chat_with(&b.account()).unwrap().unwrap();
    let round = a.chat.round(&chat).unwrap();
    a.chat.set_name("Anna").unwrap();
    assert!(a.chat.next_task(NOW).unwrap().is_none(), "nothing changed");
    a.chat.set_name("Anna B.").unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!(
        b.contact(&a.account(), NOW).unwrap().name.as_deref(),
        Some("Anna B.")
    );
    assert_eq!(net.logins.len(), 1);
    assert_eq!(a.chat.round(&chat).unwrap(), round, "only text renews keys");
    settle(&mut net, &mut a, &mut b, NOW + 5 * DAY);
    assert!(a.chat.next_task(NOW + 5 * DAY).unwrap().is_none(), "confirmed");

    // Changed while the answer to the request is still open.
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    a.chat.set_name("Anna C.").unwrap();
    b.chat.accept(&a.account(), NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!(
        b.contact(&a.account(), NOW).unwrap().name.as_deref(),
        Some("Anna C.")
    );
}

fn reserved_name_is_hidden(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    assert!(matches!(
        a.chat.set_name("clearito Support"),
        Err(ChatError::ReservedName)
    ));
    assert_eq!(a.chat.name().unwrap().as_deref(), Some("Anna"));
    a.db()
        .execute("UPDATE account SET name = 'clearito Support'", [])
        .unwrap();
    a.chat.request(&b.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    let seen = b.contact(&a.account(), NOW).unwrap();
    assert_eq!((seen.name, seen.reserved_name), (None, true));
}

fn deleted_account_is_shown(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    net.deleted.insert(b.account());
    a.chat.set_name("New").unwrap();
    let task = a.chat.next_task(NOW).unwrap().unwrap();
    a.report(task, Err(Failure::Deleted), NOW);
    assert!(a.contact(&b.account(), NOW).unwrap().gone);
    a.chat.set_name("Newer").unwrap();
    assert!(a.chat.next_task(NOW + 30).unwrap().is_none());
    a.work(&mut net, NOW + 5 * DAY);
    assert_eq!(net.waiting(&b), 0);
    b.work(&mut net, NOW);

    let (mut net, mut a, b) = strangers(make);
    net.deleted.insert(b.account());
    a.chat.request(&b.account(), None, NOW).unwrap();
    a.work(&mut net, NOW);
    let contact = a.contact(&b.account(), NOW + 8 * DAY).unwrap();
    assert!(contact.gone && !contact.may_repeat);
}

fn stage_2_database_opens(make: Make) {
    let mut phone = Phone::with_account(make, None, "Anna");
    let before = phone.chat.registration().unwrap();
    phone
        .db()
        .execute_batch(
            "DROP TABLE contacts; DROP TABLE tasks; DROP TABLE address; DROP TABLE old_envelope_keys;
             DROP TABLE invitations; DROP TABLE held_requests;",
        )
        .unwrap();
    let sql = "SELECT group_concat(name) FROM (SELECT name FROM sqlite_master WHERE type = 'table'
               AND name NOT LIKE 'openmls%' AND name NOT LIKE 'sqlite%' AND name NOT LIKE 'refinery%' AND name NOT LIKE 'vc!_%' ESCAPE '!' ORDER BY name)";
    let tables: String = phone.db().query_row(sql, [], |r| r.get(0)).unwrap();
    assert_eq!(tables, "account,chats,messages,seen");
    phone.reopen();
    assert_eq!(phone.chat.registration().unwrap(), before);
    assert_eq!(phone.chat.name().unwrap().as_deref(), Some("Anna"));
    assert!(phone.chat.contacts(NOW).unwrap().is_empty());
    assert!(matches!(
        phone.chat.next_task(NOW).unwrap(),
        Some(Task::PublishAddress { .. })
    ));
}

/// B accepted, but A never heard of it and asks again, in a new chat.
fn repeated_request_reaches_somebody_who_accepted(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    b.chat.accept(&a.account(), NOW).unwrap();
    b.work(&mut net, NOW);
    net.lose(&a);
    let later = NOW + 8 * DAY;
    a.chat.request(&b.account(), None, later).unwrap();
    a.work(&mut net, later);
    settle(&mut net, &mut a, &mut b, later);
    settle(&mut net, &mut a, &mut b, later + 3 * DAY);
    assert_connected(&mut a, &mut b);
}

fn at_most_hundred_requests(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    for i in 0..100u8 {
        let sql = "INSERT INTO contacts (account, state, since) VALUES (?1, 'incoming', ?2)";
        b.db().execute(sql, ([i; 16], NOW - 1000 + i64::from(i))).unwrap();
    }
    a.chat.request(&b.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    let contacts = b.chat.contacts(NOW).unwrap();
    assert_eq!(contacts.len(), 100);
    assert_eq!(b.contact(&[0; 16], NOW), None, "the oldest one makes room");
    assert!(b.contact(&[1; 16], NOW).is_some() && b.contact(&a.account(), NOW).is_some());
}

fn a_task_is_locked_until_it_is_released(make: Make) {
    let (_, mut a, b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    assert!(matches!(
        a.chat.next_task(NOW).unwrap(),
        Some(Task::TakePackage { .. })
    ));
    assert!(a.chat.next_task(NOW + 5 * MINUTE - 1).unwrap().is_none());
    assert!(a.chat.next_task(NOW + 5 * MINUTE).unwrap().is_some());
    assert!(a.chat.next_task(NOW + 5 * MINUTE).unwrap().is_none());
    a.chat.release_tasks().unwrap();
    assert!(a.chat.next_task(NOW + 5 * MINUTE).unwrap().is_some());
}

fn offline_server_is_asked_again_later(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    let task = a.chat.next_task(NOW).unwrap().unwrap();
    a.report(task, Err(Failure::TooMany { retry_after: 7200 }), NOW);
    assert!(a.chat.next_task(NOW + 7199).unwrap().is_none());
    let task = a.chat.next_task(NOW + 7200).unwrap().unwrap();
    a.report(task, Err(Failure::Unreachable), NOW + 7200);
    settle(&mut net, &mut a, &mut b, NOW + DAY);
    assert_eq!(b.state(&a.account()), ContactState::Incoming);
}

/// The record of a phone is signed by itself, so anybody can write any account into it.
fn impostor_does_not_replace_a_contact(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    let before = a.contact(&b.account(), NOW);
    let mut mallory = impostor(make, b.account());
    mallory.chat.request(&a.account(), None, NOW).unwrap();
    mallory.work(&mut net, NOW);
    assert_eq!(net.waiting(&a), 1);
    a.work(&mut net, NOW);
    assert_eq!(a.contact(&b.account(), NOW), before);
    assert_eq!(net.waiting(&mallory), 0, "nothing goes to them");
    assert_connected(&mut a, &mut b);
}

fn impostor_does_not_answer_a_request(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    let mut mallory = impostor(make, b.account());
    mallory.chat.request(&a.account(), None, NOW).unwrap();
    mallory.work(&mut net, NOW);
    a.work(&mut net, NOW);
    assert_eq!(a.state(&b.account()), ContactState::Requested);
    assert_eq!(net.waiting(&mallory), 0);
    b.work(&mut net, NOW);
    b.chat.accept(&a.account(), NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    assert_connected(&mut a, &mut b);
}

fn impostor_is_not_shown(make: Make) {
    let (mut net, mut a, b) = strangers(make);
    let mut mallory = impostor(make, b.account());
    mallory.chat.request(&a.account(), None, NOW).unwrap();
    mallory.work(&mut net, NOW);
    a.work(&mut net, NOW);
    assert_eq!(a.contact(&b.account(), NOW), None);
}

fn request_waits_for_the_server(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    a.work(&mut net, NOW);
    let envelope = net.fetch(&b.device()).remove(0);
    b.chat.receive(&envelope, NOW).unwrap();
    assert_eq!(b.contact(&a.account(), NOW), None);
    b.reopen();
    let task = b.chat.next_task(NOW).unwrap().unwrap();
    assert!(matches!(task, Task::FetchAddress { account } if account == a.account()));
    b.report(task, Err(Failure::Unreachable), NOW);
    assert!(b.chat.next_task(NOW).unwrap().is_none(), "not again at once");
    b.work(&mut net, NOW + DAY);
    assert_eq!(b.state(&a.account()), ContactState::Incoming);
    b.chat.accept(&a.account(), NOW + DAY).unwrap();
    settle(&mut net, &mut a, &mut b, NOW + DAY);
    assert_connected(&mut a, &mut b);
}

fn request_of_a_deleted_account_is_dropped(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    a.work(&mut net, NOW);
    net.deleted.insert(a.account());
    b.work(&mut net, NOW);
    assert_eq!(b.contact(&a.account(), NOW), None);
    assert!(b.chat.next_task(NOW + 6 * DAY).unwrap().is_none());
}

fn held(phone: &Phone) -> (i64, i64) {
    let sql = "SELECT (SELECT count(*) FROM held_requests), (SELECT count(*) FROM chats)";
    phone
        .db()
        .query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
}

/// Requests in the name of accounts that do not exist must not use up the lookups of a day.
fn forged_requests_do_not_pile_up(make: Make) {
    let (mut net, mut a, _) = strangers(make);
    for i in 0..101u8 {
        let mut mallory = impostor(make, [i; 16]);
        mallory.chat.request(&a.account(), None, NOW).unwrap();
        mallory.work(&mut net, NOW);
    }
    for envelope in net.fetch(&a.device()) {
        a.chat.receive(&envelope, NOW).unwrap();
    }
    assert_eq!(held(&a), (100, 100), "the oldest one is dropped");
    let mut lookups = 0;
    for hour in 0..72 {
        let now = NOW + hour * 60 * MINUTE;
        while let Some(task) = a.chat.next_task(now).unwrap() {
            lookups += 1;
            a.report(task, Err(Failure::Unreachable), now);
        }
    }
    assert_eq!((lookups, held(&a)), (300, (0, 0)));
}

fn held_requests_of_a_blocked_contact_are_dropped(make: Make) {
    let (mut net, mut a, b) = friends(make);
    let chats = held(&a).1;
    let mut mallory = impostor(make, b.account());
    mallory.chat.request(&a.account(), None, NOW).unwrap();
    mallory.work(&mut net, NOW);
    let envelope = net.fetch(&a.device()).remove(0);
    a.chat.receive(&envelope, NOW).unwrap();
    assert_eq!(held(&a), (1, chats + 1));
    a.chat.block(&b.account(), NOW).unwrap();
    assert_eq!(held(&a), (0, chats));
}

fn a_repeated_request_is_held_once(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    for now in [NOW, NOW + 7 * DAY] {
        a.chat.request(&b.account(), None, now).unwrap();
        a.work(&mut net, now);
        for envelope in net.fetch(&b.device()) {
            b.chat.receive(&envelope, now).unwrap();
        }
        assert_eq!(held(&b), (1, 1));
    }
    b.work(&mut net, NOW + 7 * DAY);
    assert_eq!(held(&b), (0, 1));
    b.chat.accept(&a.account(), NOW + 7 * DAY).unwrap();
    settle(&mut net, &mut a, &mut b, NOW + 7 * DAY);
    assert_connected(&mut a, &mut b);
}
