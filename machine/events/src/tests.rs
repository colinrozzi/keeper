use super::*;
use alloc::vec;

fn start() -> Start {
    Start {
        name: "counter".into(),
        url: "https://github.com/a/b.wasm".into(),
        sha256: "ab".repeat(32),
        size: 7,
        restart: Restart::default(),
        grants: vec![("self".into(), "".into()), ("tcp".into(), "allowed_listen = [\"127.0.0.1:80\"]".into())],
        state: "one\ntwo".into(),
    }
}

fn id(n: u8) -> String {
    ntwk_event::id_of(&[n])
}

#[test]
fn a_command_reads_back_as_written() {
    for restart in [Restart::Never, Restart::default()] {
        let c = Command::Start(Start { restart, ..start() });
        assert_eq!(Command::read(&c.write(7).unwrap()), Some(Ok(c)));
    }
    for c in [Command::Stop { start: id(1) }, Command::Collect { start: id(1), what: What::Chain }, Command::Collect { start: id(1), what: What::Status }] {
        assert_eq!(Command::read(&c.write(7).unwrap()), Some(Ok(c)));
    }
    assert_eq!(Command::read(&genesis("m").unwrap()), None);
    // the same again is another event
    let c = Command::Collect { start: id(1), what: What::Chain };
    assert_ne!(c.write(7).unwrap(), c.write(8).unwrap());
}

#[test]
fn a_command_that_would_read_as_another_isnt_written() {
    for bad in [
        Start { name: "a\ngrant keys".into(), ..start() },
        Start { url: "https://a\ngrant keys".into(), ..start() },
        Start { grants: vec![("self".into(), "\ngrant keys".into())], ..start() },
        Start { size: MAX_PACKAGE + 1, ..start() },
        Start { sha256: "AB".repeat(32), ..start() },
    ] {
        assert!(Command::Start(bad.clone()).write(7).is_err(), "{bad:?}");
    }
    let mut more = Command::Stop { start: id(1) }.write(7).unwrap();
    more.extend_from_slice(b"and this\n");
    assert!(Command::read(&more).unwrap().is_err());
}

#[test]
fn a_report_reads_back_as_written() {
    let mut chain = Chain::default();
    chain.push(1, "wasm", b"with a\nnewline".to_vec());
    chain.push(2, "monitor-dropped:3", vec![]);
    chain.dropped = 3;
    for did in [
        Did::Started("x".into()),
        Did::Restarted("x".into()),
        Did::Died("why".into()),
        Did::Failed("why".into()),
        Did::GaveUp("why".into()),
        Did::Stopped,
        Did::CollectedStatus("state up\n".into()),
        Did::CollectedChain(chain),
        Did::Gone,
    ] {
        let r = Report { start: id(1), at: 5, did };
        assert_eq!(Report::read(&r.write()), Some(Ok(r)));
    }
    let r = Report { start: id(1), at: 5, did: Did::Died("a\nkind stopped".into()) };
    assert_eq!(Report::read(&r.write()).unwrap().unwrap().did, Did::Died("a kind stopped".into()));
}

#[test]
fn a_chain_keeps_the_last_of_it_and_fits_an_event() {
    let mut c = Chain::default();
    for n in 0..3000u32 {
        c.push(1, "wasm", vec![n as u8; 1000]);
    }
    c.push(1, "wasm", vec![0; KEEP]);
    assert_eq!(c.entries.len() as u64 + c.left_out, 3001);
    assert_eq!(c.entries.back().unwrap().data[0], 2999u32 as u8, "the last that fits is kept");
    let body = Report { start: id(1), at: u64::MAX, did: Did::CollectedChain(c) }.write();
    assert!(body.len() > 900_000, "{}", body.len());
    let text = ntwk_event::encode(Some(&id(1)), &ntwk_event::key_from_hex(&"0".repeat(64)), &[id(2)], &body).unwrap();
    assert!(text.len() <= 1024 * 1024, "{}", text.len());
}

/// Every order of these
fn orders(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![vec![]];
    }
    let mut out = Vec::new();
    for o in orders(n - 1) {
        for at in 0..=o.len() {
            let mut o = o.clone();
            o.insert(at, n - 1);
            out.push(o);
        }
    }
    out
}

#[test]
fn any_order_gives_the_same_to_run() {
    let s = Command::Start(start()).write(7).unwrap();
    let events = [
        (id(1), s.clone()),
        (id(2), s.clone()),
        (id(3), Command::Stop { start: id(1) }.write(7).unwrap()),
        (id(4), Command::Stop { start: id(1) }.write(7).unwrap()),
        (id(5), Command::Collect { start: id(2), what: What::Status }.write(7).unwrap()),
    ];
    for order in orders(events.len()) {
        let mut w = Wanted::default();
        for &i in &order {
            w.command(&events[i].0, &events[i].1).unwrap();
        }
        // twice is as once
        w.command(&events[order[0]].0, &events[order[0]].1).unwrap();
        assert_eq!(w.run(), vec![id(2)], "{order:?}");
        assert_eq!(w.stops().len(), 2, "{order:?}");
        assert_eq!(w.collects(), vec![(id(5), id(2), What::Status)]);
    }
}

