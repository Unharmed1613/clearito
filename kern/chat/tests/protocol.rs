//! How a chat behaves when packets are lost, doubled, swapped or late.

mod common;

use std::collections::{HashSet, VecDeque};

use clearito_chat::{ChatError, Event, Packet};
use clearito_mls_api::{Header, MlsError};
use common::{Make, Phone, connected, started};

for_all_suites! {
    turns_alternate monologue_renews_once both_send_at_once first_packets_lost offline_forty_days
    duplicate_packet damaged_packet_changes_nothing renewal_without_message_confirms
    history_survives_reopen chat_with_unknown_id_is_refused
    random_network random_loss_in_order
}

fn may_renew(phone: &Phone) -> bool {
    let db = clearito_chat::db::open(&phone.path(), &common::KEY).unwrap();
    db.query_row("SELECT may_renew FROM chats", [], |r| r.get(0))
        .unwrap()
}

fn send_now(events: &[Event]) -> Option<Vec<u8>> {
    events.iter().find_map(|e| match e {
        Event::SendNow { packet, .. } => Some(packet.clone()),
        _ => None,
    })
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
            let p = from.chat.send(&id, &text).unwrap();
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
        let p = a.chat.send(&id, &i.to_string()).unwrap();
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
    let from_a = a.chat.send(&id, "from a").unwrap();
    let from_b = b.chat.send(&id, "from b").unwrap();
    let events = a.reads(&from_b, "from b");
    b.reads(&from_a, "from a");
    let again = send_now(&events).expect("b's message came from the round before");
    assert_eq!(b.chat.receive(&again).unwrap(), vec![]);
    assert_eq!(a.chat.round(&id).unwrap(), b.chat.round(&id).unwrap());
    let p = b.chat.send(&id, "goes on").unwrap();
    assert_eq!(send_now(&a.reads(&p, "goes on")), None);
}

fn first_packets_lost(make: Make) {
    let (mut a, mut b, id) = started(make);
    for i in 0..5 {
        a.chat.send(&id, &format!("lost {i}")).unwrap();
    }
    let p = a.chat.send(&id, "arrives").unwrap();
    let events = b.reads(&p, "arrives");
    assert_eq!(events[0], Event::Joined { chat: id });
    let p = b.chat.send(&id, "answer").unwrap();
    a.reads(&p, "answer");
    let p = a.chat.send(&id, "no welcome needed any more").unwrap();
    assert_eq!(Packet::decode(&p).unwrap().welcome, None);
}

fn offline_forty_days(make: Make) {
    let (mut a, mut b, id) = connected(make);
    for i in 0..3 {
        a.chat.send(&id, &format!("expired {i}")).unwrap();
    }
    assert!(a.chat.round(&id).unwrap() > b.chat.round(&id).unwrap());

    let late = [
        b.chat.send(&id, "back 1").unwrap(),
        b.chat.send(&id, "back 2").unwrap(),
    ];
    let events = a.reads(&late[0], "back 1");
    a.reads(&late[1], "back 2");
    let again = send_now(&events).expect("a repeats the renewal");
    assert_eq!(Packet::decode(&again).unwrap().message, None);
    b.chat.receive(&again).unwrap();
    assert_eq!(a.chat.round(&id).unwrap(), b.chat.round(&id).unwrap());
    let p = b.chat.send(&id, "b to a").unwrap();
    a.reads(&p, "b to a");
    let p = a.chat.send(&id, "a to b").unwrap();
    b.reads(&p, "a to b");
    assert_eq!(a.chat.round(&id).unwrap(), b.chat.round(&id).unwrap());
}

fn duplicate_packet(make: Make) {
    let (mut a, mut b, id) = connected(make);
    let p = a.chat.send(&id, "once").unwrap();
    b.reads(&p, "once");
    let before = (b.chat.history(&id).unwrap(), b.chat.round(&id).unwrap());
    assert_eq!(b.chat.receive(&p).unwrap(), vec![Event::Duplicate]);
    assert_eq!((b.chat.history(&id).unwrap(), b.chat.round(&id).unwrap()), before);
    let p = a.chat.send(&id, "next").unwrap();
    b.reads(&p, "next");
}

