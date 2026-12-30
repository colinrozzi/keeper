//! `keeper`: keep this machine's apps up, and ask the keeper that does. See src/lib.rs.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use keeper::{socket, your_home, Event, Keeper, Options, Status};
use serde::de::DeserializeOwned;
use tokio::signal::unix::{signal, SignalKind};

const USAGE: &str = "usage: keeper run [--list <file>]     keep the apps on the list up, until stopped
       keeper ls [--json]             each app: up or down, since when, restarts
       keeper restart <app>           stop it if it's up, and start it
       keeper events <app> [--json]   what's happened to it lately
       keeper plist [--list <file>]   a launchd agent that runs this keeper with your PATH, to stdout
       keeper version                 which release this is

The list is ~/.config/keeper/keep.toml; the keeper's folder is $KEEPER_HOME, or ~/.local/share/keeper";

/// The release's tag, which its workflow sets. A build of your own has none
const VERSION: &str = match option_env!("KEEPER_VERSION") {
    Some(v) => v,
    None => concat!("v", env!("CARGO_PKG_VERSION"), " (not a release)"),
};

fn home() -> PathBuf {
    std::env::var_os("KEEPER_HOME").map(PathBuf::from).unwrap_or_else(|| your_home().join(".local/share/keeper"))
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let list = your_home().join(".config/keeper/keep.toml");
    let r = match args.as_slice() {
        ["run"] => run(list).await,
        ["run", "--list", file] => run(PathBuf::from(file)).await,
        ["ls"] => ask(&["ls"]).await.map(|all: Vec<Status>| table(&all)),
        ["ls", "--json"] | ["events", _, "--json"] => socket::ask(&home(), &args[..args.len() - 1]).await.map(|v| println!("{v:#}")),
        ["restart", app] => socket::ask(&home(), &args).await.map(|_| println!("{app} is up")),
        ["events", _] => ask(&args).await.map(|all: Vec<Event>| all.iter().for_each(event)),
        ["plist"] => plist(&list),
        ["plist", "--list", file] => plist(Path::new(file)),
        ["version" | "--version"] => {
            println!("{VERSION}");
            Ok(())
        }
        ["help" | "--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("keeper: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(list: PathBuf) -> Result<(), String> {
    let mut term = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
    let opts = Options { home: home(), list: list.clone(), keys: ntwk_host::default_keys(), peers: ntwk_syncer::default_peers_dir() };
    let keeper = Keeper::run(opts).await?;
    println!("keeper: keeping up the apps in {}; its folder is {}", list.display(), home().display());
    tokio::select! {
        _ = keeper.ended() => return Err("the keeper actor is gone".to_string()),
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    println!("keeper: stopping");
    Ok(())
}

async fn ask<T: DeserializeOwned>(words: &[&str]) -> Result<T, String> {
    serde_json::from_value(socket::ask(&home(), words).await?).map_err(|e| format!("the keeper's answer: {e}"))
}

fn table(all: &[Status]) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    let mut rows = vec![["APP", "STATE", "FOR", "RESTARTS", "WHY"].map(String::from)];
    rows.extend(all.iter().map(|a| {
        let why = match a.state.as_str() {
            "up" if !a.why.is_empty() => format!("last down: {}", a.why),
            _ => a.why.clone(),
        };
        [a.name.clone(), a.state.replace('-', " "), span(now.saturating_sub(a.since) / 1000), a.restarts.to_string(), why]
    }));
    let width = |c: usize| rows.iter().map(|r| r[c].chars().count()).max().unwrap_or(0);
    let widths = [width(0), width(1), width(2), width(3)];
    for r in &rows {
        let line = format!("{:<a$}  {:<b$}  {:<c$}  {:<d$}  {}", r[0], r[1], r[2], r[3], r[4], a = widths[0], b = widths[1], c = widths[2], d = widths[3]);
        println!("{}", line.trim_end());
    }
}

/// `5s`, `3m`, `2h 10m`, `4d 1h`
fn span(s: u64) -> String {
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86_399 => format!("{}h {}m", s / 3600, s % 3600 / 60),
        _ => format!("{}d {}h", s / 86_400, s % 86_400 / 3600),
    }
}

fn event(e: &Event) {
    // UTC: the time of day says enough of when
    let s = e.at / 1000 % 86_400;
    let who = if e.actor.is_empty() { "keeper" } else { &e.actor[..8.min(e.actor.len())] };
    let times = if e.times > 1 { format!(" (x{})", e.times) } else { String::new() };
    println!("{:02}:{:02}:{:02}Z  {who:<8}  {}{times}", s / 3600, s % 3600 / 60, s % 60, e.what);
}

/// A launchd agent for this binary. launchd's own PATH has no tmux or claude in it, and an app's
/// programs, and the agents they start, get the keeper's: so it's yours, as it is now
fn plist(list: &Path) -> Result<(), String> {
    let full = |p: &Path| std::path::absolute(p).map(|p| escape(&p.to_string_lossy())).map_err(|e| format!("{}: {e}", p.display()));
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut env = String::new();
    for name in ["PATH", "KEEPER_HOME", "NTWK_KEYS", "NTWK_PEERS"] {
        if let Ok(v) = std::env::var(name) {
            env.push_str(&format!("\n    <key>{name}</key><string>{}</string>", escape(&v)));
        }
    }
    println!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>ntwk.keeper</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
    <string>run</string>
    <string>--list</string>
    <string>{}</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>{env}
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>AbandonProcessGroup</key><true/>
  <key>StandardOutPath</key><string>{log}</string>
  <key>StandardErrorPath</key><string>{log}</string>
</dict>
</plist>"#,
        full(&me)?,
        full(list)?,
        log = full(&home().join("log"))?,
    );
    Ok(())
}

fn escape(x: &str) -> String {
    x.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}
