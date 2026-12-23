//! Tests every library behind [`MlsEngine`] has to pass.

use rusqlite::{Connection, Transaction};
use tempfile::TempDir;

use crate::{ChatId, Decrypted, MlsEngine, MlsError};

pub type Make<'a> = &'a dyn Fn() -> Box<dyn MlsEngine>;

pub const CHAT: ChatId = [9; 16];

/// One device with its own database, also for tests that are specific to one library.
pub struct Peer {
    dir: TempDir,
    db: Connection,
    mls: Box<dyn MlsEngine>,
}

impl Peer {
    pub fn new(make: Make, device: u8) -> Peer {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Connection::open(dir.path().join("mls.db")).unwrap();
        let mls = make();
        mls.migrate(&mut db).unwrap();
        let mut peer = Peer { dir, db, mls };
        peer.tx(|mls, tx| mls.create_identity(tx, &[device; 16])).unwrap();
        peer
    }

    /// Commits even after an error: a failed call must not have written anything harmful.
    pub fn tx<T>(&mut self, f: impl FnOnce(&dyn MlsEngine, &Transaction) -> T) -> T {
        let tx = self.db.transaction().unwrap();
        let out = f(&*self.mls, &tx);
        tx.commit().unwrap();
        out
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
pub fn pair(make: Make) -> (Peer, Peer) {
    let (mut a, mut b) = (Peer::new(make, 1), Peer::new(make, 2));
    let package = b.package(false);
    let welcome = a.tx(|mls, tx| mls.start_chat(tx, &CHAT, &package)).unwrap();
    assert_eq!(b.tx(|mls, tx| mls.join_chat(tx, &welcome)).unwrap(), CHAT);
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
            b.tx(|mls, tx| mls.join_chat(tx, m)).is_err(),
            "welcome variant {i}"
        );
        assert!(
            b.tx(|mls, tx| mls.start_chat(tx, &[8; 16], m)).is_err(),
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
    let mut c = Peer::new(make, 3);
    let package = c.package(false);
    let other: ChatId = [4; 16];
    a.tx(|mls, tx| mls.start_chat(tx, &other, &package)).unwrap();
    let m = a.tx(|mls, tx| mls.encrypt(tx, &other, b"not for b")).unwrap();
    assert!(b.decrypt(&m).is_err());
    let m = a.encrypt("for b");
    b.reads(&m, "for b");
}

pub fn package_works_once_but_last_resort_twice(make: Make) {
    let mut b = Peer::new(make, 2);
    for (last_resort, expected) in [(false, [true, false]), (true, [true, true])] {
        let package = b.package(last_resort);
        for (i, works) in expected.into_iter().enumerate() {
            let chat = [i as u8 + 10 * last_resort as u8; 16];
            let mut a = Peer::new(make, 1);
            let welcome = a.tx(|mls, tx| mls.start_chat(tx, &chat, &package)).unwrap();
            let joined = b.tx(|mls, tx| mls.join_chat(tx, &welcome));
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
    let mut mallory = Peer::new(make, 6);
    let welcome = mallory.tx(|mls, tx| mls.start_chat(tx, &CHAT, &package)).unwrap();
    assert!(b.tx(|mls, tx| mls.join_chat(tx, &welcome)).is_err());
    assert!(a.tx(|mls, tx| mls.start_chat(tx, &CHAT, &package)).is_err());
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
            long_messages_and_padding);
    };
    (@each $make:expr; $($name:ident)*) => {
        $(#[test] fn $name() { $crate::contract::$name(&|| Box::new($make)); })*
    };
}
