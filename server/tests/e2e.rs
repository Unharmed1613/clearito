//! The real core against the real server, over HTTP.

mod common;

use clearito_chat::{AccountState, ChatEngine, Event};
use clearito_mls_openmls::OpenMlsEngine;
use common::{N1, N2, N3, Reply, Server, b64, hex, unb64};
use serde_json::{Value, json};
use tempfile::TempDir;

struct App {
    dir: TempDir,
    core: ChatEngine,
}

fn open(dir: &TempDir) -> ChatEngine {
    let mls = Box::new(OpenMlsEngine::new_0020());
    ChatEngine::open(&dir.path().join("clearito.db"), &[1; 32], mls).unwrap()
}

impl App {
    fn new() -> App {
        let dir = tempfile::tempdir().unwrap();
        let core = open(&dir);
        App { dir, core }
    }

    /// Creates an account, logs in and uploads packages.
    fn with_account(s: &Server, number: &str) -> App {
        let mut app = App::new();
        app.core.prepare_account(None).unwrap();
        app.register(s, number, "new").ok();
        app.go_online(s);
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
        let signature = self
            .core
            .sign_login(&unb64(&nonce).try_into().unwrap())
            .unwrap();
        let r = self.core.registration().unwrap();
        let body = json!({ "account": hex(&r.account), "device": hex(&r.device), "nonce": nonce,
                           "signature": b64(&signature) });
        s.post("/session", body)
    }

    fn token(&self, s: &Server) -> String {
        self.log_in(s).ok()["token"].as_str().unwrap().into()
    }

    /// What the app does after the server has accepted the login.
    fn go_online(&mut self, s: &Server) {
        let token = self.token(s);
        self.core.set_account_state(AccountState::Active).unwrap();
        let encode = |p: Vec<Vec<u8>>| p.iter().map(|p| b64(p)).collect::<Vec<_>>();
        let packages = encode(self.core.key_packages(30, false).unwrap());
        let last = encode(self.core.key_packages(1, true).unwrap()).remove(0);
        let body = json!({ "packages": packages, "last_resort": last });
        assert_eq!(s.call("PUT", "/packages", &token, body).ok()["left"], 30);
        let address = json!({ "envelope_key": "AAAA", "delivery_hash": b64(&[0; 32]), "keep_previous": true });
        s.call("PUT", "/address", &token, address).ok();
    }

    fn account(&self) -> [u8; 16] {
        self.core.registration().unwrap().account
    }

    fn take(&self, s: &Server, of: [u8; 16]) -> Value {
        let path = format!("/packages/{}/take", hex(&of));
        s.call("POST", &path, &self.token(s), json!({})).ok()
    }

    fn start(&mut self, s: &Server, with: [u8; 16]) -> [u8; 16] {
        let taken = self.take(s, with);
        let chat = self
            .core
            .start(&unb64(&taken["record"]), &unb64(&taken["package"]))
            .unwrap();
        assert_eq!(self.core.peer(&chat).unwrap().account, with);
        chat
    }

    fn send(&mut self, s: &Server, chat: [u8; 16], text: &str) {
        let mut packet = self.core.send(&chat, text).unwrap();
        packet.push(1);
        packet.resize(32_768, 0);
        let device = hex(&self.core.peer(&chat).unwrap().device);
        s.raw("POST", &format!("/queue/{device}"), &self.token(s), packet)
            .ok();
    }

    /// Fetches, stores and only then deletes.
    fn receive(&mut self, s: &Server) -> Vec<String> {
        let token = self.token(s);
        let mut texts = Vec::new();
        for entry in s
            .call("GET", "/queue", &token, Value::Null)
            .ok()
            .as_array()
            .unwrap()
        {
            let mut packet = unb64(&entry["packet"]);
            packet.truncate(packet.iter().rposition(|b| *b != 0).unwrap());
            for event in self.core.receive(&packet).unwrap() {
                if let Event::Message { text, .. } = event {
                    texts.push(text);
                }
            }
            let path = format!("/queue/{}", entry["id"].as_str().unwrap());
            s.call("DELETE", &path, &token, Value::Null).ok();
        }
        texts
    }
}

