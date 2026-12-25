//! Who may write to whom. The states and the reasons are in docs/adr/0006-contacts.md.

use clearito_mls_api::{AccountId, ChatId, DeviceId, MlsEngine, MlsError, Peer};
use clearito_wire::{NameError, clean_name, is_reserved};
use rusqlite::{Connection, OptionalExtension, Row as SqlRow, Transaction, params};

use crate::content::{Card, Content, MessageId};
use crate::engine::{ChatEngine, ChatError, Event, delete_chat, hash, store, write};
use crate::held::{self, Held};
use crate::tasks::{self, Kind};
use crate::{account, address, invitations};

const DAY: i64 = 86_400;
/// A request can be repeated after this time, and a declined one is ignored for as long.
const REQUEST_AGAIN: i64 = 7 * DAY;
const MAX_INCOMING: i64 = 100;
const MAX_NAME: usize = 40;
/// How long to wait for a new card before asking for it again.
const CARD_WAIT: i64 = DAY;

pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS contacts (
        account BLOB PRIMARY KEY, state TEXT NOT NULL, since INTEGER NOT NULL,
        account_key BLOB, device BLOB, chat BLOB, request_chat BLOB,
        name TEXT, reserved_name INTEGER NOT NULL DEFAULT 0, own_name TEXT,
        verified INTEGER NOT NULL DEFAULT 0, new_phone INTEGER NOT NULL DEFAULT 0,
        gone INTEGER NOT NULL DEFAULT 0, key_mismatch INTEGER NOT NULL DEFAULT 0,
        confirmed INTEGER NOT NULL DEFAULT 0, was_accepted INTEGER NOT NULL DEFAULT 0,
        card_version INTEGER NOT NULL DEFAULT 0, sent_version INTEGER NOT NULL DEFAULT 0,
        delivery_key BLOB, envelope_key BLOB,
        requested_at INTEGER NOT NULL DEFAULT 0, fingerprint BLOB, secret BLOB,
        route TEXT NOT NULL DEFAULT 'ok', route_due INTEGER NOT NULL DEFAULT 0,
        locked_until INTEGER NOT NULL DEFAULT 0
    ) STRICT;";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactState {
    /// Asked, no answer yet.
    Requested,
    /// They asked.
    Incoming,
    Accepted,
    /// Only remembered to ignore repeated requests.
    Declined,
    Blocked,
}

impl ContactState {
    const STORED: [(ContactState, &str); 5] = [
        (ContactState::Requested, "requested"),
        (ContactState::Incoming, "incoming"),
        (ContactState::Accepted, "accepted"),
        (ContactState::Declined, "declined"),
        (ContactState::Blocked, "blocked"),
    ];
}

/// What the app shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    pub account: AccountId,
    /// The name they chose. Missing if it is not known yet or not allowed.
    pub name: Option<String>,
    /// They chose a name that could pass for clearito itself.
    pub reserved_name: bool,
    /// The name the user gave them. Nobody else gets to know it.
    pub own_name: Option<String>,
    pub state: ContactState,
    /// The account key was compared with a code or a link.
    pub verified: bool,
    /// They use another phone, which has not been checked.
    pub new_phone: bool,
    /// The account was deleted.
    pub gone: bool,
    /// The server handed out another key than the one in the invitation.
    pub key_mismatch: bool,
    pub may_repeat: bool,
}

/// Whether envelopes can be delivered, and what to do if not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    Ok,
    /// Look the address up, then ask for a card.
    KeyInvalid,
    /// Look the address up, they may have a new phone.
    Unreachable,
    /// Asked for a card. Everything else waits.
    CardWanted,
    /// Look up whether the server knows the key of an invitation.
    CheckKey,
}

impl Route {
    const STORED: [(Route, &str); 5] = [
        (Route::Ok, "ok"),
        (Route::KeyInvalid, "key_invalid"),
        (Route::Unreachable, "unreachable"),
        (Route::CardWanted, "card_wanted"),
        (Route::CheckKey, "check_key"),
    ];

    pub fn needs_lookup(self) -> bool {
        matches!(self, Route::KeyInvalid | Route::Unreachable | Route::CheckKey)
    }
}

