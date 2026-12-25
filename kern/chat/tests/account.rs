//! The own account and who the other side of a chat is.

mod common;

use clearito_chat::{AccountState, ChatEngine, ChatError};
use common::{KEY, Make, NOW, Phone, connected, strangers};
use ed25519_dalek::{Signature, VerifyingKey};

for_all_suites! {
    prepare_twice_replaces_keys prepare_is_refused_when_active recovery_keeps_the_account_id
    state_and_name_survive_reopen login_signature_verifies history_stays_readable_when_replaced
    both_sides_know_each_other nothing_works_without_an_account last_resort_is_due_every_week
    findable_answer_is_remembered record_travels_with_the_welcome
}

fn blank(make: Make) -> (tempfile::TempDir, ChatEngine) {
    let dir = tempfile::tempdir().unwrap();
    let chat = ChatEngine::open(&dir.path().join("c.db"), &KEY, make()).unwrap();
    (dir, chat)
}

fn prepare_twice_replaces_keys(make: Make) {
    let (_dir, mut chat) = blank(make);
    assert_eq!(chat.account_state().unwrap(), AccountState::None);
    let first = chat.prepare_account(None).unwrap();
    assert_eq!(chat.account_state().unwrap(), AccountState::Pending);
    let second = chat.prepare_account(None).unwrap();
    assert_ne!(first.account, second.account);
    assert_ne!(first.device, second.device);
    assert_ne!(first.login_key, second.login_key);
    assert_ne!(first.record, second.record);
    assert_eq!(chat.registration().unwrap(), second);
    chat.set_account_state(AccountState::Active).unwrap();
    assert_eq!(chat.key_packages(1, false).unwrap().len(), 1);
}

fn prepare_is_refused_when_active(make: Make) {
    let (_dir, mut chat) = blank(make);
    let real = chat.prepare_account(None).unwrap();
    for state in [
        AccountState::Active,
        AccountState::Replaced,
        AccountState::Deleted,
        AccountState::Unknown,
    ] {
        chat.set_account_state(state).unwrap();
        assert_eq!(chat.account_state().unwrap(), state);
        assert!(matches!(
            chat.prepare_account(None),
            Err(ChatError::AccountExists)
        ));
        for unfinished in [AccountState::None, AccountState::Pending] {
            assert!(matches!(
                chat.set_account_state(unfinished),
                Err(ChatError::AccountExists)
            ));
        }
        assert_eq!(chat.registration().unwrap(), real);
    }
}

fn recovery_keeps_the_account_id(make: Make) {
    let (_dir, mut chat) = blank(make);
    assert_eq!(chat.prepare_account(Some([7; 16])).unwrap().account, [7; 16]);
}

fn state_and_name_survive_reopen(make: Make) {
    let (dir, mut chat) = blank(make);
    let registration = chat.prepare_account(None).unwrap();
    assert_eq!(chat.name().unwrap(), None);
    assert_eq!(chat.set_name("  Ada\u{202e}  L ").unwrap(), "Ada L");
    assert!(matches!(chat.set_name(" "), Err(ChatError::Name(_))));
    chat.set_account_state(AccountState::Active).unwrap();
    drop(chat);
    let chat = ChatEngine::open(&dir.path().join("c.db"), &KEY, make()).unwrap();
    assert_eq!(chat.account_state().unwrap(), AccountState::Active);
    assert_eq!(chat.name().unwrap().as_deref(), Some("Ada L"));
    assert_eq!(chat.registration().unwrap(), registration);
}

fn login_signature_verifies(make: Make) {
    let (_dir, mut chat) = blank(make);
    let r = chat.prepare_account(None).unwrap();
    let signature = Signature::from_bytes(&chat.sign_login(&[4; 32]).unwrap());
    let key = VerifyingKey::from_bytes(&r.login_key).unwrap();
    let message = |nonce| clearito_wire::login_message(&r.account, &r.device, nonce);
    key.verify_strict(&message(&[4; 32]), &signature).unwrap();
    assert!(key.verify_strict(&message(&[5; 32]), &signature).is_err());
}