#[test]
fn two_accounts_chat() {
    let s = Server::start();
    let (mut a, mut b) = (App::with_account(&s, N1), App::with_account(&s, N2));
    let chat = a.start(&s, b.account());
    for i in 0..3 {
        a.send(&s, chat, &format!("a{i}"));
        assert_eq!(b.receive(&s), [format!("a{i}")]);
        b.send(&s, chat, &format!("b{i}"));
        assert_eq!(a.receive(&s), [format!("b{i}")]);
    }
    assert_eq!(b.core.peer(&chat).unwrap().account, a.account());
    assert_eq!(a.core.round(&chat).unwrap(), b.core.round(&chat).unwrap());
    assert!(a.receive(&s).is_empty() && b.receive(&s).is_empty());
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
    a.go_online(&s);
    assert_eq!(a.core.account_state().unwrap(), AccountState::Active);
    assert_eq!(s.existing(N1)["account"], hex(&a.account()));
}

#[test]
fn lost_request_on_recovery() {
    let s = Server::start();
    let old = App::with_account(&s, N1);
    let mut new = App::new();
    let lost = new.core.prepare_account(Some(old.account())).unwrap();
    new.log_in(&s).fails(403, "replaced");
    let again = new.core.prepare_account(Some(old.account())).unwrap();
    assert_ne!(lost.device, again.device);
    new.register(&s, N1, "recover").ok();
    new.go_online(&s);
    old.log_in(&s).fails(403, "replaced");
}

#[test]
fn server_forgot_the_account() {
    let s = Server::start();
    let (mut a, mut b) = (App::with_account(&s, N1), App::with_account(&s, N2));
    let chat = a.start(&s, b.account());
    a.send(&s, chat, "before");
    assert_eq!(b.receive(&s), ["before"]);

    // As after an old backup.
    let accounts = rusqlite::Connection::open(s.data("konten.sqlite")).unwrap();
    accounts
        .execute("DELETE FROM devices WHERE account = ?1", [a.account()])
        .unwrap();
    accounts
        .execute("DELETE FROM accounts WHERE account = ?1", [a.account()])
        .unwrap();
    a.log_in(&s).fails(404, "unknown");
    a.core.set_account_state(AccountState::Unknown).unwrap();
    s.app.clean_up().unwrap();

    a.register(&s, N1, "new").ok();
    a.go_online(&s);
    b.send(&s, chat, "after");
    assert_eq!(a.receive(&s), ["after"]);
    a.send(&s, chat, "still here");
    assert_eq!(b.receive(&s), ["still here"]);
}

#[test]
fn recovered_account_has_new_keys() {
    let s = Server::start();
    let (mut old, mut friend) = (App::with_account(&s, N1), App::with_account(&s, N2));
    let chat = friend.start(&s, old.account());
    friend.send(&s, chat, "hello");
    assert_eq!(old.receive(&s), ["hello"]);
    let before = friend.core.peer(&chat).unwrap();

    let mut new = App::new();
    new.core.prepare_account(Some(old.account())).unwrap();
    new.register(&s, N1, "recover").ok();
    new.go_online(&s);
    let chat_with_new = friend.start(&s, old.account());
    let after = friend.core.peer(&chat_with_new).unwrap();
    assert_eq!(before.account, after.account);
    assert_ne!(before.device, after.device);
    assert_ne!(before.account_key, after.account_key);

    old.log_in(&s).fails(403, "replaced");
    old.core.set_account_state(AccountState::Replaced).unwrap();
    old.reopen();
    assert_eq!(old.core.history(&chat).unwrap()[0].text, "hello");
}

/// If the server swaps record AND package for those of an account of its own, including a matching
/// account key, nothing here can notice it. Only comparing the account keys by QR code does (stage 3).
#[test]
fn server_swaps_record() {
    let s = Server::start();
    let [mut a, b, c] = [N1, N2, N3].map(|n| App::with_account(&s, n));
    let (from_b, from_c) = (a.take(&s, b.account()), a.take(&s, c.account()));
    for (record, package) in [(&from_c, &from_b), (&from_b, &from_c)] {
        let result = a
            .core
            .start(&unb64(&record["record"]), &unb64(&package["package"]));
        assert!(result.is_err());
    }
    a.core
        .start(&unb64(&from_b["record"]), &unb64(&from_b["package"]))
        .unwrap();
}
