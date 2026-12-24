//! Blocking, new keys and contacts who use another phone.

mod common;

use clearito_chat::{ContactState, Event, Failure, InvitationKind, Opened, Task};
use common::{DAY, Make, NOW, Net, Phone, friends, settle, strangers};

for_all_suites! {
    blocked_contact_cannot_reach_me others_get_the_new_key block_without_network
    unblocked_chat_goes_on unblocked_request_disappears keys_change_after_thirty_days
    forty_days_offline new_phone_loses_the_check new_phone_asks_first scan_after_new_phone_verifies
    accept_survives_a_key_change blocked_before_the_answer_was_sent both_notice_the_new_phone
}

fn delivery_key(phone: &Phone) -> [u8; 32] {
    let sql = "SELECT delivery_key FROM address";
    phone.db().query_row(sql, [], |r| r.get(0)).unwrap()
}

/// The key that `phone` uses for `other`.
fn known_key(phone: &Phone, other: &Phone) -> [u8; 32] {
    let sql = "SELECT delivery_key FROM contacts WHERE account = ?1";
    phone
        .db()
        .query_row(sql, [other.account()], |r| r.get(0))
        .unwrap()
}

fn assert_chat_works(a: &mut Phone, b: &mut Phone, net: &mut Net) {
    let chat = a.chat.chat_with(&b.account()).unwrap().unwrap();
    assert_eq!(b.chat.chat_with(&a.account()).unwrap(), Some(chat));
    for i in 0..2 {
        text(net, a, b, &format!("there {i}")).unwrap();
        text(net, b, a, &format!("back {i}")).unwrap();
    }
}

/// Sends a text through the server.
fn text(net: &mut Net, from: &mut Phone, to: &mut Phone, text: &str) -> Result<Vec<Event>, Failure> {
    let chat = from.chat.chat_with(&to.account()).unwrap().unwrap();
    let sent = from.chat.send(&chat, text).unwrap();
    let task = Task::Deliver {
        id: 0,
        device: sent.device,
        delivery_key: Some(sent.delivery_key),
        envelope: sent.envelope,
    };
    net.request(from, &task)?;
    let envelopes = net.fetch(&to.device());
    let events = to.chat.receive(envelopes.last().unwrap(), net.now).unwrap();
    let arrived = |e: &Event| matches!(e, Event::Message { text: t, .. } if t == text);
    assert!(
        events == [Event::Ignored] || events.iter().any(arrived),
        "{events:?}"
    );
    Ok(events)
}

fn blocked_contact_cannot_reach_me(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    a.chat.block(&b.account(), NOW).unwrap();
    assert_eq!(a.state(&b.account()), ContactState::Blocked);
    a.work(&mut net, NOW);
    assert_eq!(net.waiting(&b), 0, "nobody is told");
    assert_eq!(
        text(&mut net, &mut b, &mut a, "hello?"),
        Err(Failure::DeliveryKeyInvalid)
    );

    b.chat.set_name("Ben 2").unwrap();
    b.work(&mut net, NOW);
    assert_eq!(net.logins.last(), Some(&b.account()), "asks for a new card");
    let envelopes = net.fetch(&a.device());
    assert_eq!(envelopes.len(), 1);
    assert_eq!(a.chat.receive(&envelopes[0], NOW).unwrap(), [Event::Ignored]);
    // At most once a day.
    let logins = net.logins.len();
    for hour in 1..=24 {
        b.work(&mut net, NOW + hour * 3600);
    }
    assert_eq!(net.logins.len(), logins + 1);

    // A new request, as after a reinstallation, is dropped as well.
    let mut again = Phone::with_account(make, Some(b.account()), "Ben");
    again.work(&mut net, NOW);
    net.lose(&a);
    again.chat.request(&a.account(), None, NOW).unwrap();
    again.work(&mut net, NOW);
    let envelopes = net.fetch(&a.device());
    assert_eq!(envelopes.len(), 1);
    assert_eq!(a.chat.receive(&envelopes[0], NOW).unwrap(), [Event::Ignored]);
    assert_eq!(a.state(&b.account()), ContactState::Blocked);
    assert_eq!(a.contact(&b.account(), NOW).unwrap().name.as_deref(), Some("Ben"));
    a.work(&mut net, NOW + DAY);
    assert_eq!((net.waiting(&b), net.waiting(&again)), (0, 0));
}

fn others_get_the_new_key(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    let mut c = Phone::with_account(make, None, "Carl");
    c.chat.request(&a.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut c, NOW);
    a.chat.accept(&c.account(), NOW).unwrap();
    settle(&mut net, &mut a, &mut c, NOW);
    let old = delivery_key(&a);
    a.chat.block(&b.account(), NOW).unwrap();
    assert_ne!(delivery_key(&a), old);
    settle(&mut net, &mut a, &mut c, NOW);
    assert_eq!(known_key(&c, &a), delivery_key(&a));
    assert_eq!(known_key(&b, &a), old);
    assert_eq!(net.logins.len(), 2, "only the two requests");
    assert_chat_works(&mut a, &mut c, &mut net);
    b.work(&mut net, NOW);
    assert_eq!(known_key(&b, &a), old);
}

