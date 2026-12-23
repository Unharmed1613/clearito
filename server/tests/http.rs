//! Talks to the server over real HTTP.

use std::io::Write;
use std::sync::{Arc, Mutex};

use base64::{Engine, prelude::BASE64_STANDARD};
use clearito_chat::{ChatEngine, Event};
use clearito_mls_api::MlsEngine;
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    fn lines(&self) -> Vec<Value> {
        let text = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

struct Server {
    url: String,
    log: Log,
    _runtime: tokio::runtime::Runtime,
}

impl Server {
    fn start() -> Server {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let log = Log::default();
        let router = clearito_server::router(Box::new(log.clone()));
        runtime.spawn(async move { axum::serve(listener, router).await });
        Server {
            url,
            log,
            _runtime: runtime,
        }
    }

    fn put_packages(&self, device: &str, packages: &[Vec<u8>], last_resort: &[u8]) {
        let packages: Vec<_> = packages.iter().map(|p| BASE64_STANDARD.encode(p)).collect();
        let body =
            json!({ "packages": packages, "last_resort": BASE64_STANDARD.encode(last_resort) });
        ureq::put(format!("{}/packages/{device}", self.url))
            .send_json(body)
            .unwrap();
    }

    fn take(&self, device: &str) -> Result<Vec<u8>, ureq::Error> {
        ureq::post(format!("{}/packages/{device}/take", self.url))
            .send_empty()?
            .body_mut()
            .read_to_vec()
    }

    fn push(&self, device: &str, packet: &[u8]) -> String {
        let mut response = ureq::post(format!("{}/queue/{device}", self.url))
            .send(packet)
            .unwrap();
        response.body_mut().read_to_string().unwrap()
    }

    fn waiting(&self, device: &str) -> Vec<(String, Vec<u8>)> {
        let mut response = ureq::get(format!("{}/queue/{device}", self.url))
            .call()
            .unwrap();
        let list: Value = response.body_mut().read_json().unwrap();
        let entry = |v: &Value| {
            let packet = BASE64_STANDARD
                .decode(v["packet"].as_str().unwrap())
                .unwrap();
            (v["id"].as_str().unwrap().to_owned(), packet)
        };
        list.as_array().unwrap().iter().map(entry).collect()
    }

    fn delete(&self, device: &str, id: &str) {
        ureq::delete(format!("{}/queue/{device}/{id}", self.url))
            .call()
            .unwrap();
    }
}

const A: &str = "000102030405060708090a0b0c0d0e0f";
const B: &str = "ffffffffffffffffffffffffffffffff";

#[test]
fn queue_keeps_the_order_until_deleted() {
    let server = Server::start();
    let ids: Vec<_> = [b"1", b"2", b"3"]
        .iter()
        .map(|p| server.push(A, *p))
        .collect();
    server.push(B, b"other");
    let packets = |s: &Server| s.waiting(A).into_iter().map(|(_, p)| p).collect::<Vec<_>>();
    assert_eq!(packets(&server), [b"1", b"2", b"3"]);
    assert_eq!(
        packets(&server),
        [b"1", b"2", b"3"],
        "reading does not delete"
    );
    server.delete(A, &ids[1]);
    assert_eq!(packets(&server), [b"1", b"3"]);
    ureq::post(format!("{}/test/drop/{A}", server.url))
        .send_empty()
        .unwrap();
    assert!(packets(&server).is_empty());
    assert_eq!(server.waiting(B).len(), 1);
}

#[test]
fn each_package_is_handed_out_once_then_the_last_resort() {
    let server = Server::start();
    assert!(server.take(A).is_err(), "nothing there yet");
    server.put_packages(A, &[b"one".to_vec(), b"two".to_vec()], b"last");
    let taken: Vec<_> = (0..4).map(|_| server.take(A).unwrap()).collect();
    assert_eq!(taken, [&b"one"[..], b"two", b"last", b"last"]);
    server.put_packages(A, &[b"three".to_vec()], b"new last");
    assert_eq!(server.take(A).unwrap(), b"three");
    assert_eq!(server.take(A).unwrap(), b"new last");
}

#[test]
fn rejects_malformed_device_ids() {
    let server = Server::start();
    for bad in ["x", &A[1..], "zz0102030405060708090a0b0c0d0e0f"] {
        assert!(
            ureq::get(format!("{}/queue/{bad}", server.url))
                .call()
                .is_err(),
            "{bad}"
        );
    }
}

fn open(dir: &tempfile::TempDir, name: &str, mls: Box<dyn MlsEngine>) -> (ChatEngine, String) {
    let chat = ChatEngine::open(&dir.path().join(name), &[1; 32], mls).unwrap();
    let device = chat
        .device_id()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    (chat, device)
}

/// Fetches, stores and only then deletes, like the app.
fn fetch(server: &Server, chat: &mut ChatEngine, device: &str) -> Vec<Event> {
    let mut events = Vec::new();
    for (id, packet) in server.waiting(device) {
        events.extend(chat.receive(&packet).unwrap());
        server.delete(device, &id);
    }
    events
}

fn second_chat_uses_the_last_resort(make: fn() -> Box<dyn MlsEngine>) {
    let server = Server::start();
    let dir = tempfile::tempdir().unwrap();
    let (mut b, b_id) = open(&dir, "b", make());
    let packages = b.key_packages(1, false).unwrap();
    let last = b.key_packages(1, true).unwrap().remove(0);
    server.put_packages(&b_id, &packages, &last);
    for name in ["a", "c"] {
        let (mut a, a_id) = open(&dir, name, make());
        let package = server.take(&b_id).unwrap();
        assert_eq!(package == last, name == "c");
        let chat = a.start(&package).unwrap();
        server.push(&b_id, &a.send(&chat, "hello").unwrap());
        assert!(matches!(
            &fetch(&server, &mut b, &b_id)[..],
            [Event::Joined { .. }, Event::Message { .. }]
        ));
        server.push(&a_id, &b.send(&chat, "welcome").unwrap());
        assert!(
            matches!(&fetch(&server, &mut a, &a_id)[..], [Event::Message { text, .. }] if text == "welcome")
        );
        assert_eq!(a.round(&chat).unwrap(), b.round(&chat).unwrap());
        assert!(server.waiting(&b_id).is_empty());
    }

    // What the server saw: the sizes and the readable MLS header, never a text.
    let lines = server.log.lines();
    let delivery = lines.iter().find(|l| l["request"] == "deliver").unwrap();
    assert_eq!(delivery["to"], b_id);
    assert_eq!(delivery["message"]["round"], 1);
    assert_eq!(delivery["message"]["content"], "Application");
    assert_eq!(delivery["message"]["group"], delivery["chat"]);
    assert!(delivery["welcome"]["bytes"].as_u64().unwrap() > 1000);
    assert!(
        !String::from_utf8(server.log.0.lock().unwrap().clone())
            .unwrap()
            .contains("hello")
    );
}

#[test]
fn second_chat_uses_the_last_resort_openmls() {
    second_chat_uses_the_last_resort(|| Box::new(clearito_mls_openmls::OpenMlsEngine::new_0020()));
}

#[test]
fn second_chat_uses_the_last_resort_mls_rs() {
    second_chat_uses_the_last_resort(|| Box::new(clearito_mls_rs_engine::MlsRsEngine::new()));
}
