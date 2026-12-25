//! QR codes and links: who counts as checked, and what a swapped key leads to.

mod common;

use clearito_chat::{ChatError, ContactState, InvitationKind, Opened};
use common::{DAY, MINUTE, Make, NOW, Net, Phone, friends, impostor, settle, strangers};

for_all_suites! {
    impostor_with_a_code_is_not_checked scan_before_the_answer_arrives
    answer_does_not_hide_a_wrong_key request_does_not_hide_a_wrong_key
    request_of_a_scanned_new_phone request_does_not_hide_the_warning_about_a_contact
    code_verifies_both_sides link_works_once expired_link_becomes_a_request
    code_is_accepted_for_one_hour withdrawn_link_becomes_a_request own_code wrong_key_sends_nothing
    verify_existing_contact wrong_secret_verifies_nobody scan_answers_open_request
    both_scan_each_other at_most_twenty_links wrong_key_of_a_contact_is_noticed
    scan_while_the_request_is_open blocked_contact_stays_blocked
}

/// State and whether the contact is checked.
fn seen(me: &Phone, other: &Phone) -> Option<(ContactState, bool)> {
    me.contact(&other.account(), NOW).map(|c| (c.state, c.verified))
}

const CHECKED: Option<(ContactState, bool)> = Some((ContactState::Accepted, true));

fn scan(of: &mut Phone, by: &mut Phone, kind: InvitationKind, now: i64) -> Opened {
    let invitation = of.chat.invite(kind, now).unwrap();
    by.chat.open_invitation(&invitation, now).unwrap()
}

fn assert_chat_works(a: &mut Phone, b: &mut Phone) {
    let chat = a.chat.chat_with(&b.account()).unwrap().unwrap();
    assert_eq!(b.chat.chat_with(&a.account()).unwrap(), Some(chat));
    let p = a.packet(&chat, "there");
    b.reads(&p, "there");
    let p = b.packet(&chat, "back");
    a.reads(&p, "back");
}

fn code_verifies_both_sides(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    assert_eq!(scan(&mut a, &mut b, InvitationKind::Code, NOW), Opened::Requested);
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!((seen(&a, &b), seen(&b, &a)), (CHECKED, CHECKED));
    assert_eq!(net.logins, [b.account()]);
    assert_chat_works(&mut a, &mut b);
    assert_eq!(
        scan(&mut a, &mut b, InvitationKind::Code, NOW),
        Opened::AlreadyVerified
    );
}

fn link_works_once(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    let mut c = Phone::with_account(make, None, "Carl");
    let link = a.chat.invite(InvitationKind::Link, NOW).unwrap();
    assert_eq!(a.chat.open_links(NOW).unwrap().len(), 1);
    assert!(a.chat.invitation_is_open(&link.secret, NOW).unwrap());
    for phone in [&mut b, &mut c] {
        phone.chat.open_invitation(&link, NOW).unwrap();
        settle(&mut net, &mut a, phone, NOW);
    }
    assert_eq!(seen(&a, &b), CHECKED);
    assert_eq!(seen(&a, &c), Some((ContactState::Incoming, false)));
    assert!(a.chat.open_links(NOW).unwrap().is_empty());
    assert!(!a.chat.invitation_is_open(&link.secret, NOW).unwrap());
}

fn expired_link_becomes_a_request(make: Make) {
    for (age, state) in [
        (7 * DAY - 1, ContactState::Accepted),
        (7 * DAY, ContactState::Incoming),
    ] {
        let (mut net, mut a, mut b) = strangers(make);
        let link = a.chat.invite(InvitationKind::Link, NOW).unwrap();
        assert_eq!(a.chat.open_links(NOW).unwrap()[0].expires, NOW + 7 * DAY);
        b.chat.open_invitation(&link, NOW + age).unwrap();
        settle(&mut net, &mut a, &mut b, NOW + age);
        assert_eq!(seen(&a, &b), Some((state, state == ContactState::Accepted)));
    }
}

