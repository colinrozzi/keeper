//! What the tests share: a machine of the test's own, its owner's command line, and a server to fetch
//! packages from. All of it is in a folder of the test's, and on loopback.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use keeper_machine::cli::{self, Desk};
use keeper_machine::{machine_line, Keeper, Options};
use keeper_machine_events::{Command, Did, Restart, Start, What};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const EXAMPLE: &[u8] = include_bytes!("../../build/keeper-example.wasm");
pub const ACTOR: &[u8] = include_bytes!("../../build/keeper-test-actor.wasm");

/// What a path answers
#[derive(Clone)]
pub enum Answer {
    Bytes(Vec<u8>),
    Redirect(String),
    Status(u16),
    /// it never does
    Nothing,
}

/// A server of packages: what each path answers, and how often it was asked. Gone when it's dropped
pub struct Server {
    pub port: u16,
    pub asked: Arc<Mutex<HashMap<String, usize>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

impl Server {
    pub async fn on(port: u16, answers: Vec<(&str, Answer)>) -> Server {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let answers: HashMap<String, Answer> = answers.into_iter().map(|(p, a)| (p.to_string(), a)).collect();
        let asked: Arc<Mutex<HashMap<String, usize>>> = Default::default();
        let count = asked.clone();
        let task = tokio::spawn(async move {
            // what's being answered ends with the server
            let mut open = tokio::task::JoinSet::new();
            loop {
                let Ok((mut conn, _)) = listener.accept().await else { continue };
                let (answers, count) = (answers.clone(), count.clone());
                open.spawn(async move {
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") {
                        let Ok(b) = conn.read_u8().await else { return };
                        head.push(b);
                    }
                    let path = String::from_utf8_lossy(&head).split(' ').nth(1).unwrap_or_default().to_string();
                    *count.lock().unwrap().entry(path.clone()).or_default() += 1;
                    let (head, body) = match answers.get(&path).cloned().unwrap_or(Answer::Status(404)) {
                        Answer::Bytes(b) => ("200 OK\r\n".to_string(), b),
                        Answer::Redirect(to) => (format!("302 Found\r\nlocation: {to}\r\n"), Vec::new()),
                        Answer::Status(n) => (format!("{n} No\r\n"), Vec::new()),
                        Answer::Nothing => std::future::pending().await,
                    };
                    let _ = conn.write_all(format!("HTTP/1.1 {head}content-length: {}\r\nconnection: close\r\n\r\n", body.len()).as_bytes()).await;
                    let _ = conn.write_all(&body).await;
                });
            }
        });
        Server { port, asked, task }
    }

    pub async fn new(answers: Vec<(&str, Answer)>) -> Server {
        Server::on(free_port(), answers).await
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn asked(&self, path: &str) -> usize {
        self.asked.lock().unwrap().get(path).copied().unwrap_or(0)
    }
}

pub struct World {
    pub dir: tempfile::TempDir,
    pub owner: String,
    pub listen: String,
    pub hosts: Vec<String>,
}

/// Soon enough that a test sees both, and that it's given up on soon
pub const SOON: Restart = Restart::After { first: 100, most: 400, quick: 60_000, give_up: 2 };

impl World {
    pub async fn new(hosts: &[&str]) -> World {
        let dir = tempfile::tempdir().unwrap();
        let mut w = World { dir, owner: String::new(), listen: format!("127.0.0.1:{}", free_port()), hosts: hosts.iter().map(|h| h.to_string()).collect() };
        w.owner = cli::owner(w.mine()).await.unwrap();
        w
    }

    pub fn at(&self, p: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(p)
    }

    pub fn mine(&self) -> cli::Options {
        cli::Options { home: self.at("mine/cli"), keys: self.at("my-keys"), timeout: Duration::from_secs(60) }
    }

    pub async fn keeper(&self) -> Keeper {
        Keeper::run(Options { home: self.at("machine"), owner: self.owner.clone(), name: "box".to_string(), listen: self.listen.clone(), hosts: self.hosts.clone() }).await.unwrap()
    }

