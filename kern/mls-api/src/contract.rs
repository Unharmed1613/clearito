//! Tests every library behind [`MlsEngine`] has to pass.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use rusqlite::{Connection, Transaction};
use tempfile::TempDir;

use crate::{ChatId, Decrypted, DeviceRecord, EnvelopeKey, MlsEngine, MlsError, Peer};

pub type Make<'a> = &'a dyn Fn() -> Box<dyn MlsEngine>;

pub const CHAT: ChatId = [9; 16];

/// One device with its own database, also for tests that are specific to one library.
pub struct Phone {
    dir: TempDir,
    db: Connection,
    mls: Box<dyn MlsEngine>,
    pub record: Vec<u8>,
}

impl Phone {
    /// `n` stands for both the account and the device.
    pub fn new(make: Make, n: u8) -> Phone {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Connection::open(dir.path().join("mls.db")).unwrap();
        let mls = make();
        mls.migrate(&mut db).unwrap();
        let mut phone = Phone {
            dir,
            db,
            mls,
            record: Vec::new(),
        };
        phone.create_identity(n, n);
        phone
    }

    fn create_identity(&mut self, account: u8, device: u8) {
        self.record = self
            .tx(|mls, tx| mls.create_identity(tx, &[account; 16], &[device; 16]))
            .unwrap();
    }

    fn peer(&self) -> Peer {
        DeviceRecord::decode(&self.record).unwrap().peer()
    }

    /// Commits even after an error: a failed call must not have written anything harmful.
    pub fn tx<T>(&mut self, f: impl FnOnce(&dyn MlsEngine, &Transaction) -> T) -> T {
        let tx = self.db.transaction().unwrap();
        let out = f(&*self.mls, &tx);
        tx.commit().unwrap();
        out
    }

    /// Like a real caller: rolls back after an error.
    fn tx_or_undo<T>(
        &mut self,
        f: impl FnOnce(&dyn MlsEngine, &Transaction) -> Result<T, MlsError>,
    ) -> Result<T, MlsError> {
        let tx = self.db.transaction().unwrap();
        let out = f(&*self.mls, &tx)?;
        tx.commit().unwrap();
        Ok(out)
    }

    fn reopen(&mut self, make: Make) {
        self.db = Connection::open(self.dir.path().join("mls.db")).unwrap();
        self.mls = make();
        self.mls.migrate(&mut self.db).unwrap();
    }

    pub fn package(&mut self, last_resort: bool) -> Vec<u8> {
        self.tx(|mls, tx| mls.key_packages(tx, 1, last_resort))
            .unwrap()
            .remove(0)
    }

    pub fn encrypt(&mut self, text: &str) -> Vec<u8> {
        self.tx(|mls, tx| mls.encrypt(tx, &CHAT, text.as_bytes()))
            .unwrap()
    }

    pub fn decrypt(&mut self, message: &[u8]) -> Result<Decrypted, MlsError> {
        self.tx(|mls, tx| mls.decrypt(tx, &CHAT, message))
    }

    fn reads(&mut self, message: &[u8], text: &str) {
        assert_eq!(self.decrypt(message).unwrap().plaintext, text.as_bytes());
    }

    fn round(&mut self) -> u64 {
        self.tx(|mls, tx| mls.round(tx, &CHAT)).unwrap()
    }

    fn renew(&mut self) -> Vec<u8> {
        self.tx(|mls, tx| mls.renew(tx, &CHAT)).unwrap()
    }

    fn apply(&mut self, commit: &[u8]) {
        self.tx(|mls, tx| mls.apply_renewal(tx, &CHAT, commit)).unwrap()
    }
}

/// Two devices that share the chat [`CHAT`].
pub fn pair(make: Make) -> (Phone, Phone) {
    let (mut a, mut b) = (Phone::new(make, 1), Phone::new(make, 2));
    let package = b.package(false);
    let welcome = a
        .tx(|mls, tx| mls.start_chat(tx, &CHAT, &b.record, &package))
        .unwrap()
        .0;
    assert_eq!(
        b.tx(|mls, tx| mls.join_chat(tx, &welcome, &a.record)).unwrap().0,
        CHAT
    );
    (a, b)
}

