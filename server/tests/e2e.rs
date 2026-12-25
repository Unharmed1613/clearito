//! The real core against the real server, over HTTP.

mod common;

use clearito_chat::{
    AccountState, ChatEngine, Contact, ContactState, Event, Failure, InvitationKind, Opened, SIZES,
    Task,
};
use clearito_mls_openmls::OpenMlsEngine;
use common::{DAY, N1, N2, N3, Reply, Server, b64, hex, unb64};
use serde_json::{Value, json};
use tempfile::TempDir;

/// Keys of an account that the server made up. It hands them out instead of the real ones.
struct Swap {
    account: [u8; 16],
    core: ChatEngine,
    _dir: TempDir,
    envelope_key: Vec<u8>,
    package: Vec<u8>,
    /// What was sent to the made-up phone.
    caught: Vec<Vec<u8>>,
}

struct App {
    dir: TempDir,
    core: ChatEngine,
    /// How often something was delivered with a login and without.
    deliveries: (usize, usize),
    swap: Option<Swap>,
    events: Vec<Event>,
}

fn open(dir: &TempDir) -> ChatEngine {
    let mls = Box::new(OpenMlsEngine::new_0020());
    ChatEngine::open(&dir.path().join("clearito.db"), &[1; 32], mls).unwrap()
}

impl App {
    fn new() -> App {
        let dir = tempfile::tempdir().unwrap();
        let core = open(&dir);
        App {
            dir,
            core,
            deliveries: (0, 0),
            swap: None,
            events: vec![],
        }
    }

    /// Creates an account, logs in and uploads packages and the address.
    fn with_account(s: &Server, number: &str, name: &str) -> App {
        let mut app = App::new();
        app.core.prepare_account(None).unwrap();
        app.register(s, number, "new").ok();
        app.core.set_account_state(AccountState::Active).unwrap();
        app.core.set_name(name).unwrap();
        app.work(s);
        app
    }

    /// The same account on a new phone.
    fn recovered(s: &Server, number: &str, old: &App) -> App {
        let mut app = App::new();
        app.core.prepare_account(Some(old.account())).unwrap();
        app.register(s, number, "recover").ok();
        app.core.set_account_state(AccountState::Active).unwrap();
        app.core
            .set_name(&old.core.name().unwrap().unwrap())
            .unwrap();
        app.work(s);
        app
    }

    fn reopen(&mut self) {
        self.core = open(&tempfile::tempdir().unwrap());
        self.core = open(&self.dir);
    }

    fn register(&self, s: &Server, number: &str, mode: &str) -> Reply {
        let r = self.core.registration().unwrap();
        let body = json!({
            "ticket": s.ticket(number), "mode": mode, "account": hex(&r.account), "device": hex(&r.device),
            "login_key": b64(&r.login_key), "record": b64(&r.record),
        });
        s.post("/accounts", body)
    }

    fn log_in(&self, s: &Server) -> Reply {
        let nonce = s.post("/challenge", json!({})).ok()["nonce"].clone();
        let signature = self.core.sign_login(&unb64(&nonce).try_into().unwrap());
        let r = self.core.registration().unwrap();
        let body = json!({ "account": hex(&r.account), "device": hex(&r.device), "nonce": nonce,
                           "signature": b64(&signature.unwrap()) });
        s.post("/session", body)
    }

    fn account(&self) -> [u8; 16] {
        self.core.registration().unwrap().account
    }

    fn contact(&self, of: &App) -> Option<Contact> {
        let contacts = self.core.contacts(common::START).unwrap();
        contacts.into_iter().find(|c| c.account == of.account())
    }

    fn state(&self, of: &App) -> ContactState {
        self.contact(of).expect("a contact").state
    }

    fn chat(&self, with: &App) -> [u8; 16] {
        self.core.chat_with(&with.account()).unwrap().unwrap()
    }