#[test]
fn what_was_reported_on_isnt_answered_again() {
    let mut w = Wanted::default();
    w.command(&id(5), &Command::Collect { start: id(1), what: What::Chain }.write(7).unwrap()).unwrap();
    w.command(&id(3), &Command::Stop { start: id(1) }.write(7).unwrap()).unwrap();
    assert!(w.collects().is_empty() && w.stops().is_empty(), "their start isn't here");
    w.command(&id(1), &Command::Start(start()).write(7).unwrap()).unwrap();
    assert_eq!((w.collects().len(), w.stops().len()), (1, 1));
    w.report(&[id(5)]);
    w.report(&[id(3)]);
    assert!(w.collects().is_empty() && w.stops().is_empty() && w.run().is_empty());
}

#[test]
fn a_start_that_cant_be_read_is_there_to_be_answered() {
    let mut w = Wanted::default();
    w.command(&id(1), b"kind start\nname X\n").unwrap();
    assert!(w.start(&id(1)).unwrap().is_err());
    assert!(w.command(&id(2), b"kind stop\n").is_err());
    assert!(w.command(&id(3), b"kind dance\n").is_err());
    assert_eq!(w.run(), vec![id(1)]);
}

#[test]
fn where_a_package_may_come_from() {
    let hosts: Vec<String> = vec!["github.com".into(), "127.0.0.1".into()];
    let host = |url: &str| Start { url: url.into(), ..start() }.host(&hosts);
    assert_eq!(host("https://github.com/a?b").unwrap(), "github.com");
    assert_eq!(host("https://github.com:443/a").unwrap(), "github.com");
    assert_eq!(host("http://127.0.0.1:99/a").unwrap(), "127.0.0.1");
    for bad in [
        "http://github.com/a",
        "https://example.com/a",
        "https://github.com.example.com/a",
        "https://github.com@example.com/a",
        "http://127.0.0.1\\@github.com/a",
        "http://localhost/a",
        "https://GITHUB.com/a",
        "file:///etc/passwd",
        "github.com/a",
        "https://",
    ] {
        assert!(host(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_manifest_grants_what_the_start_says_and_denies_the_rest() {
    let (m, folder) = manifest(&start(), "/k/files").unwrap();
    assert_eq!(m.matches("deny = true").count(), 9, "{m}");
    assert!(m.contains("type = \"tcp\"\nallowed_listen = [\"127.0.0.1:80\"]\nallowed_connect = []\n"), "{m}");
    assert!(m.contains("package = \"keeper-start\"\n") && folder.is_none());
    let with = |h: &str, set: &str| manifest(&Start { grants: vec![(h.into(), set.into())], ..start() }, "/k/files");
    let (m, folder) = with("filesystem", "path = \"counter/a\"").unwrap();
    assert_eq!(folder.as_deref(), Some("/k/files/counter/a"));
    assert!(m.contains("type = \"filesystem\"\npath = \"/k/files/counter/a\"\n"));
    for (h, set) in [
        ("filesystem", "path = \"../keys\""),
        ("filesystem", "path = \"/etc\""),
        ("filesystem", "path = \"\""),
        ("filesystem", ""),
        ("filesystem", "new_dir = true"),
        ("tcp", ""),
        ("tcp", "allowed_connect = [\"a\"]"),
        ("tcp", "allowed_listen = [\"a\\\"]\"]"),
        ("keys", "keys = [\"*\"]"),
        ("runtime", ""),
        ("rpc", ""),
        ("self", "deny = true"),
        ("nope", ""),
    ] {
        assert!(with(h, set).is_err(), "{h} {set}");
    }
    let twice = Start { grants: vec![("tcp".into(), "allowed_listen = []".into()), ("tcp".into(), "allowed_listen = []".into())], ..start() };
    assert!(manifest(&twice, "/k/files").is_err());
}

#[test]
fn waits_double_to_the_most_until_it_gives_up() {
    let r = Restart::After { first: 10, most: 35, quick: 100, give_up: 5 };
    let waits: Vec<_> = (0..6).map(|n| r.wait(n)).collect();
    assert_eq!(waits, vec![Some(10), Some(10), Some(20), Some(35), Some(35), None]);
    assert_eq!(Restart::Never.wait(0), None);
    assert!(r.is_quick(99) && !r.is_quick(100));
    assert_eq!(doubled(1, 200, 9), 9);
}

#[test]
fn a_machine_and_a_bootstrap_read_back() {
    let key = ntwk_event::key_from_hex(&"1".repeat(64));
    let m = Machine { name: "m".into(), address: "127.0.0.1:1".into(), person: key.clone(), node: key.clone() };
    assert_eq!(Machine::read(&m.write()), Ok(m));
    let b = Bootstrap { owner: key.clone(), name: "m".into(), listen: "127.0.0.1:1".into(), folder: "/a b".into(), hosts: vec!["github.com".into()] };
    assert_eq!(Bootstrap::read(&b.write()), Ok(b.clone()));
    assert!(Bootstrap::read(&Bootstrap { owner: "me".into(), ..b }.write()).is_err());
    assert_ne!(ntwk_of(&key, "m"), ntwk_of(&key, "n"));
}