fn history_stays_readable_when_replaced(make: Make) {
    let (mut a, _b, id) = connected(make);
    a.chat.set_account_state(AccountState::Replaced).unwrap();
    a.chat = ChatEngine::open(&a.path(), &KEY, make()).unwrap();
    assert_eq!(a.chat.account_state().unwrap(), AccountState::Replaced);
    assert_eq!(a.texts(&id), ["hello", "hi"]);
}

fn both_sides_know_each_other(make: Make) {
    let (a, b, id) = connected(make);
    for (me, other) in [(&a, &b), (&b, &a)] {
        let (peer, real) = (me.chat.peer(&id).unwrap(), other.chat.registration().unwrap());
        assert_eq!((peer.account, peer.device), (real.account, real.device));
    }
    assert!(matches!(a.chat.peer(&[0; 16]), Err(ChatError::UnknownChat)));
}

fn nothing_works_without_an_account(make: Make) {
    let (_dir, mut chat) = blank(make);
    assert!(matches!(
        chat.request(&[1; 16], None, NOW),
        Err(ChatError::NoAccount)
    ));
    assert!(matches!(chat.receive(&[1; 4096], NOW), Err(ChatError::NoAccount)));
    let invited = chat.invite(clearito_chat::InvitationKind::Link, NOW);
    assert!(matches!(invited, Err(ChatError::NoAccount)));
    assert!(chat.next_task(NOW).unwrap().is_none());
    assert!(matches!(chat.key_packages(1, false), Err(ChatError::NoAccount)));
    assert!(matches!(chat.registration(), Err(ChatError::NoAccount)));
    assert!(matches!(chat.sign_login(&[0; 32]), Err(ChatError::NoAccount)));
    assert!(matches!(chat.set_name("Ada"), Err(ChatError::NoAccount)));
    let state = chat.set_account_state(AccountState::Active);
    assert!(matches!(state, Err(ChatError::NoAccount)));
}

fn record_travels_with_the_welcome(make: Make) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    a.step(&mut net, NOW);
    let packet = clearito_chat::Packet::decode(&a.next_packet().unwrap()).unwrap();
    assert_eq!(packet.record, Some(a.chat.registration().unwrap().record));
    // Somebody else's genuine record must not work.
    let forged = clearito_chat::Packet {
        record: Some(Phone::new(make).chat.registration().unwrap().record),
        ..packet.clone()
    };
    assert!(b.receive(&forged.encode()).is_err());
    assert_eq!(b.receive(&packet.encode()).unwrap(), []);
    b.work(&mut net, NOW);
    assert_eq!(b.state(&a.account()), clearito_chat::ContactState::Incoming);
}

fn last_resort_is_due_every_week(make: Make) {
    const WEEK: i64 = 7 * 86_400;
    let now = 1_800_000_000;
    let (_dir, mut chat) = blank(make);
    chat.prepare_account(None).unwrap();
    chat.set_account_state(AccountState::Active).unwrap();
    assert!(chat.last_resort_due(now).unwrap());
    chat.last_resort_uploaded(now).unwrap();
    assert!(!chat.last_resort_due(now + WEEK - 1).unwrap());
    assert!(chat.last_resort_due(now + WEEK).unwrap());
    // The clock of the phone was wrong when it was uploaded.
    assert!(chat.last_resort_due(now - 86_400).unwrap());
    // Saying "active" again changes nothing, but a server that forgot the account has no package.
    chat.set_account_state(AccountState::Active).unwrap();
    assert!(!chat.last_resort_due(now).unwrap());
    chat.set_account_state(AccountState::Unknown).unwrap();
    chat.set_account_state(AccountState::Active).unwrap();
    assert!(chat.last_resort_due(now).unwrap());
}

fn findable_answer_is_remembered(make: Make) {
    let (dir, mut chat) = blank(make);
    chat.prepare_account(None).unwrap();
    assert!(!chat.findable_answered().unwrap());
    chat.set_findable_answered().unwrap();
    drop(chat);
    let chat = ChatEngine::open(&dir.path().join("c.db"), &KEY, make()).unwrap();
    assert!(chat.findable_answered().unwrap());
}
