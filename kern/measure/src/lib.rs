//! Sizes and speed of an MLS library, measured on an encrypted database file like the real one.

use std::path::Path;
use std::time::{Duration, Instant};

use clearito_chat::{Packet, db};
use clearito_mls_api::{ChatId, MlsEngine, MlsError};
use rusqlite::{Connection, Transaction};

struct Device<'a> {
    mls: &'a dyn MlsEngine,
    db: Connection,
    record: Vec<u8>,
}

impl<'a> Device<'a> {
    fn new(mls: &'a dyn MlsEngine, dir: &Path, name: &str, id: u8) -> Result<Self, MlsError> {
        let path = dir.join(name);
        // Leftovers of an interrupted measurement.
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(dir.join(format!("{name}{suffix}")));
        }
        let mut db = db::open(&path, &[3; 32]).map_err(|e| MlsError::Storage(e.to_string()))?;
        mls.migrate(&mut db)?;
        let mut device = Self {
            mls,
            db,
            record: Vec::new(),
        };
        device.record = device.run(|mls, tx| mls.create_identity(tx, &[id; 16], &[id; 16]))?;
        Ok(device)
    }

    fn run<T>(
        &mut self,
        f: impl FnOnce(&dyn MlsEngine, &Transaction) -> Result<T, MlsError>,
    ) -> Result<T, MlsError> {
        let tx = self.db.transaction()?;
        let out = f(self.mls, &tx)?;
        tx.commit()?;
        Ok(out)
    }

    fn timed<T>(
        &mut self,
        times: &mut Vec<Duration>,
        f: impl FnOnce(&dyn MlsEngine, &Transaction) -> Result<T, MlsError>,
    ) -> Result<T, MlsError> {
        let start = Instant::now();
        let out = self.run(f)?;
        times.push(start.elapsed());
        Ok(out)
    }
}

/// Runs every step `runs` times and returns a Markdown table.
pub fn measure(mls: &dyn MlsEngine, dir: &Path, runs: usize) -> Result<String, MlsError> {
    let mut a = Device::new(mls, dir, "measure-a.db", 1)?;
    let mut b = Device::new(mls, dir, "measure-b.db", 2)?;
    let [
        mut package,
        mut start,
        mut join,
        mut send,
        mut receive,
        mut renew,
        mut apply,
    ] = std::array::from_fn(|_| Vec::with_capacity(runs));

    let mut chat: ChatId = [0; 16];
    let (mut package_size, mut welcome) = (0, Vec::new());
    for i in 0..runs {
        chat[..8].copy_from_slice(&(i as u64).to_be_bytes());
        let key_package = b
            .timed(&mut package, |mls, tx| mls.key_packages(tx, 1, false))?
            .remove(0);
        package_size = key_package.len();
        welcome = a
            .timed(&mut start, |mls, tx| {
                mls.start_chat(tx, &chat, &b.record, &key_package)
            })?
            .0;
        b.timed(&mut join, |mls, tx| mls.join_chat(tx, &welcome, &a.record))?;
    }

    // Message ids take 16 bytes, see the chat engine.
    let short = [b'x'; 16 + 20];
    let long = [b'x'; 16 + 4000];
    // The limit counts characters, and one character takes up to 4 bytes.
    let longest = [b'x'; 16 + 4 * 4000];
    for _ in 0..runs {
        let m = a.timed(&mut send, |mls, tx| mls.encrypt(tx, &chat, &short))?;
        b.timed(&mut receive, |mls, tx| mls.decrypt(tx, &chat, &m))?;
    }
    let short = a.run(|mls, tx| mls.encrypt(tx, &chat, &short))?;
    let long = a.run(|mls, tx| mls.encrypt(tx, &chat, &long))?;
    let longest = a.run(|mls, tx| mls.encrypt(tx, &chat, &longest))?;

    let mut commit = Vec::new();
    for i in 0..runs {
        let (from, to) = if i % 2 == 0 {
            (&mut a, &mut b)
        } else {
            (&mut b, &mut a)
        };
        commit = from.timed(&mut renew, |mls, tx| mls.renew(tx, &chat))?;
        to.timed(&mut apply, |mls, tx| mls.apply_renewal(tx, &chat, &commit))?;
    }

    let packet = |welcome: Option<&Vec<u8>>, renewal: Option<&Vec<u8>>, message: &Vec<u8>| {
        let message = Some(message.clone());
        Packet {
            version: clearito_chat::PACKET_VERSION,
            chat,
            welcome: welcome.cloned(),
            record: welcome.map(|_| a.record.clone()),
            renewal: renewal.cloned(),
            message,
        }
        .encode()
        .len()
    };
    let mut out = format!("## {}\n\n| Size | Bytes |\n| --- | ---: |\n", mls.name());
    for (name, size) in [
        ("key package", package_size),
        ("device record", a.record.len()),
        ("welcome", welcome.len()),
        ("welcome + device record", welcome.len() + a.record.len()),
        ("renewal", commit.len()),
        ("message, 20 characters", short.len()),
        ("message, 4000 characters", long.len()),
        ("message, 4000 emoji", longest.len()),
        ("packet: message 20", packet(None, None, &short)),
        (
            "packet: message 20 + renewal",
            packet(None, Some(&commit), &short),
        ),
        (
            "packet: message 20 + welcome",
            packet(Some(&welcome), None, &short),
        ),
        (
            "packet: message 4000 + renewal",
            packet(None, Some(&commit), &long),
        ),
        (
            "packet: message 4000 + welcome",
            packet(Some(&welcome), None, &long),
        ),
        (
            "packet: message 4000 emoji + renewal",
            packet(None, Some(&commit), &longest),
        ),
        (
            "packet: message 4000 emoji + welcome",
            packet(Some(&welcome), None, &longest),
        ),
    ] {
        out += &format!("| {name} | {size} |\n");
    }
    out += "\n| Time in ms | Median | 95 % |\n| --- | ---: | ---: |\n";
    for (name, mut times) in [
        ("create key package", package),
        ("start chat", start),
        ("join chat", join),
        ("send", send),
        ("receive", receive),
        ("renew", renew),
        ("apply renewal", apply),
    ] {
        times.sort();
        let at =
            |share: f64| times[((times.len() - 1) as f64 * share).round() as usize].as_secs_f64() * 1000.0;
        out += &format!("| {name} | {:.1} | {:.1} |\n", at(0.5), at(0.95));
    }
    Ok(out)
}
