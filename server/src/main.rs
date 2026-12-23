//! `clearito-server init-secrets <file>` creates the keys, `clearito-server <data dir> <secrets file>`
//! runs the server. It only listens on this computer.

use std::error::Error;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clearito_server::{Clock, Secrets, Settings, SmsSender};

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["init-secrets", file] => Secrets::create(Path::new(file)).map_err(Into::into),
        [data, secrets] => run(Path::new(data), Path::new(secrets)).await,
        _ => Err("usage: clearito-server init-secrets <file> | <data dir> <secrets file>".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(data: &Path, secrets: &Path) -> Result<(), Box<dyn Error>> {
    let sms = sms_service()?;
    let secrets = Secrets::load(secrets)?;
    std::fs::create_dir_all(data)?;
    let app = clearito_server::open(data, secrets, Settings::default(), Clock::system(), sms)?;
    let cleaner = app.clone();
    tokio::spawn(async move {
        let mut hour = tokio::time::interval(Duration::from_secs(3600));
        loop {
            hour.tick().await;
            if let Err(e) = cleaner.clean_up() {
                eprintln!("clean-up failed: {e}");
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080").await?;
    println!("listening on http://{}", listener.local_addr()?);
    axum::serve(listener, app.router()).await?;
    Ok(())
}

#[cfg(not(feature = "test-endpoints"))]
fn sms_service() -> Result<Arc<dyn SmsSender>, Box<dyn Error>> {
    Err("no SMS service configured".into())
}

/// Shows the codes instead of sending them.
#[cfg(feature = "test-endpoints")]
fn sms_service() -> Result<Arc<dyn SmsSender>, Box<dyn Error>> {
    struct Console;
    impl SmsSender for Console {
        fn send(&self, number: &str, code: &str) -> Result<(), clearito_server::SmsError> {
            println!("SMS to {number}: {code}");
            Ok(())
        }
    }
    println!("TEST SERVER: codes are shown here, nothing is sent");
    Ok(Arc::new(Console))
}
