//! Kotlin bindings for the core. Ids are hexadecimal text.

use std::fmt::Display;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use clearito_chat::{ChatEngine, ChatError};
use clearito_mls_openmls::OpenMlsEngine;
use clearito_wire::api::{from_hex, to_hex};
use clearito_wire::{Invitation, InvitationError};

uniffi::setup_scaffolding!();

const DATABASE: &str = "clearito.db";
/// How long the app shows a code before it makes a new one.
const CODE_SHOWN: i64 = 10 * 60;

/// The cipher suite of every chat. Changing it makes existing databases unreadable.
fn new_engine() -> OpenMlsEngine {
    OpenMlsEngine::new_0020()
}

#[derive(Debug, uniffi::Error)]
#[uniffi(flat_error)]
pub enum KernError {
    /// The database did not work, for example because the disk is full. The same call can succeed later.
    Temporary(String),
    /// Trying again gives the same result.
    Failed(String),
    ReservedName,
    TooManyLinks,
    /// The contact has to be unblocked first.
    Blocked,
    /// The text is no invitation to clearito.
    NotClearito,
    /// The invitation was made by a newer version of the app.
    NewerVersion,
    DamagedInvitation,
}

impl Display for KernError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KernError::Temporary(text) | KernError::Failed(text) => f.write_str(text),
            other => write!(f, "{other:?}"),
        }
    }
}

impl std::error::Error for KernError {}

fn failed(e: impl Display) -> KernError {
    KernError::Failed(e.to_string())
}

impl From<ChatError> for KernError {
    fn from(e: ChatError) -> Self {
        match e {
            ChatError::ReservedName => KernError::ReservedName,
            ChatError::TooManyLinks => KernError::TooManyLinks,
            ChatError::Blocked => KernError::Blocked,
            e if e.is_temporary() => KernError::Temporary(e.to_string()),
            e => failed(e),
        }
    }
}

impl From<InvitationError> for KernError {
    fn from(e: InvitationError) -> Self {
        match e {
            InvitationError::NotClearito => KernError::NotClearito,
            InvitationError::NewerVersion => KernError::NewerVersion,
            InvitationError::Damaged => KernError::DamagedInvitation,
        }
    }
}

#[derive(uniffi::Record)]
pub struct StoredMessage {
    pub id: String,
    pub mine: bool,
    pub text: String,
}

#[derive(Debug, uniffi::Enum)]
pub enum Event {
    ContactsChanged,
    Message { chat: String, id: String, text: String },
    Duplicate,
    Ignored,
}

impl From<clearito_chat::Event> for Event {
    fn from(event: clearito_chat::Event) -> Self {
        use clearito_chat::Event as E;
        match event {
            E::ContactsChanged => Event::ContactsChanged,
            E::Message { chat, id, text } => Event::Message {
                chat: hex(&chat),
                id: hex(&id),
                text,
            },
            E::Duplicate => Event::Duplicate,
            E::Ignored => Event::Ignored,
        }
    }
}

fn hex(id: &[u8; 16]) -> String {
    to_hex(id)
}

fn unhex(text: &str) -> Result<[u8; 16], KernError> {
    from_hex(text).ok_or_else(|| failed("not an id"))
}

/// One per process. Holds the account, the chats and every private key.
#[derive(uniffi::Object)]
pub struct Core(Mutex<ChatEngine>);

impl Core {
    fn engine(&self) -> MutexGuard<'_, ChatEngine> {
        // The engine keeps no state in memory that a panic could have left half done.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AccountState {
    None,
    /// Keys exist, but the server has not confirmed them.
    Pending,
    Active,
    /// Another phone uses the account now.
    Replaced,
    Deleted,
    /// The server does not know the account.
    Unknown,
}

/// Translates between two enums with the same variants.
macro_rules! same {
    ($name:ident: $($variant:ident)*) => {
        impl From<clearito_chat::$name> for $name {
            fn from(value: clearito_chat::$name) -> Self {
                match value { $(clearito_chat::$name::$variant => $name::$variant,)* }
            }
        }
        impl From<$name> for clearito_chat::$name {
            fn from(value: $name) -> Self {
                match value { $($name::$variant => clearito_chat::$name::$variant,)* }
            }
        }
    };
}
same! { AccountState: None Pending Active Replaced Deleted Unknown }

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ContactState {
    Requested,
    Incoming,
    Accepted,
    Declined,
    Blocked,
}
same! { ContactState: Requested Incoming Accepted Declined Blocked }

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum InvitationKind {
    /// A QR code, shown to somebody nearby.
    Code,
    /// Sent to somebody.
    Link,
}
same! { InvitationKind: Code Link }

