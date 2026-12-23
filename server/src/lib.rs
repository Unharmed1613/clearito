//! Hands out key packages and keeps a queue of packets per device, all in memory.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::sync::{Arc, Mutex, MutexGuard};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, post, put};
use axum::{Json, Router};
use base64::{Engine, prelude::BASE64_STANDARD};
use clearito_chat::Packet;
use clearito_mls_api::Header;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Default)]
struct Device {
    packages: VecDeque<Vec<u8>>,
    last_resort: Option<Vec<u8>>,
    queue: VecDeque<(u64, Bytes)>,
}

struct Server {
    devices: HashMap<String, Device>,
    next_id: u64,
    log: Box<dyn Write + Send>,
}

type Shared = Arc<Mutex<Server>>;

impl Server {
    fn device(&mut self, id: &str) -> Result<&mut Device, StatusCode> {
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(StatusCode::BAD_REQUEST);
        }
        Ok(self.devices.entry(id.to_ascii_lowercase()).or_default())
    }

    fn log(&mut self, line: Value) -> Result<(), StatusCode> {
        writeln!(self.log, "{line}").map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    }
}

fn lock(server: &Shared) -> MutexGuard<'_, Server> {
    server.lock().unwrap_or_else(|e| e.into_inner())
}

/// `log` receives one JSON line per request with everything the server can see.
pub fn router(log: Box<dyn Write + Send>) -> Router {
    let server = Server {
        devices: HashMap::new(),
        next_id: 1,
        log,
    };
    Router::new()
        .route("/packages/{device}", put(store_packages))
        .route("/packages/{device}/take", post(take_package))
        .route("/queue/{device}", post(deliver).get(waiting))
        .route("/queue/{device}/{id}", delete(remove))
        .route("/test/drop/{device}", post(drop_all))
        .with_state(Arc::new(Mutex::new(server)))
}

#[derive(Deserialize)]
struct Packages {
    packages: Vec<String>,
    last_resort: String,
}

async fn store_packages(
    State(server): State<Shared>,
    Path(id): Path<String>,
    Json(body): Json<Packages>,
) -> Result<(), StatusCode> {
    let decode = |text: &String| {
        BASE64_STANDARD
            .decode(text)
            .map_err(|_| StatusCode::BAD_REQUEST)
    };
    let packages = body
        .packages
        .iter()
        .map(decode)
        .collect::<Result<Vec<_>, _>>()?;
    let last_resort = decode(&body.last_resort)?;
    let mut server = lock(&server);
    let device = server.device(&id)?;
    let sizes: Vec<_> = packages.iter().map(Vec::len).collect();
    let line = json!({ "request": "store packages", "of": id, "bytes": sizes, "last_resort_bytes": last_resort.len() });
    device.packages.extend(packages);
    device.last_resort = Some(last_resort);
    server.log(line)
}

async fn take_package(
    State(server): State<Shared>,
    Path(id): Path<String>,
) -> Result<Vec<u8>, StatusCode> {
    let mut server = lock(&server);
    let device = server.device(&id)?;
    let single_use = device.packages.pop_front();
    let last_resort = single_use.is_none();
    let package = single_use
        .or_else(|| device.last_resort.clone())
        .ok_or(StatusCode::NOT_FOUND)?;
    let left = device.packages.len();
    server.log(
        json!({ "request": "take package", "of": id, "last_resort": last_resort, "left": left }),
    )?;
    Ok(package)
}

/// What anyone can read from an MLS message without a key.
fn visible(message: &Option<Vec<u8>>) -> Value {
    let Some(bytes) = message else {
        return Value::Null;
    };
    match Header::parse(bytes) {
        Some(h) => json!({
            "bytes": bytes.len(), "group": hex(&h.group_id), "round": h.round, "content": format!("{:?}", h.content),
        }),
        None => json!({ "bytes": bytes.len() }),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

async fn deliver(
    State(server): State<Shared>,
    Path(id): Path<String>,
    packet: Bytes,
) -> Result<String, StatusCode> {
    let mut line = json!({ "request": "deliver", "to": id, "bytes": packet.len() });
    if let Ok(p) = Packet::decode(&packet) {
        line["version"] = p.version.into();
        line["chat"] = hex(&p.chat).into();
        line["welcome"] = visible(&p.welcome);
        line["renewal"] = visible(&p.renewal);
        line["message"] = visible(&p.message);
    }
    let mut server = lock(&server);
    let number = server.next_id;
    server.device(&id)?.queue.push_back((number, packet));
    server.next_id += 1;
    server.log(line)?;
    Ok(number.to_string())
}

async fn waiting(
    State(server): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<Value>, StatusCode> {
    let mut server = lock(&server);
    let entry = |(id, packet): &(u64, Bytes)| json!({ "id": id.to_string(), "packet": BASE64_STANDARD.encode(packet) });
    let list: Vec<_> = server.device(&id)?.queue.iter().map(entry).collect();
    server.log(json!({ "request": "fetch", "by": id, "waiting": list.len() }))?;
    Ok(Json(list.into()))
}

async fn remove(
    State(server): State<Shared>,
    Path((id, number)): Path<(String, u64)>,
) -> Result<(), StatusCode> {
    let mut server = lock(&server);
    server.device(&id)?.queue.retain(|(n, _)| *n != number);
    server.log(json!({ "request": "delete", "by": id, "packet": number }))
}

/// Plays the expiry after seven days.
async fn drop_all(State(server): State<Shared>, Path(id): Path<String>) -> Result<(), StatusCode> {
    let mut server = lock(&server);
    let dropped = std::mem::take(&mut server.device(&id)?.queue).len();
    server.log(json!({ "request": "drop", "of": id, "packets": dropped }))
}