pub fn both_directions(make: Make) {
    let (mut a, mut b) = pair(make);
    assert_eq!(a.round(), b.round());
    for i in 0..3 {
        let m = a.encrypt(&format!("a{i}"));
        b.reads(&m, &format!("a{i}"));
        let m = b.encrypt(&format!("b{i}"));
        a.reads(&m, &format!("b{i}"));
    }
}

pub fn out_of_order(make: Make) {
    let (mut a, mut b) = pair(make);
    let m: Vec<_> = ["1", "2", "3"].iter().map(|t| a.encrypt(t)).collect();
    b.reads(&m[2], "3");
    b.reads(&m[0], "1");
    b.reads(&m[1], "2");
}

pub fn replay_is_rejected(make: Make) {
    let (mut a, mut b) = pair(make);
    let m = a.encrypt("once");
    b.reads(&m, "once");
    let again = b.decrypt(&m);
    assert!(
        matches!(again, Err(MlsError::AlreadyUsed | MlsError::Undecryptable)),
        "{again:?}"
    );
    let next = a.encrypt("next");
    b.reads(&next, "next");
}

pub fn renewal_moves_both_sides(make: Make) {
    let (mut a, mut b) = pair(make);
    let before = a.round();
    let commit = a.renew();
    assert_eq!((a.round(), b.round()), (before + 1, before));
    b.apply(&commit);
    assert_eq!(b.round(), before + 1);
    let m = a.encrypt("new round");
    assert_eq!(
        b.decrypt(&m).unwrap(),
        Decrypted {
            plaintext: b"new round".to_vec(),
            round: before + 1
        }
    );
    let m = b.encrypt("me too");
    a.reads(&m, "me too");
    let commit = b.renew();
    a.apply(&commit);
    assert_eq!((a.round(), b.round()), (before + 2, before + 2));
}

pub fn previous_round_readable_until_forgotten(make: Make) {
    let (mut a, mut b) = pair(make);
    let old = a.round();
    let (m1, m2) = (b.encrypt("old 1"), b.encrypt("old 2"));
    a.renew();
    assert_eq!(
        a.decrypt(&m1).unwrap(),
        Decrypted {
            plaintext: b"old 1".to_vec(),
            round: old
        }
    );
    a.tx(|mls, tx| mls.forget_previous_round(tx, &CHAT)).unwrap();
    assert_eq!(a.decrypt(&m2), Err(MlsError::Undecryptable));

    // Forgetting is not a permanent setting: the next round before is kept again.
    let (mut a, mut b) = pair(make);
    a.tx(|mls, tx| mls.forget_previous_round(tx, &CHAT)).unwrap();
    let m = b.encrypt("kept");
    a.renew();
    a.reads(&m, "kept");
}

pub fn joined_side_keeps_the_previous_round_too(make: Make) {
    let (mut a, mut b) = pair(make);
    let (m1, m2) = (a.encrypt("old 1"), a.encrypt("old 2"));
    b.renew();
    b.reads(&m1, "old 1");
    b.tx(|mls, tx| mls.forget_previous_round(tx, &CHAT)).unwrap();
    assert_eq!(b.decrypt(&m2), Err(MlsError::Undecryptable));
}

pub fn only_one_previous_round_is_kept(make: Make) {
    let (mut a, mut b) = pair(make);
    let m = b.encrypt("two rounds old");
    a.renew();
    a.renew();
    assert_eq!(a.decrypt(&m), Err(MlsError::Undecryptable));
}

pub fn rollback_restores_state(make: Make) {
    let (mut a, mut b) = pair(make);
    let m = a.encrypt("twice");
    {
        let tx = b.db.transaction().unwrap();
        assert_eq!(b.mls.decrypt(&tx, &CHAT, &m).unwrap().plaintext, b"twice");
        tx.rollback().unwrap();
    }
    b.reads(&m, "twice");

    let commit = a.renew();
    let before = b.round();
    {
        let tx = b.db.transaction().unwrap();
        b.mls.apply_renewal(&tx, &CHAT, &commit).unwrap();
        tx.rollback().unwrap();
    }
    assert_eq!(b.round(), before);
    b.apply(&commit);
    assert_eq!(b.round(), before + 1);
}