fn code_is_accepted_for_one_hour(make: Make) {
    for (age, state) in [
        (60 * MINUTE - 1, ContactState::Accepted),
        (60 * MINUTE, ContactState::Incoming),
    ] {
        let (mut net, mut a, mut b) = strangers(make);
        let code = a.chat.invite(InvitationKind::Code, NOW).unwrap();
        assert!(a.chat.open_links(NOW).unwrap().is_empty(), "a code is not a link");
        b.chat.open_invitation(&code, NOW).unwrap();
        settle(&mut net, &mut a, &mut b, NOW + age);
        assert_eq!(seen(&a, &b), Some((state, state == ContactState::Accepted)));
    }
}

fn withdrawn_link_becomes_a_request(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    let link = a.chat.invite(InvitationKind::Link, NOW).unwrap();
    let id = a.chat.open_links(NOW).unwrap()[0].id;
    a.chat.withdraw(id).unwrap();
    b.chat.open_invitation(&link, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!(seen(&a, &b), Some((ContactState::Incoming, false)));
    a.chat.accept(&b.account(), NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    // B has seen A's real key, A has not seen B's.
    assert_eq!(seen(&a, &b), Some((ContactState::Accepted, false)));
    assert_eq!(seen(&b, &a), CHECKED);
}

fn own_code(make: Make) {
    let mut a = Phone::with_account(make, None, "Anna");
    let code = a.chat.invite(InvitationKind::Code, NOW).unwrap();
    assert_eq!(a.chat.open_invitation(&code, NOW).unwrap(), Opened::OwnAccount);
    assert!(a.chat.contacts(NOW).unwrap().is_empty());
}

fn wrong_key_sends_nothing(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    let code = a.chat.invite(InvitationKind::Code, NOW).unwrap();
    // The server hands out keys of its own for A's account, which fit together perfectly.
    let mut fake = Phone::with_account(make, Some(a.account()), "Anna");
    let mut real_net = std::mem::take(&mut net);
    settle(&mut net, &mut fake, &mut b, NOW);
    b.chat.address_missing().unwrap();
    b.chat.open_invitation(&code, NOW).unwrap();
    b.work(&mut net, NOW);
    let contact = b.contact(&a.account(), NOW).unwrap();
    assert!(contact.key_mismatch && !contact.verified);
    assert_eq!(contact.state, ContactState::Requested);
    assert_eq!((net.waiting(&fake), net.deliveries), (0, 0));
    assert_eq!(b.chat.chat_with(&a.account()).unwrap(), None);
    b.work(&mut net, NOW + 2 * DAY);
    assert_eq!(net.deliveries, 0);
    // Asking again checks again.
    b.chat.request(&a.account(), None, NOW).unwrap();
    b.work(&mut net, NOW);
    assert!(b.contact(&a.account(), NOW).unwrap().key_mismatch);
    b.chat.request(&a.account(), None, NOW).unwrap();
    settle(&mut real_net, &mut a, &mut b, NOW);
    assert_eq!((seen(&a, &b), seen(&b, &a)), (CHECKED, CHECKED));
    assert!(!b.contact(&a.account(), NOW).unwrap().key_mismatch);
}

fn verify_existing_contact(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    let deliveries = net.deliveries;
    assert_eq!(scan(&mut a, &mut b, InvitationKind::Code, NOW), Opened::Verified);
    assert_eq!((seen(&a, &b).unwrap().1, seen(&b, &a).unwrap().1), (false, true));
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!((seen(&a, &b), seen(&b, &a)), (CHECKED, CHECKED));
    assert_eq!(net.deliveries, deliveries + 2);
    assert_eq!(net.logins.len(), 1);
    assert!(b.chat.next_task(NOW + 4 * DAY).unwrap().is_none(), "confirmed");
}

fn wrong_secret_verifies_nobody(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    let mut code = a.chat.invite(InvitationKind::Code, NOW).unwrap();
    code.secret[0] ^= 1;
    b.chat.open_invitation(&code, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    assert!(!seen(&a, &b).unwrap().1);
    assert!(
        b.chat.next_task(NOW + 4 * DAY).unwrap().is_none(),
        "confirmed anyway"
    );

    let (mut net, mut a, mut b) = strangers(make);
    let mut code = a.chat.invite(InvitationKind::Code, NOW).unwrap();
    code.secret[0] ^= 1;
    b.chat.open_invitation(&code, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!(seen(&a, &b), Some((ContactState::Incoming, false)));
}

fn scan_answers_open_request(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!(scan(&mut a, &mut b, InvitationKind::Code, NOW), Opened::Verified);
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!((seen(&a, &b), seen(&b, &a)), (CHECKED, CHECKED));
    assert_chat_works(&mut a, &mut b);
}

fn scan_while_the_request_is_open(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    b.chat.request(&a.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!(scan(&mut a, &mut b, InvitationKind::Code, NOW), Opened::Requested);
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!((seen(&a, &b), seen(&b, &a)), (CHECKED, CHECKED));
    assert_chat_works(&mut a, &mut b);
}

fn both_scan_each_other(make: Make) {
    for _ in 0..4 {
        let (mut net, mut a, mut b) = strangers(make);
        scan(&mut a, &mut b, InvitationKind::Code, NOW);
        scan(&mut b, &mut a, InvitationKind::Code, NOW);
        while a.step(&mut net, NOW) || b.step(&mut net, NOW) {}
        settle(&mut net, &mut a, &mut b, NOW);
        assert_eq!((seen(&a, &b), seen(&b, &a)), (CHECKED, CHECKED));
        assert_chat_works(&mut a, &mut b);
    }
}

fn at_most_twenty_links(make: Make) {
    let mut a = Phone::with_account(make, None, "Anna");
    for _ in 0..20 {
        a.chat.invite(InvitationKind::Link, NOW).unwrap();
    }
    let refused = a.chat.invite(InvitationKind::Link, NOW);
    assert!(matches!(refused, Err(ChatError::TooManyLinks)));
    a.chat.invite(InvitationKind::Code, NOW).unwrap();
    assert_eq!(a.chat.open_links(NOW).unwrap().len(), 20);
    a.chat.invite(InvitationKind::Link, NOW + 7 * DAY).unwrap();
    let count = |table| {
        let sql = format!("SELECT count(*) FROM {table}");
        a.db().query_row(&sql, [], |r| r.get::<_, i64>(0)).unwrap()
    };
    assert_eq!(count("invitations"), 1, "expired ones are deleted");
}

/// The code shows another key than the one of the contact, and the server does not know it either.
fn wrong_key_of_a_contact_is_noticed(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    let mut code = a.chat.invite(InvitationKind::Code, NOW).unwrap();
    code.fingerprint[0] ^= 1;
    assert_eq!(b.chat.open_invitation(&code, NOW).unwrap(), Opened::Requested);
    let deliveries = net.deliveries;
    settle(&mut net, &mut a, &mut b, NOW);
    let contact = b.contact(&a.account(), NOW).unwrap();
    assert!(contact.key_mismatch && !contact.verified && !contact.new_phone);
    assert_eq!(net.deliveries, deliveries);
    assert_chat_works(&mut a, &mut b);
}

fn blocked_contact_stays_blocked(make: Make) {
    let (mut net, mut a, mut b): (Net, _, _) = friends(make);
    b.chat.block(&a.account(), NOW).unwrap();
    let code = a.chat.invite(InvitationKind::Code, NOW).unwrap();
    assert!(matches!(
        b.chat.open_invitation(&code, NOW),
        Err(ChatError::Blocked)
    ));
    assert!(matches!(
        b.chat.request(&a.account(), None, NOW),
        Err(ChatError::Blocked)
    ));
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!(b.state(&a.account()), ContactState::Blocked);
}

fn impostor_with_a_code_is_not_checked(make: Make) {
    let (mut net, mut a, mut b) = friends(make);
    let mut mallory = impostor(make, b.account());
    let code = a.chat.invite(InvitationKind::Code, NOW).unwrap();
    mallory.chat.open_invitation(&code, NOW).unwrap();
    mallory.work(&mut net, NOW);
    assert_eq!(net.waiting(&a), 1);
    a.work(&mut net, NOW);
    assert_eq!(seen(&a, &b), Some((ContactState::Accepted, false)));
    assert!(!a.contact(&b.account(), NOW).unwrap().new_phone);
    assert!(
        a.chat.invitation_is_open(&code.secret, NOW).unwrap(),
        "not used up"
    );
    assert_chat_works(&mut a, &mut b);
}

/// The answer is already on its way when the code is scanned.
fn scan_before_the_answer_arrives(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    b.chat.request(&a.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    a.chat.accept(&b.account(), NOW).unwrap();
    a.work(&mut net, NOW);
    assert_eq!(net.waiting(&b), 1);
    assert_eq!(scan(&mut a, &mut b, InvitationKind::Code, NOW), Opened::Requested);
    settle(&mut net, &mut a, &mut b, NOW);
    assert_eq!((seen(&a, &b), seen(&b, &a)), (CHECKED, CHECKED));
    assert_chat_works(&mut a, &mut b);
}

/// A server that has its own keys for the account of A, and B, who has asked "A" with them.
fn swapped(make: Make) -> (Net, Phone, Phone, Phone) {
    let (_, a, mut b) = strangers(make);
    let mut net = Net::default();
    let mut fake = Phone::with_account(make, Some(a.account()), "Anna");
    settle(&mut net, &mut fake, &mut b, NOW);
    b.chat.address_missing().unwrap();
    settle(&mut net, &mut fake, &mut b, NOW);
    (net, a, b, fake)
}

fn assert_warned(b: &Phone, a: &Phone, state: ContactState) {
    let contact = b.contact(&a.account(), NOW).unwrap();
    assert_eq!(contact.state, state);
    assert!(contact.key_mismatch && !contact.verified && !contact.new_phone);
}

fn answer_does_not_hide_a_wrong_key(make: Make) {
    let (mut net, mut a, mut b, mut fake) = swapped(make);
    b.chat.request(&a.account(), None, NOW).unwrap();
    settle(&mut net, &mut fake, &mut b, NOW);
    fake.chat.accept(&b.account(), NOW).unwrap();
    fake.work(&mut net, NOW);
    assert_eq!(net.waiting(&b), 1);
    scan(&mut a, &mut b, InvitationKind::Code, NOW);
    b.work(&mut net, NOW);
    assert_warned(&b, &a, ContactState::Requested);
    assert_eq!(net.waiting(&fake), 0, "nothing goes out");
}

fn request_does_not_hide_a_wrong_key(make: Make) {
    for warned_first in [false, true] {
        let (mut net, mut a, mut b, mut fake) = swapped(make);
        scan(&mut a, &mut b, InvitationKind::Code, NOW);
        if warned_first {
            b.work(&mut net, NOW);
        }
        fake.chat.request(&b.account(), None, NOW).unwrap();
        fake.work(&mut net, NOW);
        assert_eq!(net.waiting(&b), 1);
        b.work(&mut net, NOW);
        assert_warned(&b, &a, ContactState::Requested);
        assert_eq!(net.waiting(&fake), 0, "nothing goes out");
    }
}

fn request_of_a_scanned_new_phone(make: Make) {
    let (mut net, a, mut b) = friends(make);
    let mut new = Phone::with_account(make, Some(a.account()), "Anna");
    new.work(&mut net, NOW);
    new.chat.request(&b.account(), None, NOW).unwrap();
    new.work(&mut net, NOW);
    assert_eq!(net.waiting(&b), 1);
    assert_eq!(
        scan(&mut new, &mut b, InvitationKind::Code, NOW),
        Opened::Requested
    );
    settle(&mut net, &mut new, &mut b, NOW);
    assert_eq!((seen(&new, &b), seen(&b, &new)), (CHECKED, CHECKED));
    assert_chat_works(&mut new, &mut b);
}

fn request_does_not_hide_the_warning_about_a_contact(make: Make) {
    let (_, mut a, mut b) = friends(make);
    let mut net = Net::default();
    let mut fake = Phone::with_account(make, Some(a.account()), "Anna");
    settle(&mut net, &mut fake, &mut b, NOW);
    b.chat.address_missing().unwrap();
    settle(&mut net, &mut fake, &mut b, NOW);
    let mut code = a.chat.invite(InvitationKind::Code, NOW).unwrap();
    code.fingerprint[0] ^= 1;
    b.chat.open_invitation(&code, NOW).unwrap();
    b.work(&mut net, NOW);
    assert_warned(&b, &a, ContactState::Accepted);
    fake.chat.request(&b.account(), None, NOW).unwrap();
    fake.work(&mut net, NOW);
    b.work(&mut net, NOW);
    assert_warned(&b, &a, ContactState::Accepted);
    assert_eq!(net.waiting(&fake), 0, "nothing goes out");
    assert_chat_works(&mut a, &mut b);
}
