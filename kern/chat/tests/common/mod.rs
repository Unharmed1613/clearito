#![allow(dead_code)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Mutex;

use clearito_chat::{
    AccountState, ChatEngine, Contact, ContactState, Event, Failure, SIZES, Task, db, envelope,
};
use clearito_mls_api::{AccountId, ChatId, DeviceId, EnvelopeKey, MlsEngine};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use zeroize::Zeroizing;

pub type Make = fn() -> Box<dyn MlsEngine>;

pub const KEY: [u8; 32] = [5; 32];
pub const NOW: i64 = 1_800_000_000;
pub const MINUTE: i64 = 60;
pub const DAY: i64 = 86_400;

/// Envelope keys of all phones in this process, so that tests can look into envelopes.
static ENVELOPE_KEYS: Mutex<Vec<EnvelopeKeys>> = Mutex::new(Vec::new());

#[derive(Clone)]
struct EnvelopeKeys {
    device: DeviceId,
    private: Vec<u8>,
    public: Vec<u8>,
}

/// The latest ones first.
fn envelope_keys(device: &DeviceId) -> Vec<EnvelopeKeys> {
    let keys = ENVELOPE_KEYS.lock().unwrap();
    keys.iter()
        .rev()
        .filter(|k| k.device == *device)
        .cloned()
        .collect()
}

pub struct Phone {
    pub dir: TempDir,
    pub chat: ChatEngine,
    pub make: Make,
    pub events: Vec<Event>,
}

impl Phone {
    pub fn new(make: Make) -> Phone {
        Phone::with_account(make, None, "")
    }

    /// `existing` recovers an account on a new phone.
    pub fn with_account(make: Make, existing: Option<AccountId>, name: &str) -> Phone {
        let dir = tempfile::tempdir().unwrap();
        let mut chat = ChatEngine::open(&dir.path().join("c.db"), &KEY, make()).unwrap();
        chat.prepare_account(existing).unwrap();
        chat.set_account_state(AccountState::Active).unwrap();
        if !name.is_empty() {
            chat.set_name(name).unwrap();
        }
        Phone {
            dir,
            chat,
            make,
            events: Vec::new(),
        }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.path().join("c.db")
    }

    pub fn db(&self) -> Connection {
        db::open(&self.path(), &KEY).unwrap()
    }

    pub fn reopen(&mut self) {
        self.chat = ChatEngine::open(&self.path(), &KEY, (self.make)()).unwrap();
    }

    pub fn account(&self) -> AccountId {
        self.chat.registration().unwrap().account
    }

    pub fn device(&self) -> DeviceId {
        self.chat.registration().unwrap().device
    }

    pub fn contact(&self, other: &AccountId, now: i64) -> Option<Contact> {
        let contacts = self.chat.contacts(now).unwrap();
        contacts.into_iter().find(|c| c.account == *other)
    }

    #[track_caller]
    pub fn state(&self, other: &AccountId) -> ContactState {
        self.contact(other, NOW).expect("a contact").state
    }

    pub fn texts(&self, chat: &ChatId) -> Vec<String> {
        let history = self.chat.history(chat).unwrap();
        history.into_iter().map(|m| m.text).collect()
    }

    /// Fetches and handles everything that waits, then does everything that has to go out.
    pub fn work(&mut self, net: &mut Net, now: i64) {
        net.now = now;
        for envelope in net.fetch(&self.device()) {
            match self.chat.receive(&envelope, now) {
                Ok(events) => self.events.extend(events),
                // The app deletes such an envelope.
                Err(e) => assert!(!e.is_temporary(), "{e}"),
            }
        }
        while self.step(net, now) {}
    }

    /// Does one task. Returns whether there was one.
    pub fn step(&mut self, net: &mut Net, now: i64) -> bool {
        net.now = now;
        let Some(task) = self.chat.next_task(now).unwrap() else {
            return false;
        };
        let done = net.request(self, &task);
        self.report(task, done, now);
        true
    }

    pub fn report(&mut self, task: Task, done: Answer, now: i64) {
        let chat = &mut self.chat;
        match (task, done) {
            (Task::PublishAddress { delivery_hash, .. }, _) => chat.address_published(&delivery_hash, now),
            (Task::TakePackage { account }, Ok(Some((record, key, package)))) => {
                chat.package_taken(&account, &record, &key, &package, now)
            }
            (Task::FetchAddress { account }, Ok(Some((record, key, _)))) => {
                chat.address_fetched(&account, &record, &key, now)
            }
            (Task::Deliver { id, .. }, Ok(_)) => chat.delivered(id, now),
            (Task::Deliver { id, .. }, Err(why)) => chat.delivery_failed(id, why, now),
            (Task::TakePackage { account } | Task::FetchAddress { account }, Err(why)) => {
                chat.lookup_failed(&account, why, now)
            }
            _ => panic!("answer does not fit"),
        }
        .unwrap()
    }