    /// What the app does whenever it is opened.
    fn work(&mut self, s: &Server) {
        let now = s.clock.now();
        let token: String = self.log_in(s).ok()["token"].as_str().unwrap().into();
        let status = s.call("GET", "/account", &token, Value::Null).ok();
        if status["address_known"] == false {
            self.core.address_missing().unwrap();
        }
        if status["packages_left"] == 0 {
            let encode = |p: Vec<Vec<u8>>| p.iter().map(|p| b64(p)).collect::<Vec<_>>();
            let packages = encode(self.core.key_packages(5, false).unwrap());
            let last = encode(self.core.key_packages(1, true).unwrap()).remove(0);
            let body = json!({ "packages": packages, "last_resort": last });
            s.call("PUT", "/packages", &token, body).ok();
        }
        self.fetch(s, &token, now);
        self.core.release_tasks().unwrap();
        while let Some(task) = self.core.next_task(now).unwrap() {
            self.do_task(s, &token, task, now);
        }
    }

    /// Fetches, stores and only then deletes.
    fn fetch(&mut self, s: &Server, token: &str, now: i64) {
        let list = s.call("GET", "/queue", token, Value::Null).ok();
        for entry in list.as_array().unwrap() {
            let envelope = unb64(&entry["packet"]);
            self.events
                .extend(self.core.receive(&envelope, now).unwrap());
            let path = format!("/queue/{}", entry["id"].as_str().unwrap());
            s.call("DELETE", &path, token, Value::Null).ok();
        }
    }

    fn do_task(&mut self, s: &Server, token: &str, task: Task, now: i64) {
        match task {
            Task::PublishAddress {
                envelope_key,
                delivery_hash,
                keep_previous,
            } => {
                let body = json!({ "envelope_key": b64(&envelope_key), "delivery_hash": b64(&delivery_hash),
                                   "keep_previous": keep_previous });
                s.call("PUT", "/address", token, body).ok();
                self.core.address_published(&delivery_hash, now).unwrap();
            }
            Task::TakePackage { account } => {
                let path = format!("/packages/{}/take", hex(&account));
                match failure(s.call("POST", &path, token, json!({}))) {
                    Ok(taken) => {
                        let (mut record, mut key) =
                            (unb64(&taken["record"]), unb64(&taken["envelope_key"]));
                        let mut package = unb64(&taken["package"]);
                        if let Some(swap) =
                            self.swap.as_ref().filter(|swap| swap.account == account)
                        {
                            record = swap.core.registration().unwrap().record;
                            (key, package) = (swap.envelope_key.clone(), swap.package.clone());
                        }
                        self.core
                            .package_taken(&account, &record, &key, &package, now)
                            .unwrap();
                    }
                    Err(why) => self.core.lookup_failed(&account, why, now).unwrap(),
                }
            }
            Task::FetchAddress { account } => {
                let path = format!("/address/{}", hex(&account));
                match failure(s.call("GET", &path, token, Value::Null)) {
                    Ok(found) => {
                        let (mut record, mut key) =
                            (unb64(&found["record"]), unb64(&found["envelope_key"]));
                        if let Some(swap) =
                            self.swap.as_ref().filter(|swap| swap.account == account)
                        {
                            record = swap.core.registration().unwrap().record;
                            key = swap.envelope_key.clone();
                        }
                        self.core
                            .address_fetched(&account, &record, &key, now)
                            .unwrap();
                    }
                    Err(why) => self.core.lookup_failed(&account, why, now).unwrap(),
                }
            }
            Task::Deliver {
                id,
                device,
                delivery_key,
                envelope,
            } => match self.deliver(s, token, &device, delivery_key, envelope) {
                Ok(()) => self.core.delivered(id, now).unwrap(),
                Err(why) => self.core.delivery_failed(id, why, now).unwrap(),
            },
        }
    }

