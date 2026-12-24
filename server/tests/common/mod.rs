//! A server on a random port, and phones that talk to it over real HTTP.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use base64::{Engine, prelude::BASE64_STANDARD};
use clearito_server::{App, Clock, Secrets, Settings, SmsError, SmsSender};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use tempfile::TempDir;

pub const N1: &str = "+49 171 3920001";
pub const N2: &str = "+49 171 3920002";
pub const N3: &str = "+49 171 3920003";
pub const PIN: &str = "739105";
pub const MINUTE: i64 = 60;
pub const DAY: i64 = 86_400;
/// 2027-01-10 12:00 UTC
pub const START: i64 = 1_799_582_400;

/// Keeps the messages instead of sending them.
#[derive(Default)]
pub struct Sms(pub Mutex<HashMap<String, String>>);

impl SmsSender for Sms {
    fn send(&self, number: &str, text: &str) -> Result<(), SmsError> {
        self.0.lock().unwrap().insert(number.into(), text.into());
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub status: u16,
    pub body: Value,
}

impl Reply {
    /// The request must have worked.
    #[track_caller]
    pub fn ok(self) -> Value {
        assert!((200..300).contains(&self.status), "{self:?}");
        self.body
    }

    #[track_caller]
    pub fn fails(self, status: u16, error: &str) -> Value {
        assert_eq!(
            (self.status, self.body["error"].as_str()),
            (status, Some(error)),
            "{self:?}"
        );
        self.body
    }
}

pub struct Server {
    url: String,
    agent: ureq::Agent,
    pub app: App,
    pub clock: Clock,
    pub sms: Arc<Sms>,
    pub dir: Arc<TempDir>,
    _runtime: tokio::runtime::Runtime,
}

impl Server {
    /// Without limits for SMS codes, because most tests need many.
    pub fn start() -> Server {
        Server::with(Settings {
            codes_per_hour: 1000,
            codes_per_day: 1000,
            ..Settings::default()
        })
    }

    pub fn with(settings: Settings) -> Server {
        let dir = Arc::new(tempfile::tempdir().unwrap());
        std::fs::create_dir(dir.path().join("data")).unwrap();
        Secrets::create(&dir.path().join("secrets")).unwrap();
        Server::open(dir, settings, Clock::stopped(START))
    }

    fn open(dir: Arc<TempDir>, settings: Settings, clock: Clock) -> Server {
        let sms = Arc::new(Sms::default());
        let secrets = Secrets::load(&dir.path().join("secrets")).unwrap();
        let data = dir.path().join("data");
        let app =
            clearito_server::open(&data, secrets, settings, clock.clone(), sms.clone()).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let router = app.router();
        runtime.spawn(async move { axum::serve(listener, router).await });
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        Server {
            url,
            agent,
            app,
            clock,
            sms,
            dir,
            _runtime: runtime,
        }
    }

    /// Stops the server and starts it again with the same files.
    pub fn restart(self) -> Server {
        let (dir, clock) = (self.dir.clone(), self.clock.clone());
        drop(self);
        Server::open(dir, Settings::default(), clock)
    }

    pub fn data(&self, file: &str) -> PathBuf {
        self.dir.path().join("data").join(file)
    }

    pub fn raw(&self, method: &str, path: &str, token: &str, body: Vec<u8>) -> Reply {
        let mut request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.url))
            .header("Content-Type", "application/json");
        if !token.is_empty() {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let response = match method {
            "GET" | "DELETE" => self.agent.run(request.body(()).unwrap()),
            _ => self.agent.run(request.body(body).unwrap()),
        };
        let mut response = response.unwrap();
        let text = response.body_mut().read_to_string().unwrap();
        Reply {
            status: response.status().as_u16(),
            body: serde_json::from_str(&text).unwrap_or(Value::String(text)),
        }
    }

    pub fn call(&self, method: &str, path: &str, token: &str, body: Value) -> Reply {
        self.raw(method, path, token, body.to_string().into())
    }

    pub fn post(&self, path: &str, body: Value) -> Reply {
        self.call("POST", path, "", body)
    }

    pub fn request_code(&self, number: &str) -> Reply {
        self.post("/codes", json!({ "number": number }))
    }

    pub fn last_code(&self, number: &str) -> String {
        let number = number.replace(' ', "");
        let text = self.sms.0.lock().unwrap()[&number].clone();
        let code = text.strip_prefix("clearito: ").unwrap();
        code[..6].into()
    }

    pub fn check(&self, number: &str, code: &str) -> Reply {
        self.post("/codes/check", json!({ "number": number, "code": code }))
    }

    /// Confirms the number by SMS and returns `ticket` and `existing`.
    pub fn confirm(&self, number: &str) -> Value {
        self.request_code(number).ok();
        self.check(number, &self.last_code(number)).ok()
    }