    /// Sends a text and returns the packet inside the envelope.
    pub fn packet(&mut self, chat: &ChatId, text: &str) -> Vec<u8> {
        let sent = self.chat.send(chat, text).unwrap();
        look_into(&sent.device, &sent.envelope)
    }

    /// The next thing that has to go out, as a packet.
    pub fn next_packet(&mut self) -> Option<Vec<u8>> {
        match self.chat.next_task(NOW).unwrap()? {
            Task::Deliver {
                id, device, envelope, ..
            } => {
                self.chat.delivered(id, NOW).unwrap();
                Some(look_into(&device, &envelope))
            }
            _ => panic!("not a packet"),
        }
    }

    pub fn receive(&mut self, packet: &[u8]) -> Result<Vec<Event>, clearito_chat::ChatError> {
        let envelope = self.envelope(packet);
        self.chat.receive(&envelope, NOW)
    }

    /// Puts a packet for this phone into an envelope.
    pub fn envelope(&self, packet: &[u8]) -> Vec<u8> {
        let keys = envelope_keys(&self.device());
        envelope::wrap(&*(self.make)(), &self.device(), &keys[0].public, packet).unwrap()
    }

    /// Receives a packet that must contain this new, readable message.
    #[track_caller]
    pub fn reads(&mut self, packet: &[u8], text: &str) -> Vec<Event> {
        let events = self.receive(packet).unwrap();
        let found = events
            .iter()
            .any(|e| matches!(e, Event::Message { text: t, .. } if t == text));
        assert!(found, "{text:?} not in {events:?}");
        events
    }

    fn remember_envelope_keys(&self) {
        let sql = "SELECT envelope_private, envelope_public FROM address";
        let row = self.db().query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?)));
        let (private, public) = row.unwrap();
        let device = self.device();
        let keys = EnvelopeKeys {
            device,
            private,
            public,
        };
        ENVELOPE_KEYS.lock().unwrap().push(keys);
    }
}

fn look_into(device: &DeviceId, envelope: &[u8]) -> Vec<u8> {
    let keys = envelope_keys(device).into_iter();
    let keys: Vec<_> = keys.map(|k| Zeroizing::new(k.private)).collect();
    // The library does not matter for envelopes, both suites use the same HPKE except for the cipher.
    let engines: [Box<dyn MlsEngine>; 2] = [
        Box::new(clearito_mls_openmls::OpenMlsEngine::new_0020()),
        Box::new(clearito_mls_openmls::OpenMlsEngine::new_0011()),
    ];
    let packet = engines
        .iter()
        .find_map(|mls| envelope::unwrap(&**mls, device, &keys, envelope).ok());
    packet.expect("a readable envelope")
}

/// Device record, envelope key and, for a new chat, a key package.
pub type Answer = Result<Option<(Vec<u8>, Vec<u8>, Vec<u8>)>, Failure>;

struct Entry {
    device: DeviceId,
    record: Vec<u8>,
    envelope_key: Vec<u8>,
    hash: [u8; 32],
    previous: Option<([u8; 32], i64)>,
    packages: Vec<Vec<u8>>,
}

/// A server in memory with the same rules and errors as the real one.
#[derive(Default)]
pub struct Net {
    pub now: i64,
    accounts: HashMap<AccountId, Entry>,
    pub queues: HashMap<DeviceId, VecDeque<Vec<u8>>>,
    pub deleted: HashSet<AccountId>,
    /// Who sent something with a login.
    pub logins: Vec<AccountId>,
    pub deliveries: usize,
    /// Swaps everything it hands out for one account with that of another one.
    pub swapped: HashMap<AccountId, AccountId>,
}

impl Net {
    pub fn fetch(&mut self, device: &DeviceId) -> Vec<Vec<u8>> {
        self.queues.remove(device).unwrap_or_default().into()
    }

    pub fn waiting(&self, phone: &Phone) -> usize {
        self.queues.get(&phone.device()).map_or(0, |q| q.len())
    }

    /// Throws away what waits for the phone.
    pub fn lose(&mut self, phone: &Phone) -> usize {
        self.fetch(&phone.device()).len()
    }

    fn entry(&mut self, account: &AccountId) -> Result<&mut Entry, Failure> {
        if self.deleted.contains(account) {
            return Err(Failure::Deleted);
        }
        let account = self.swapped.get(account).unwrap_or(account);
        self.accounts.get_mut(account).ok_or(Failure::Unreachable)
    }