    fn deliver(
        &mut self,
        s: &Server,
        token: &str,
        device: &[u8; 16],
        key: Option<[u8; 32]>,
        envelope: Vec<u8>,
    ) -> Result<(), Failure> {
        assert!(SIZES.contains(&envelope.len()));
        if let Some(swap) = &mut self.swap
            && swap.core.registration().unwrap().device == *device
        {
            swap.caught.push(envelope);
            return Ok(());
        }
        let path = format!("/queue/{}", hex(device));
        let reply = match key {
            Some(key) => {
                self.deliveries.1 += 1;
                s.with_headers("POST", &path, &[("Delivery-Key", &b64(&key))], envelope)
            }
            None => {
                self.deliveries.0 += 1;
                s.raw("POST", &path, token, envelope)
            }
        };
        failure(reply).map(|_| ())
    }

    fn send(&mut self, s: &Server, to: &App, text: &str) {
        let chat = self.chat(to);
        let sent = self.core.send(&chat, text).unwrap();
        self.deliver(s, "", &sent.device, Some(sent.delivery_key), sent.envelope)
            .unwrap();
    }

    /// The new texts since the last call.
    fn texts(&mut self, s: &Server) -> Vec<String> {
        self.work(s);
        let texts = self.events.drain(..).filter_map(|e| match e {
            Event::Message { text, .. } => Some(text),
            _ => None,
        });
        texts.collect()
    }
}

/// What the app tells the core about an answer.
fn failure(reply: Reply) -> Result<Value, Failure> {
    Err(match (reply.status, reply.body["error"].as_str()) {
        (200..300, _) => return Ok(reply.body),
        (_, Some("delivery_key_invalid")) => Failure::DeliveryKeyInvalid,
        (_, Some("unreachable")) => Failure::Unreachable,
        (_, Some("deleted")) => Failure::Deleted,
        (_, Some("too_many" | "too_many_requests")) => Failure::TooMany {
            retry_after: reply.body["retry_after"].as_i64().unwrap_or(3600),
        },
        _ => panic!("{reply:?}"),
    })
}

fn settle(s: &Server, a: &mut App, b: &mut App) {
    for _ in 0..3 {
        a.work(s);
        b.work(s);
    }
}

fn assert_chat_works(s: &Server, a: &mut App, b: &mut App) {
    for i in 0..3 {
        a.send(s, b, &format!("a{i}"));
        assert_eq!(b.texts(s), [format!("a{i}")]);
        b.send(s, a, &format!("b{i}"));
        assert_eq!(a.texts(s), [format!("b{i}")]);
    }
    assert_eq!(a.chat(b), b.chat(a));
    assert_eq!(
        a.core.round(&a.chat(b)).unwrap(),
        b.core.round(&b.chat(a)).unwrap()
    );
}

/// A has asked and B has accepted.
fn friends(s: &Server) -> (App, App) {
    let mut a = App::with_account(s, N1, "Anna");
    let mut b = App::with_account(s, N2, "Ben");
    a.core.request(&b.account(), None, s.clock.now()).unwrap();
    settle(s, &mut a, &mut b);
    b.core.accept(&a.account(), s.clock.now()).unwrap();
    settle(s, &mut b, &mut a);
    (a, b)
}

#[test]
fn two_accounts_chat() {
    let s = Server::start();
    let (mut a, mut b) = friends(&s);
    assert_chat_works(&s, &mut a, &mut b);
    assert_eq!(b.core.peer(&b.chat(&a)).unwrap().account, a.account());
    assert!(a.texts(&s).is_empty() && b.texts(&s).is_empty());
}

#[test]
fn invitation_connects() {
    let s = Server::start();
    let mut a = App::with_account(&s, N1, "Anna");
    let mut b = App::with_account(&s, N2, "Ben");
    let code = a.core.invite(InvitationKind::Code, s.clock.now()).unwrap();
    let scanned = clearito_wire::Invitation::parse(&code.link("http://127.0.0.1:8080")).unwrap();
    let opened = b.core.open_invitation(&scanned, s.clock.now()).unwrap();
    assert_eq!(opened, Opened::Requested);
    settle(&s, &mut b, &mut a);
    for (me, other, name) in [(&a, &b, "Ben"), (&b, &a, "Anna")] {
        let contact = me.contact(other).unwrap();
        assert_eq!(contact.name.as_deref(), Some(name));
        assert!(contact.verified && contact.state == ContactState::Accepted);
    }
    assert_chat_works(&s, &mut a, &mut b);
}

