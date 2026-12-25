//! How a chat behaves when packets are lost, doubled, swapped or late.

mod common;

use std::collections::{HashSet, VecDeque};

use clearito_chat::{ChatError, Event, Packet};
use clearito_mls_api::{Header, MlsError};
use common::{Make, Phone, connected, friends};

for_all_suites! {
    turns_alternate monologue_renews_once both_send_at_once first_packets_lost offline_forty_days
    duplicate_packet damaged_packet_changes_nothing renewal_without_message_confirms
    history_survives_reopen chat_with_unknown_id_is_refused text_with_a_welcome
    random_network random_loss_in_order
}

fn may_renew(phone: &Phone) -> bool {
    let db = clearito_chat::db::open(&phone.path(), &common::KEY).unwrap();
    db.query_row("SELECT may_renew FROM chats", [], |r| r.get(0))
        .unwrap()
}

fn turns_alternate(make: Make) {
    let (mut a, mut b, id) = connected(make);
    let mut round = a.chat.round(&id).unwrap();
    for i in 0..10 {
        let (from, to) = if i % 2 == 0 {
            (&mut a, &mut b)
        } else {
            (&mut b, &mut a)
        };
        for part in 0..2 {
            let text = format!("{i}.{part}");
            let p = from.packet(&id, &text);
            assert!(!(may_renew(from) && may_renew(to)), "both may renew");
            to.reads(&p, &text);
            assert!(!(may_renew(from) && may_renew(to)), "both may renew");
        }
        round += 1;
        assert_eq!(from.chat.round(&id).unwrap(), round);
        assert_eq!(to.chat.round(&id).unwrap(), round);
    }
}

fn monologue_renews_once(make: Make) {
    let (mut a, mut b, id) = connected(make);
    let before = a.chat.round(&id).unwrap();
    for i in 0..20 {
        let p = a.packet(&id, &i.to_string());
        assert!(
            Packet::decode(&p).unwrap().renewal.is_some(),
            "unconfirmed renewal is attached"
        );
        b.reads(&p, &i.to_string());
    }
    assert_eq!(a.chat.round(&id).unwrap(), before + 1);
    assert_eq!(b.chat.round(&id).unwrap(), before + 1);
}

fn both_send_at_once(make: Make) {
    let (mut a, mut b, id) = connected(make);
    let from_a = a.packet(&id, "from a");
    let from_b = b.packet(&id, "from b");
    a.reads(&from_b, "from b");
    b.reads(&from_a, "from a");
    let again = a.next_packet().expect("b's message came from the round before");
    assert_eq!(b.receive(&again).unwrap(), vec![]);
    assert_eq!(a.chat.round(&id).unwrap(), b.chat.round(&id).unwrap());
    let p = b.packet(&id, "goes on");
    a.reads(&p, "goes on");
    assert_eq!(a.next_packet(), None);
}

/// A pending welcome is attached until the other side has answered in the chat.
fn first_packets_lost(make: Make) {
    let (mut net, mut a, mut b) = common::strangers(make);
    a.chat.request(&b.account(), None, common::NOW).unwrap();
    a.step(&mut net, common::NOW);
    let first = a.next_packet().unwrap();
    assert!(Packet::decode(&first).unwrap().welcome.is_some());
    // Only the answer is needed to get rid of it.
    b.receive(&first).unwrap();
    b.work(&mut net, common::NOW);
    b.chat.accept(&a.account(), common::NOW).unwrap();
    let answer = b.next_packet().unwrap();
    a.receive(&answer).unwrap();
    let id = a.chat.chat_with(&b.account()).unwrap().unwrap();
    for i in 0..5 {
        a.packet(&id, &format!("lost {i}"));
    }
    let p = a.packet(&id, "arrives");
    assert_eq!(Packet::decode(&p).unwrap().welcome, None);
    b.reads(&p, "arrives");
    let p = b.packet(&id, "answer");
    a.reads(&p, "answer");
}

/// Requests crossed and one was lost, so the first text can be what brings the welcome along.
fn text_with_a_welcome(make: Make) {
    let (mut net, mut a, mut b) = common::strangers(make);
    a.chat.request(&b.account(), None, common::NOW).unwrap();
    b.chat.request(&a.account(), None, common::NOW).unwrap();
    while a.step(&mut net, common::NOW) || b.step(&mut net, common::NOW) {}
    net.lose(&b);
    for envelope in net.fetch(&a.device()) {
        a.chat.receive(&envelope, common::NOW).unwrap();
    }
    let id = a.chat.chat_with(&b.account()).unwrap().unwrap();
    let text = a.packet(&id, "too early");
    // B does not know yet that A has accepted, so nothing of it remains.
    let result = b.receive(&text);
    assert_eq!(result.unwrap(), [Event::Ignored]);
    let accept = a.next_packet().unwrap();
    b.receive(&accept).unwrap();
    assert_eq!(b.chat.chat_with(&a.account()).unwrap(), Some(id));
    let p = a.packet(&id, "in time");
    b.reads(&p, "in time");
}