/// What opening an invitation led to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Opened {
    OwnAccount,
    AlreadyVerified,
    Verified,
    /// The rest needs the server.
    Requested,
}
same! { Opened: OwnAccount AlreadyVerified Verified Requested }

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Contact {
    pub account: String,
    /// The name they chose, if it is known and allowed.
    pub name: Option<String>,
    pub reserved_name: bool,
    /// The name the user gave them.
    pub own_name: Option<String>,
    pub state: ContactState,
    pub verified: bool,
    pub new_phone: bool,
    pub gone: bool,
    pub key_mismatch: bool,
    pub may_repeat: bool,
}

impl From<clearito_chat::Contact> for Contact {
    fn from(c: clearito_chat::Contact) -> Self {
        Contact {
            account: hex(&c.account),
            name: c.name,
            reserved_name: c.reserved_name,
            own_name: c.own_name,
            state: c.state.into(),
            verified: c.verified,
            new_phone: c.new_phone,
            gone: c.gone,
            key_mismatch: c.key_mismatch,
            may_repeat: c.may_repeat,
        }
    }
}

#[derive(uniffi::Record)]
pub struct InvitationLink {
    pub link: String,
    /// How long to show it.
    pub open_until: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OpenLink {
    pub id: i64,
    pub expires: i64,
}

/// Something for the server.
#[derive(uniffi::Enum)]
pub enum Task {
    /// Report with `address_published`.
    PublishAddress {
        envelope_key: Vec<u8>,
        delivery_hash: Vec<u8>,
        keep_previous: bool,
    },
    /// Report with `package_taken` or `lookup_failed`.
    TakePackage { account: String },
    /// Report with `address_fetched` or `lookup_failed`.
    FetchAddress { account: String },
    /// Report with `delivered` or `delivery_failed`. Without a delivery key it needs a login.
    Deliver {
        id: i64,
        device: String,
        delivery_key: Option<Vec<u8>>,
        envelope: Vec<u8>,
    },
}

impl From<clearito_chat::Task> for Task {
    fn from(task: clearito_chat::Task) -> Self {
        use clearito_chat::Task as T;
        match task {
            T::PublishAddress {
                envelope_key,
                delivery_hash,
                keep_previous,
            } => Task::PublishAddress {
                envelope_key,
                delivery_hash: delivery_hash.into(),
                keep_previous,
            },
            T::TakePackage { account } => Task::TakePackage {
                account: hex(&account),
            },
            T::FetchAddress { account } => Task::FetchAddress {
                account: hex(&account),
            },
            T::Deliver {
                id,
                device,
                delivery_key,
                envelope,
            } => Task::Deliver {
                id,
                device: hex(&device),
                delivery_key: delivery_key.map(Vec::from),
                envelope,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Failure {
    DeliveryKeyInvalid,
    Unreachable,
    Deleted,
    TooMany { retry_after: i64 },
}

impl From<Failure> for clearito_chat::Failure {
    fn from(why: Failure) -> Self {
        match why {
            Failure::DeliveryKeyInvalid => clearito_chat::Failure::DeliveryKeyInvalid,
            Failure::Unreachable => clearito_chat::Failure::Unreachable,
            Failure::Deleted => clearito_chat::Failure::Deleted,
            Failure::TooMany { retry_after } => clearito_chat::Failure::TooMany { retry_after },
        }
    }
}

/// A message on its way to the other phone.
#[derive(uniffi::Record)]
pub struct Outgoing {
    pub device: String,
    pub delivery_key: Vec<u8>,
    pub envelope: Vec<u8>,
}

/// What the server gets to know when an account is created or recovered.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Registration {
    pub account: String,
    pub device: String,
    pub login_key: Vec<u8>,
    pub record: Vec<u8>,
}

impl From<clearito_chat::Registration> for Registration {
    fn from(r: clearito_chat::Registration) -> Self {
        Registration {
            account: hex(&r.account),
            device: hex(&r.device),
            login_key: r.login_key.into(),
            record: r.record,
        }
    }
}

/// The other side of a chat.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Peer {
    pub account: String,
    pub device: String,
    pub account_key: Vec<u8>,
}

#[uniffi::export]
impl Core {
    /// Opens or creates the database in `dir`. `key` has 32 bytes.
    #[uniffi::constructor]
    pub fn open(dir: String, key: Vec<u8>) -> Result<Self, KernError> {
        let key = key.try_into().map_err(|_| failed("the key needs 32 bytes"))?;
        let path = Path::new(&dir).join(DATABASE);
        Ok(Self(Mutex::new(ChatEngine::open(
            &path,
            &key,
            Box::new(new_engine()),
        )?)))
    }

    pub fn account_state(&self) -> Result<AccountState, KernError> {
        Ok(self.engine().account_state()?.into())
    }

    /// Creates new keys, for a new account or for `existing` after a recovery.
    pub fn prepare_account(&self, existing: Option<String>) -> Result<Registration, KernError> {
        let existing = existing.map(|id| unhex(&id)).transpose()?;
        Ok(self.engine().prepare_account(existing)?.into())
    }

    pub fn registration(&self) -> Result<Registration, KernError> {
        Ok(self.engine().registration()?.into())
    }

    pub fn set_account_state(&self, state: AccountState) -> Result<(), KernError> {
        Ok(self.engine().set_account_state(state.into())?)
    }

    pub fn sign_login(&self, nonce: Vec<u8>) -> Result<Vec<u8>, KernError> {
        let nonce = nonce.try_into().map_err(|_| failed("the nonce needs 32 bytes"))?;
        Ok(self.engine().sign_login(&nonce)?.into())
    }

    /// Returns the name as it was stored, without invisible characters.
    pub fn set_name(&self, name: String) -> Result<String, KernError> {
        Ok(self.engine().set_name(&name)?)
    }

    pub fn name(&self) -> Result<Option<String>, KernError> {
        Ok(self.engine().name()?)
    }

    pub fn last_resort_due(&self, now: i64) -> Result<bool, KernError> {
        Ok(self.engine().last_resort_due(now)?)
    }

    pub fn last_resort_uploaded(&self, now: i64) -> Result<(), KernError> {
        Ok(self.engine().last_resort_uploaded(now)?)
    }

    /// Whether the user has decided if others may find the account by its number.
    pub fn findable_answered(&self) -> Result<bool, KernError> {
        Ok(self.engine().findable_answered()?)
    }

    pub fn set_findable_answered(&self) -> Result<(), KernError> {
        Ok(self.engine().set_findable_answered()?)
    }

    pub fn key_packages(&self, count: u32, last_resort: bool) -> Result<Vec<Vec<u8>>, KernError> {
        Ok(self.engine().key_packages(count as usize, last_resort)?)
    }

    /// Everybody except those who were declined.
    pub fn contacts(&self, now: i64) -> Result<Vec<Contact>, KernError> {
        let contacts = self.engine().contacts(now)?;
        Ok(contacts.into_iter().map(Contact::from).collect())
    }

    /// The chat in use with a contact.
    pub fn chat_with(&self, account: String) -> Result<Option<String>, KernError> {
        Ok(self.engine().chat_with(&unhex(&account)?)?.map(|chat| hex(&chat)))
    }

    /// Asks somebody to become a contact.
    pub fn request(&self, account: String, own_name: Option<String>, now: i64) -> Result<(), KernError> {
        Ok(self
            .engine()
            .request(&unhex(&account)?, own_name.as_deref(), now)?)
    }

    pub fn accept(&self, account: String, now: i64) -> Result<(), KernError> {
        Ok(self.engine().accept(&unhex(&account)?, now)?)
    }

    pub fn decline(&self, account: String, now: i64) -> Result<(), KernError> {
        Ok(self.engine().decline(&unhex(&account)?, now)?)
    }

    pub fn rename(&self, account: String, own_name: Option<String>) -> Result<(), KernError> {
        Ok(self.engine().rename(&unhex(&account)?, own_name.as_deref())?)
    }

    pub fn block(&self, account: String, now: i64) -> Result<(), KernError> {
        Ok(self.engine().block(&unhex(&account)?, now)?)
    }

    pub fn unblock(&self, account: String, now: i64) -> Result<(), KernError> {
        Ok(self.engine().unblock(&unhex(&account)?, now)?)
    }

    /// `base` is the address of the server, without a slash at the end.
    pub fn invite(&self, kind: InvitationKind, base: String, now: i64) -> Result<InvitationLink, KernError> {
        let invitation = self.engine().invite(kind.into(), now)?;
        let shown = match kind {
            InvitationKind::Code => CODE_SHOWN,
            InvitationKind::Link => clearito_chat::LINK_VALID,
        };
        Ok(InvitationLink {
            link: invitation.link(&base),
            open_until: now + shown,
        })
    }

    /// Whether nobody has used an own invitation yet.
    pub fn invitation_is_open(&self, link: String, now: i64) -> Result<bool, KernError> {
        let invitation = Invitation::parse(&link)?;
        Ok(self.engine().invitation_is_open(&invitation.secret, now)?)
    }

    pub fn open_links(&self, now: i64) -> Result<Vec<OpenLink>, KernError> {
        let links = self.engine().open_links(now)?;
        Ok(links
            .into_iter()
            .map(|link| OpenLink {
                id: link.id,
                expires: link.expires,
            })
            .collect())
    }

    pub fn withdraw(&self, id: i64) -> Result<(), KernError> {
        Ok(self.engine().withdraw(id)?)
    }

    /// `text` is what was scanned or the link that was opened.
    pub fn open_invitation(&self, text: String, now: i64) -> Result<Opened, KernError> {
        let invitation = Invitation::parse(&text)?;
        Ok(self.engine().open_invitation(&invitation, now)?.into())
    }

    /// What to do next, if anything.
    pub fn next_task(&self, now: i64) -> Result<Option<Task>, KernError> {
        Ok(self.engine().next_task(now)?.map(Task::from))
    }

    /// For the start of a run, when no other run is active.
    pub fn release_tasks(&self) -> Result<(), KernError> {
        Ok(self.engine().release_tasks()?)
    }

    pub fn address_published(&self, delivery_hash: Vec<u8>, now: i64) -> Result<(), KernError> {
        let hash = delivery_hash
            .try_into()
            .map_err(|_| failed("the hash needs 32 bytes"))?;
        Ok(self.engine().address_published(&hash, now)?)
    }

    /// The server has no address of this phone.
    pub fn address_missing(&self) -> Result<(), KernError> {
        Ok(self.engine().address_missing()?)
    }

    pub fn package_taken(
        &self,
        account: String,
        record: Vec<u8>,
        envelope_key: Vec<u8>,
        package: Vec<u8>,
        now: i64,
    ) -> Result<(), KernError> {
        let account = unhex(&account)?;
        Ok(self
            .engine()
            .package_taken(&account, &record, &envelope_key, &package, now)?)
    }

    pub fn address_fetched(
        &self,
        account: String,
        record: Vec<u8>,
        envelope_key: Vec<u8>,
        now: i64,
    ) -> Result<(), KernError> {
        let account = unhex(&account)?;
        Ok(self
            .engine()
            .address_fetched(&account, &record, &envelope_key, now)?)
    }

    pub fn delivered(&self, id: i64, now: i64) -> Result<(), KernError> {
        Ok(self.engine().delivered(id, now)?)
    }

    pub fn delivery_failed(&self, id: i64, why: Failure, now: i64) -> Result<(), KernError> {
        Ok(self.engine().delivery_failed(id, why.into(), now)?)
    }

    pub fn lookup_failed(&self, account: String, why: Failure, now: i64) -> Result<(), KernError> {
        Ok(self.engine().lookup_failed(&unhex(&account)?, why.into(), now)?)
    }

    pub fn peer(&self, chat: String) -> Result<Peer, KernError> {
        let peer = self.engine().peer(&unhex(&chat)?)?;
        Ok(Peer {
            account: hex(&peer.account),
            device: hex(&peer.device),
            account_key: peer.account_key,
        })
    }

    pub fn send(&self, chat: String, text: String) -> Result<Outgoing, KernError> {
        let sent = self.engine().send(&unhex(&chat)?, &text)?;
        Ok(Outgoing {
            device: hex(&sent.device),
            delivery_key: sent.delivery_key.into(),
            envelope: sent.envelope,
        })
    }

    /// After `Failed` the envelope is useless and can be deleted, after `Temporary` it has to be kept.
    pub fn receive(&self, envelope: Vec<u8>, now: i64) -> Result<Vec<Event>, KernError> {
        let events = self.engine().receive(&envelope, now)?;
        Ok(events.into_iter().map(Event::from).collect())
    }

    pub fn history(&self, chat: String) -> Result<Vec<StoredMessage>, KernError> {
        let messages = self.engine().history(&unhex(&chat)?)?;
        Ok(messages
            .into_iter()
            .map(|m| StoredMessage {
                id: hex(&m.id),
                mine: m.mine,
                text: m.text,
            })
            .collect())
    }

    pub fn round(&self, chat: String) -> Result<u64, KernError> {
        Ok(self.engine().round(&unhex(&chat)?)?)
    }
}

/// The number in the form the server expects, or nothing if it is not a German mobile number.
#[uniffi::export]
pub fn german_mobile(input: String) -> Option<String> {
    clearito_wire::german_mobile(&input)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Error)]
pub enum NameError {
    Empty,
    TooLong,
}

impl Display for NameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for NameError {}

/// The name without invisible characters, as it would be stored.
#[uniffi::export]
pub fn clean_name(input: String) -> Result<String, NameError> {
    clearito_wire::clean_name(&input).map_err(|e| match e {
        clearito_wire::NameError::Empty => NameError::Empty,
        clearito_wire::NameError::TooLong => NameError::TooLong,
    })
}

/// Whether a name could pass for clearito itself.
#[uniffi::export]
pub fn is_reserved(name: String) -> bool {
    clearito_wire::is_reserved(&name)
}

/// When the account is deleted if the app is not opened again after `now`.
#[uniffi::export]
pub fn deletion_time_from(now: i64) -> i64 {
    clearito_wire::deletion_time(clearito_wire::month_of(now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_survive_conversion() {
        let id = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 255];
        assert_eq!(unhex(&hex(&id)).unwrap(), id);
        for bad in [
            "",
            "00",
            "+0000000000000000000000000000001",
            &"g".repeat(32),
            &"0".repeat(33),
        ] {
            assert!(unhex(bad).is_err(), "{bad}");
        }
    }

    const NOW: i64 = 1_800_000_000;

    struct Phone {
        dir: tempfile::TempDir,
        core: Core,
        packages: Vec<Vec<u8>>,
        envelope_key: Vec<u8>,
    }

    impl Phone {
        fn new(name: &str) -> Phone {
            let dir = tempfile::tempdir().unwrap();
            let core = Core::open(dir.path().to_str().unwrap().into(), vec![1; 32]).unwrap();
            core.prepare_account(None).unwrap();
            core.set_account_state(AccountState::Active).unwrap();
            core.set_name(name.into()).unwrap();
            let Some(Task::PublishAddress {
                envelope_key,
                delivery_hash,
                ..
            }) = core.next_task(NOW).unwrap()
            else {
                panic!("the address comes first")
            };
            core.address_published(delivery_hash, NOW).unwrap();
            let packages = core.key_packages(2, false).unwrap();
            Phone {
                dir,
                core,
                packages,
                envelope_key,
            }
        }

        fn account(&self) -> String {
            self.core.registration().unwrap().account
        }

        /// Does everything there is to do and returns the envelopes for `other`.
        fn work(&self, other: &Phone) -> Vec<Vec<u8>> {
            let mut out = Vec::new();
            while let Some(task) = self.core.next_task(NOW).unwrap() {
                match task {
                    Task::TakePackage { account } => {
                        let record = other.core.registration().unwrap().record;
                        let (key, package) = (other.envelope_key.clone(), other.packages[0].clone());
                        self.core
                            .package_taken(account, record, key, package, NOW)
                            .unwrap();
                    }
                    Task::FetchAddress { account } => {
                        let record = other.core.registration().unwrap().record;
                        let key = other.envelope_key.clone();
                        self.core.address_fetched(account, record, key, NOW).unwrap();
                    }
                    Task::Deliver { id, envelope, .. } => {
                        out.push(envelope);
                        self.core.delivered(id, NOW).unwrap();
                    }
                    _ => panic!("unexpected task"),
                }
            }
            out
        }

        fn receive(&self, envelopes: Vec<Vec<u8>>) -> Vec<Event> {
            let events = envelopes
                .into_iter()
                .flat_map(|e| self.core.receive(e, NOW).unwrap());
            events.collect()
        }
    }

    /// B has scanned the code of A.
    fn connected() -> (Phone, Phone, String) {
        let (a, b) = (Phone::new("Anna"), Phone::new("Ben"));
        let code = a
            .core
            .invite(InvitationKind::Code, "https://example.org".into(), NOW);
        let code = code.unwrap();
        assert_eq!(code.open_until, NOW + 600);
        assert_eq!(
            b.core.open_invitation(code.link.clone(), NOW).unwrap(),
            Opened::Requested
        );
        assert!(a.core.invitation_is_open(code.link.clone(), NOW).unwrap());
        a.receive(b.work(&a));
        let answer = a.work(&b);
        assert!(!a.core.invitation_is_open(code.link, NOW).unwrap());
        b.receive(answer);
        a.receive(b.work(&a));
        let chat = a.core.chat_with(b.account()).unwrap().unwrap();
        (a, b, chat)
    }

    #[test]
    fn contacts_through_the_bindings() {
        let (a, b, chat) = connected();
        for (me, other, name) in [(&a, &b, "Ben"), (&b, &a, "Anna")] {
            let contacts = me.core.contacts(NOW).unwrap();
            assert_eq!(contacts.len(), 1);
            assert_eq!(contacts[0].account, other.account());
            assert_eq!(contacts[0].name.as_deref(), Some(name));
            assert_eq!(contacts[0].state, ContactState::Accepted);
            assert!(contacts[0].verified);
        }
        let sent = a.core.send(chat.clone(), "hi".into()).unwrap();
        assert_eq!(sent.device, b.core.registration().unwrap().device);
        let events = b.receive(vec![sent.envelope]);
        assert!(matches!(&events[..], [Event::Message { text, .. }] if text == "hi"));
        assert_eq!(b.core.history(chat.clone()).unwrap().len(), 1);
        assert_eq!(b.core.peer(chat.clone()).unwrap().account, a.account());
        assert_eq!(a.core.round(chat.clone()).unwrap(), b.core.round(chat).unwrap());
    }

    #[test]
    fn errors_say_what_to_do() {
        let (a, b, _) = connected();
        assert!(matches!(
            a.core.set_name("clearito Team".into()),
            Err(KernError::ReservedName)
        ));
        a.core.block(b.account(), NOW).unwrap();
        assert!(matches!(
            a.core.request(b.account(), None, NOW),
            Err(KernError::Blocked)
        ));
        let open = |text: &str| a.core.open_invitation(text.into(), NOW);
        assert!(matches!(open("https://example.org"), Err(KernError::NotClearito)));
        assert!(matches!(
            open("https://example.org/i#AQ"),
            Err(KernError::DamagedInvitation)
        ));
        assert!(matches!(
            open("https://example.org/i#Ag"),
            Err(KernError::NewerVersion)
        ));
        for _ in 0..20 {
            a.core.invite(InvitationKind::Link, "x".into(), NOW).unwrap();
        }
        assert_eq!(a.core.open_links(NOW).unwrap().len(), 20);
        let one_more = a.core.invite(InvitationKind::Link, "x".into(), NOW);
        assert!(matches!(one_more, Err(KernError::TooManyLinks)));
    }

    /// The app may only delete an envelope from the server if trying again is pointless.
    #[test]
    fn only_temporary_errors_are_worth_another_try() {
        let (a, b, chat) = connected();
        let envelope = a.core.send(chat.clone(), "kept".into()).unwrap().envelope;

        let other = clearito_chat::db::open(&b.dir.path().join(DATABASE), &[1; 32]).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let result = b.core.receive(envelope.clone(), NOW);
        assert!(matches!(result, Err(KernError::Temporary(_))));
        other.execute_batch("ROLLBACK").unwrap();
        b.core.receive(envelope, NOW).unwrap();
        assert_eq!(b.core.history(chat).unwrap()[0].text, "kept");

        let result = b.core.receive(vec![1, 2, 3], NOW);
        assert!(matches!(result, Err(KernError::Failed(_))));
    }
}