#[test]
fn address_book_connects() {
    let s = Server::start();
    let mut a = App::with_account(&s, N1, "Anna");
    let mut b = App::with_account(&s, N2, "Ben");
    let match_numbers = |by: &App| {
        let token: String = by.log_in(&s).ok()["token"].as_str().unwrap().into();
        let body = json!({ "numbers": ["0171 3920002", "0171 3920003"] });
        s.call("POST", "/contacts/match", &token, body).ok()["matches"].clone()
    };
    assert_eq!(match_numbers(&a), json!([]));
    let token: String = b.log_in(&s).ok()["token"].as_str().unwrap().into();
    s.call(
        "PUT",
        "/account/findable",
        &token,
        json!({ "findable": true }),
    )
    .ok();
    let found = match_numbers(&a);
    assert_eq!(
        found,
        json!([{ "number": "0171 3920002", "account": hex(&b.account()) }])
    );
    a.core
        .request(&b.account(), Some("Benni"), s.clock.now())
        .unwrap();
    settle(&s, &mut a, &mut b);
    assert_eq!(b.state(&a), ContactState::Incoming);
    b.core.accept(&a.account(), s.clock.now()).unwrap();
    settle(&s, &mut b, &mut a);
    let contact = a.contact(&b).unwrap();
    assert_eq!(
        (contact.own_name.as_deref(), contact.verified),
        (Some("Benni"), false)
    );
    assert_chat_works(&s, &mut a, &mut b);
}

#[test]
fn server_never_learns_the_sender() {
    let s = Server::start();
    let (mut a, mut b) = friends(&s);
    assert_eq!((a.deliveries.0, b.deliveries.0), (1, 0), "only the request");
    a.core.set_name("Anna 2").unwrap();
    settle(&s, &mut a, &mut b);
    assert_chat_works(&s, &mut a, &mut b);
    assert_eq!(b.contact(&a).unwrap().name.as_deref(), Some("Anna 2"));
    assert_eq!((a.deliveries.0, b.deliveries.0), (1, 0));
    assert!(a.deliveries.1 > 3 && b.deliveries.1 > 3);
}

/// The server hands out keys of its own for B's account. They fit together, so only a comparison
/// with what B shows can reveal it.
#[test]
fn server_swaps_everything() {
    let s = Server::start();
    let mut b = App::with_account(&s, N2, "Ben");
    let swap = |b: &App| {
        let dir = tempfile::tempdir().unwrap();
        let mut core = open(&dir);
        core.prepare_account(Some(b.account())).unwrap();
        core.set_account_state(AccountState::Active).unwrap();
        core.set_name("Ben").unwrap();
        let now = s.clock.now();
        let Some(Task::PublishAddress {
            envelope_key,
            delivery_hash,
            ..
        }) = core.next_task(now).unwrap()
        else {
            panic!("the address comes first")
        };
        core.address_published(&delivery_hash, now).unwrap();
        let package = core.key_packages(1, false).unwrap().remove(0);
        let caught = vec![];
        Some(Swap {
            account: b.account(),
            core,
            _dir: dir,
            envelope_key,
            package,
            caught,
        })
    };
    let now = s.clock.now();

    // Through the address book nothing looks wrong, but the contact is not checked.
    let mut a = App::with_account(&s, N1, "Anna");
    a.swap = swap(&b);
    a.core.request(&b.account(), None, now).unwrap();
    a.work(&s);
    let token: String = a.log_in(&s).ok()["token"].as_str().unwrap().into();
    let fake = a.swap.as_mut().unwrap();
    assert_eq!(fake.caught.len(), 1);
    let own = a.core.registration().unwrap();
    assert_eq!(fake.core.receive(&fake.caught.remove(0), now).unwrap(), []);
    // It works for the server, so it knows that the key is right.
    let task = fake.core.next_task(now).unwrap();
    assert!(matches!(task, Some(Task::FetchAddress { account }) if account == own.account));
    let found = s.call(
        "GET",
        &format!("/address/{}", hex(&own.account)),
        &token,
        Value::Null,
    );
    let found = failure(found).unwrap();
    let (record, key) = (unb64(&found["record"]), unb64(&found["envelope_key"]));
    fake.core
        .address_fetched(&own.account, &record, &key, now)
        .unwrap();
    fake.core.accept(&own.account, now).unwrap();
    let Some(Task::Deliver { envelope, .. }) = fake.core.next_task(now).unwrap() else {
        panic!("the answer")
    };
    a.core.receive(&envelope, now).unwrap();
    let contact = a.contact(&b).unwrap();
    assert_eq!(contact.state, ContactState::Accepted);
    assert!(!contact.verified && !contact.key_mismatch);
    // The code reveals it.
    let code = b.core.invite(InvitationKind::Code, now).unwrap();
    assert_eq!(
        a.core.open_invitation(&code, now).unwrap(),
        Opened::Requested
    );
    a.work(&s);
    let contact = a.contact(&b).unwrap();
    assert!(!contact.verified && contact.key_mismatch);

    // Through an invitation nothing is sent at all.
    let mut c = App::with_account(&s, N3, "Carl");
    c.swap = swap(&b);
    let code = b.core.invite(InvitationKind::Code, now).unwrap();
    c.core.open_invitation(&code, now).unwrap();
    c.work(&s);
    let contact = c.contact(&b).unwrap();
    assert!(!contact.verified && contact.key_mismatch);
    assert!(c.swap.as_ref().unwrap().caught.is_empty());
    assert_eq!(c.deliveries, (0, 0));
    b.work(&s);
    assert!(b.core.contacts(now).unwrap().is_empty());
}