fn block_without_network(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    a.chat.block(&b.account(), NOW).unwrap();
    // The server still accepts the old key, but the packet is dropped here.
    assert_eq!(
        text(&mut net, &mut b, &mut a, "too late").unwrap(),
        [Event::Ignored]
    );
    let chat = b.chat.chat_with(&a.account()).unwrap().unwrap();
    assert!(a.texts(&chat).is_empty());
    // Another change before the upload does not weaken the first one.
    a.db()
        .execute("UPDATE address SET created = created - ?1", [31 * DAY])
        .unwrap();
    let task = a.chat.next_task(NOW).unwrap().unwrap();
    let Task::PublishAddress { keep_previous, .. } = &task else {
        panic!("the address comes first");
    };
    assert!(!keep_previous);
    let done = net.request(&mut a, &task);
    a.report(task, done, NOW);
    assert_eq!(
        text(&mut net, &mut b, &mut a, "x"),
        Err(Failure::DeliveryKeyInvalid)
    );
}

fn unblocked_chat_goes_on(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    assert_chat_works(&mut a, &mut b, &mut net);
    a.chat.block(&b.account(), NOW).unwrap();
    for i in 0..20 {
        let dropped = text(&mut net, &mut b, &mut a, &i.to_string()).unwrap();
        assert_eq!(dropped, [Event::Ignored]);
    }
    a.work(&mut net, NOW);
    a.chat.unblock(&b.account(), NOW).unwrap();
    assert_eq!(a.state(&b.account()), ContactState::Accepted);
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!(known_key(&b, &a), delivery_key(&a));
    assert_chat_works(&mut b, &mut a, &mut net);
    let chat = a.chat.chat_with(&b.account()).unwrap().unwrap();
    assert_eq!(a.chat.round(&chat).unwrap(), b.chat.round(&chat).unwrap());
}