/// One row of `contacts`.
pub(crate) struct Row {
    pub account: AccountId,
    pub state: ContactState,
    /// When the state began.
    since: i64,
    pub account_key: Option<Vec<u8>>,
    pub device: Option<DeviceId>,
    /// The chat in use.
    pub chat: Option<ChatId>,
    /// The chat of an own request, until it is clear which chat both sides use.
    pub request_chat: Option<ChatId>,
    name: Option<String>,
    reserved_name: bool,
    pub own_name: Option<String>,
    pub verified: bool,
    pub new_phone: bool,
    pub gone: bool,
    pub key_mismatch: bool,
    /// The other side knows that both are contacts, and in which chat.
    pub confirmed: bool,
    was_accepted: bool,
    card_version: u32,
    /// The version of the own card that they were sent last.
    pub sent_version: u32,
    pub delivery_key: Option<[u8; 32]>,
    pub envelope_key: Option<Vec<u8>>,
    requested_at: i64,
    /// From an invitation: what the account key has to match, and what proves the invitation.
    pub fingerprint: Option<[u8; 32]>,
    pub secret: Option<[u8; 16]>,
    pub route: Route,
    pub route_due: i64,
    pub locked_until: i64,
}

const COLUMNS: &str = "account, state, since, account_key, device, chat, request_chat, name, reserved_name,
    own_name, verified, new_phone, gone, key_mismatch, confirmed, was_accepted, card_version, sent_version,
    delivery_key, envelope_key, requested_at, fingerprint, secret, route, route_due, locked_until";

fn read(r: &SqlRow) -> rusqlite::Result<Row> {
    let (state, route): (String, String) = (r.get(1)?, r.get(23)?);
    let state = ContactState::STORED.iter().find(|(_, name)| *name == state);
    let route = Route::STORED.iter().find(|(_, name)| *name == route);
    Ok(Row {
        account: r.get(0)?,
        // Written by a newer version of the app: nothing gets through is the safe choice.
        state: state.map_or(ContactState::Blocked, |(state, _)| *state),
        since: r.get(2)?,
        account_key: r.get(3)?,
        device: r.get(4)?,
        chat: r.get(5)?,
        request_chat: r.get(6)?,
        name: r.get(7)?,
        reserved_name: r.get(8)?,
        own_name: r.get(9)?,
        verified: r.get(10)?,
        new_phone: r.get(11)?,
        gone: r.get(12)?,
        key_mismatch: r.get(13)?,
        confirmed: r.get(14)?,
        was_accepted: r.get(15)?,
        card_version: r.get(16)?,
        sent_version: r.get(17)?,
        delivery_key: r.get(18)?,
        envelope_key: r.get(19)?,
        requested_at: r.get(20)?,
        fingerprint: r.get(21)?,
        secret: r.get(22)?,
        route: route.map_or(Route::Ok, |(route, _)| *route),
        route_due: r.get(24)?,
        locked_until: r.get(25)?,
    })
}