pub fn garbage_changes_nothing(make: Make) {
    let (mut a, mut b) = pair(make);
    let real = a.encrypt("real");
    let mut bad: Vec<Vec<u8>> = vec![vec![], vec![0], vec![0xff; 40]];
    bad.extend([1, 10, real.len() / 2, real.len() - 1].map(|n| real[..n].to_vec()));
    bad.extend((0..real.len()).step_by(50).map(|i| {
        let mut m = real.clone();
        m[i] ^= 0x55;
        m
    }));
    for (i, m) in bad.iter().enumerate() {
        assert!(b.decrypt(m).is_err(), "variant {i}");
        assert!(
            b.tx(|mls, tx| mls.apply_renewal(tx, &CHAT, m)).is_err(),
            "commit variant {i}"
        );
        assert!(
            b.tx(|mls, tx| mls.join_chat(tx, m, &a.record)).is_err(),
            "welcome variant {i}"
        );
        assert!(
            b.tx(|mls, tx| mls.start_chat(tx, &[8; 16], &a.record, m))
                .is_err(),
            "package variant {i}"
        );
    }
    b.reads(&real, "real");

    let commit = a.renew();
    for i in (0..commit.len()).step_by(50) {
        let mut m = commit.clone();
        m[i] ^= 0x55;
        assert!(
            b.tx(|mls, tx| mls.apply_renewal(tx, &CHAT, &m)).is_err(),
            "damaged commit {i}"
        );
    }
    b.apply(&commit);
    let m = a.encrypt("still fine");
    b.reads(&m, "still fine");
}

pub fn wrong_kind_is_rejected(make: Make) {
    let (mut a, mut b) = pair(make);
    let m = a.encrypt("text");
    assert!(b.tx(|mls, tx| mls.apply_renewal(tx, &CHAT, &m)).is_err());
    b.reads(&m, "text");
    let commit = a.renew();
    assert!(b.decrypt(&commit).is_err());
    b.apply(&commit);
    let own = b.encrypt("own");
    assert!(b.decrypt(&own).is_err(), "own message");
}

pub fn foreign_message_is_rejected(make: Make) {
    let (mut a, mut b) = pair(make);
    let mut c = Phone::new(make, 3);
    let package = c.package(false);
    let other: ChatId = [4; 16];
    a.tx(|mls, tx| mls.start_chat(tx, &other, &c.record, &package))
        .unwrap();
    let m = a.tx(|mls, tx| mls.encrypt(tx, &other, b"not for b")).unwrap();
    assert!(b.decrypt(&m).is_err());
    let m = a.encrypt("for b");
    b.reads(&m, "for b");
}

pub fn package_works_once_but_last_resort_twice(make: Make) {
    let mut b = Phone::new(make, 2);
    for (last_resort, expected) in [(false, [true, false]), (true, [true, true])] {
        let package = b.package(last_resort);
        for (i, works) in expected.into_iter().enumerate() {
            let chat = [i as u8 + 10 * last_resort as u8; 16];
            let mut a = Phone::new(make, 1);
            let welcome = a
                .tx(|mls, tx| mls.start_chat(tx, &chat, &b.record, &package))
                .unwrap()
                .0;
            let joined = b.tx(|mls, tx| mls.join_chat(tx, &welcome, &a.record));
            assert_eq!(
                joined.is_ok(),
                works,
                "last resort {last_resort}, use {i}: {joined:?}"
            );
            if works {
                let m = a.tx(|mls, tx| mls.encrypt(tx, &chat, b"hi")).unwrap();
                assert_eq!(
                    b.tx(|mls, tx| mls.decrypt(tx, &chat, &m)).unwrap().plaintext,
                    b"hi"
                );
            }
        }
    }
}