    /// A keeper, and its owner's command line
    pub async fn open(&self) -> (Keeper, Desk) {
        let keeper = self.keeper().await;
        (keeper, self.mine_opened().await)
    }

    /// The command line of a keeper that runs, once it's been told of the machine
    pub async fn mine_opened(&self) -> Desk {
        let line = machine_line(&self.at("machine")).unwrap();
        cli::add(self.mine(), &line, None).await.unwrap();
        self.desk().await
    }

    pub async fn desk(&self) -> Desk {
        Desk::open(self.mine(), "box").await.unwrap()
    }
}

/// A start of these bytes, from there
pub fn start(name: &str, url: String, wasm: &[u8], restart: Restart, grants: &[&str], state: &str) -> Start {
    let grants = grants.iter().map(|g| g.split_once(' ').unwrap_or((g, ""))).map(|(a, b)| (a.to_string(), b.to_string())).collect();
    Start { name: name.to_string(), url, sha256: sha256(wasm), size: wasm.len() as u64, restart, grants, state: state.to_string() }
}

pub fn sha256(x: &[u8]) -> String {
    ntwk_event::id_of(x)["sha256:".len()..].to_string()
}

/// The example, listening on this port
pub fn example(server: &Server, port: u16, restart: Restart) -> Start {
    let grants = ["self".to_string(), format!("tcp allowed_listen = [\"127.0.0.1:{port}\"]")];
    let grants: Vec<&str> = grants.iter().map(String::as_str).collect();
    start("example", server.url("/example"), EXAMPLE, restart, &grants, &format!("listen 127.0.0.1:{port}\nsay it's {port}\n"))
}

/// The actor that goes wrong, as this says
pub fn wrong(server: &Server, restart: Restart, state: &str) -> Start {
    start("wrong", server.url("/actor"), ACTOR, restart, &["self", "timer", "filesystem path = \"wrong\""], state)
}

pub async fn packages() -> Server {
    Server::new(vec![("/example", Answer::Bytes(EXAMPLE.to_vec())), ("/actor", Answer::Bytes(ACTOR.to_vec()))]).await
}

/// What whoever connects to a port is told. None: nobody's there
pub async fn hear(port: u16) -> Option<String> {
    let mut conn = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.ok()?;
    let mut said = String::new();
    conn.read_to_string(&mut said).await.ok()?;
    Some(said.trim().to_string())
}

pub async fn say_start(desk: &mut Desk, s: Start) -> String {
    desk.say(&Command::Start(s)).await.unwrap()
}

/// What keeper says first about a start
pub async fn begin(desk: &mut Desk, s: Start) -> (String, Did) {
    let id = say_start(desk, s).await;
    let did = desk.answer(&id, |_| true).await.unwrap().did;
    (id, did)
}

pub async fn stop(desk: &mut Desk, start: &str) -> Duration {
    let from = Instant::now();
    let id = desk.say(&Command::Stop { start: start.to_string() }).await.unwrap();
    assert_eq!(desk.answer(&id, |_| true).await.unwrap().did, Did::Stopped);
    from.elapsed()
}

pub async fn collect(desk: &mut Desk, start: &str, what: What) -> Did {
    let id = desk.say(&Command::Collect { start: start.to_string(), what }).await.unwrap();
    desk.answer(&id, |_| true).await.unwrap().did
}

pub fn failed(did: &Did) -> &str {
    match did {
        Did::Failed(why) => why,
        other => panic!("not failed: {other:?}"),
    }
}

/// The kinds of what keeper has said of a start, in order. Events needn't come in theirs, so once all have
pub async fn kinds(desk: &mut Desk, start: &str) -> Vec<String> {
    desk.catch_up().await.unwrap();
    desk.reports(start).iter().map(|r| cli::did(&r.did).0).collect()
}
