//! `keeper-machine`: a machine's keeper, and its owner's command line. See lib.rs and cli.rs.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use keeper_machine::{cli, machine_line, Keeper, Options};
use keeper_machine_events::{Command, Did};
use tokio::signal::unix::{signal, SignalKind};

const USAGE: &str = "usage, on the machine:
  keeper-machine run --owner <key> --name <name> --listen 127.0.0.1:<port> [--host <host>]...
        run what the machine's ntwk says to, until stopped. --host: where packages may be fetched from
  keeper-machine key
        the line that says which machine this is, for `add`. Nothing in it is secret

on yours:
  keeper-machine owner
        your key, for --owner
  keeper-machine add <the line> [--at <host:port>]
        keep a machine, and say it's yours. --at: where a tunnel to it listens, if not where it does
  keeper-machine start <machine> --name <name> --url <url> (--package <file> | --sha256 <hex> --size <bytes>)
        [--grant '<handler> [<key> = <value>]']... [--state <text> | --state-file <file>]
        [--restart never | --restart <quick ends in a row, to give up after>]
        run an actor there. --package: a copy of what the URL has, for its sha256 and size
  keeper-machine stop <machine> <start>
  keeper-machine collect <machine> <start> [chain | status]
  keeper-machine ls <machine>
        <start> is a start's id, the beginning of it, or the name of one that isn't stopped

  keeper-machine version

Each takes --home <folder>, else $KEEPER_MACHINE_HOME, or ~/.local/share/keeper-machine; those on yours
take --timeout <seconds> (60), and use your key, in $NTWK_KEYS or ~/.local/share/ntwk/keys";

/// The release's tag, which its workflow sets. A build of your own has none
const VERSION: &str = match option_env!("KEEPER_VERSION") {
    Some(v) => v,
    None => concat!("v", env!("CARGO_PKG_VERSION"), " (not a release)"),
};

fn default_home() -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    std::env::var_os("KEEPER_MACHINE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share/keeper-machine"))
}

/// Take an option and its value out of the words
fn take(args: &mut Vec<String>, option: &str) -> Result<Option<String>, String> {
    let Some(at) = args.iter().position(|a| a == option) else { return Ok(None) };
    if at + 1 == args.len() {
        return Err(format!("{option} wants a value"));
    }
    args.remove(at);
    Ok(Some(args.remove(at)))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("keeper-machine: {e}");
            return ExitCode::FAILURE;
        }
    };
    let did = runtime.block_on(act(args));
    // not waited for: an actor can be stuck in a loop or a read for good, and that must not keep the
    // process, which has to end for systemd to start the next
    runtime.shutdown_background();
    match did {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.is_empty() => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
        Err(e) => {
            eprintln!("keeper-machine: {e}");
            ExitCode::FAILURE
        }
    }
}

/// An empty error is for words this doesn't know
async fn act(mut args: Vec<String>) -> Result<(), String> {
    let home = take(&mut args, "--home")?.map(PathBuf::from).unwrap_or_else(default_home);
    let timeout = match take(&mut args, "--timeout")? {
        Some(t) => t.parse().map_err(|_| format!("--timeout: {t:?} isn't a number of seconds"))?,
        None => 60,
    };
    let mine = || cli::Options { home: home.join("cli"), keys: ntwk_host::default_keys(), timeout: Duration::from_secs(timeout) };
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["run", ..] => run(home, args).await,
        ["key"] => machine_line(&home).map(|l| print!("{l}")),
        ["owner"] => cli::owner(mine()).await.map(|k| println!("{k}")),
        ["add", ..] => {
            let at = take(&mut args, "--at")?;
            // the line, as one word or as its own
            let m = cli::add(mine(), &args[1..].join(" "), at.as_deref()).await?;
            println!("{} is yours, at {}", m.name, m.address);
            Ok(())
        }
        ["start", machine, options @ ..] => {
            let start = cli::start_of(options)?;
            let mut desk = cli::Desk::open(mine(), machine).await?;
            let id = desk.say(&Command::Start(start)).await?;
            println!("{}", cli::short(&id));
            match desk.answer(&id, |_| true).await?.did {
                Did::Started(_) => {
                    println!("started");
                    Ok(())
                }
                other => Err(format!("{}: {}", cli::did(&other).0, cli::did(&other).1)),
            }
        }
        ["stop", machine, start] => {
            let mut desk = cli::Desk::open(mine(), machine).await?;
            let start = desk.start(start)?;
            let id = desk.say(&Command::Stop { start }).await?;
            desk.answer(&id, |_| true).await?;
            println!("stopped");
            Ok(())
        }
        ["collect", machine, start] | ["collect", machine, start, _] => {
            let what = cli::what_of(words.get(3).unwrap_or(&"chain"))?;
            let mut desk = cli::Desk::open(mine(), machine).await?;
            let start = desk.start(start)?;
            let id = desk.say(&Command::Collect { start, what }).await?;
            print!("{}", cli::collected(&desk.answer(&id, |_| true).await?.did));
            Ok(())
        }
        ["ls", machine] => {
            let mut desk = cli::Desk::open(mine(), machine).await?;
            let reached = desk.catch_up().await;
            print!("{}", desk.table());
            reached.map_err(|e| format!("{e}: this is what was here"))
        }
        ["version" | "--version"] => {
            println!("{VERSION}");
            Ok(())
        }
        ["help" | "--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(String::new()),
    }
}

async fn run(home: PathBuf, mut args: Vec<String>) -> Result<(), String> {
    let mut need = |option: &str| take(&mut args, option)?.ok_or_else(|| format!("run wants {option}"));
    let (owner, name, listen) = (need("--owner")?, need("--name")?, need("--listen")?);
    let mut hosts = Vec::new();
    while let Some(h) = take(&mut args, "--host")? {
        hosts.push(h);
    }
    if args.len() > 1 {
        return Err(format!("run doesn't know {:?}", args[1]));
    }
    let mut term = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
    let keeper = Keeper::run(Options { home, owner, name, listen, hosts }).await?;
    tokio::select! {
        _ = keeper.ended() => return Err("keeper ended, and all it ran with it".to_string()),
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    println!("keeper: stopping");
    Ok(())
}