    pub fn request(&mut self, by: &mut Phone, task: &Task) -> Answer {
        let now = self.now;
        match task {
            Task::PublishAddress {
                envelope_key,
                delivery_hash,
                keep_previous,
            } => {
                by.remember_envelope_keys();
                assert!(EnvelopeKey::decode(envelope_key).is_ok());
                let own = by.chat.registration().unwrap();
                let old = self.accounts.remove(&own.account);
                let old = old.filter(|old| old.device == own.device);
                let previous = old.as_ref().filter(|_| *keep_previous).and_then(|old| {
                    match old.hash == *delivery_hash {
                        true => old.previous,
                        false => Some((old.hash, now + 7 * DAY)),
                    }
                });
                let packages = match old {
                    Some(old) => old.packages,
                    None => {
                        let mut packages = by.chat.key_packages(1, true).unwrap();
                        packages.extend(by.chat.key_packages(3, false).unwrap());
                        packages
                    }
                };
                let entry = Entry {
                    device: own.device,
                    record: own.record,
                    envelope_key: envelope_key.clone(),
                    hash: *delivery_hash,
                    previous,
                    packages,
                };
                self.accounts.insert(own.account, entry);
                Ok(None)
            }
            Task::TakePackage { account } => {
                let entry = self.entry(account)?;
                // The first one is the last resort.
                let package = match entry.packages.len() {
                    1 => entry.packages[0].clone(),
                    _ => entry.packages.pop().unwrap(),
                };
                Ok(Some((entry.record.clone(), entry.envelope_key.clone(), package)))
            }
            Task::FetchAddress { account } => {
                let entry = self.entry(account)?;
                Ok(Some((entry.record.clone(), entry.envelope_key.clone(), vec![])))
            }
            Task::Deliver {
                device,
                delivery_key,
                envelope,
                ..
            } => {
                assert!(SIZES.contains(&envelope.len()));
                let entry = self.accounts.values().find(|e| e.device == *device);
                let entry = entry.ok_or(Failure::Unreachable)?;
                if let Some(key) = delivery_key {
                    let hash: [u8; 32] = Sha256::digest(key).into();
                    let previous = entry.previous.filter(|(_, until)| *until > now);
                    if hash != entry.hash && previous.is_none_or(|(old, _)| old != hash) {
                        return Err(Failure::DeliveryKeyInvalid);
                    }
                } else {
                    self.logins.push(by.account());
                }
                self.deliveries += 1;
                self.queues
                    .entry(*device)
                    .or_default()
                    .push_back(envelope.clone());
                Ok(None)
            }
        }
    }
}

/// Lets both phones work until nothing is left to do.
pub fn settle(net: &mut Net, a: &mut Phone, b: &mut Phone, now: i64) {
    loop {
        a.work(net, now);
        b.work(net, now);
        if net.waiting(a) + net.waiting(b) == 0 {
            return;
        }
    }
}

/// Two phones with names that know the server, but not each other.
pub fn strangers(make: Make) -> (Net, Phone, Phone) {
    let mut net = Net::default();
    let mut a = Phone::with_account(make, None, "Anna");
    let mut b = Phone::with_account(make, None, "Ben");
    settle(&mut net, &mut a, &mut b, NOW);
    (net, a, b)
}

/// Somebody with a modified app who claims to be `account`. The real server does not know their key.
pub fn impostor(make: Make, account: AccountId) -> Phone {
    let mut phone = Phone::with_account(make, Some(account), "Mallory");
    phone.work(&mut Net::default(), NOW);
    phone
}

/// A has asked and B has accepted.
pub fn friends(make: Make) -> (Net, Phone, Phone) {
    let (mut net, mut a, mut b) = strangers(make);
    a.chat.request(&b.account(), None, NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    b.chat.accept(&a.account(), NOW).unwrap();
    settle(&mut net, &mut a, &mut b, NOW);
    (net, a, b)
}

/// Both sides have read a message from the other.
pub fn connected(make: Make) -> (Phone, Phone, ChatId) {
    let (_, mut a, mut b) = friends(make);
    let id = a.chat.chat_with(&b.account()).unwrap().unwrap();
    let p = a.packet(&id, "hello");
    b.reads(&p, "hello");
    let p = b.packet(&id, "hi");
    a.reads(&p, "hi");
    (a, b, id)
}

/// Declares the tests once per cipher suite.
#[macro_export]
macro_rules! for_all_suites {
    ($($name:ident)*) => {
        mod openmls_0020 {
            $(#[test] fn $name() {
                super::$name(|| Box::new(clearito_mls_openmls::OpenMlsEngine::new_0020()));
            })*
        }
        mod openmls_0011 {
            $(#[test] fn $name() {
                super::$name(|| Box::new(clearito_mls_openmls::OpenMlsEngine::new_0011()));
            })*
        }
    };
}
