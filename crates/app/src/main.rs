//! Convenience entry point. The client always talks to the same HTTP API,
//! even when this process also owns the server.
use anyhow::Result;
use simple_media_client as client;
use simple_media_server as server;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str).unwrap_or("client") {
        "server" | "enabled" | "mount-selected" | "token" | "scan" => server::cli(&args),
        "client" | "--windowed" => {
            let _service = if std::env::var_os("SIMPLE_MEDIA_MANAGED").is_none() {
                server::start()?
            } else {
                None
            };
            client::cli(&args)
        }
        _ => client::cli(&args),
    }
}