    pub fn ticket(&self, number: &str) -> String {
        self.confirm(number)["ticket"].as_str().unwrap().into()
    }

    pub fn existing(&self, number: &str) -> Value {
        self.confirm(number)["existing"].clone()
    }

    pub fn register(&self, phone: &Phone, ticket: &str, mode: &str, pin: Option<&str>) -> Reply {
        let mut body = json!({
            "ticket": ticket, "mode": mode, "account": hex(&phone.account), "device": hex(&phone.device),
            "login_key": b64(phone.key.verifying_key().as_bytes()), "record": b64(&phone.record),
        });
        if let Some(pin) = pin {
            body["pin"] = pin.into();
        }
        self.post("/accounts", body)
    }

    pub fn log_in(&self, phone: &Phone) -> Reply {
        let nonce = self.post("/challenge", json!({})).ok()["nonce"]
            .as_str()
            .unwrap()
            .to_owned();
        self.log_in_with(phone, &nonce)
    }

    pub fn log_in_with(&self, phone: &Phone, nonce: &str) -> Reply {
        let bytes: [u8; 32] = BASE64_STANDARD.decode(nonce).unwrap().try_into().unwrap();
        let message = clearito_wire::login_message(&phone.account, &phone.device, &bytes);
        let signature = phone.key.sign(&message).to_bytes();
        self.post(
            "/session",
            json!({ "account": hex(&phone.account), "device": hex(&phone.device), "nonce": nonce,
                    "signature": b64(&signature) }),
        )
    }

    /// A new session.
    pub fn token(&self, phone: &Phone) -> String {
        self.log_in(phone).ok()["token"].as_str().unwrap().into()
    }

    /// A phone with a new account.
    pub fn new_account(&self, number: &str) -> Phone {
        let phone = Phone::new();
        self.register(&phone, &self.ticket(number), "new", None)
            .ok();
        phone
    }

    pub fn status(&self, phone: &Phone) -> Value {
        self.call("GET", "/account", &self.token(phone), Value::Null)
            .ok()
    }

    pub fn set_pin(&self, phone: &Phone, current: Option<&str>, new: Option<&str>) -> Reply {
        let mut body = json!({});
        for (field, value) in [("current", current), ("new", new)] {
            if let Some(value) = value {
                body[field] = value.into();
            }
        }
        self.call("PUT", "/account/pin", &self.token(phone), body)
    }

    pub fn store_packages(
        &self,
        phone: &Phone,
        packages: &[&[u8]],
        last_resort: Option<&[u8]>,
    ) -> Reply {
        let mut body = json!({ "packages": packages.iter().map(|p| b64(p)).collect::<Vec<_>>() });
        if let Some(last) = last_resort {
            body["last_resort"] = b64(last).into();
        }
        self.call("PUT", "/packages", &self.token(phone), body)
    }

    /// `by` takes a package of `of`.
    pub fn take(&self, by: &Phone, of: &Phone) -> Reply {
        let path = format!("/packages/{}/take", hex(&of.account));
        self.call("POST", &path, &self.token(by), json!({}))
    }

    pub fn send(&self, from: &Phone, to: &Phone, packet: &[u8]) -> Reply {
        let path = format!("/queue/{}", hex(&to.device));
        self.raw("POST", &path, &self.token(from), packet.into())
    }

    /// Ids and packets.
    pub fn waiting(&self, phone: &Phone) -> Vec<(String, Vec<u8>)> {
        let list = self
            .call("GET", "/queue", &self.token(phone), Value::Null)
            .ok();
        let entry = |v: &Value| (v["id"].as_str().unwrap().to_owned(), unb64(&v["packet"]));
        list.as_array().unwrap().iter().map(entry).collect()
    }
}

/// Keys of a phone, without the chat core.
#[derive(Clone)]
pub struct Phone {
    pub account: [u8; 16],
    pub device: [u8; 16],
    pub key: SigningKey,
    pub record: Vec<u8>,
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).unwrap();
    bytes
}

impl Phone {
    pub fn new() -> Phone {
        Phone {
            account: random(),
            device: random(),
            key: SigningKey::from_bytes(&random()),
            record: random::<40>().into(),
        }
    }

    /// Another phone for the same account.
    pub fn successor(&self) -> Phone {
        Phone {
            account: self.account,
            ..Phone::new()
        }
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn b64(bytes: &[u8]) -> String {
    BASE64_STANDARD.encode(bytes)
}

pub fn unb64(value: &Value) -> Vec<u8> {
    BASE64_STANDARD.decode(value.as_str().unwrap()).unwrap()
}

/// Runs `work` in `n` threads at once.
pub fn at_once<T: Send>(n: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    std::thread::scope(|s| {
        let threads: Vec<_> = (0..n)
            .map(|i| {
                let work = &work;
                s.spawn(move || work(i))
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    })
}