fn offline_forty_days(make: Make) {
    let (mut a, mut b, id) = connected(make);
    for i in 0..3 {
        a.packet(&id, &format!("expired {i}"));
    }
    assert!(a.chat.round(&id).unwrap() > b.chat.round(&id).unwrap());

    let late = [b.packet(&id, "back 1"), b.packet(&id, "back 2")];
    a.reads(&late[0], "back 1");
    a.reads(&late[1], "back 2");
    let again = a.next_packet().expect("a repeats the renewal");
    assert_eq!(a.next_packet(), None, "once is enough");
    assert_eq!(Packet::decode(&again).unwrap().message, None);
    b.receive(&again).unwrap();
    assert_eq!(a.chat.round(&id).unwrap(), b.chat.round(&id).unwrap());
    let p = b.packet(&id, "b to a");
    a.reads(&p, "b to a");
    let p = a.packet(&id, "a to b");
    b.reads(&p, "a to b");
    assert_eq!(a.chat.round(&id).unwrap(), b.chat.round(&id).unwrap());
}

fn duplicate_packet(make: Make) {
    let (mut a, mut b, id) = connected(make);
    let p = a.packet(&id, "once");
    b.reads(&p, "once");
    let before = (b.chat.history(&id).unwrap(), b.chat.round(&id).unwrap());
    assert_eq!(b.receive(&p).unwrap(), vec![Event::Duplicate]);
    assert_eq!((b.chat.history(&id).unwrap(), b.chat.round(&id).unwrap()), before);
    let p = a.packet(&id, "next");
    b.reads(&p, "next");
}

fn damaged_packet_changes_nothing(make: Make) {
    let (mut a, mut b, id) = connected(make);
    let good = a.packet(&id, "good");
    let packet = Packet::decode(&good).unwrap();
    assert!(packet.renewal.is_some());
    let before = b.chat.round(&id).unwrap();
    // The renewal is fine but the message is not: neither may take effect.
    let mut damaged = packet.clone();
    damaged
        .message
        .as_mut()
        .unwrap()
        .last_mut()
        .into_iter()
        .for_each(|x| *x ^= 1);
    assert!(b.receive(&damaged.encode()).is_err());
    let mut damaged = packet.clone();
    damaged
        .renewal
        .as_mut()
        .unwrap()
        .last_mut()
        .into_iter()
        .for_each(|x| *x ^= 1);
    assert!(b.receive(&damaged.encode()).is_err());
    assert!(b.receive(&good[..good.len() - 1]).is_err());
    assert!(b.receive(&[]).is_err());
    assert_eq!(b.chat.round(&id).unwrap(), before);
    b.reads(&good, "good");
}

fn renewal_without_message_confirms(make: Make) {
    let (mut a, mut b, id) = connected(make);
    let p = a.packet(&id, "1");
    b.reads(&p, "1");
    let p = b.packet(&id, "2");
    // Only b's renewal gets through, as it does when it is repeated. It builds on a's renewal,
    // so a knows that b has applied that one.
    let only = Packet {
        message: None,
        ..Packet::decode(&p).unwrap()
    };
    a.receive(&only.encode()).unwrap();
    let before = a.chat.round(&id).unwrap();
    let p = a.packet(&id, "3");
    assert_eq!(a.chat.round(&id).unwrap(), before + 1, "a may renew again");
    b.reads(&p, "3");
    assert_eq!(b.chat.round(&id).unwrap(), before + 1);
}

fn history_survives_reopen(make: Make) {
    let (mut a, mut b, id) = connected(make);
    let p = a.packet(&id, "grüße 👋");
    let (path, device) = (b.path(), b.chat.registration().unwrap());
    b.chat = clearito_chat::ChatEngine::open(&path, &common::KEY, make()).unwrap();
    assert_eq!(b.chat.registration().unwrap(), device);
    b.reads(&p, "grüße 👋");
    assert_eq!(b.texts(&id), ["hello", "hi", "grüße 👋"]);
    let mine: Vec<bool> = b.chat.history(&id).unwrap().iter().map(|m| m.mine).collect();
    assert_eq!(mine, [false, true, false]);
}

fn chat_with_unknown_id_is_refused(make: Make) {
    let (mut net, mut a, mut b) = common::strangers(make);
    assert!(matches!(a.chat.send(&[1; 16], "x"), Err(ChatError::UnknownChat)));
    assert!(matches!(a.chat.round(&[1; 16]), Err(ChatError::UnknownChat)));
    a.chat.request(&b.account(), None, common::NOW).unwrap();
    a.step(&mut net, common::NOW);
    let p = Packet::decode(&a.next_packet().unwrap()).unwrap();
    let without_welcome = Packet {
        welcome: None,
        record: None,
        ..p.clone()
    };
    assert!(matches!(
        b.receive(&without_welcome.encode()),
        Err(ChatError::UnknownChat)
    ));
    // The readable chat id has to match the one inside the welcome.
    let other_id = Packet {
        chat: [1; 16],
        ..p.clone()
    };
    assert!(b.receive(&other_id.encode()).is_err());
    assert_eq!(b.receive(&p.encode()).unwrap(), []);
    b.work(&mut net, common::NOW);
    assert!(b.contact(&a.account(), common::NOW).is_some());
}

