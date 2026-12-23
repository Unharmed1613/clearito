//! `crash_helper <library> <db> receive <packet file>` or `… send <chat id file> <packet file>`
//!
//! Runs one step in its own process, which dies at the point named in CLEARITO_CRASH_AT.

use std::path::Path;

use clearito_chat::ChatEngine;
use clearito_mls_api::MlsEngine;
use clearito_mls_openmls::OpenMlsEngine;
use clearito_mls_rs_engine::MlsRsEngine;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mls: Box<dyn MlsEngine> = match args[0] {
        "mls-rs" => Box::new(MlsRsEngine::new()),
        "openmls-0011" => Box::new(OpenMlsEngine::new_0011()),
        "openmls-0020" => Box::new(OpenMlsEngine::new_0020()),
        other => panic!("unknown library {other}"),
    };
    let mut chat = ChatEngine::open(Path::new(args[1]), &[5; 32], mls).unwrap();
    match args[2..] {
        ["receive", packet] => {
            chat.receive(&std::fs::read(packet).unwrap()).unwrap();
        }
        ["send", id, out] => {
            let id = std::fs::read(id).unwrap().try_into().unwrap();
            let packet = chat.send(&id, "sent while crashing").unwrap();
            std::fs::write(out, packet).unwrap();
        }
        _ => panic!("unknown arguments"),
    }
}