pub fn existing_chat_is_not_replaced(make: Make) {
    let (mut a, mut b) = pair(make);
    let package = b.package(false);
    let mut mallory = Phone::new(make, 6);
    let welcome = mallory
        .tx(|mls, tx| mls.start_chat(tx, &CHAT, &b.record, &package))
        .unwrap()
        .0;
    assert!(
        b.tx(|mls, tx| mls.join_chat(tx, &welcome, &mallory.record))
            .is_err()
    );
    assert!(
        a.tx(|mls, tx| mls.start_chat(tx, &CHAT, &b.record, &package))
            .is_err()
    );
    let m = a.encrypt("same chat");
    b.reads(&m, "same chat");
}

pub fn state_survives_reopen(make: Make) {
    let (mut a, mut b) = pair(make);
    let m = a.encrypt("before");
    b.reads(&m, "before");
    let commit = a.renew();
    a.reopen(make);
    b.reopen(make);
    b.apply(&commit);
    let m = a.encrypt("after");
    b.reads(&m, "after");
    let m = b.encrypt("back");
    a.reads(&m, "back");
}

pub fn delete_removes_keys(make: Make) {
    let (mut a, mut b) = pair(make);
    let m = a.encrypt("late");
    b.tx(|mls, tx| mls.delete_chat(tx, &CHAT)).unwrap();
    assert_eq!(b.decrypt(&m), Err(MlsError::UnknownChat));
    assert_eq!(b.tx(|mls, tx| mls.round(tx, &CHAT)), Err(MlsError::UnknownChat));
    assert_eq!(
        b.tx(|mls, tx| mls.encrypt(tx, &CHAT, b"x")),
        Err(MlsError::UnknownChat)
    );
    assert_eq!(b.tx(|mls, tx| mls.renew(tx, &CHAT)), Err(MlsError::UnknownChat));
}

pub fn long_messages_and_padding(make: Make) {
    let (mut a, mut b) = pair(make);
    let long = "ä".repeat(4000);
    let m = a.encrypt(&long);
    b.reads(&m, &long);
    let lengths: Vec<_> = ["", "a", "a longer text"]
        .iter()
        .map(|t| a.encrypt(t).len())
        .collect();
    assert!(
        lengths.iter().all(|l| *l == lengths[0]),
        "length reveals the text: {lengths:?}"
    );
}

impl Phone {
    /// Runs `work` again and again, and each time the database stops working a little later, until
    /// it gets through. Nothing is saved.
    fn fails_with_storage_error<T: std::fmt::Debug>(
        &mut self,
        what: &str,
        work: impl Fn(&dyn MlsEngine, &Transaction) -> Result<T, MlsError>,
    ) {
        let left = Arc::new(AtomicI64::new(i64::MAX));
        let handler = {
            let left = left.clone();
            move || left.fetch_sub(1, Ordering::Relaxed) <= 0
        };
        self.db.progress_handler(1, Some(handler)).unwrap();
        let (mut steps, mut failures) = (0, 0);
        loop {
            let tx = self.db.transaction().unwrap();
            left.store(steps, Ordering::Relaxed);
            let result = work(&*self.mls, &tx);
            left.store(i64::MAX, Ordering::Relaxed);
            drop(tx);
            match result {
                Ok(_) => break,
                Err(MlsError::Storage(_)) => failures += 1,
                Err(e) => panic!("{what}, database fails after {steps} steps: {e:?}"),
            }
            steps += 1 + steps / 20;
        }
        assert!(failures > 0, "{what} never touched the database");
        self.db.progress_handler(0, None::<fn() -> bool>).unwrap();
    }
}