/// Small deterministic generator (splitmix64), so that a failing seed can be repeated.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % n
    }
}

struct Simulation {
    phones: [Phone; 2],
    /// Packets on their way to phone 0 and phone 1.
    queues: [VecDeque<Vec<u8>>; 2],
    /// Texts whose packets were delivered without an error.
    delivered: [HashSet<String>; 2],
    id: [u8; 16],
}

impl Simulation {
    fn deliver(&mut self, to: usize, packet: &[u8], reordered: bool) {
        let phone = &mut self.phones[to];
        let round = phone.chat.round(&self.id).ok();
        match phone.receive(packet) {
            Ok(events) => {
                for event in events {
                    match event {
                        Event::Message { text, .. } => {
                            assert!(self.delivered[to].insert(text.clone()), "{text} arrived twice");
                        }
                        Event::Duplicate => {}
                        other => panic!("{other:?}"),
                    }
                }
                while let Some(packet) = phone.next_packet() {
                    self.queues[1 - to].push_back(packet);
                }
            }
            // Swapped packets may belong to a round whose keys are gone. Nothing else may fail.
            Err(ChatError::Mls(MlsError::Undecryptable)) if reordered => {
                let message = Packet::decode(packet).unwrap().message.unwrap();
                assert!(Header::parse(&message).unwrap().round < round.unwrap());
                assert_eq!(phone.chat.round(&self.id).ok(), round);
            }
            Err(e) => panic!("{e}"),
        }
    }

    fn run(make: Make, seed: u64, reordered: bool) {
        let (_, a, b) = friends(make);
        let id = a.chat.chat_with(&b.account()).unwrap().unwrap();
        let mut sim = Simulation {
            phones: [a, b],
            queues: Default::default(),
            delivered: Default::default(),
            id,
        };
        let mut rng = Rng(seed);
        for step in 0..100 {
            let who = rng.below(2) as usize;
            let can_send = sim.phones[who].chat.round(&id).is_ok();
            if can_send && rng.below(2) == 0 {
                let packet = sim.phones[who].packet(&id, &format!("{who}/{step}"));
                if rng.below(100) >= 20 {
                    sim.queues[1 - who].push_back(packet.clone());
                    if rng.below(100) < 10 {
                        sim.queues[1 - who].push_back(packet);
                    }
                }
            } else {
                let window = if reordered {
                    sim.queues[who].len().min(5)
                } else {
                    1
                };
                let index = rng.below(window.max(1) as u64) as usize;
                if let Some(packet) = sim.queues[who].remove(index) {
                    sim.deliver(who, &packet, reordered);
                }
            }
        }
        // From here on nothing is lost any more.
        while let Some(to) = (0..2).find(|i| !sim.queues[*i].is_empty()) {
            let packet = sim.queues[to].pop_front().unwrap();
            sim.deliver(to, &packet, reordered);
        }
        for who in [0, 1] {
            let text = format!("final {who}");
            let packet = sim.phones[who].packet(&id, &text);
            sim.phones[1 - who].reads(&packet, &text);
            sim.delivered[1 - who].insert(text);
        }
        let [a, b] = &sim.phones;
        assert_eq!(a.chat.round(&id).unwrap(), b.chat.round(&id).unwrap());
        for (phone, delivered) in sim.phones.iter().zip(&sim.delivered) {
            let history = phone.chat.history(&id).unwrap();
            let theirs: Vec<_> = history.into_iter().filter(|m| !m.mine).map(|m| m.text).collect();
            assert_eq!(theirs.len(), delivered.len());
            assert_eq!(&theirs.into_iter().collect::<HashSet<_>>(), delivered);
        }
    }

    /// Runs fixed seeds on several threads and names the seeds that fail.
    fn run_all(make: Make, reordered: bool) {
        let next = std::sync::atomic::AtomicU64::new(0);
        let failed = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get().div_ceil(2)) {
                scope.spawn(|| {
                    loop {
                        let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if seed >= 150 {
                            break;
                        }
                        if std::panic::catch_unwind(|| Simulation::run(make, seed, reordered)).is_err() {
                            failed.lock().unwrap().push(seed);
                        }
                    }
                });
            }
        });
        let failed = failed.into_inner().unwrap();
        assert!(failed.is_empty(), "failing seeds: {failed:?}");
    }
}

fn random_network(make: Make) {
    Simulation::run_all(make, true);
}

/// The server's queue keeps the order, so here every delivered message has to be readable.
fn random_loss_in_order(make: Make) {
    Simulation::run_all(make, false);
}