fn damaged_packet_changes_nothing(make: Make) {
    let (mut a, mut b, id) = connected(make);
    let good = a.chat.send(&id, "good").unwrap();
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
    assert!(b.chat.receive(&damaged.encode()).is_err());
    let mut damaged = packet.clone();
    damaged
        .renewal
        .as_mut()
        .unwrap()
        .last_mut()
        .into_iter()
        .for_each(|x| *x ^= 1);
    assert!(b.chat.receive(&damaged.encode()).is_err());
    assert!(b.chat.receive(&good[..good.len() - 1]).is_err());
    assert!(b.chat.receive(&[]).is_err());
    assert_eq!(b.chat.round(&id).unwrap(), before);
    b.reads(&good, "good");
}

fn renewal_without_message_confirms(make: Make) {
    let (mut a, mut b, id) = connected(make);
    let p = a.chat.send(&id, "1").unwrap();
    b.reads(&p, "1");
    let p = b.chat.send(&id, "2").unwrap();
    // Only b's renewal gets through, as it does in a SendNow packet. It builds on a's renewal,
    // so a knows that b has applied that one.
    let only = Packet {
        message: None,
        ..Packet::decode(&p).unwrap()
    };
    a.chat.receive(&only.encode()).unwrap();
    let before = a.chat.round(&id).unwrap();
    let p = a.chat.send(&id, "3").unwrap();
    assert_eq!(a.chat.round(&id).unwrap(), before + 1, "a may renew again");
    b.reads(&p, "3");
    assert_eq!(b.chat.round(&id).unwrap(), before + 1);
}

fn history_survives_reopen(make: Make) {
    let (mut a, mut b, id) = connected(make);
    let p = a.chat.send(&id, "grüße 👋").unwrap();
    let (path, device) = (b.path(), b.chat.registration().unwrap());
    b.chat = clearito_chat::ChatEngine::open(&path, &common::KEY, make()).unwrap();
    assert_eq!(b.chat.registration().unwrap(), device);
    b.reads(&p, "grüße 👋");
    assert_eq!(b.texts(&id), ["hello", "hi", "grüße 👋"]);
    let mine: Vec<bool> = b.chat.history(&id).unwrap().iter().map(|m| m.mine).collect();
    assert_eq!(mine, [false, true, false]);
}

fn chat_with_unknown_id_is_refused(make: Make) {
    let (mut a, mut b, id) = started(make);
    assert!(matches!(a.chat.send(&[1; 16], "x"), Err(ChatError::UnknownChat)));
    assert!(matches!(a.chat.round(&[1; 16]), Err(ChatError::UnknownChat)));
    let p = Packet::decode(&a.chat.send(&id, "x").unwrap()).unwrap();
    let without_welcome = Packet {
        welcome: None,
        record: None,
        ..p.clone()
    };
    assert!(matches!(
        b.chat.receive(&without_welcome.encode()),
        Err(ChatError::UnknownChat)
    ));
    // The readable chat id has to match the one inside the welcome.
    assert!(
        b.chat
            .receive(
                &Packet {
                    chat: [1; 16],
                    ..p.clone()
                }
                .encode()
            )
            .is_err()
    );
    b.reads(&p.encode(), "x");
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
        match phone.chat.receive(packet) {
            Ok(events) => {
                for event in events {
                    match event {
                        Event::Message { text, .. } => {
                            assert!(self.delivered[to].insert(text.clone()), "{text} arrived twice");
                        }
                        Event::SendNow { packet, .. } => self.queues[1 - to].push_back(packet),
                        Event::Joined { .. } | Event::Duplicate => {}
                    }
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
        let (a, b, id) = started(make);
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
                let packet = sim.phones[who].chat.send(&id, &format!("{who}/{step}")).unwrap();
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
            let packet = sim.phones[who].chat.send(&id, &text).unwrap();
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