/// A full disk is temporary, a forged message is not. Mixing them up would lose messages.
pub fn database_errors_are_recognized(make: Make) {
    let (mut a, mut b) = (Phone::new(make, 1), Phone::new(make, 2));
    let package = b.package(false);
    b.fails_with_storage_error("delete identity", |mls, tx| mls.delete_identity(tx));
    b.fails_with_storage_error("identity", |mls, tx| {
        mls.delete_identity(tx)?;
        mls.create_identity(tx, &[2; 16], &[3; 16])
    });
    a.fails_with_storage_error("envelope key", |mls, tx| mls.sign_envelope_key(tx, &[1; 9]));
    b.fails_with_storage_error("key package", |mls, tx| mls.key_packages(tx, 1, true));
    a.fails_with_storage_error("start", |mls, tx| mls.start_chat(tx, &CHAT, &b.record, &package));
    let welcome = a
        .tx(|mls, tx| mls.start_chat(tx, &CHAT, &b.record, &package))
        .unwrap()
        .0;
    b.fails_with_storage_error("join", |mls, tx| mls.join_chat(tx, &welcome, &a.record));
    b.tx(|mls, tx| mls.join_chat(tx, &welcome, &a.record)).unwrap();

    a.fails_with_storage_error("encrypt", |mls, tx| mls.encrypt(tx, &CHAT, b"x"));
    let message = a.encrypt("kept");
    b.fails_with_storage_error("decrypt", |mls, tx| mls.decrypt(tx, &CHAT, &message));
    a.fails_with_storage_error("renew", |mls, tx| mls.renew(tx, &CHAT));
    let commit = a.renew();
    b.fails_with_storage_error("apply", |mls, tx| mls.apply_renewal(tx, &CHAT, &commit));
    b.apply(&commit);
    b.fails_with_storage_error("decrypt old round", |mls, tx| mls.decrypt(tx, &CHAT, &message));
    b.fails_with_storage_error("forget", |mls, tx| mls.forget_previous_round(tx, &CHAT));
    b.fails_with_storage_error("round", |mls, tx| mls.round(tx, &CHAT));
    b.fails_with_storage_error("delete", |mls, tx| mls.delete_chat(tx, &CHAT));
    b.reads(&message, "kept");
}

pub fn peer_is_reported(make: Make) {
    let (mut a, mut b) = (Phone::new(make, 1), Phone::new(make, 2));
    let package = b.package(false);
    let (welcome, peer) = a
        .tx(|mls, tx| mls.start_chat(tx, &CHAT, &b.record, &package))
        .unwrap();
    assert_eq!((peer.account, peer.device), ([2; 16], [2; 16]));
    assert_eq!(peer, b.peer());
    let (_, peer) = b.tx(|mls, tx| mls.join_chat(tx, &welcome, &a.record)).unwrap();
    assert_eq!((peer.account, peer.device), ([1; 16], [1; 16]));
    assert_eq!(peer, a.peer());
    assert_ne!(a.peer().account_key, b.peer().account_key);
}

/// Tries `record` for both sides of a new chat between accounts 1 and 2, then the real ones.
fn only_the_real_record_works(make: Make, what: &str, forge: impl Fn(&Phone) -> Vec<Vec<u8>>) {
    let (mut a, mut b) = (Phone::new(make, 1), Phone::new(make, 2));
    let package = b.package(false);
    for (i, record) in forge(&b).iter().enumerate() {
        let result = a.tx_or_undo(|mls, tx| mls.start_chat(tx, &CHAT, record, &package));
        assert!(
            matches!(result, Err(MlsError::Invalid(_))),
            "{what} {i}, start: {result:?}"
        );
    }
    let started = a.tx(|mls, tx| mls.start_chat(tx, &CHAT, &b.record, &package));
    let welcome = started.unwrap().0;
    for (i, record) in forge(&a).iter().enumerate() {
        let result = b.tx_or_undo(|mls, tx| mls.join_chat(tx, &welcome, record));
        assert!(
            matches!(result, Err(MlsError::Invalid(_))),
            "{what} {i}, join: {result:?}"
        );
    }
    b.tx(|mls, tx| mls.join_chat(tx, &welcome, &a.record)).unwrap();
    let m = a.encrypt("works");
    b.reads(&m, "works");
}

pub fn swapped_account_key_is_rejected(make: Make) {
    let mallory = DeviceRecord::decode(&Phone::new(make, 6).record).unwrap();
    only_the_real_record_works(make, "swapped", |phone| {
        let real = DeviceRecord::decode(&phone.record).unwrap();
        let mut key_only = real.clone();
        key_only.account_key = mallory.account_key.clone();
        let mut with_signature = key_only.clone();
        with_signature.signature = mallory.signature.clone();
        let mut other_scheme = real;
        other_scheme.scheme ^= 1;
        [key_only, with_signature, other_scheme]
            .map(|r| r.encode())
            .into()
    });
}