fn unblocked_request_disappears(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    b.chat.request(&a.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    a.chat.block(&b.account(), NOW).unwrap();
    a.chat.unblock(&b.account(), NOW).unwrap();
    assert!(a.chat.contacts(NOW).unwrap().is_empty());
    let sql = "SELECT count(*) FROM chats";
    assert_eq!(a.db().query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    // They can ask again.
    b.chat.request(&a.account(), None, NOW + 7 * DAY).unwrap();
    settle(&mut net, &mut a, &mut b, NOW + 7 * DAY);
    assert_eq!(a.state(&b.account()), ContactState::Incoming);
}

fn keys_change_after_thirty_days(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    let old = delivery_key(&a);
    a.work(&mut net, NOW + 30 * DAY - 1);
    assert_eq!(delivery_key(&a), old);
    // Sent with the old keys, fetched after the change.
    let chat = b.chat.chat_with(&a.account()).unwrap().unwrap();
    let late = b.chat.send(&chat, "late").unwrap();
    let now = NOW + 30 * DAY;
    a.work(&mut net, now);
    assert_ne!(delivery_key(&a), old);
    let deliver = |sent: &clearito_chat::Outgoing| Task::Deliver {
        id: 0,
        device: sent.device,
        delivery_key: Some(sent.delivery_key),
        envelope: sent.envelope.clone(),
    };
    net.now = now + 7 * DAY - 1;
    assert!(net.request(&mut b, &deliver(&late)).is_ok());
    net.now = now + 7 * DAY;
    assert!(matches!(
        net.request(&mut b, &deliver(&late)),
        Err(Failure::DeliveryKeyInvalid)
    ));
    let waiting = net.fetch(&a.device());
    let events = a.chat.receive(&waiting[0], now + 14 * DAY - 1).unwrap();
    assert!(matches!(&events[..], [Event::Message { text, .. }] if text == "late"));
    let gone = b.chat.send(&chat, "too late").unwrap();
    a.work(&mut net, now + 14 * DAY);
    assert!(a.chat.receive(&gone.envelope, now + 14 * DAY).is_err());
    b.work(&mut net, now);
    assert_eq!(known_key(&b, &a), delivery_key(&a));
    assert_eq!(net.logins.len(), 1);
}

fn forty_days_offline(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    for day in 1..=40 {
        a.work(&mut net, NOW + day * DAY);
        net.lose(&b);
    }
    assert_ne!(known_key(&b, &a), delivery_key(&a));
    let logins = net.logins.len();
    let now = NOW + 40 * DAY;
    settle(&mut net, &mut b, &mut a, now);
    assert_eq!(known_key(&b, &a), delivery_key(&a));
    assert_eq!(known_key(&a, &b), delivery_key(&b));
    assert_eq!(net.logins.len(), logins + 1);
    assert_chat_works(&mut b, &mut a, &mut net);
    settle(&mut net, &mut b, &mut a, now + 4 * DAY);
    assert_eq!(net.logins.len(), logins + 1);
}

/// B has a new phone with the same account, A is checked and does not know yet.
fn moved(make: Make) -> (Net, Phone, Phone) {
    let (mut net, mut a, mut b) = friends(make);
    let code = b.chat.invite(InvitationKind::Code, NOW).unwrap();
    a.chat.open_invitation(&code, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    assert!(a.contact(&b.account(), NOW).unwrap().verified);
    assert_chat_works(&mut a, &mut b, &mut net);
    let mut new = Phone::with_account(make, Some(b.account()), "Ben");
    new.work(&mut net, NOW);
    (net, a, new)
}

fn new_phone_loses_the_check(make: Make) {
    let (mut net, mut a, mut new) = moved(make);
    let old_chat = a.chat.chat_with(&new.account()).unwrap().unwrap();
    let history = a.texts(&old_chat);
    assert!(!history.is_empty());
    a.chat.set_name("Anna 2").unwrap();
    a.work(&mut net, NOW);
    let contact = a.contact(&new.account(), NOW).unwrap();
    assert_eq!(contact.state, ContactState::Accepted);
    assert!(contact.new_phone && !contact.verified);
    assert!(a.chat.send(&old_chat, "x").is_err(), "nobody could read it");
    new.work(&mut net, NOW);
    assert_eq!(new.state(&a.account()), ContactState::Incoming);
    new.chat.accept(&a.account(), NOW).unwrap();
    settle(&mut net, &mut a, &mut new, NOW);
    assert!(
        a.contact(&new.account(), NOW).unwrap().new_phone,
        "until it is checked"
    );
    assert_eq!(a.texts(&old_chat), history);
    assert_chat_works(&mut a, &mut new, &mut net);
}

fn new_phone_asks_first(make: Make) {
    let (mut net, mut a, mut new) = moved(make);
    let old_chat = a.chat.chat_with(&new.account()).unwrap().unwrap();
    let history = a.texts(&old_chat);
    new.chat.request(&a.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut new, NOW);
    let contact = a.contact(&new.account(), NOW).unwrap();
    assert_eq!(contact.state, ContactState::Accepted);
    assert!(contact.new_phone && !contact.verified);
    assert_eq!(new.state(&a.account()), ContactState::Accepted);
    assert_eq!(a.texts(&old_chat), history);
    assert_chat_works(&mut a, &mut new, &mut net);
}

fn scan_after_new_phone_verifies(make: Make) {
    // A scans before noticing the new phone, while the request is open, or afterwards.
    for noticed in 0..3 {
        let (mut net, mut a, mut new) = moved(make);
        if noticed > 0 {
            a.chat.set_name("Anna 2").unwrap();
            a.work(&mut net, NOW);
        }
        if noticed == 2 {
            new.work(&mut net, NOW);
            new.chat.accept(&a.account(), NOW).unwrap();
            settle(&mut net, &mut a, &mut new, NOW);
        }
        let code = new.chat.invite(InvitationKind::Code, NOW).unwrap();
        let opened = a.chat.open_invitation(&code, NOW).unwrap();
        let expected = if noticed == 0 {
            Opened::Requested
        } else {
            Opened::Verified
        };
        assert_eq!(opened, expected, "{noticed}");
        settle(&mut net, &mut a, &mut new, NOW);
        for (me, other) in [(&a, &new), (&new, &a)] {
            let contact = me.contact(&other.account(), NOW).unwrap();
            assert_eq!(contact.state, ContactState::Accepted, "{noticed}");
            assert!(contact.verified && !contact.new_phone && !contact.key_mismatch);
        }
        assert_chat_works(&mut a, &mut new, &mut net);
    }
}

/// Both sides start a new chat at the same time.
fn both_notice_the_new_phone(make: Make) {
    for _ in 0..4 {
        let (mut net, mut a, mut new) = moved(make);
        a.chat.set_name("Anna 2").unwrap();
        new.chat.request(&a.account(), None, NOW).unwrap();
        while a.step(&mut net, NOW) || new.step(&mut net, NOW) {}
        assert_eq!((net.waiting(&a), net.waiting(&new)), (1, 1));
        settle(&mut net, &mut a, &mut new, NOW);
        assert!(a.contact(&new.account(), NOW).unwrap().new_phone);
        assert_chat_works(&mut a, &mut new, &mut net);
    }
}

/// The key in the request is no longer valid when the other side accepts.
fn accept_survives_a_key_change(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    let mut c = Phone::with_account(make, None, "Carl");
    c.work(&mut net, NOW);
    a.chat.request(&c.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut c, NOW);
    a.chat.block(&b.account(), NOW).unwrap();
    a.work(&mut net, NOW);
    c.chat.accept(&a.account(), NOW).unwrap();
    settle(&mut net, &mut a, &mut c, NOW);
    assert_eq!(a.state(&c.account()), ContactState::Accepted);
    assert_eq!(known_key(&c, &a), delivery_key(&a));
    assert_chat_works(&mut a, &mut c, &mut net);
    b.work(&mut net, NOW);
}

fn blocked_before_the_answer_was_sent(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    b.chat.request(&a.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    a.chat.accept(&b.account(), NOW).unwrap();
    a.chat.block(&b.account(), NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!(b.state(&a.account()), ContactState::Requested);
    a.chat.unblock(&b.account(), NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!(b.state(&a.account()), ContactState::Accepted);
    assert_chat_works(&mut a, &mut b, &mut net);
}
