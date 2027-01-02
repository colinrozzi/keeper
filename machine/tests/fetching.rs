//! Where a package comes from, and what of it is run

mod world;

use std::time::Duration;

use keeper_machine_events::{Did, Restart, What};
use world::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_what_the_start_says_is_run() {
    let mut other = EXAMPLE.to_vec();
    *other.last_mut().unwrap() ^= 1;
    let server = Server::new(vec![("/example", Answer::Bytes(EXAMPLE.to_vec())), ("/other", Answer::Bytes(other)), ("/long", Answer::Bytes([EXAMPLE, b"more"].concat())), ("/short", Answer::Bytes(EXAMPLE[..99].to_vec()))]).await;
    let (w, port) = (World::new(&["127.0.0.1"]).await, free_port());
    let (_keeper, mut desk) = w.open().await;
    let from = |url: String| {
        let mut s = example(&server, port, Restart::default());
        s.url = url;
        s
    };
    let mut refused = Vec::new();
    for (url, says) in [
        (server.url("/other"), "and the start says sha256:"),
        (server.url("/long"), "larger than"),
        (server.url("/short"), "is 99 bytes"),
        (server.url("/example").replace("127.0.0.1", "localhost"), "localhost isn't a host this machine may fetch from"),
        ("https://example.com/a.wasm".to_string(), "example.com isn't a host"),
        ("http://example.com/a.wasm".to_string(), "plain http"),
    ] {
        let (id, did) = begin(&mut desk, from(url.clone())).await;
        assert!(failed(&did).contains(says), "{url}: {did:?}");
        refused.push(id);
    }
    assert_eq!(server.asked("/example"), 0);
    // none is tried again
    let asked = ["/other", "/long", "/short"].map(|p| server.asked(p));
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(["/other", "/long", "/short"].map(|p| server.asked(p)), asked);
    assert_eq!(asked, [1, 1, 1]);
    assert_eq!(std::fs::read_dir(w.at("machine/data/packages")).unwrap().count(), 0, "nothing was kept");
    let Did::CollectedStatus(status) = collect(&mut desk, &refused[0], What::Status).await else { panic!() };
    assert!(status.starts_with("state left\n"), "{status}");

    let (_, did) = begin(&mut desk, from(server.url("/example"))).await;
    assert!(matches!(did, Did::Started(_)), "{did:?}");
    assert!(hear(port).await.is_some());
}

/// As GitHub's releases do: the file is on another host than the URL's
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_redirect_is_followed_to_an_allowed_host_only() {
    let port = free_port();
    let server = Server::on(port, vec![("/example", Answer::Bytes(EXAMPLE.to_vec())), ("/moved", Answer::Redirect(format!("http://127.0.0.1:{port}/example")))]).await;
    for (hosts, runs) in [(vec!["localhost", "127.0.0.1"], true), (vec!["localhost"], false)] {
        let (w, port) = (World::new(&hosts).await, free_port());
        let (_keeper, mut desk) = w.open().await;
        let mut s = example(&server, port, Restart::default());
        s.url = server.url("/moved").replace("127.0.0.1", "localhost");
        let (_, did) = begin(&mut desk, s).await;
        match did {
            Did::Started(_) => assert!(runs),
            did => assert!(!runs && failed(&did).contains("127.0.0.1"), "{did:?}"),
        }
    }
    assert_eq!((server.asked("/moved"), server.asked("/example")), (2, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_thats_down_is_failed_once_and_tried_until_its_up() {
    let (w, port) = (World::new(&["127.0.0.1"]).await, free_port());
    let (_keeper, mut desk) = w.open().await;
    let server = Server::new(vec![]).await;
    let (at, s) = (server.port, example(&server, port, Restart::Never));
    let (first, missing) = begin(&mut desk, s.clone()).await;
    assert!(failed(&missing).contains("answered 404"), "{missing:?}");
    // or it would be tried again too, and take the port
    stop(&mut desk, &first).await;
    drop(server);
    let (id, did) = begin(&mut desk, s).await;
    failed(&did);
    tokio::time::sleep(Duration::from_secs(4)).await;
    let _server = Server::on(at, vec![("/example", Answer::Bytes(EXAMPLE.to_vec()))]).await;
    desk.answer(&id, |r| matches!(r.did, Did::Started(_))).await.unwrap();
    assert_eq!(kinds(&mut desk, &id).await, ["failed", "started"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_never_answers_holds_up_nothing() {
    let server = Server::new(vec![("/example", Answer::Bytes(EXAMPLE.to_vec())), ("/never", Answer::Nothing)]).await;
    let (w, port) = (World::new(&["127.0.0.1"]).await, free_port());
    let (keeper, mut desk) = w.open().await;
    let mut s = wrong(&server, Restart::default(), "");
    s.url = server.url("/never");
    let id = say_start(&mut desk, s).await;
    while server.asked("/never") == 0 {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(matches!(begin(&mut desk, example(&server, port, Restart::default())).await.1, Did::Started(_)));
    let Did::CollectedStatus(status) = collect(&mut desk, &id, What::Status).await else { panic!() };
    assert!(status.starts_with("state fetching\n"), "{status}");
    let took = stop(&mut desk, &id).await;
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert!(kinds(&mut desk, &id).await.is_empty());
    assert!(!keeper.actors().await.unwrap().iter().any(|(_, n)| n == "keeper-fetcher"), "its fetcher's gone too");
}