/// A genuine record, but for another device or another account.
pub fn record_of_other_device_is_rejected(make: Make) {
    let other = Phone::new(make, 6).record;
    only_the_real_record_works(make, "other device", |_| vec![other.clone()]);
}

pub fn damaged_record_changes_nothing(make: Make) {
    only_the_real_record_works(make, "damaged", |phone| {
        let real = &phone.record;
        let mut bad = vec![
            vec![],
            real[..real.len() / 2].to_vec(),
            [&real[..], &[0]].concat(),
        ];
        bad.extend((0..real.len()).step_by(50).map(|i| {
            let mut m = real.clone();
            m[i] ^= 0x55;
            m
        }));
        bad
    });
}

pub fn own_account_is_rejected(make: Make) {
    let (mut a, mut b) = (Phone::new(make, 1), Phone::new(make, 2));
    let package = b.package(false);
    let started = a.tx(|mls, tx| mls.start_chat(tx, &CHAT, &b.record, &package));
    let welcome = started.unwrap().0;
    // B becomes another device of account 1.
    b.tx(|mls, tx| mls.delete_identity(tx)).unwrap();
    b.create_identity(1, 9);
    let joined = b.tx_or_undo(|mls, tx| mls.join_chat(tx, &welcome, &a.record));
    assert_eq!(joined, Err(MlsError::Invalid("chat with the own account".into())));
    let package = b.package(false);
    let started = a.tx_or_undo(|mls, tx| mls.start_chat(tx, &[8; 16], &b.record, &package));
    assert_eq!(
        started,
        Err(MlsError::Invalid("chat with the own account".into()))
    );
}

pub fn identity_can_be_replaced(make: Make) {
    let mut a = Phone::new(make, 1);
    let old = a.record.clone();
    a.tx(|mls, tx| mls.delete_identity(tx)).unwrap();
    let package = a.tx(|mls, tx| mls.key_packages(tx, 1, false));
    assert!(matches!(package, Err(MlsError::Invalid(_))), "{package:?}");
    a.create_identity(1, 1);
    let [old, new] = [&old, &a.record].map(|r| DeviceRecord::decode(r).unwrap());
    assert_ne!(old.account_key, new.account_key);
    assert_ne!(old.device_key, new.device_key);
}

fn envelope_key(phone: &mut Phone, public: &[u8]) -> Vec<u8> {
    phone.tx(|mls, tx| mls.sign_envelope_key(tx, public)).unwrap()
}

pub fn sealed_text_opens(make: Make) {
    let mls = make();
    let (private, public) = mls.envelope_keys().unwrap();
    for text in [&b""[..], b"hello", &[7; 30_000]] {
        let sealed = mls.seal(&public, b"info", text).unwrap();
        assert_eq!(sealed.len(), 1120 + text.len() + 16);
        assert_eq!(mls.open(&private, b"info", &sealed).unwrap(), text);
        assert_ne!(mls.seal(&public, b"info", text).unwrap(), sealed);
    }
}

pub fn other_key_or_info_fails(make: Make) {
    let mls = make();
    let (private, public) = mls.envelope_keys().unwrap();
    let (other, _) = mls.envelope_keys().unwrap();
    assert_ne!(*private, *other);
    let sealed = mls.seal(&public, b"info", b"text").unwrap();
    assert_eq!(mls.open(&other, b"info", &sealed), Err(MlsError::Undecryptable));
    assert_eq!(mls.open(&private, b"infO", &sealed), Err(MlsError::Undecryptable));
    for bad in [&public[1..], &[], &[0xff; 3]] {
        assert!(
            mls.seal(bad, b"info", b"text").is_err(),
            "key of {} bytes",
            bad.len()
        );
        assert!(
            mls.open(bad, b"info", &sealed).is_err(),
            "key of {} bytes",
            bad.len()
        );
    }
}