/// A record of one account with the package of another one does not even fit together.
#[test]
fn server_swaps_record() {
    let s = Server::start();
    let mut a = App::with_account(&s, N1, "Anna");
    let b = App::with_account(&s, N2, "Ben");
    let c = App::with_account(&s, N3, "Carl");
    let now = s.clock.now();
    let token: String = a.log_in(&s).ok()["token"].as_str().unwrap().into();
    let take = |of: &App| {
        let path = format!("/packages/{}/take", hex(&of.account()));
        s.call("POST", &path, &token, json!({})).ok()
    };
    let (from_b, from_c) = (take(&b), take(&c));
    a.core.request(&b.account(), None, now).unwrap();
    for parts in [
        [&from_c, &from_b, &from_b],
        [&from_b, &from_c, &from_b],
        [&from_b, &from_b, &from_c],
    ] {
        let [record, key, package] = parts;
        let (record, key) = (unb64(&record["record"]), unb64(&key["envelope_key"]));
        let package = unb64(&package["package"]);
        a.core.release_tasks().unwrap();
        let taken = a
            .core
            .package_taken(&b.account(), &record, &key, &package, now);
        assert!(taken.is_err());
        assert_eq!(a.core.chat_with(&b.account()).unwrap(), None);
    }
}

#[test]
fn lost_answer_on_registration() {
    let s = Server::start();
    let mut a = App::new();
    a.core.prepare_account(None).unwrap();
    // The app is closed before it sees the answer.
    a.register(&s, N1, "new").ok();
    a.reopen();
    assert_eq!(a.core.account_state().unwrap(), AccountState::Pending);
    a.log_in(&s).ok();
    a.core.set_account_state(AccountState::Active).unwrap();
    a.work(&s);
    assert_eq!(s.existing(N1)["account"], hex(&a.account()));
}

#[test]
fn lost_request_on_recovery() {
    let s = Server::start();
    let old = App::with_account(&s, N1, "Anna");
    let mut new = App::new();
    let lost = new.core.prepare_account(Some(old.account())).unwrap();
    new.log_in(&s).fails(403, "replaced");
    let again = new.core.prepare_account(Some(old.account())).unwrap();
    assert_ne!(lost.device, again.device);
    new.register(&s, N1, "recover").ok();
    new.core.set_account_state(AccountState::Active).unwrap();
    new.work(&s);
    old.log_in(&s).fails(403, "replaced");
}

