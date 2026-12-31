//! Slint HTPC and mpv controls. No SQLite, local scanner or server dependency.
mod api;
mod art;
mod catalog;
mod labels;
mod mpv;
mod pi;
mod player;
mod scan;
mod ui;
mod update;
slint::include_modules!();

use anyhow::{bail, Context, Result};
use api::Api;
use std::{env, fs};

pub fn cli(args: &[String]) -> Result<()> {
    let mode = args.first().map(String::as_str).unwrap_or("client");
    let port = match mode {
        "version" | "--version" => {
            println!("Simple Media {} · Slint", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        "--font-license" => {
            print!("{}", include_str!("../ui/fonts/LICENSE.txt"));
            return Ok(());
        }
        "bridge" => {
            let port = env::var("SM_TUNNEL_PORT")
                .ok()
                .map(|s| s.parse())
                .transpose()?;
            return player::bridge(&Api::new(port)?, &args[1..]);
        }
        "remote" => Some(
            args.get(1)
                .context("Specify a forwarded loopback port")?
                .parse()?,
        ),
        "client" | "--windowed" => None,
        _ => bail!("Usage: simple-media-client [client | remote PORT [--pair] | --font-license] [--windowed]"),
    };
    let api = Api::new(port)?;
    if api.remote && args.iter().any(|v| v == "--pair") {
        let mut key = String::new();
        std::io::stdin().read_line(&mut key)?;
        api.pair(key.trim())?;
    }
    let lock = fs::File::create(api.home.join("client.lock"))?;
    match lock.try_lock() {
        Ok(()) => (),
        Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    ui::run(api, !args.iter().any(|a| a == "--windowed"))
}