pub fn damaged_envelope_fails(make: Make) {
    let mls = make();
    let (private, public) = mls.envelope_keys().unwrap();
    let sealed = mls.seal(&public, b"info", &[1; 500]).unwrap();
    for i in (0..sealed.len()).step_by(50) {
        let mut bad = sealed.clone();
        bad[i] ^= 0x55;
        assert!(mls.open(&private, b"info", &bad).is_err(), "changed at {i}");
        assert!(mls.open(&private, b"info", &sealed[..i]).is_err(), "cut to {i}");
    }
}

pub fn envelope_key_of_other_account_is_rejected(make: Make) {
    let (mut a, mut b) = (Phone::new(make, 1), Phone::new(make, 2));
    let public = make().envelope_keys().unwrap().1;
    let (from_a, from_b) = (envelope_key(&mut a, &public), envelope_key(&mut b, &public));
    let mls = make();
    assert_eq!(mls.verify_envelope_key(&from_a, &a.peer()), Ok(public));
    assert!(matches!(
        mls.verify_envelope_key(&from_b, &a.peer()),
        Err(MlsError::Invalid(_))
    ));

    let real = EnvelopeKey::decode(&from_a).unwrap();
    let mut forged = vec![vec![], from_a[..9].to_vec(), [&from_a[..], &[0]].concat()];
    // B signs a key and claims to be A.
    let mut lie = EnvelopeKey::decode(&from_b).unwrap();
    (lie.account, lie.device) = (real.account, real.device);
    forged.push(lie.encode());
    let mut other_device = real.clone();
    other_device.device = [9; 16];
    forged.push(other_device.encode());
    forged.extend((0..from_a.len()).step_by(50).map(|i| {
        let mut bad = from_a.clone();
        bad[i] ^= 0x55;
        bad
    }));
    for (i, key) in forged.iter().enumerate() {
        let result = mls.verify_envelope_key(key, &a.peer());
        assert!(matches!(result, Err(MlsError::Invalid(_))), "{i}: {result:?}");
    }
}

/// The account key signs both, but neither signature may be used for the other purpose.
pub fn device_record_is_no_envelope_key(make: Make) {
    let mut a = Phone::new(make, 1);
    let mls = make();
    let record = DeviceRecord::decode(&a.record).unwrap();
    assert_eq!(mls.verify_record(&a.record), Ok(record.peer()));
    let as_envelope_key = EnvelopeKey {
        scheme: record.scheme,
        account: record.account,
        device: record.device,
        public: record.device_key.clone(),
        signature: record.signature.clone(),
    };
    assert!(
        mls.verify_envelope_key(&as_envelope_key.encode(), &a.peer())
            .is_err()
    );
    let signed = envelope_key(&mut a, &record.device_key);
    let as_record = DeviceRecord {
        signature: EnvelopeKey::decode(&signed).unwrap().signature,
        ..record
    };
    assert!(mls.verify_record(&as_record.encode()).is_err());
}

/// Declares one `#[test]` per contract test, so they run in parallel and fail separately.
#[macro_export]
macro_rules! contract_tests {
    ($make:expr) => {
        $crate::contract_tests!(@each $make;
            both_directions out_of_order replay_is_rejected renewal_moves_both_sides
            previous_round_readable_until_forgotten only_one_previous_round_is_kept
            joined_side_keeps_the_previous_round_too
            rollback_restores_state garbage_changes_nothing wrong_kind_is_rejected
            foreign_message_is_rejected package_works_once_but_last_resort_twice
            existing_chat_is_not_replaced state_survives_reopen delete_removes_keys
            long_messages_and_padding database_errors_are_recognized
            peer_is_reported swapped_account_key_is_rejected record_of_other_device_is_rejected
            damaged_record_changes_nothing own_account_is_rejected identity_can_be_replaced
            sealed_text_opens other_key_or_info_fails damaged_envelope_fails
            envelope_key_of_other_account_is_rejected device_record_is_no_envelope_key);
    };
    (@each $make:expr; $($name:ident)*) => {
        $(#[test] fn $name() { $crate::contract::$name(&|| Box::new($make)); })*
    };
}
