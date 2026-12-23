//! Prints sizes and speed of every library. Run it in release mode and with nothing else running.

use clearito_mls_api::MlsEngine;
use clearito_mls_openmls::OpenMlsEngine;
use clearito_mls_rs_engine::MlsRsEngine;

fn main() {
    let engines: [Box<dyn MlsEngine>; 3] = [
        Box::new(OpenMlsEngine::new_0020()),
        Box::new(OpenMlsEngine::new_0011()),
        Box::new(MlsRsEngine::new()),
    ];
    for engine in engines {
        let dir = tempfile::tempdir().expect("temporary directory");
        println!(
            "{}",
            clearito_measure::measure(&*engine, dir.path(), 100).expect("measurement")
        );
    }
}
