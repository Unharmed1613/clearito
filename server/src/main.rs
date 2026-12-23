//! Test server for stage 1. It keeps everything in memory, checks no identities and only listens on
//! this computer. Every request is written to `mitschnitt.jsonl`, to see what a server can learn.

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let log = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "mitschnitt.jsonl".into());
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080").await?;
    println!("listening on http://{}", listener.local_addr()?);
    axum::serve(listener, clearito_server::router(Box::new(log))).await
}
