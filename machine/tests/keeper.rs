//! A machine's keeper on a real runtime, told what to do by its owner's command line, over ntwk's sync

mod world;

use std::time::Duration;

use keeper_machine::Keeper;
use keeper_machine_events::{Command, Did, Restart, What};
use world::*;

const ON: &[&str] = &["127.0.0.1"];

async fn kill(keeper: &Keeper, name: &str) {
    let all = keeper.actors().await.unwrap();
    let id = all.iter().find(|(_, n)| n == name).unwrap_or_else(|| panic!("no {name} in {all:?}")).0;
    keeper.kill(id).await.unwrap();
}

/// The whole way round with the binary, as its owner uses it
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn by_the_command_line_an_actor_starts_answers_and_stops() {
    let (w, server, port) = (World::new(ON).await, packages().await, free_port());
    let run = |args: Vec<String>| {
        let mut c = tokio::process::Command::new(env!("CARGO_BIN_EXE_keeper-machine"));
        c.args(args).env("KEEPER_MACHINE_HOME", w.at("mine")).env("NTWK_KEYS", w.at("my-keys")).kill_on_drop(true);
        c
    };
    let words = |line: &str| line.split_whitespace().map(String::from).collect::<Vec<_>>();
    let ask = |args: Vec<String>| {
        let c = run(args.clone()).output();
        async move {
            let o = c.await.unwrap();
            let (out, err) = (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned());
            assert!(o.status.success(), "{args:?}: {out}{err}");
            out
        }
    };
    assert_eq!(ask(words("owner")).await.trim(), w.owner);
    let machine = w.at("machine").display().to_string();
    let mut keeper = run(words(&format!("run --home {machine} --owner {} --name box --listen {} --host 127.0.0.1", w.owner, w.listen))).spawn().unwrap();
    let line = loop {
        match keeper_machine::machine_line(&w.at("machine")) {
            Ok(l) => break l,
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    };
    assert_eq!(ask(words(&format!("key --home {machine}"))).await, line);
    ask(words(&format!("add {line}"))).await;

    std::fs::write(w.at("example.wasm"), EXAMPLE).unwrap();
    let mut start = words(&format!("start box --name example --url {} --package {} --grant self --grant", server.url("/example"), w.at("example.wasm").display()));
    start.extend([format!("tcp allowed_listen = [\"127.0.0.1:{port}\"]"), "--state".into(), format!("listen 127.0.0.1:{port}\nsay hello there")]);
    let said = ask(start.clone()).await;
    assert!(said.ends_with("started\n"), "{said}");
    assert_eq!(hear(port).await.as_deref(), Some("hello there"));

    assert!(ask(words("collect box example status")).await.starts_with("state up\n"));
    let chain = ask(words("collect box example")).await;
    let first: Vec<&str> = chain.lines().take(2).collect();
    assert!(first[1].contains("actor.init called with"), "the chain starts with init: {chain}");
    assert!(chain.contains(&format!("log: listening on 127.0.0.1:{port}")), "{chain}");
    assert!(ask(words("ls box")).await.contains("started"));

    assert_eq!(ask(words("stop box example")).await, "stopped\n");
    std::net::TcpListener::bind(("127.0.0.1", port)).expect("its port is free once it's stopped");
    let id = said.lines().next().unwrap();
    let gone = ask(words(&format!("collect box {id}"))).await;
    assert!(gone.starts_with("gone"), "{gone}");
    let ls = ask(words("ls box")).await;
    assert!(ls.contains("stopped") && !ls.contains("started"), "{ls}");
    // the same start, said again, is another
    let again = ask(start).await;
    assert!(again.ends_with("started\n") && again.lines().next() != Some(id), "{again}");
    assert_eq!(hear(port).await.as_deref(), Some("hello there"));
    keeper.kill().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_killed_actor_comes_back_until_its_given_up_on() {
    let (w, server, port) = (World::new(ON).await, packages().await, free_port());
    let (keeper, mut desk) = w.open().await;
    let (id, did) = begin(&mut desk, example(&server, port, SOON)).await;
    assert!(matches!(did, Did::Started(_)), "{did:?}");
    kill(&keeper, "example").await;
    desk.answer(&id, |r| matches!(r.did, Did::Restarted(_))).await.unwrap();
    assert_eq!(hear(port).await, Some(format!("it's {port}")));
    kill(&keeper, "example").await;
    desk.answer(&id, |r| matches!(r.did, Did::GaveUp(_))).await.unwrap();
    assert_eq!(kinds(&mut desk, &id).await, ["started", "died", "restarted", "died", "gave up"]);
    assert_eq!(hear(port).await, None);
    let Did::CollectedStatus(status) = collect(&mut desk, &id, What::Status).await else { panic!() };
    assert!(status.starts_with("state left\n") && status.contains("restarts 1\n") && status.contains("last-down killed\n"), "{status}");
    // both runs are in its chain
    let Did::CollectedChain(chain) = collect(&mut desk, &id, What::Chain).await else { panic!() };
    assert_eq!((chain.entries.front().unwrap().run, chain.entries.back().unwrap().run), (1, 2));

    // one that's not to be run again isn't
    let (id, _) = begin(&mut desk, example(&server, port, Restart::Never)).await;
    kill(&keeper, "example").await;
    desk.answer(&id, |r| matches!(r.did, Did::Died(_))).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    desk.catch_up().await.unwrap();
    assert_eq!(kinds(&mut desk, &id).await, ["started", "died"]);
    assert_eq!(hear(port).await, None);
}

#[test]
fn an_init_that_errs_spins_or_waits_for_good_is_failed_and_can_be_stopped_meanwhile() {
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap();
    runtime.block_on(errs_spins_or_waits());
    // its stuck threads aren't waited for
    runtime.shutdown_background();
}

async fn errs_spins_or_waits() {
    let (w, server) = (World::new(ON).await, packages().await);
    let (_keeper, mut desk) = w.open().await;
    let (_, did) = begin(&mut desk, wrong(&server, Restart::Never, "err")).await;
    assert!(failed(&did).contains("asked to err"), "{did:?}");
    // a pipe nobody writes to: reading it waits for good
    assert!(std::process::Command::new("mkfifo").arg(w.at("machine/data/files/wrong/pipe")).status().unwrap().success());
    let mut stuck = Vec::new();
    for state in ["spin", "read pipe"] {
        stuck.push(say_start(&mut desk, wrong(&server, Restart::Never, state)).await);
        let id = say_start(&mut desk, wrong(&server, Restart::Never, state)).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        let Did::CollectedStatus(status) = collect(&mut desk, &id, What::Status).await else { panic!() };
        assert!(status.starts_with("state starting\n"), "{status}");
        let took = stop(&mut desk, &id).await;
        assert!(took < Duration::from_secs(5), "{state}: stopped after {took:?}");
        assert_eq!(kinds(&mut desk, &id).await, Vec::<String>::new(), "{state}");
    }
    for id in stuck {
        let did = desk.answer(&id, |_| true).await.unwrap().did;
        assert!(failed(&did).contains("its init wasn't done in 30 s"), "{did:?}");
    }
}

/// What an actor is stuck in doesn't keep the process, which systemd waits for to start the next
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_actor_thats_stuck_doesnt_keep_keeper_from_ending() {
    let (w, server) = (World::new(ON).await, packages().await);
    let mut keeper = tokio::process::Command::new(env!("CARGO_BIN_EXE_keeper-machine"))
        .args(["run", "--name", "box", "--host", "127.0.0.1", "--owner", &w.owner, "--listen", &w.listen])
        .env("KEEPER_MACHINE_HOME", w.at("machine"))
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    while keeper_machine::machine_line(&w.at("machine")).is_err() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut desk = w.mine_opened().await;
    failed(&begin(&mut desk, wrong(&server, Restart::Never, "err")).await.1);
    assert!(std::process::Command::new("mkfifo").arg(w.at("machine/data/files/wrong/pipe")).status().unwrap().success());
    for state in ["spin", "read pipe"] {
        let id = say_start(&mut desk, wrong(&server, Restart::Never, state)).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        let Did::CollectedStatus(status) = collect(&mut desk, &id, What::Status).await else { panic!() };
        assert!(status.starts_with("state starting\n"), "{status}");
    }
    assert!(std::process::Command::new("kill").arg(keeper.id().unwrap().to_string()).status().unwrap().success());
    let ended = tokio::time::timeout(Duration::from_secs(10), keeper.wait()).await.expect("it ends").unwrap();
    assert!(ended.success(), "{ended}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_init_is_tried_again_as_its_policy_says() {
    let (w, server) = (World::new(ON).await, packages().await);
    let (_keeper, mut desk) = w.open().await;
    let id = say_start(&mut desk, wrong(&server, SOON, "err")).await;
    desk.answer(&id, |r| matches!(r.did, Did::GaveUp(_))).await.unwrap();
    assert_eq!(kinds(&mut desk, &id).await, ["failed", "failed", "gave up"]);
    // an actor that ends itself quickly
    let id = say_start(&mut desk, wrong(&server, SOON, "die 300")).await;
    let gave_up = desk.answer(&id, |r| matches!(r.did, Did::GaveUp(_))).await.unwrap().did;
    assert!(matches!(&gave_up, Did::GaveUp(why) if why.contains("asked to die")), "{gave_up:?}");
    assert_eq!(kinds(&mut desk, &id).await, ["started", "died", "restarted", "died", "gave up"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_actor_has_what_its_start_grants_and_no_more() {
    // keeper itself, and its fetcher, want the runtime, keys and http
    let (keeper_wasm, fetcher) = (include_bytes!("../build/keeper.wasm").to_vec(), include_bytes!("../build/keeper-fetcher.wasm").to_vec());
    let server = Server::new(vec![("/example", Answer::Bytes(EXAMPLE.to_vec())), ("/keeper", Answer::Bytes(keeper_wasm.clone())), ("/fetcher", Answer::Bytes(fetcher.clone()))]).await;
    let (w, port) = (World::new(ON).await, free_port());
    let (_keeper, mut desk) = w.open().await;
    let listen = format!("listen 127.0.0.1:{port}");
    let all = ["self", "timer", "random", "tcp allowed_listen = []", "filesystem path = \"x\""];
    for (what, says, s) in [
        ("no tcp", "unknown import: `theater:simple/tcp", start("a", server.url("/example"), EXAMPLE, Restart::Never, &["self"], &listen)),
        ("another port", "not allowed", start("a", server.url("/example"), EXAMPLE, Restart::Never, &["self", "tcp allowed_listen = [\"127.0.0.1:1\"]"], &listen)),
        ("another address", "allowed_listen", start("a", server.url("/example"), EXAMPLE, Restart::Never, &["self", "tcp allowed_listen = [\"0.0.0.0\"]"], &listen)),
        ("the runtime and keys", "unknown import: `theater:simple/runtime", start("a", server.url("/keeper"), &keeper_wasm, Restart::Never, &all, "")),
        ("http", "unknown import: `theater:simple/http-client", start("a", server.url("/fetcher"), &fetcher, Restart::Never, &all, "")),
        ("a grant of keys", "a start can grant", start("a", server.url("/example"), EXAMPLE, Restart::Never, &["keys keys = [\"*\"]"], "")),
        ("files above its own", "isn't the path", start("a", server.url("/example"), EXAMPLE, Restart::Never, &["filesystem path = \"../node\""], "")),
    ] {
        let (_, did) = begin(&mut desk, s).await;
        assert!(failed(&did).contains(says), "{what}: {did:?}");
    }
    assert_eq!(hear(port).await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_ran_runs_again_from_its_copy_and_what_was_stopped_doesnt() {
    let w = World::new(ON).await;
    let (server, a, b) = (packages().await, free_port(), free_port());
    let (keeper, mut desk) = w.open().await;
    let (runs, _) = begin(&mut desk, example(&server, a, SOON)).await;
    let (stopped, _) = begin(&mut desk, example(&server, b, SOON)).await;
    stop(&mut desk, &stopped).await;
    collect(&mut desk, &runs, What::Chain).await;
    assert_eq!(server.asked("/example"), 1, "the second is from the copy");
    // one that's told while keeper's away
    drop(keeper);
    let port = server.port;
    drop(server);
    let asked = desk.say(&Command::Collect { start: runs.clone(), what: What::Status }).await.unwrap();
    until_free(a).await;

    let keeper = w.keeper().await;
    desk.answer(&asked, |_| true).await.unwrap();
    desk.answer(&runs, |r| matches!(r.did, Did::Started(_)) && r.at > 0).await.unwrap();
    until_heard(a).await;
    assert_eq!(hear(b).await, None);
    desk.catch_up().await.unwrap();
    assert_eq!(kinds(&mut desk, &runs).await, ["started", "started"]);
    assert_eq!((desk.count("stopped"), desk.count("collected")), (1, 2), "nothing is answered twice");

    // a copy that isn't what its name says any more is fetched again, never run
    drop(keeper);
    until_free(a).await;
    let copy = w.at("machine/data/packages").join(format!("{}.wasm", sha256(EXAMPLE)));
    std::fs::write(&copy, b"not that").unwrap();
    let server = Server::on(port, vec![("/example", Answer::Bytes(EXAMPLE.to_vec()))]).await;
    let _keeper = w.keeper().await;
    until_heard(a).await;
    assert_eq!(server.asked("/example"), 1);
    assert_eq!(std::fs::read(&copy).unwrap(), EXAMPLE);
}

async fn until_heard(port: u16) {
    for _ in 0..300 {
        if hear(port).await.is_some() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("nobody on {port}");
}

async fn until_free(port: u16) {
    for _ in 0..300 {
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{port} is still taken");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_its_node_or_its_syncer_keeper_ends_and_the_next_brings_all_back() {
    let (w, server, port) = (World::new(ON).await, packages().await, free_port());
    let (mut keeper, mut desk) = w.open().await;
    begin(&mut desk, example(&server, port, SOON)).await;
    for part in ["ntwk-node", "ntwk-syncer"] {
        kill(&keeper, part).await;
        tokio::time::timeout(Duration::from_secs(10), keeper.ended()).await.unwrap_or_else(|_| panic!("keeper's still there without its {part}"));
        drop(keeper);
        until_free(port).await;
        until_free(w.listen.rsplit(':').next().unwrap().parse().unwrap()).await;
        keeper = w.keeper().await;
        until_heard(port).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_strangers_commands_do_nothing() {
    use ed25519_dalek::{Signer, SigningKey};
    use ntwk_host::theater::pack_bridge::Value;
    let (w, server, port) = (World::new(ON).await, packages().await, free_port());
    let (keeper, mut desk) = w.open().await;
    let (id, _) = begin(&mut desk, example(&server, port, SOON)).await;
    let key = SigningKey::from_bytes(&[7; 32]);
    let author = ntwk_event::key_from_hex(&key.verifying_key().as_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>());
    let other = free_port();
    let commands = [Command::Stop { start: id.clone() }, Command::Start(example(&server, other, SOON)), Command::Collect { start: id.clone(), what: What::Chain }];
    for c in &commands {
        let (host, ntwk) = desk.node();
        let text = ntwk_event::encode(Some(ntwk), &author, std::slice::from_ref(&id), &c.write(1).unwrap()).unwrap();
        let sig = key.sign(ntwk_event::to_sign(&ntwk_event::id_of(&text)).as_bytes()).to_bytes().to_vec();
        let event = Value::Record { type_name: "signed-event".into(), fields: vec![("sig".into(), Value::Bytes(sig)), ("text".into(), Value::Bytes(text))] };
        host.call(host.node_handle(), "ntwk:core/ntwk-node.admit", vec![event]).await.unwrap();
    }
    // one of the owner's, after them: once it's answered, they've come too
    collect(&mut desk, &id, What::Status).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    desk.catch_up().await.unwrap();
    assert_eq!((desk.count("started"), desk.count("stopped"), desk.count("collected")), (1, 0, 1));
    assert!(hear(port).await.is_some() && hear(other).await.is_none());
    let events = std::fs::read_dir(w.at("machine/data/node/events")).unwrap().count();
    assert!(events >= 7, "the stranger's are in the machine's node: {events}");
    drop(keeper);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_init_with_more_events_than_can_wait_is_started_not_killed() {
    let (w, server) = (World::new(ON).await, packages().await);
    let (_keeper, mut desk) = w.open().await;
    let (id, did) = begin(&mut desk, wrong(&server, Restart::Never, "log 20000")).await;
    assert!(matches!(did, Did::Started(_)), "{did:?}");
    // past the time an init has
    tokio::time::sleep(Duration::from_secs(32)).await;
    let Did::CollectedStatus(status) = collect(&mut desk, &id, What::Status).await else { panic!() };
    assert!(status.starts_with("state up\n"), "{status}");
    let Did::CollectedChain(chain) = collect(&mut desk, &id, What::Chain).await else { panic!() };
    assert!(chain.dropped > 0, "the test wants events dropped: {} came", chain.entries.len());
    assert_eq!(kinds(&mut desk, &id).await, ["started"]);
}