fn stored<T: PartialEq>(table: &[(T, &'static str)], value: &T) -> &'static str {
    let found = table.iter().find(|(known, _)| known == value);
    found.expect("every value has a name").1
}

impl Row {
    pub fn new(account: AccountId, state: ContactState, now: i64) -> Row {
        Row {
            account,
            state,
            since: now,
            account_key: None,
            device: None,
            chat: None,
            request_chat: None,
            name: None,
            reserved_name: false,
            own_name: None,
            verified: false,
            new_phone: false,
            gone: false,
            key_mismatch: false,
            confirmed: false,
            was_accepted: false,
            card_version: 0,
            sent_version: 0,
            delivery_key: None,
            envelope_key: None,
            requested_at: 0,
            fingerprint: None,
            secret: None,
            route: Route::Ok,
            route_due: 0,
            locked_until: 0,
        }
    }

    pub fn load(tx: &Connection, account: &AccountId) -> Result<Option<Row>, ChatError> {
        let sql = format!("SELECT {COLUMNS} FROM contacts WHERE account = ?1");
        Ok(tx.query_row(&sql, [account], read).optional()?)
    }

    fn load_all(tx: &Connection) -> Result<Vec<Row>, ChatError> {
        let sql = format!("SELECT {COLUMNS} FROM contacts ORDER BY since DESC, account");
        let mut query = tx.prepare(&sql)?;
        Ok(query.query_map([], read)?.collect::<Result<_, _>>()?)
    }

    /// The next contact whose address has to be looked up.
    pub fn next_lookup(tx: &Connection, now: i64) -> Result<Option<Row>, ChatError> {
        // They did not send a card, so look again whether something has changed.
        tx.execute(
            "UPDATE contacts SET route = 'key_invalid' WHERE route = 'card_wanted' AND route_due <= ?1",
            [now],
        )?;
        let sql = format!(
            "SELECT {COLUMNS} FROM contacts WHERE route IN ('key_invalid', 'unreachable', 'check_key')
             AND route_due <= ?1 AND locked_until <= ?1 ORDER BY route_due LIMIT 1"
        );
        Ok(tx.query_row(&sql, [now], read).optional()?)
    }

    pub fn save(&self, tx: &Connection) -> Result<(), ChatError> {
        let marks = vec!["?"; COLUMNS.split(',').count()].join(", ");
        tx.execute(
            &format!("INSERT OR REPLACE INTO contacts ({COLUMNS}) VALUES ({marks})"),
            params![
                self.account,
                stored(&ContactState::STORED, &self.state),
                self.since,
                self.account_key,
                self.device,
                self.chat,
                self.request_chat,
                self.name,
                self.reserved_name,
                self.own_name,
                self.verified,
                self.new_phone,
                self.gone,
                self.key_mismatch,
                self.confirmed,
                self.was_accepted,
                self.card_version,
                self.sent_version,
                self.delivery_key,
                self.envelope_key,
                self.requested_at,
                self.fingerprint,
                self.secret,
                stored(&Route::STORED, &self.route),
                self.route_due,
                self.locked_until,
            ],
        )?;
        Ok(())
    }

    fn may_repeat(&self, now: i64) -> bool {
        self.state == ContactState::Requested && !self.gone && now >= self.requested_at + REQUEST_AGAIN
    }

    fn visible(&self, now: i64) -> Option<Contact> {
        (self.state != ContactState::Declined).then(|| Contact {
            account: self.account,
            name: self.name.clone(),
            reserved_name: self.reserved_name,
            own_name: self.own_name.clone(),
            state: self.state,
            verified: self.verified,
            new_phone: self.new_phone,
            gone: self.gone,
            key_mismatch: self.key_mismatch,
            may_repeat: self.may_repeat(now),
        })
    }

    fn enter(&mut self, state: ContactState, now: i64) {
        if self.state != state {
            (self.state, self.since) = (state, now);
        }
    }

    pub fn has_key(&self, account_key: &[u8]) -> bool {
        self.account_key.as_deref() == Some(account_key)
    }

    /// Whether the key is the one from the invitation, if there was one.
    pub fn fits_invitation(&self, account_key: &[u8]) -> bool {
        self.fingerprint.is_none_or(|f| f == hash(account_key))
    }

    /// Whether the key is known to be right from an invitation.
    fn is_invited(&self, account_key: &[u8]) -> bool {
        self.fingerprint.is_some() && self.fits_invitation(account_key)
    }

    /// Whether nothing contradicts that somebody with this key is the one the user means.
    fn trusts(&self, account_key: &[u8]) -> bool {
        // What is known about a contact stays valid while an invitation is still being checked.
        let known = self.state == ContactState::Accepted && self.has_key(account_key);
        known || self.is_invited(account_key) || (self.fingerprint.is_none() && !self.key_mismatch)
    }

    /// Whether the other side has not been sent the secret of the invitation yet.
    fn secret_is_unsent(&self, tx: &Connection) -> Result<bool, ChatError> {
        Ok(self.route == Route::CheckKey || tasks::request_of(tx, &self.account)?.is_some())
    }

    /// The key fits the invitation. An `unsent` secret goes to the other side.
    fn settle_invitation(&mut self, tx: &Connection, unsent: bool, now: i64) -> Result<(), ChatError> {
        if let Some(secret) = self.secret.filter(|_| unsent) {
            tasks::enqueue(tx, &self.account, Kind::Verify, Some(&secret), now)?;
        }
        if self.route == Route::CheckKey {
            self.route = Route::Ok;
        }
        (self.fingerprint, self.secret) = (None, None);
        (self.verified, self.new_phone, self.key_mismatch) = (true, false, false);
        Ok(())
    }

    /// Everything that depends on the account key has to be learned again.
    pub fn set_peer(&mut self, peer: &Peer) {
        if !self.has_key(&peer.account_key) {
            (self.delivery_key, self.envelope_key, self.card_version) = (None, None, 0);
            (self.verified, self.confirmed, self.sent_version) = (false, false, 0);
        }
        self.account_key = Some(peer.account_key.clone());
        self.device = Some(peer.device);
    }

    /// Looks the address up as soon as possible.
    pub fn lookup(&mut self, route: Route, now: i64) {
        (self.route, self.route_due, self.locked_until) = (route, now, 0);
    }

    pub fn check_address(&mut self, now: i64) {
        self.lookup(Route::CheckKey, now);
    }

    /// Learns from a card. An older one changes nothing.
    fn apply_card(&mut self, mls: &dyn MlsEngine, peer: &Peer, card: Card) -> Result<(), ChatError> {
        if card.version < self.card_version {
            return Ok(());
        }
        // They have answered, so there is nothing left to wait for.
        if self.route != Route::CheckKey {
            self.route = Route::Ok;
        }
        if card.version == self.card_version {
            return Ok(());
        }
        self.envelope_key = Some(mls.verify_envelope_key(&card.envelope_key, peer)?);
        self.delivery_key = Some(card.delivery_key);
        self.card_version = card.version;
        self.name = clean_name(&card.name).ok().filter(|name| !is_reserved(name));
        self.reserved_name = self.name.is_none();
        Ok(())
    }

    fn chats(&self, tx: &Connection) -> Result<Vec<ChatId>, ChatError> {
        let mut query = tx.prepare("SELECT chat FROM chats WHERE peer_account = ?1")?;
        let chats = query.query_map([self.account], |r| r.get(0))?;
        Ok(chats.collect::<Result<_, _>>()?)
    }

    pub fn delete_chats(&self, tx: &Transaction, mls: &dyn MlsEngine) -> Result<(), ChatError> {
        self.chats(tx)?
            .iter()
            .try_for_each(|chat| delete_chat(tx, mls, chat))
    }

    /// Deletes the chats that are not used, except those with a history.
    pub fn delete_spare_chats(&self, tx: &Transaction, mls: &dyn MlsEngine) -> Result<(), ChatError> {
        for chat in self.chats(tx)? {
            let sql = "SELECT EXISTS (SELECT 1 FROM messages WHERE chat = ?1)";
            let has_messages: bool = tx.query_row(sql, [chat], |r| r.get(0))?;
            let used = Some(chat) == self.chat || Some(chat) == self.request_chat;
            if !used && !has_messages && !held::is_held(tx, &chat)? {
                delete_chat(tx, mls, &chat)?;
            }
        }
        Ok(())
    }

    /// Both sides use the same chat now.
    fn settle_chat(&mut self, tx: &Transaction, mls: &dyn MlsEngine) -> Result<(), ChatError> {
        (self.confirmed, self.request_chat) = (true, None);
        self.delete_spare_chats(tx, mls)
    }
}

/// Forgets declined requests after a while.
pub(crate) fn purge(tx: &Connection, now: i64) -> Result<(), ChatError> {
    tx.execute(
        "DELETE FROM contacts WHERE state = 'declined' AND since <= ?1",
        [now - REQUEST_AGAIN],
    )?;
    Ok(())
}

/// Tells every contact the own name and keys.
pub(crate) fn send_cards(tx: &Connection, now: i64) -> Result<(), ChatError> {
    for row in Row::load_all(tx)? {
        // The request to a new phone contains the card anyway.
        if row.state == ContactState::Accepted && !row.gone && row.delivery_key.is_some() {
            tasks::enqueue(tx, &row.account, Kind::Card, None, now)?;
        }
    }
    Ok(())
}

/// The caller saves the row.
pub(crate) fn accept_request(tx: &Connection, row: &mut Row, now: i64) -> Result<(), ChatError> {
    row.enter(ContactState::Accepted, now);
    tasks::enqueue(tx, &row.account, Kind::Accept, None, now)
}

/// Asks with a new package in a new chat. The caller saves the row.
pub(crate) fn restart_request(tx: &Connection, row: &mut Row, now: i64) -> Result<(), ChatError> {
    (row.requested_at, row.key_mismatch, row.gone) = (now, false, false);
    tasks::enqueue(tx, &row.account, Kind::Request, None, now)
}

/// The account has another key now, so they use another phone.
fn new_phone(tx: &Transaction, row: &mut Row, peer: &Peer, checked: bool) -> Result<(), ChatError> {
    row.set_peer(peer);
    (row.verified, row.new_phone, row.key_mismatch) = (checked, !checked, false);
    row.request_chat = None;
    row.route = Route::Ok;
    tasks::drop_all(tx, &row.account)
}

pub(crate) fn address_fetched(
    tx: &Transaction,
    mls: &dyn MlsEngine,
    account: &AccountId,
    record: &[u8],
    envelope_key: &[u8],
    now: i64,
) -> Result<(), ChatError> {
    let peer = mls.verify_record(record)?;
    if peer.account != *account {
        return Err(MlsError::Invalid("record belongs to another account".into()).into());
    }
    let public = mls.verify_envelope_key(envelope_key, &peer)?;
    if let Some(row) = Row::load(tx, account)?.filter(|row| row.route.needs_lookup()) {
        address_changed(tx, row, &peer, public, now)?;
    }
    let Some(held) = held::release(tx, mls, &peer)? else {
        return Ok(());
    };
    let (chat, row) = (held.chat, Row::load(tx, account)?);
    let ignored = match &row {
        Some(row) => ignores(tx, row, &held)?,
        None => false,
    };
    if ignored || !answer(tx, mls, row, held, now)? {
        delete_chat(tx, mls, &chat)?;
    }
    Ok(())
}

/// What the address means for a contact that could not be reached or has to be checked.
fn address_changed(
    tx: &Transaction,
    mut row: Row,
    peer: &Peer,
    public: Vec<u8>,
    now: i64,
) -> Result<(), ChatError> {
    let route = std::mem::replace(&mut row.route, Route::Ok);
    row.locked_until = 0;
    if !row.has_key(&peer.account_key) {
        if route == Route::CheckKey && !row.fits_invitation(&peer.account_key) {
            // Neither the known key nor the one from the invitation. Nothing is sent to it.
            row.key_mismatch = true;
            (row.fingerprint, row.secret) = (None, None);
            return row.save(tx);
        }
        let checked = row.fingerprint.is_some() && row.fits_invitation(&peer.account_key);
        new_phone(tx, &mut row, peer, checked)?;
        if !checked {
            (row.fingerprint, row.secret) = (None, None);
        }
        row.envelope_key = Some(public);
        restart_request(tx, &mut row, now)?;
        return row.save(tx);
    }
    row.envelope_key = Some(public);
    match route {
        Route::KeyInvalid => {
            (row.route, row.route_due) = (Route::CardWanted, now + CARD_WAIT);
            tasks::enqueue(tx, &row.account, Kind::CardWanted, None, now)?;
        }
        Route::CheckKey => {
            // The server still knows the old key, so the invitation shows a wrong one.
            row.key_mismatch = true;
            (row.fingerprint, row.secret) = (None, None);
        }
        _ => {}
    }
    row.save(tx)
}

/// What a message led to. `None` means that nothing of it may have an effect.
pub(crate) fn handle(
    tx: &Transaction,
    mls: &dyn MlsEngine,
    peer: &Peer,
    chat: &ChatId,
    (id, content): (MessageId, Content),
    now: i64,
) -> Result<Option<Vec<Event>>, ChatError> {
    let row = Row::load(tx, &peer.account)?;
    let before = row.as_ref().and_then(|row| row.visible(now));
    let mut events = Vec::new();
    let handled = match (row, content) {
        (row, Content::Request { card, secret }) => {
            let held = Held {
                peer: peer.clone(),
                chat: *chat,
                card,
                secret,
                received: now,
            };
            request(tx, mls, row, held, now)?
        }
        (Some(row), content) if row.has_key(&peer.account_key) => {
            from_contact(tx, mls, row, peer, chat, id, content, now, &mut events)?
        }
        _ => false,
    };
    if !handled {
        return Ok(None);
    }
    let after = Row::load(tx, &peer.account)?.and_then(|row| row.visible(now));
    if before != after {
        events.insert(0, Event::ContactsChanged);
    }
    Ok(Some(events))
}

/// Everything but a request, from somebody whose key is known.
#[allow(clippy::too_many_arguments)]
fn from_contact(
    tx: &Transaction,
    mls: &dyn MlsEngine,
    mut row: Row,
    peer: &Peer,
    chat: &ChatId,
    id: MessageId,
    content: Content,
    now: i64,
    events: &mut Vec<Event>,
) -> Result<bool, ChatError> {
    let account = row.account;
    let answers = matches!(content, Content::Accept(_) | Content::CardWanted(_));
    match row.state {
        ContactState::Accepted => {}
        // Only somebody who has accepted asks for a card.
        ContactState::Requested if answers => {}
        _ => return Ok(false),
    }
    let confirm = |now| tasks::enqueue(tx, &account, Kind::Confirm, Some(&id), now);
    let (was_requested, accepted) = (
        row.state == ContactState::Requested,
        matches!(content, Content::Accept(_)),
    );
    if accepted || was_requested {
        if was_requested && !row.trusts(&peer.account_key) {
            // The code shows that somebody else has answered. They get nothing.
            row.key_mismatch = true;
            row.save(tx)?;
            return Ok(true);
        }
        row.enter(ContactState::Accepted, now);
        row.chat = Some(*chat);
        if row.is_invited(&peer.account_key) {
            let unsent = row.secret_is_unsent(tx)?;
            row.settle_invitation(tx, unsent, now)?;
        }
        tasks::drop_kind(tx, &account, Kind::Request)?;
    }
    match content {
        Content::Accept(card) => {
            row.apply_card(mls, peer, card)?;
            confirm(now)?;
            let own = address::load(tx)?.map_or(0, |address| address.card_version);
            if row.sent_version < own {
                tasks::enqueue(tx, &account, Kind::Card, None, now)?;
            }
        }
        Content::Card(card) => {
            row.apply_card(mls, peer, card)?;
            confirm(now)?;
        }
        Content::CardWanted(card) => {
            row.apply_card(mls, peer, card)?;
            tasks::enqueue(tx, &account, Kind::Card, None, now)?;
        }
        Content::Verify(secret) => {
            if invitations::redeem(tx, &secret, now)? {
                (row.verified, row.new_phone, row.key_mismatch) = (true, false, false);
            }
            confirm(now)?;
        }
        Content::Confirm(id) => tasks::confirmed(tx, &account, &id)?,
        Content::Text(text) => events.push(store(tx, chat, &id, &text)?),
        Content::Request { .. } | Content::Unknown(_) => return Ok(false),
    }
    if row.chat == Some(*chat) {
        row.settle_chat(tx, mls)?;
    }
    row.save(tx)?;
    Ok(true)
}

/// Somebody asks. Until it is certain that the account is theirs, the request has no effect.
fn request(
    tx: &Transaction,
    mls: &dyn MlsEngine,
    row: Option<Row>,
    request: Held,
    now: i64,
) -> Result<bool, ChatError> {
    if let Some(row) = row {
        if ignores(tx, &row, &request)? {
            return Ok(false);
        }
        let key = &request.peer.account_key;
        if row.has_key(key) || row.is_invited(key) {
            return answer(tx, mls, Some(row), request, now);
        }
    }
    held::hold(tx, mls, &request)?;
    Ok(true)
}

/// Whether the request is dropped without an answer.
fn ignores(tx: &Connection, row: &Row, request: &Held) -> Result<bool, ChatError> {
    Ok(match row.state {
        ContactState::Blocked => true,
        ContactState::Declined => {
            request.received < row.since + REQUEST_AGAIN
                && !invitations::is_open(tx, request.secret.as_ref(), request.received)?
        }
        _ => false,
    })
}

/// The key belongs to the account, according to the server or to an invitation.
fn answer(
    tx: &Transaction,
    mls: &dyn MlsEngine,
    row: Option<Row>,
    request: Held,
    now: i64,
) -> Result<bool, ChatError> {
    let Held {
        peer,
        chat,
        card,
        secret,
        received,
    } = request;
    let mut row = row.unwrap_or_else(|| Row::new(peer.account, ContactState::Declined, now));
    let state = row.state;
    let has_key = row.has_key(&peer.account_key);
    if matches!(state, ContactState::Requested | ContactState::Accepted) && !row.trusts(&peer.account_key) {
        // It is not the person with the code. The warning stays until a code fits.
        row.key_mismatch = true;
        row.save(tx)?;
        row.delete_spare_chats(tx, mls)?;
        return Ok(true);
    }
    let invited = match secret {
        Some(secret) => invitations::redeem(tx, &secret, received)?,
        None => false,
    };
    let scanned = row.is_invited(&peer.account_key);
    let unsent = row.secret_is_unsent(tx)?;
    let same_key = has_key || (state == ContactState::Requested && (row.account_key.is_none() || scanned));
    match state {
        ContactState::Blocked => return Ok(false),
        ContactState::Requested | ContactState::Accepted if same_key => {
            if state == ContactState::Accepted {
                if row.chat == Some(chat) {
                    return Ok(true);
                }
                // Late, both sides use another chat already.
                if row.confirmed && !invited {
                    return Ok(false);
                }
            }
            // Both asked, or they never got the answer and ask again.
            let checked = invited || row.verified;
            row.set_peer(&peer);
            row.verified = checked;
            row.new_phone &= !invited;
            row.chat = Some(row.request_chat.map_or(chat, |own| own.min(chat)));
            row.confirmed = false;
            row.apply_card(mls, &peer, card)?;
            accept_request(tx, &mut row, now)?;
            if scanned {
                row.settle_invitation(tx, unsent, now)?;
            }
            tasks::drop_kind(tx, &row.account, Kind::Request)?;
        }
        ContactState::Accepted => {
            new_phone(tx, &mut row, &peer, invited)?;
            row.chat = Some(chat);
            row.apply_card(mls, &peer, card)?;
            accept_request(tx, &mut row, now)?;
            if scanned {
                row.settle_invitation(tx, unsent, now)?;
            }
            (row.fingerprint, row.secret) = (None, None);
            row.delete_spare_chats(tx, mls)?;
        }
        ContactState::Incoming if row.chat == Some(chat) => row.apply_card(mls, &peer, card)?,
        ContactState::Incoming | ContactState::Requested | ContactState::Declined => {
            tasks::drop_all(tx, &row.account)?;
            let own_name = row.own_name.take();
            row = Row::new(peer.account, ContactState::Incoming, now);
            row.own_name = own_name;
            row.set_peer(&peer);
            row.chat = Some(chat);
            row.verified = invited;
            row.apply_card(mls, &peer, card)?;
            row.delete_spare_chats(tx, mls)?;
            if invited {
                accept_request(tx, &mut row, now)?;
            } else {
                make_room(tx, mls, &row.account)?;
            }
        }
    }
    row.save(tx)?;
    Ok(true)
}

/// A flood of requests pushes out the oldest ones.
fn make_room(tx: &Transaction, mls: &dyn MlsEngine, except: &AccountId) -> Result<(), ChatError> {
    let sql = "SELECT account FROM contacts WHERE state = 'incoming' AND account != ?1
               ORDER BY since DESC, rowid DESC LIMIT -1 OFFSET ?2";
    let mut query = tx.prepare(sql)?;
    let old = query.query_map((except, MAX_INCOMING - 1), |r| r.get(0))?;
    for account in old.collect::<Result<Vec<AccountId>, _>>()? {
        forget(tx, mls, &account)?;
    }
    Ok(())
}

/// Deletes the contact with all its chats.
fn forget(tx: &Transaction, mls: &dyn MlsEngine, account: &AccountId) -> Result<(), ChatError> {
    if let Some(row) = Row::load(tx, account)? {
        row.delete_chats(tx, mls)?;
    }
    tasks::drop_all(tx, account)?;
    tx.execute("DELETE FROM contacts WHERE account = ?1", [account])?;
    Ok(())
}

/// Names from the address book may be longer than those in clearito.
fn shortened(name: &str) -> Option<String> {
    match clean_name(name) {
        Err(NameError::TooLong) => {
            // Cleaning only removes characters, so the visible ones are found one by one.
            let mut short = String::new();
            for c in name.chars() {
                short.push(c);
                if let Ok(clean) = clean_name(&short)
                    && clean.chars().count() == MAX_NAME
                {
                    return Some(clean);
                }
            }
            None
        }
        other => other.ok(),
    }
}

impl ChatEngine {
    /// Everybody except those who were declined, the latest first.
    pub fn contacts(&self, now: i64) -> Result<Vec<Contact>, ChatError> {
        let rows = Row::load_all(&self.db)?;
        Ok(rows.iter().filter_map(|row| row.visible(now)).collect())
    }

    /// The chat that is in use with a contact.
    pub fn chat_with(&self, account: &AccountId) -> Result<Option<ChatId>, ChatError> {
        Ok(Row::load(&self.db, account)?.and_then(|row| row.chat))
    }

    /// Asks somebody to become a contact. Accepts if they have asked already.
    pub fn request(
        &mut self,
        account: &AccountId,
        own_name: Option<&str>,
        now: i64,
    ) -> Result<(), ChatError> {
        let tx = write(&mut self.db)?;
        if account::registration(&tx)?.account == *account {
            return Err(ChatError::OwnAccount);
        }
        let row = Row::load(&tx, account)?.filter(|row| row.state != ContactState::Declined);
        let mut row = match row {
            Some(row) => row,
            None => {
                let mut row = Row::new(*account, ContactState::Requested, now);
                restart_request(&tx, &mut row, now)?;
                row
            }
        };
        match row.state {
            ContactState::Blocked => return Err(ChatError::Blocked),
            ContactState::Incoming => accept_request(&tx, &mut row, now)?,
            ContactState::Requested if row.may_repeat(now) || row.key_mismatch => {
                restart_request(&tx, &mut row, now)?
            }
            _ => {}
        }
        if row.own_name.is_none() {
            row.own_name = own_name.and_then(shortened);
        }
        row.save(&tx)?;
        Ok(tx.commit()?)
    }

    pub fn accept(&mut self, account: &AccountId, now: i64) -> Result<(), ChatError> {
        let tx = write(&mut self.db)?;
        let mut row = Row::load(&tx, account)?.ok_or(ChatError::UnknownContact)?;
        match row.state {
            ContactState::Incoming => accept_request(&tx, &mut row, now)?,
            ContactState::Accepted => return Ok(()),
            ContactState::Blocked => return Err(ChatError::Blocked),
            ContactState::Requested | ContactState::Declined => return Err(ChatError::UnknownContact),
        }
        row.save(&tx)?;
        Ok(tx.commit()?)
    }

    /// Forgets the request. They do not get an answer.
    pub fn decline(&mut self, account: &AccountId, now: i64) -> Result<(), ChatError> {
        let tx = write(&mut self.db)?;
        let row = Row::load(&tx, account)?.filter(|row| row.state == ContactState::Incoming);
        row.ok_or(ChatError::UnknownContact)?;
        forget(&tx, &*self.mls, account)?;
        Row::new(*account, ContactState::Declined, now).save(&tx)?;
        Ok(tx.commit()?)
    }

    /// Sets or removes the name that only the user sees.
    pub fn rename(&mut self, account: &AccountId, own_name: Option<&str>) -> Result<(), ChatError> {
        let name = own_name.map(clean_name).transpose().map_err(ChatError::Name)?;
        let sql = "UPDATE contacts SET own_name = ?2 WHERE account = ?1 AND state != 'declined'";
        match self.db.execute(sql, (account, name))? {
            0 => Err(ChatError::UnknownContact),
            _ => Ok(()),
        }
    }

    /// From now on nothing of them is read, and they can no longer deliver anything.
    pub fn block(&mut self, account: &AccountId, now: i64) -> Result<(), ChatError> {
        let tx = write(&mut self.db)?;
        let row = Row::load(&tx, account)?.filter(|row| row.state != ContactState::Declined);
        let mut row = row.ok_or(ChatError::UnknownContact)?;
        if row.state == ContactState::Blocked {
            return Ok(());
        }
        row.was_accepted = row.state == ContactState::Accepted;
        row.enter(ContactState::Blocked, now);
        row.route = Route::Ok;
        row.save(&tx)?;
        tasks::drop_all(&tx, account)?;
        held::drop_all(&tx, &*self.mls, account)?;
        address::replace(&tx, &*self.mls, false, now)?;
        send_cards(&tx, now)?;
        Ok(tx.commit()?)
    }

    pub fn unblock(&mut self, account: &AccountId, now: i64) -> Result<(), ChatError> {
        let tx = write(&mut self.db)?;
        let row = Row::load(&tx, account)?.filter(|row| row.state == ContactState::Blocked);
        let mut row = row.ok_or(ChatError::UnknownContact)?;
        if !row.was_accepted {
            forget(&tx, &*self.mls, account)?;
            return Ok(tx.commit()?);
        }
        row.enter(ContactState::Accepted, now);
        if row.delivery_key.is_none() {
            restart_request(&tx, &mut row, now)?;
        } else if row.confirmed {
            tasks::enqueue(&tx, account, Kind::Card, None, now)?;
        } else {
            tasks::enqueue(&tx, account, Kind::Accept, None, now)?;
        }
        row.save(&tx)?;
        Ok(tx.commit()?)
    }
}
