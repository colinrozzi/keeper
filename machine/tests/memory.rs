//! What the largest things cost in memory: a machine in the fleet has 1 GB, and other things to run.
//! Alone in its file, as the peak is the process's: the test's server and command line count too.

mod world;

use keeper_machine_events::{Did, Restart, What};
use world::*;

const MIB: usize = 1024 * 1024;

/// The most memory this process has had, in MiB
#[cfg(target_os = "linux")]
fn peak() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find_map(|l| l.strip_prefix("VmHWM:")).unwrap();
    line.trim().trim_end_matches(" kB").parse::<usize>().unwrap() / 1024
}

/// Count the peak from here
#[cfg(target_os = "linux")]
fn start_over() {
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
}

fn leb(mut n: usize, out: &mut Vec<u8>) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn unleb(b: &[u8], at: &mut usize) -> usize {
    let (mut n, mut shift) = (0, 0);
    loop {
        let x = b[*at];
        *at += 1;
        n |= ((x & 0x7f) as usize) << shift;
        shift += 7;
        if x < 0x80 {
            return n;
        }
    }
}

/// A wasm with functions of its own added, as large as this: code, which has to be compiled, not padding
fn grown(wasm: &[u8], to: usize) -> Vec<u8> {
    // () -> (), its type added last; 400 times `i32.const n; i32.const n; i32.mul; drop`
    let mut body = vec![0];
    for n in 0..400 {
        for _ in 0..2 {
            body.push(0x41);
            leb(n % 64, &mut body);
        }
        body.extend([0x6c, 0x1a]);
    }
    body.push(0x0b);
    let mut entry = Vec::new();
    leb(body.len(), &mut entry);
    entry.extend(&body);
    let more = (to - wasm.len()) / (entry.len() + 1) - 1;
    let (mut out, mut at, mut types) = (wasm[..8].to_vec(), 8, 0);
    while at < wasm.len() {
        let id = wasm[at];
        at += 1;
        let size = unleb(wasm, &mut at);
        let section = &wasm[at..at + size];
        at += size;
        let mut of = 0;
        let mut new = Vec::new();
        let mut add = |n: usize, what: &dyn Fn(&mut Vec<u8>)| {
            let count = unleb(section, &mut of);
            leb(count + n, &mut new);
            new.extend(&section[of..]);
            (0..n).for_each(|_| what(&mut new));
            count
        };
        match id {
            1 => types = add(1, &|o| o.extend([0x60, 0, 0])),
            3 => {
                add(more, &|o| leb(types, o));
            }
            10 => {
                add(more, &|o| o.extend(&entry));
            }
            _ => new = section.to_vec(),
        }
        out.push(id);
        leb(new.len(), &mut out);
        out.extend(new);
    }
    out
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_largest_things_fit_in_a_small_machine() {
    let large = grown(EXAMPLE, 10 * MIB - 1000);
    assert!(large.len() > 9 * MIB && large.len() <= 10 * MIB, "{}", large.len());
    let server = Server::new(vec![("/actor", Answer::Bytes(ACTOR.to_vec())), ("/large", Answer::Bytes(large.clone())), ("/not", Answer::Bytes(large.clone()))]).await;
    let w = World::new(&["127.0.0.1"]).await;
    let (_keeper, mut desk) = w.open().await;
    begin(&mut desk, wrong(&server, Restart::Never, "")).await;
    let mut said = vec![("with keeper, an actor, and the command line", peak())];

    // an event of 5 MiB: a file it reads
    start_over();
    std::fs::write(w.at("machine/data/files/wrong/large"), vec![7; 5 * MIB]).unwrap();
    let (id, did) = begin(&mut desk, wrong(&server, Restart::Never, "read large")).await;
    assert!(matches!(did, Did::Started(_)), "{did:?}");
    let Did::CollectedChain(chain) = collect(&mut desk, &id, What::Chain).await else { panic!() };
    assert!(chain.left_out > 0 && !chain.entries.is_empty(), "the large one isn't kept, and is counted");
    said.push(("a 5 MiB event", peak()));

    // a full chain, collected
    start_over();
    std::fs::write(w.at("machine/data/files/wrong/some"), vec![7; 200_000]).unwrap();
    let (id, _) = begin(&mut desk, wrong(&server, Restart::Never, &"read some\n".repeat(12))).await;
    let Did::CollectedChain(chain) = collect(&mut desk, &id, What::Chain).await else { panic!() };
    assert!(chain.entries.iter().map(|e| e.data.len()).sum::<usize>() > 700_000);
    said.push(("a full chain", peak()));

    // a fetch of 10 MiB, and no more: it isn't what the start says
    start_over();
    let mut s = start("large", server.url("/not"), &large, Restart::Never, &["self"], "");
    s.sha256 = "0".repeat(64);
    failed(&begin(&mut desk, s).await.1);
    said.push(("a 10 MiB fetch", peak()));

    // a start of it
    start_over();
    let port = free_port();
    let tcp = format!("tcp allowed_listen = [\"127.0.0.1:{port}\"]");
    let from = std::time::Instant::now();
    let (_, did) = begin(&mut desk, start("large", server.url("/large"), &large, Restart::Never, &["self", &tcp], &format!("listen 127.0.0.1:{port}"))).await;
    assert!(matches!(did, Did::Started(_)), "{did:?}");
    assert!(hear(port).await.is_some());
    said.push(("a 10 MiB package compiled and started", peak()));
    println!("peaks, in MiB: {said:?}; the last took {:?}", from.elapsed());
}