#[test]
fn server_forgot_the_account() {
    let s = Server::start();
    let (mut a, mut b) = friends(&s);
    assert_chat_works(&s, &mut a, &mut b);

    // As after an old backup.
    let accounts = rusqlite::Connection::open(s.data("konten.sqlite")).unwrap();
    for table in ["devices", "accounts"] {
        let sql = format!("DELETE FROM {table} WHERE account = ?1");
        accounts.execute(&sql, [a.account()]).unwrap();
    }
    a.log_in(&s).fails(404, "unknown");
    a.core.set_account_state(AccountState::Unknown).unwrap();
    s.app.clean_up().unwrap();

    a.register(&s, N1, "new").ok();
    a.core.set_account_state(AccountState::Active).unwrap();
    a.work(&s);
    assert_chat_works(&s, &mut b, &mut a);
}

#[test]
fn server_loses_the_queue() {
    let s = Server::start();
    let (mut a, mut b) = friends(&s);
    a.send(&s, &b, "lost");
    let s = s.restart_after(|data| {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(data.join(format!("warteschlange.sqlite{suffix}")));
        }
    });
    let token: String = b.log_in(&s).ok()["token"].as_str().unwrap().into();
    let status = s.call("GET", "/account", &token, Value::Null).ok();
    assert_eq!(status["address_known"], false);
    assert_eq!(status["packages_left"], 0);
    a.work(&s);
    b.work(&s);
    let status = s.call("GET", "/account", &token, Value::Null).ok();
    assert_eq!(status["address_known"], true);
    assert_eq!(status["packages_left"], 5);
    assert_chat_works(&s, &mut a, &mut b);
    assert_eq!((a.deliveries.0, b.deliveries.0), (1, 0));
}

#[test]
fn recovered_phone() {
    let s = Server::start();
    let (mut friend, mut old) = friends(&s);
    assert_chat_works(&s, &mut friend, &mut old);
    let (chat, before) = (
        friend.chat(&old),
        friend.core.peer(&friend.chat(&old)).unwrap(),
    );

    let mut new = App::recovered(&s, N2, &old);
    assert!(new.core.contacts(s.clock.now()).unwrap().is_empty());
    friend.core.set_name("Anna 2").unwrap();
    friend.work(&s);
    let contact = friend.contact(&new).unwrap();
    assert!(contact.new_phone && contact.state == ContactState::Accepted);
    new.work(&s);
    assert_eq!(new.state(&friend), ContactState::Incoming);
    new.core.accept(&friend.account(), s.clock.now()).unwrap();
    settle(&s, &mut new, &mut friend);
    let after = friend.core.peer(&friend.chat(&new)).unwrap();
    assert_eq!(before.account, after.account);
    assert_ne!(before.device, after.device);
    assert_ne!(before.account_key, after.account_key);
    assert_chat_works(&s, &mut friend, &mut new);

    old.log_in(&s).fails(403, "replaced");
    old.core.set_account_state(AccountState::Replaced).unwrap();
    old.reopen();
    assert_eq!(old.core.history(&chat).unwrap()[0].text, "a0");
    assert_eq!(friend.core.history(&chat).unwrap().len(), 6);
}

/// Nothing goes out in another size, whatever it contains.
#[test]
fn only_fixed_sizes() {
    let s = Server::start();
    let (mut a, mut b) = friends(&s);
    for text in ["", "x", &"x".repeat(4000), &"🎉".repeat(4000)] {
        // `deliver` checks the size.
        a.send(&s, &b, text);
        assert_eq!(b.texts(&s), [text]);
    }
    s.clock.advance(30 * DAY);
    settle(&s, &mut a, &mut b);
    assert_chat_works(&s, &mut a, &mut b);
    let path = format!("/queue/{}", hex(&b.core.registration().unwrap().device));
    let token: String = a.log_in(&s).ok()["token"].as_str().unwrap().into();
    s.raw("POST", &path, &token, vec![0; 4097])
        .fails(400, "bad_request");
}
