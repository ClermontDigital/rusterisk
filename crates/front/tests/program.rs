//! The front as a program: what it does with clients, with the engine or the server behind it,
//! and with the files of its certificates.

// The clients here come from many addresses of this machine, and only Linux gives a machine
// more than one of them without being asked. So this is compiled there and nowhere else.
#![cfg(target_os = "linux")]
// Tests have addresses of this machine, and no names.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::disallowed_methods
)]

mod support;

use std::{
    fs::File,
    io::{Read, Write},
    net::{Ipv4Addr, TcpStream},
    path::Path,
    process::Command,
    sync::Arc,
    thread,
    time::{Duration, Instant, SystemTime},
};

use front::limits::{
    HANDSHAKE_BYTES, LOG_LINES, OWN_QUESTIONS, PHONES, PIECE, SETTLED, STORE, STORE_BACK,
    UNFINISHED, WEB,
};
use preface::{
    Preface, Tls,
    app::{Answer, Who},
};
use rustix::net::sockopt;
use rustls::{
    AlertDescription, ClientConnection, HandshakeKind, NamedGroup, ProtocolVersion, StreamOwned,
    pki_types::ServerName,
    version::{TLS12, TLS13},
};

use crate::support::{
    Behind, Client, LONG, NAME, PAGES, PHONES_NAME, PROOF, Running, Site, Tried, UNDER_TEST,
    address, all_ended, ended_by_itself, is_closed, left_out, local, long_hello,
    made::{self, Authority},
    many_files, much, now, pour, poured, tcp, until,
};

/// What a client says. The tests look for it in the log, where it must never be.
const ASKED: &[u8] = b"ASKED as a client would";
/// What the engine or the server says to that.
const ANSWERED: &[u8] = b"ANSWERED as the other side would";
/// How an app asks to be a phone, with the key of RFC 6455, 1.3.
const AS_AN_APP: &str = "GET /ws HTTP/1.1\r\nHost: pbx.example\r\nConnection: Upgrade\r\n\
    Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
    Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Protocol: sip\r\n\
    Authorization: Bearer 6f0c6d1e\r\n\r\n";
/// What it hears when it may come in.
const COME_IN: &str = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
    Connection: Upgrade\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\
    Sec-WebSocket-Protocol: sip\r\n\r\n";
/// What a client is told that is refused before it has seen a certificate.
fn refused() -> rustls::Error {
    rustls::Error::AlertReceived(AlertDescription::AccessDenied)
}

/// The version of TLS and the word in the line about a connection.
fn line(ended: &support::Ended) -> (&str, &str) {
    (ended.tls.as_str(), ended.word.as_str())
}

/// These tests run twice: with the program that is built beside them, and with the one that the
/// image holds, which a job names. If nobody took that name up, both times would be the first.
#[test]
fn the_program_that_is_named_is_the_one_that_these_tests_start() {
    let site = Site::new("phones");
    let command = site.command();
    let started = Path::new(command.get_program());
    match std::env::var_os(UNDER_TEST) {
        Some(named) => assert_eq!(started, Path::new(&named)),
        None => assert!(started.ends_with("rusterisk-front"), "{started:?}"),
    }
}

#[test]
fn desk_phones_are_passed_on_with_either_tls() {
    let site = Site::new("phones");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    for (version, tls, word) in [(&TLS13, Tls::V1_3, "1.3"), (&TLS12, Tls::V1_2, "1.2")] {
        let mut client = Client::of(&site);
        client.versions = vec![version];
        let mut phone = client.connect(front.at);
        phone.send(ASKED);
        let mut engine = behind.next();
        // The first line says who the client is. After it comes what the client sent, and
        // nothing else.
        let client = phone.local;
        assert_eq!(engine.first, Preface { client, tls });
        assert_eq!(engine.receive(ASKED.len()), ASKED);
        engine.send(ANSWERED);
        assert_eq!(phone.receive(ANSWERED.len()), ANSWERED);
        // Desk phones name no protocol, and none is named to them.
        assert_eq!(phone.tls.conn.alpn_protocol(), None);

        // The phone ends. The engine is told so, and ends as well.
        phone.end();
        assert_eq!(engine.rest(), b"");
        drop(engine);
        assert_eq!(line(&front.end_of(phone.local)), (word, "closed"));
    }
    // Nothing of what passed is in the log.
    let (well, said) = front.stop();
    assert!(well, "{said}");
    assert!(
        !said.contains("ASKED") && !said.contains("ANSWERED"),
        "{said}"
    );
}

#[test]
fn pages_are_passed_on_with_the_newer_tls_only() {
    let site = Site::new("web");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    let new = Client::of(&site);
    let mut browser = new.connect(front.at);
    let version = browser.tls.conn.protocol_version();
    assert_eq!(version, Some(ProtocolVersion::TLSv1_3));
    assert_eq!(browser.tls.conn.alpn_protocol(), Some(PAGES));
    browser.send(ASKED);
    let mut server = behind.next();
    let (client, tls) = (browser.local, Tls::V1_3);
    assert_eq!(server.first, Preface { client, tls });
    assert_eq!(server.receive(ASKED.len()), ASKED);
    server.send(ANSWERED);
    assert_eq!(browser.receive(ANSWERED.len()), ANSWERED);

    // A client that has only the older one is told that there is nothing in common.
    let mut old = new.clone();
    old.versions = vec![&TLS12];
    let tried = old.try_connect(front.at);
    let told = rustls::Error::AlertReceived(AlertDescription::ProtocolVersion);
    assert_eq!(tried.error(), Some(&told));
    assert_eq!(tried.shown(), None);
    assert_eq!(line(&front.end_of(tried.local)), ("-", "nothing_in_common"));
    assert!(behind.gets_nothing(Duration::from_millis(200)));
}

#[test]
fn the_strongest_is_agreed_on_and_the_curve_of_old_phones_works() {
    let site = Site::new("phones");
    let _behind = Behind::new(&site);
    let front = Running::start(&site);
    let agreed = |tried: &Tried| {
        let group = tried.tls.conn.negotiated_key_exchange_group();
        group.map(|group| group.name())
    };
    let client = Client::of(&site);
    let new = client.connect(front.at);
    assert_eq!(agreed(&new), Some(NamedGroup::X25519MLKEM768));
    let mut old = client.clone();
    old.only_the_old_curve = true;
    for version in [&TLS13, &TLS12] {
        old.versions = vec![version];
        assert_eq!(agreed(&old.connect(front.at)), Some(NamedGroup::secp256r1));
    }
}

#[test]
fn a_client_that_asks_for_another_name_is_shown_no_certificate() {
    let site = Site::new("phones");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    for version in [&TLS13, &TLS12] {
        // The name of the pages is not the name of the desk phones.
        let mut stranger = Client::of(&site);
        stranger.versions = vec![version];
        stranger.name = NAME;
        let tried = stranger.try_connect(front.at);
        assert_eq!(tried.error(), Some(&refused()));
        assert_eq!(tried.shown(), None);
        assert_eq!(line(&front.end_of(tried.local)), ("-", "wrong_name"));

        // A desk phone may ask for no name at all.
        let mut phone = Client::of(&site);
        phone.versions = vec![version];
        phone.asks = false;
        let mut phone = phone.connect(front.at);
        phone.send(ASKED);
        assert_eq!(behind.next().receive(ASKED.len()), ASKED);
    }
    assert!(behind.gets_nothing(Duration::from_millis(200)));

    // A browser has to ask for the name of the pages.
    let site = Site::new("web");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    for (name, asks) in [(NAME, false), (PHONES_NAME, true), ("other.example", true)] {
        let mut stranger = Client::of(&site);
        stranger.name = name;
        stranger.asks = asks;
        let tried = stranger.try_connect(front.at);
        assert_eq!(tried.error(), Some(&refused()), "{name}");
        assert_eq!(tried.shown(), None);
        assert_eq!(line(&front.end_of(tried.local)), ("-", "wrong_name"));
    }
    assert!(behind.gets_nothing(Duration::from_millis(200)));
}

#[test]
fn nothing_of_one_connection_shortens_the_next() {
    let site = Site::new("phones");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    for version in [&TLS13, &TLS12] {
        let mut client = Client::of(&site);
        client.versions = vec![version];
        // The client remembers what it is given, as phones and browsers do.
        let config = client.config();
        for _ in 0..3 {
            let mut phone = client.try_with(Arc::clone(&config), front.at);
            assert!(phone.failed.is_none(), "{:?}", phone.failed);
            // Something has to come back, because what a client could remember comes with it.
            phone.send(ASKED);
            let mut engine = behind.next();
            engine.send(ANSWERED);
            assert_eq!(phone.receive(ANSWERED.len()), ANSWERED);
            assert_eq!(phone.tls.conn.handshake_kind(), Some(HandshakeKind::Full));
            assert_eq!(phone.tls.conn.tls13_tickets_received(), 0);
        }
    }
}

#[test]
fn a_handshake_has_five_seconds_and_sixteen_kilobytes() {
    let site = Site::new("phones");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    let start = Instant::now();
    // Says nothing.
    let silent = tcp(address(1), front.at, None);
    // Begins as TLS begins, and stops.
    let mut slow = tcp(address(2), front.at, None);
    slow.write_all(&[0x16, 0x03, 0x01]).unwrap();
    // Sends nearly as much as a handshake may have, and stops.
    let mut nearly = tcp(address(3), front.at, None);
    let nearly_all = long_hello(HANDSHAKE_BYTES - 1024);
    nearly.write_all(&nearly_all).unwrap();

    // Speaks something else.
    let mut other = tcp(address(4), front.at, None);
    other.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
    assert_eq!(line(&front.end_of(local(&other))), ("-", "not_tls"));
    // Sends more than a handshake may have. It does not have to wait for the five seconds.
    let mut large = tcp(address(5), front.at, None);
    let too_much = long_hello(HANDSHAKE_BYTES + 1024);
    large.write_all(&too_much).unwrap();
    assert_eq!(line(&front.end_of(local(&large))), ("-", "not_tls"));
    assert!(start.elapsed() < Duration::from_secs(3));

    for waiting in [&silent, &slow, &nearly] {
        let ended = front.end_of(local(waiting));
        assert_eq!(line(&ended), ("-", "too_slow"));
        assert!((4.9..7.0).contains(&ended.lasted), "{ended:?}");
        thread::sleep(Duration::from_millis(50));
        assert!(is_closed(waiting));
    }
    assert!(behind.gets_nothing(Duration::from_millis(100)));
}

/// A browser that has its request ready sends it with the last word of its handshake, and a
/// request can be long. The sixteen kilobytes are for the handshake alone.
#[test]
fn what_comes_with_the_end_of_a_handshake_is_no_part_of_it() {
    for role in ["phones", "web"] {
        let site = Site::new(role);
        let behind = Behind::new(&site);
        let front = Running::start(&site);
        let mut client = Client::of(&site);
        // Only with the newer TLS a client has the last word of a handshake.
        client.versions = vec![&TLS13];
        let mut tcp = tcp(client.from, front.at, None);
        let local = local(&tcp);
        let name = ServerName::try_from(client.name).unwrap();
        let mut tls = ClientConnection::new(client.config(), name).unwrap();
        // Its handshake, up to the moment at which only its last word is missing.
        while tls.is_handshaking() {
            while tls.wants_write() {
                tls.write_tls(&mut tcp).unwrap();
            }
            assert!(tls.read_tls(&mut tcp).unwrap() > 0);
            tls.process_new_packets().unwrap();
        }
        assert!(tls.wants_write());
        // That word and more than a handshake may have, in one piece.
        let question = much(3 * HANDSHAKE_BYTES);
        tls.writer().write_all(&question).unwrap();
        let mut both = Vec::new();
        while tls.wants_write() {
            tls.write_tls(&mut both).unwrap();
        }
        assert!(both.len() > question.len());
        tcp.write_all(&both).unwrap();

        let mut other = behind.next();
        assert_eq!(other.first.client, local);
        assert!(other.receive(question.len()) == question);
        other.send(ANSWERED);
        let mut client = Tried {
            local,
            tls: StreamOwned::new(tls, tcp),
            failed: None,
        };
        assert_eq!(client.receive(ANSWERED.len()), ANSWERED);
        drop(client);
        assert_eq!(other.rest(), b"");
        drop(other);
        assert_eq!(line(&front.end_of(local)), ("1.3", "closed"));
    }
}

#[test]
fn a_client_waits_a_moment_for_the_engine_and_no_longer() {
    let site = Site::new("phones");
    let front = Running::start(&site);
    let client = Client::of(&site);
    // The engine is just starting.
    let mut early = client.connect(front.at);
    early.send(ASKED);
    thread::sleep(Duration::from_secs(1));
    let behind = Behind::new(&site);
    let mut engine = behind.next();
    assert_eq!(engine.first.client, early.local);
    assert_eq!(engine.receive(ASKED.len()), ASKED);

    // The engine has gone, and its socket still lies there. The server never came.
    drop(engine);
    drop(behind);
    let pages = Site::new("web");
    let pages_front = Running::start(&pages);
    let mut phone = client.connect(front.at);
    let mut browser = Client::of(&pages).connect(pages_front.at);
    // The server is looked for once a browser has said what it wants.
    browser.send(ASKED);
    assert_eq!(phone.rest(), (Vec::new(), false));
    assert_eq!(browser.rest(), (Vec::new(), false));
    let ended = front.end_of(phone.local);
    assert_eq!(line(&ended), ("1.3", "engine_away"));
    assert!((4.5..7.0).contains(&ended.lasted), "{ended:?}");
    let ended = pages_front.end_of(browser.local);
    assert_eq!(line(&ended), ("1.3", "server_away"));
    assert!((4.5..7.0).contains(&ended.lasted), "{ended:?}");
}

#[test]
fn what_waits_is_still_sent_when_one_side_ends() {
    let (question, answer) = (much(300_000), much(200_000));

    // The phone sends much and ends. The engine gets all of it, and may still answer.
    let site = Site::new("phones");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    let mut client = Client::of(&site);
    // So that the kernel does not take all of it at once.
    client.keeps = Some(16 * 1024);
    thread::scope(|scope| {
        let phone = scope.spawn(|| {
            let mut phone = client.connect(front.at);
            phone.send(&question);
            phone.end();
            let came = phone.receive(answer.len());
            (came, phone)
        });
        let mut engine = behind.next();
        assert!(engine.rest() == question);
        engine.send(&answer);
        let (came, mut phone) = phone.join().unwrap();
        assert!(came == answer);
        // The engine ends when the phone has all of it. The phone is told so, as TLS has it.
        drop(engine);
        assert_eq!(phone.rest(), (Vec::new(), true));
        assert_eq!(line(&front.end_of(phone.local)), ("1.3", "closed"));
    });

    // The server answers and ends, and the browser reads late. It gets all of it, and then the
    // end as TLS has it.
    let site = Site::new("web");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    let mut client = Client::of(&site);
    client.keeps = Some(16 * 1024);
    thread::scope(|scope| {
        let mut browser = client.connect(front.at);
        browser.send(ASKED);
        let mut server = behind.next();
        assert_eq!(server.receive(ASKED.len()), ASKED);
        let answered = scope.spawn(|| {
            server.send(&answer);
            drop(server);
        });
        thread::sleep(Duration::from_millis(500));
        let (came, as_tls_ends) = browser.rest();
        assert!(came == answer && as_tls_ends);
        answered.join().unwrap();
        // The front waits until the browser has seen it.
        assert_eq!(front.has_ended(browser.local), None);
        let browser_address = browser.local;
        drop(browser);
        assert_eq!(line(&front.end_of(browser_address)), ("1.3", "closed"));
    });
}

/// A server may answer before it has read a whole question, and end: when the question is too
/// large for it, or when its first lines are enough to refuse it. The browser gets the whole
/// answer, and then the end as TLS has it.
#[test]
fn an_answer_that_comes_before_the_end_of_a_question_reaches_the_browser() {
    let (question, answer) = (much(300_000), much(200_000));
    let site = Site::new("web");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    let mut client = Client::of(&site);
    // So that the kernel does not take all of it at once.
    client.keeps = Some(16 * 1024);
    thread::scope(|scope| {
        let browser = scope.spawn(|| {
            let mut browser = client.connect(front.at);
            browser.send(&question);
            let came = browser.rest();
            (came, browser)
        });
        // The server reads the beginning. The rest waits for it, in the front and before it.
        let mut server = behind.next();
        assert!(server.receive(1000) == question[..1000]);
        thread::sleep(Duration::from_millis(500));
        // It answers and ends at once, while the browser still sends.
        server.send(&answer);
        drop(server);
        let ((came, as_tls_ends), browser) = browser.join().unwrap();
        assert!(came == answer && as_tls_ends);
        // The front waits until the browser has seen it.
        assert_eq!(front.has_ended(browser.local), None);
        let browser_address = browser.local;
        drop(browser);
        assert_eq!(line(&front.end_of(browser_address)), ("1.3", "closed"));
    });
}

/// A client may ask for new keys at any time. The front then says before its next piece that
/// it has new ones too, and that piece is whole all the same.
#[test]
fn a_client_that_asks_for_new_keys_gets_all_that_is_on_its_way() {
    let answer = much(300_000);
    for role in ["phones", "web"] {
        let site = Site::new(role);
        let behind = Behind::new(&site);
        let front = Running::start(&site);
        let mut client = Client::of(&site);
        // So that the kernel is full while the answer is on its way, and takes it bit by bit.
        client.keeps = Some(16 * 1024);
        thread::scope(|scope| {
            let mut asks = client.connect(front.at);
            asks.send(ASKED);
            let mut answers = behind.next();
            assert_eq!(answers.receive(ASKED.len()), ASKED);
            let sent = scope.spawn(|| {
                answers.send(&answer);
                answers
            });
            let mut came = Vec::new();
            for _ in 0..20 {
                asks.tls.conn.refresh_traffic_keys().unwrap();
                asks.tls.flush().unwrap();
                // The front has heard it before the next piece goes.
                thread::sleep(Duration::from_millis(50));
                came.extend(asks.receive(5_000));
            }
            came.extend(asks.receive(answer.len() - came.len()));
            assert!(came == answer, "{role}");
            // Whoever answered is still there, and so is the connection.
            let _answers = sent.join().unwrap();
            assert!(front.all_ended().is_empty(), "{:?}", front.all_ended());
        });
    }
}

/// Behind pages, a place counts until the server's side is closed too. So when a browser has
/// ended, the front closes that side with it, both ways and at once.
#[test]
fn a_browser_that_has_ended_holds_nothing_behind_the_front() {
    let site = Site::new("web");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    let mut client = Client::of(&site);
    // So that the kernel does not take all of it at once.
    client.keeps = Some(16 * 1024);
    let question = much(300_000);
    // One says that it ends, as TLS has it, and one just goes.
    for says_so in [true, false] {
        thread::scope(|scope| {
            let browser = scope.spawn(|| {
                let mut browser = client.connect(front.at);
                browser.send(&question);
                if says_so {
                    browser.end();
                    // It is told that this is the end, as TLS has it, and gets nothing more.
                    assert_eq!(browser.rest(), (Vec::new(), true));
                }
                browser.local
            });
            // The server gets all that was sent, then the end, and can send nothing more.
            let mut server = behind.next();
            assert!(server.rest() == question);
            assert!(server.takes_nothing());
            let ended = front.end_of(browser.join().unwrap());
            assert_eq!(line(&ended), ("1.3", "closed"));
            assert!(ended.lasted < 5.0, "{ended:?}");
        });
    }
    // And their places are free.
    let (well, said) = front.stop();
    assert!(well, "{said}");
    assert!(
        said.contains("ends, and so do the connections that were open: 0"),
        "{said}"
    );
}

/// Nothing waits for this phone when the engine closes it, so its place is free at once. When
/// a piece waits, it is free within a second, which the test after this one holds.
#[test]
fn a_phone_that_the_engine_has_closed_gives_its_place_back_at_once() {
    let site = Site::new("phones");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    let mut phone = Client::of(&site).connect(front.at);
    phone.send(ASKED);
    let mut engine = behind.next();
    assert_eq!(engine.receive(ASKED.len()), ASKED);
    engine.send(ANSWERED);
    drop(engine);
    // The phone neither reads nor ends, and its place is free all the same.
    let ended = front.end_of(phone.local);
    assert_eq!(line(&ended), ("1.3", "closed"));
    assert!(ended.lasted < 2.0, "{ended:?}");
    // What the engine said last went to the kernel, and reaches the phone.
    assert_eq!(phone.rest(), (ANSWERED.to_vec(), true));

    // Pages wait for the browser, so that it gets all of the answer. But only for ten seconds.
    let site = Site::new("web");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    let mut browser = Client::of(&site).connect(front.at);
    browser.send(ASKED);
    let mut server = behind.next();
    assert_eq!(server.receive(ASKED.len()), ASKED);
    server.send(ANSWERED);
    drop(server);
    assert_eq!(browser.receive(ANSWERED.len()), ANSWERED);
    thread::sleep(Duration::from_secs(8));
    assert_eq!(front.has_ended(browser.local), None);
    let ended = front.end_of(browser.local);
    assert_eq!(line(&ended), ("1.3", "closed"));
    assert!((9.5..13.0).contains(&ended.lasted), "{ended:?}");
}

/// The engine decides who stays, whatever the phone does with what was sent to it. Here the
/// engine has said more than the kernel keeps for a phone, so a piece waits in the front, and
/// the place is free within a second of the engine's close.
#[test]
fn a_phone_gives_its_place_back_whether_it_has_taken_what_was_sent_or_not() {
    let site = Site::new("phones");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    let mut client = Client::of(&site);
    client.keeps = Some(16 * 1024);
    // One phone takes nothing, and one takes a byte now and then.
    for takes_a_little in [false, true] {
        let mut phone = client.connect(front.at);
        phone.send(ASKED);
        let mut engine = behind.next();
        assert_eq!(engine.receive(ASKED.len()), ASKED);
        let moment = Duration::from_millis(500);
        engine.stream.set_write_timeout(Some(moment)).unwrap();
        let sent = pour(&mut engine.stream);
        assert!(sent > 3 * PIECE, "{sent} bytes");
        let mut came = Vec::new();
        if takes_a_little {
            for _ in 0..2 {
                came.extend(phone.receive(1));
                thread::sleep(Duration::from_secs(1));
            }
        }
        assert!(came == poured(came.len()));
        assert_eq!(front.has_ended(phone.local), None);

        let closed = Instant::now();
        drop(engine);
        let ended = front.end_of(phone.local);
        let took = closed.elapsed();
        assert_eq!(line(&ended), ("1.3", "closed"));
        assert!(took < Duration::from_secs(2), "{took:?}");
        // A piece still waited, so nothing more arrives, and the kernel keeps nothing of the
        // connection either: it is reset, which the phone learns when it sends.
        thread::sleep(Duration::from_millis(200));
        let sent = phone.tls.sock.write_all(b"?");
        assert!(sent.is_err(), "{sent:?}");
    }
    // And their places are free.
    let (well, said) = front.stop();
    assert!(well, "{said}");
    assert!(
        said.contains("ends, and so do the connections that were open: 0"),
        "{said}"
    );
}

/// A piece that waits for a desk phone has ten seconds, also while the engine stays.
#[test]
fn a_piece_waits_ten_seconds_for_a_phone_and_no_longer() {
    let site = Site::new("phones");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    let mut client = Client::of(&site);
    client.keeps = Some(16 * 1024);
    let mut phone = client.connect(front.at);
    phone.send(ASKED);
    let mut engine = behind.next();
    assert_eq!(engine.receive(ASKED.len()), ASKED);
    let moment = Duration::from_millis(500);
    engine.stream.set_write_timeout(Some(moment)).unwrap();
    let sent = pour(&mut engine.stream);
    assert!(sent > 3 * PIECE, "{sent} bytes");

    // The phone takes nothing, and the engine does nothing about it.
    thread::sleep(Duration::from_secs(8));
    assert_eq!(front.has_ended(phone.local), None);
    let ended = front.end_of(phone.local);
    assert_eq!(line(&ended), ("1.3", "too_slow"));
    assert!((9.5..13.0).contains(&ended.lasted), "{ended:?}");
    // The engine sees that it is over.
    let mut rest = Vec::new();
    let _ = engine.stream.read_to_end(&mut rest);
    assert_eq!(rest, b"");
}

/// A client that was told the end, with everything that was for it in the kernel, has ended in
/// the ordinary way. Its place is free at once, and the front keeps the connection for two
/// seconds more, so that the client can take what it has not confirmed yet. What the client
/// still sends meanwhile is taken by the kernel and costs it nothing: it goes on sending, and
/// then reads the whole answer and the end. Then the front lets go of the connection, and the
/// kernel keeps nothing of it: a client that has not ended it by then is reset. Each of the
/// two is asked once for that, by a byte that it sends.
#[test]
fn after_an_ordinary_end_a_client_has_a_moment_and_no_longer() {
    for role in ["phones", "web"] {
        let site = Site::new(role);
        let behind = Behind::new(&site);
        let front = Running::start(&site);
        let client = Client::of(&site);
        let mut clients = Vec::new();
        for _ in 0..2 {
            let mut tried = client.connect(front.at);
            tried.send(ASKED);
            let mut other = behind.next();
            assert_eq!(other.receive(ASKED.len()), ASKED);
            other.send(ANSWERED);
            drop(other);
            // The client says something in the same moment, and again a little later.
            for pause in [0, 200] {
                thread::sleep(Duration::from_millis(pause));
                let sent = tried.tls.write_all(b"1").and_then(|()| tried.tls.flush());
                assert!(sent.is_ok(), "{role}: {sent:?} after {pause} ms");
            }
            // And it still takes all of the answer, is told the end as TLS has it, and does
            // not end.
            assert_eq!(tried.rest(), (ANSWERED.to_vec(), true), "{role}");
            clients.push(tried);
        }
        // Behind desk phones the connection is over when the engine has ended it. A browser
        // that does not end has ten seconds.
        if role == "web" {
            thread::sleep(Duration::from_secs(8));
        }
        for tried in &clients {
            assert_eq!(
                line(&front.end_of(tried.local)),
                ("1.3", "closed"),
                "{role}"
            );
        }
        let ended = Instant::now();
        // The one that ended last is asked early, and the one that ended first is asked late.
        let (mut early, mut late) = (clients.pop().unwrap(), clients.pop().unwrap());

        thread::sleep(Duration::from_secs(1));
        let sent = early.tls.sock.write_all(b"?");
        assert!(sent.is_ok(), "{role}: {sent:?} after {:?}", ended.elapsed());
        thread::sleep(Duration::from_secs(3));
        let sent = late.tls.sock.write_all(b"?");
        assert!(
            sent.is_err(),
            "{role}: {sent:?} after {:?}",
            ended.elapsed()
        );
    }
}

/// What the engine says last reaches a phone that reads, also one that says something in the
/// same moment: just before the engine ends, or just after it.
#[test]
fn what_the_engine_says_last_reaches_a_phone_that_says_something_in_the_same_moment() {
    let site = Site::new("phones");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    let client = Client::of(&site);
    for round in 0..20 {
        let mut tried = client.connect(front.at);
        tried.send(ASKED);
        let mut engine = behind.next();
        assert_eq!(engine.receive(ASKED.len()), ASKED);
        if round % 2 == 0 {
            tried.send(b"one more");
            engine.send(ANSWERED);
            drop(engine);
        } else {
            engine.send(ANSWERED);
            drop(engine);
            tried.send(b"one more");
        }
        assert_eq!(tried.rest(), (ANSWERED.to_vec(), true), "round {round}");
        assert_eq!(line(&front.end_of(tried.local)), ("1.3", "closed"));
    }
}

#[test]
fn whoever_is_slow_makes_the_other_side_wait() {
    // How much waits at most for the other side behind the front, and for a client: one and a
    // half times what was measured, with what the client of this test and the kernel hold.
    // Measured were 69,632 and 65,536 bytes for desk phones, 69,632 and 147,456 for pages.
    let roles = [
        ("phones", PHONES, 104_448, 98_304),
        ("web", WEB, 104_448, 221_184),
    ];
    let moment = Some(Duration::from_millis(500));
    for (role, numbers, most_behind, most_for_client) in roles {
        let site = Site::new(role);
        let behind = Behind::new(&site);
        let front = Running::start(&site);
        let mut client = Client::of(&site);
        client.keeps = Some(16 * 1024);

        // Nobody reads behind the front. The client can send only so much.
        let mut sender = client.connect(front.at);
        sender.tls.sock.set_write_timeout(moment).unwrap();
        sender.tls.sock.set_read_timeout(moment).unwrap();
        let sent = pour(&mut sender.tls);
        assert!(
            sent <= most_behind,
            "{role}: {sent} bytes could be sent to nobody"
        );
        eprintln!("{role}: waiting at most, when nobody reads behind the front: {sent} bytes");
        // What it sent is all there when somebody reads at last.
        let mut reader = behind.next();
        let wrote = thread::scope(|scope| {
            let rest = scope.spawn(|| {
                sender.tls.sock.set_write_timeout(Some(LONG)).unwrap();
                sender.tls.sock.set_read_timeout(Some(LONG)).unwrap();
                sender.tls.flush().unwrap();
                sender
            });
            let came = reader.receive(sent);
            assert!(came == poured(sent), "{role}");
            rest.join().unwrap()
        });
        drop(wrote);

        // The client does not read. The engine or the server can send only so much.
        let mut receiver = client.connect(front.at);
        receiver.send(ASKED);
        let mut writer = behind.next();
        // The engine and the server ask for as much on their end as the front asks for a client.
        sockopt::set_socket_send_buffer_size(&writer.stream, numbers.kernel_out).unwrap();
        writer.stream.set_write_timeout(moment).unwrap();
        let sent = pour(&mut writer.stream);
        assert!(
            sent <= most_for_client,
            "{role}: {sent} bytes could be sent to a client that is deaf"
        );
        assert!(receiver.receive(sent) == poured(sent), "{role}");
        eprintln!("{role}: waiting at most, when the client does not read: {sent} bytes");
    }
}

#[test]
fn a_new_connection_always_gets_a_place() {
    many_files();
    let site = Site::new("phones");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    // As many as there are places, and none of them says anything. The address that came first
    // holds fewer than the one that came after it.
    let fewer = 40;
    let crowd: Vec<TcpStream> = (0..UNFINISHED)
        .map(|number| {
            let from = if number < fewer {
                address(1)
            } else {
                address(2)
            };
            tcp(from, front.at, None)
        })
        .collect();
    let mut phone = Client::of(&site);
    phone.from = address(3);
    let mut phone = phone.connect(front.at);
    phone.send(ASKED);
    let mut engine = behind.next();
    assert_eq!(engine.receive(ASKED.len()), ASKED);

    // The oldest one of the address that holds the most went for it, and nobody else. It is
    // not the oldest one of all.
    let went = local(&crowd[fewer]);
    assert_eq!(line(&front.end_of(went)), ("-", "pushed_out"));
    thread::sleep(Duration::from_millis(100));
    let closed: Vec<usize> = (0..crowd.len())
        .filter(|number| is_closed(&crowd[*number]))
        .collect();
    assert_eq!(closed, [fewer]);
    assert_eq!(front.all_ended().len(), 1);
}

#[test]
fn one_address_has_only_so_many_handshakes_in_store() {
    many_files();
    let site = Site::new("phones");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    let store = usize::try_from(STORE).unwrap();
    let more = 20;
    let start = Instant::now();
    let crowd: Vec<TcpStream> = (0..store + more)
        .map(|_| tcp(address(1), front.at, None))
        .collect();
    // Somebody else is served meanwhile. The front has seen all of the crowd by then.
    let mut other = Client::of(&site);
    other.from = address(2);
    let mut other = other.connect(front.at);
    other.send(ASKED);
    let mut engine = behind.next();
    assert_eq!(engine.receive(ASKED.len()), ASKED);
    let took = start.elapsed();
    thread::sleep(Duration::from_millis(100));

    // Those that came with a full store are there. Of the others, as many as have come back
    // meanwhile.
    assert!(crowd[..store].iter().all(|tcp| !is_closed(tcp)));
    let closed = crowd.iter().filter(|tcp| is_closed(tcp)).count();
    let back = (took.as_secs_f64() * STORE_BACK as f64).ceil() as usize + 1;
    assert!(
        closed <= more && closed + back >= more,
        "{closed} of {more} were closed, {took:?} after the first"
    );
    // Each of them has its line, and never had any TLS.
    let lines = front.all_ended();
    assert_eq!(lines.len(), closed);
    assert!(lines.iter().all(|ended| line(ended) == ("-", "too_many")));
}

#[test]
fn behind_the_handshake_desk_phones_have_a_wall() {
    many_files();
    let site = Site::new("phones");
    let kept = Behind::new(&site).takes_all();
    let front = Running::start(&site);
    let places = PHONES.places;
    let client = Client::of(&site);
    let config = client.config();
    // From many addresses, because each has only so many handshakes in store.
    let phones: Vec<Tried> = (0..places)
        .map(|number| {
            let mut client = client.clone();
            client.from = address(1 + u16::try_from(number / 40).unwrap());
            let phone = client.try_with(Arc::clone(&config), front.at);
            assert!(phone.failed.is_none(), "{:?}", phone.failed);
            phone
        })
        .collect();
    until("the engine has all of them", || {
        (kept.count() == places).then_some(())
    });

    // One more has its handshake, and is closed then. The engine never hears of it.
    let mut late = client.clone();
    late.from = address(100);
    let mut over = late.connect(front.at);
    assert_eq!(over.rest(), (Vec::new(), false));
    assert_eq!(line(&front.end_of(over.local)), ("1.3", "too_many"));
    assert_eq!(kept.count(), places);
    assert_eq!(front.all_ended().len(), 1);

    // When the engine closes one, its place is free.
    drop(kept.take(phones[7].local));
    assert_eq!(line(&front.end_of(phones[7].local)), ("1.3", "closed"));
    let mut next = late.connect(front.at);
    next.send(ASKED);
    assert_eq!(kept.take(next.local).receive(ASKED.len()), ASKED);
}

#[test]
fn behind_the_handshake_pages_give_way_to_a_new_one() {
    many_files();
    let site = Site::new("web");
    let kept = Behind::new(&site).takes_all();
    let front = Running::start(&site);
    let places = WEB.places;
    let client = Client::of(&site);
    let config = client.config();
    // One address holds sixty, which is more than any other.
    let mut browsers: Vec<Tried> = (0..places)
        .map(|number| {
            let mut client = client.clone();
            let others = u16::try_from(number.saturating_sub(60) / 49).unwrap();
            client.from = if number < 60 {
                address(1)
            } else {
                address(2 + others)
            };
            let mut browser = client.try_with(Arc::clone(&config), front.at);
            assert!(browser.failed.is_none(), "{:?}", browser.failed);
            // The server sees a browser once it has said what it wants.
            browser.send(ASKED);
            browser
        })
        .collect();
    until("the server has all of them", || {
        (kept.count() == places).then_some(())
    });
    assert!(front.all_ended().is_empty());

    // The oldest of that address says something more. So the next one was silent for longest.
    browsers[0].send(ASKED);
    let mut oldest = kept.take(browsers[0].local);
    assert_eq!(oldest.receive(2 * ASKED.len()), [ASKED, ASKED].concat());
    let mut new = client.clone();
    new.from = address(100);
    let mut new = new.connect(front.at);
    new.send(ASKED);
    let mut newest = kept.take(new.local);
    assert_eq!(newest.receive(ASKED.len()), ASKED);
    assert_eq!(
        line(&front.end_of(browsers[1].local)),
        ("1.3", "pushed_out")
    );
    // What it held behind the front is closed, both ways.
    let mut gone = kept.take(browsers[1].local);
    assert_eq!(gone.rest(), ASKED);
    assert!(gone.takes_nothing());
    thread::sleep(Duration::from_millis(100));
    let closed: Vec<usize> = (0..places)
        .filter(|number| is_closed(&browsers[*number].tls.sock))
        .collect();
    assert_eq!(closed, [1]);
    assert_eq!(front.all_ended().len(), 1);
}

/// The engine has places of its own for them, and decides there who stays.
#[test]
fn behind_the_handshake_no_page_takes_the_place_of_an_app() {
    many_files();
    let site = Site::new("web");
    let engine = Behind::for_apps(&site);
    let kept = Behind::new(&site).takes_all();
    let front = Running::start(&site);
    let places = WEB.places;
    let client = Client::of(&site);
    let config = client.config();
    // Three apps come first, from the address that then holds the most pages as well.
    let mut apps: Vec<_> = (0..3)
        .map(|_| {
            let mut client = client.clone();
            client.from = address(1);
            let mut app = client.connect(front.at);
            app.send(AS_AN_APP.as_bytes());
            let passed = engine.next_asks().hears(Answer::ComeIn);
            assert_eq!(app.receive(COME_IN.len()), COME_IN.as_bytes());
            (app, passed)
        })
        .collect();
    let pages: Vec<Tried> = (3..places)
        .map(|number| {
            let mut client = client.clone();
            let others = u16::try_from(number.saturating_sub(63) / 49).unwrap();
            client.from = if number < 63 {
                address(1)
            } else {
                address(2 + others)
            };
            let mut page = client.try_with(Arc::clone(&config), front.at);
            assert!(page.failed.is_none(), "{:?}", page.failed);
            page.send(ASKED);
            page
        })
        .collect();
    until("the server has all pages", || {
        (kept.count() == places - 3).then_some(())
    });
    assert!(front.all_ended().is_empty());

    // All places are taken. The next one gets that of the page that was silent for longest,
    // though the apps have been there for longer and have said nothing since.
    let mut new = client.clone();
    new.from = address(100);
    let mut new = new.connect(front.at);
    new.send(ASKED);
    let mut newest = kept.take(new.local);
    assert_eq!(newest.receive(ASKED.len()), ASKED);
    assert_eq!(line(&front.end_of(pages[0].local)), ("1.3", "pushed_out"));
    assert_eq!(front.all_ended().len(), 1);
    for (app, passed) in &mut apps {
        app.send(ASKED);
        assert_eq!(passed.receive(ASKED.len()), ASKED);
    }
}

#[test]
fn a_new_certificate_is_shown_to_whoever_connects_next() {
    let site = Site::new("phones");
    let kept = Behind::new(&site).takes_all();
    let front = Running::start(&site);
    let client = Client::of(&site);
    let mut before = client.connect(front.at);
    let first = before.shown().unwrap();
    // The file about the certificate says when it ends, and nothing else.
    let said = site.problem_is("the end of the certificate", |problem| {
        problem.ends.is_some()
    });
    let ends = said.ends.unwrap();
    assert_eq!(ends.count, 1);
    assert!((now() + 3500..=now() + 3600).contains(&ends.second));
    let nothing_else = preface::problem::Problems {
        ends: said.ends,
        ..Default::default()
    };
    assert_eq!(said, nothing_else);

    // A new one, with the key at the end of the file this time.
    let until_then = now() + 7200;
    let newer = site.authority.issue(PHONES_NAME, now() - 60, until_then);
    site.put("current.pem", &newer.key_last());
    let put = Instant::now();
    let after = until("the new certificate is shown", || {
        let tried = client.connect(front.at);
        if tried.shown() == Some(newer.der[0].clone()) {
            return Some(tried);
        }
        thread::sleep(Duration::from_millis(50));
        None
    });
    // The front looks at its files each second, so that does not take long.
    let took = put.elapsed();
    assert!(took < Duration::from_secs(3), "{took:?}");
    assert_ne!(after.shown(), Some(first));
    let said = site.problem_is("the end of the new certificate", |problem| {
        problem.ends.is_some_and(|ends| ends.second == until_then)
    });
    assert_eq!(said.ends.unwrap().count, 1);
    // Who was there before goes on as before.
    before.send(ASKED);
    let mut engine = kept.take(before.local);
    assert_eq!(engine.receive(ASKED.len()), ASKED);
    engine.send(ANSWERED);
    assert_eq!(before.receive(ANSWERED.len()), ANSWERED);
}

#[test]
fn a_chain_that_desk_phones_would_refuse_changes_nothing() {
    let site = Site::new("phones");
    let _kept = Behind::new(&site).takes_all();
    let mut front = Running::start(&site);
    let client = Client::of(&site);
    let first = client.connect(front.at).shown();
    let before = site.problem_is("the end of the certificate", |problem| {
        problem.ends.is_some()
    });
    assert_eq!(before.current_refused, None);

    // Signed by somebody whom desk phones do not know.
    let others = Authority::new("others");
    let other = others.issue(PHONES_NAME, now() - 60, now() + 7200);
    let began = now();
    site.put("current.pem", &other.file());
    let said = site.problem_is("the new file is refused", |problem| {
        problem.current_refused.is_some()
    });
    let refused = said.current_refused.unwrap();
    assert_eq!(refused.count, 1);
    assert!((began..=now()).contains(&refused.second));
    assert_eq!(said.ends, before.ends);
    front.wait_for("current.pem is not used, because it is signed by somebody");
    assert_eq!(client.connect(front.at).shown(), first);
    // A file that is refused is refused once, however often the front looks at it.
    thread::sleep(Duration::from_millis(2500));
    assert_eq!(site.problem(), Some(said));

    // A good one is used, and that is the end of it.
    let good = site.good();
    site.put("current.pem", &good.file());
    site.problem_is("the new file is not refused", |problem| {
        problem.current_refused.is_none() && problem.ends != before.ends
    });
    assert_eq!(client.connect(front.at).shown(), Some(good.der[0].clone()));
}

#[test]
fn without_a_certificate_it_runs_and_refuses_everybody() {
    let site = Site::empty("phones");
    let behind = Behind::new(&site);
    let mut front = Running::start(&site);
    let said = site.problem_is("there is no certificate", |problem| {
        problem.no_certificate.is_some()
    });
    assert_eq!(said.no_certificate.unwrap().count, 1);
    assert_eq!(said.ends, None);
    front.wait_for("there is no certificate to show, so every client is refused");
    let client = Client::of(&site);
    let tried = client.try_connect(front.at);
    assert_eq!(tried.error(), Some(&refused()));
    assert_eq!(tried.shown(), None);
    assert_eq!(line(&front.end_of(tried.local)), ("-", "fault"));

    // Then it gets one, and nobody has to start it again.
    site.put("roots.pem", &site.authority.root());
    site.put("current.pem", &site.good().file());
    site.problem_is("there is a certificate", |problem| {
        problem.no_certificate.is_none() && problem.ends.is_some()
    });
    let mut phone = client.connect(front.at);
    phone.send(ASKED);
    assert_eq!(behind.next().receive(ASKED.len()), ASKED);
}

#[test]
fn a_front_that_starts_shows_an_expired_certificate_rather_than_none() {
    let site = Site::empty("phones");
    let ended = now() - 3600;
    let expired = site.authority.issue(PHONES_NAME, ended - 3600, ended);
    site.put("roots.pem", &site.authority.root());
    site.put("current.pem", &expired.file());
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    // A phone that does not look at the time gets through, and that may be the call that
    // counts.
    let mut careless = Client::of(&site);
    careless.believes_anything = true;
    let mut phone = careless.connect(front.at);
    assert_eq!(phone.shown(), Some(expired.der[0].clone()));
    phone.send(ASKED);
    assert_eq!(behind.next().receive(ASKED.len()), ASKED);

    // One that looks refuses it, and is counted.
    for (count, version) in [(1, &TLS13), (2, &TLS12)] {
        let mut careful = Client::of(&site);
        careful.versions = vec![version];
        let tried = careful.try_connect(front.at);
        let error = tried.error();
        assert!(
            matches!(error, Some(rustls::Error::InvalidCertificate(_))),
            "{error:?}"
        );
        assert_eq!(front.end_of(tried.local).word, "refused_us");
        let said = site.problem_is("the phone that refused is counted", |problem| {
            problem
                .phone_expired
                .is_some_and(|entry| entry.count == count)
        });
        // The file is there and does not pass, and the front says so as well.
        assert_eq!(said.current_refused.map(|entry| entry.count), Some(1));
        assert_eq!(said.ends.map(|entry| entry.second), Some(ended));
        assert_eq!(said.no_certificate, None);
        assert_eq!(said.phone_unknown_root, None);
        assert_eq!(said.phone_bad_certificate, None);
    }
}

#[test]
fn desk_phones_that_refuse_the_certificate_are_counted() {
    let site = Site::new("phones");
    let _behind = Behind::new(&site);
    let front = Running::start(&site);
    let began = now();
    // Whoever says that it knows no such root before it was shown a certificate has refused
    // nothing of ours. It is not counted, and the log calls it what it is.
    let mut early = tcp(address(1), front.at, None);
    early
        .write_all(&[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x30])
        .unwrap();
    assert_eq!(line(&front.end_of(local(&early))), ("-", "not_tls"));
    for (count, version) in [(1, &TLS13), (2, &TLS12)] {
        // Knows other roots than the one that the certificate leads to.
        let mut stranger = Client::of(&site);
        stranger.versions = vec![version];
        stranger.roots = Authority::new("others").root();
        let tried = stranger.try_connect(front.at);
        assert_eq!(front.end_of(tried.local).word, "refused_us");
        // Wants a certificate for another name, and asks for no name.
        let mut other = Client::of(&site);
        other.versions = vec![version];
        other.name = "other.example";
        other.asks = false;
        let tried = other.try_connect(front.at);
        assert_eq!(front.end_of(tried.local).word, "refused_us");

        let said = site.problem_is("both are counted", |problem| {
            let root = problem.phone_unknown_root;
            let bad = problem.phone_bad_certificate;
            root.is_some_and(|entry| entry.count == count)
                && bad.is_some_and(|entry| entry.count == count)
        });
        assert_eq!(said.phone_expired, None);
        let last = said.phone_unknown_root.unwrap().second;
        assert!((began..=now()).contains(&last));
    }

    // A browser that refuses is in the log. The words of the file are about desk phones.
    let site = Site::new("web");
    let _behind = Behind::new(&site);
    let front = Running::start(&site);
    let mut stranger = Client::of(&site);
    stranger.roots = Authority::new("others").root();
    let tried = stranger.try_connect(front.at);
    assert_eq!(front.end_of(tried.local).word, "refused_us");
    thread::sleep(Duration::from_millis(2500));
    assert_eq!(site.problem().unwrap().phone_unknown_root, None);
}

#[test]
fn a_proof_is_shown_to_whoever_asks_for_it_and_for_an_hour() {
    let site = Site::new("web");
    let behind = Behind::new(&site);
    let mut front = Running::start(&site);
    let proof = made::proof(NAME);
    site.put("proof.pem", &proof.file());
    front.wait_for("proof.pem is shown to whoever asks for a proof");

    // An authority names the protocol of proofs and no other. Either name of the site can be
    // proved.
    let mut authority = Client::of(&site);
    authority.protocols = vec![PROOF];
    authority.believes_anything = true;
    for name in [NAME, PHONES_NAME] {
        authority.name = name;
        let mut tried = authority.connect(front.at);
        assert_eq!(tried.shown(), Some(proof.der[0].clone()));
        assert_eq!(tried.tls.conn.alpn_protocol(), Some(PROOF));
        // Nothing is behind a proof.
        assert_eq!(tried.rest(), (Vec::new(), true));
        assert_eq!(line(&front.end_of(tried.local)), ("1.3", "closed"));
    }
    authority.name = "other.example";
    let tried = authority.try_connect(front.at);
    assert_eq!(tried.error(), Some(&refused()));
    assert_eq!(tried.shown(), None);
    assert_eq!(line(&front.end_of(tried.local)), ("-", "wrong_name"));
    assert!(behind.gets_nothing(Duration::from_millis(200)));

    // A browser gets the site as before.
    let mut browser = Client::of(&site).connect(front.at);
    assert_ne!(browser.shown(), Some(proof.der[0].clone()));
    assert_eq!(browser.tls.conn.alpn_protocol(), Some(PAGES));
    browser.send(ASKED);
    assert_eq!(behind.next().receive(ASKED.len()), ASKED);

    // An hour later the proof is not shown any more, although its file is still there.
    let old = SystemTime::now() - Duration::from_secs(3601);
    let file = File::options().write(true).open(site.file("proof.pem"));
    file.unwrap().set_modified(old).unwrap();
    front.wait_for("a proof is not shown any more");
    authority.name = NAME;
    let tried = authority.try_connect(front.at);
    let told = rustls::Error::AlertReceived(AlertDescription::NoApplicationProtocol);
    assert_eq!(tried.error(), Some(&told));
    assert_eq!(line(&front.end_of(tried.local)), ("-", "nothing_in_common"));
}

#[test]
fn the_log_has_only_so_many_lines_about_strangers_and_counts_the_others() {
    many_files();
    let site = Site::new("phones");
    let front = Running::start(&site);
    let all: u16 = 200;
    let crowd: Vec<TcpStream> = (0..all)
        .map(|number| {
            let mut stranger = tcp(address(1 + number / 50), front.at, None);
            stranger.write_all(b"no TLS at all\n").unwrap();
            stranger
        })
        .collect();
    until("the front has closed all of them", || {
        crowd.iter().all(is_closed).then_some(())
    });
    // A front that has just started is in its first minute. What was left out in a minute is
    // said when that minute is over, or when the front ends before it.
    assert!(left_out(&front.said()).is_empty());
    let (well, said) = front.stop();
    assert!(well, "{said}");

    let lines = all_ended(&said);
    for ended in &lines {
        // One that came while all places were taken may have pushed another one out.
        assert!(
            ["not_tls", "pushed_out"].contains(&ended.word.as_str()),
            "{ended:?}"
        );
        assert_eq!(ended.tls, "-");
    }
    let most = usize::try_from(LOG_LINES).unwrap();
    assert_eq!(lines.len(), most, "{said}");
    assert_eq!(left_out(&said), [usize::from(all) - most], "{said}");
    // The count says how they ended, so that a crowd of one kind does not hide another.
    let counted = said.lines().find(|line| line.contains(" left out "));
    assert!(counted.unwrap().contains(" not_tls"), "{said}");
    // What the front says about itself is no part of that count.
    assert!(said.contains(" ready as phones on "), "{said}");
    assert!(said.contains(" ends, and so do the connections"), "{said}");
    // And never what a client sent.
    assert!(!said.contains("no TLS"), "{said}");
}

/// The thread that looks at the certificates is made to wait, as a disk that does not answer
/// makes it wait: where it writes its file under another name, there is a pipe that nobody
/// reads. The front goes on with what it shows, and says what is so.
#[test]
fn a_disk_that_does_not_answer_ends_nothing_and_the_front_says_so() {
    let site = Site::new("phones");
    let behind = Behind::new(&site);
    let mut front = Running::start(&site);
    let said = front.said();
    assert!(said.contains(" reads its certificates, and"), "{said}");
    // The tests put its folders and its port elsewhere, and it says that this is so.
    assert!(said.contains(" runs with a setting that is only for tests"));
    site.problem_is("the end of the certificate", |problem| {
        problem.ends.is_some()
    });
    let mut old = Client::of(&site).connect(front.at);
    old.send(ASKED);
    let mut engine = behind.next();
    assert_eq!(engine.receive(ASKED.len()), ASKED);

    let pipe = site.problem_file("problem.new");
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    // Something new to write: a certificate that ends at another time.
    let now = now();
    let other = site.authority.issue(PHONES_NAME, now - 3600, now + 7200);
    site.put("current.pem", &other.file());

    // Twice as long as a thread that ends the front may stand still. The connection that was
    // there still passes bytes on both ways, and a new one is served.
    thread::sleep(Duration::from_secs(10));
    old.send(ASKED);
    assert_eq!(engine.receive(ASKED.len()), ASKED);
    engine.send(ANSWERED);
    assert_eq!(old.receive(ANSWERED.len()), ANSWERED);
    let mut late = Client::of(&site).connect(front.at);
    late.send(ASKED);
    let mut second = behind.next();
    assert_eq!(second.receive(ASKED.len()), ASKED);
    // The log has said once that the thread stands still.
    let stands = " stands still, as it does at a disk";
    let goes_on = " certificates goes on";
    let said = front.said();
    assert_eq!(said.matches(stands).count(), 1, "{said}");
    assert!(!said.contains(goes_on), "{said}");

    // Somebody reads the pipe at last. The thread goes on, and the log says that once as well.
    let reader = thread::spawn(move || {
        let mut written = String::new();
        let mut pipe = File::open(pipe).unwrap();
        pipe.read_to_string(&mut written).unwrap();
        written
    });
    front.wait_for(goes_on);
    let written = reader.join().unwrap();
    assert!(written.contains("ends 1 "), "{written}");
    thread::sleep(Duration::from_secs(2));
    assert!(front.all_ended().is_empty(), "{:?}", front.all_ended());
    let (well, said) = front.stop();
    assert!(well, "{said}");
    assert_eq!(said.matches(stands).count(), 1, "{said}");
    assert_eq!(said.matches(goes_on).count(), 1, "{said}");
    assert!(!said.contains("ends by force"), "{said}");
}

#[test]
fn a_connection_on_which_nothing_passes_is_closed() {
    let site = Site::new("web");
    let kept = Behind::new(&site).takes_all();
    let front = Running::start(&site);
    let silence = WEB.silence;
    let client = Client::of(&site);
    let mut quiet = client.connect(front.at);
    let mut busy = client.connect(front.at);
    // And one that never says what it wants. It has as long, and the server never sees it.
    let mut mute = client.connect(front.at);
    quiet.send(ASKED);
    busy.send(ASKED);
    // Half-way, one of them says something.
    thread::sleep(silence / 2);
    busy.send(ASKED);
    thread::sleep(silence / 2 - Duration::from_secs(3));
    assert!(front.all_ended().is_empty());
    let ended = front.end_of(quiet.local);
    assert_eq!(line(&ended), ("1.3", "silent"));
    let lasted = Duration::from_secs_f64(ended.lasted);
    assert!(
        lasted >= silence && lasted < silence + Duration::from_secs(3),
        "{ended:?}"
    );
    let ended = front.end_of(mute.local);
    assert_eq!(line(&ended), ("1.3", "silent"));
    let lasted = Duration::from_secs_f64(ended.lasted);
    assert!(
        lasted >= silence && lasted < silence + Duration::from_secs(3),
        "{ended:?}"
    );
    thread::sleep(Duration::from_secs(1));
    assert_eq!(front.all_ended().len(), 2);
    assert_eq!(quiet.rest().0, b"");
    assert_eq!(mute.rest().0, b"");
    assert_eq!(kept.count(), 2);
}

/// An app comes to the port for pages and asks to be a phone. The engine hears who it says it
/// is, and after the engine's yes the app is passed on to it as a desk phone is. The server has
/// nothing to do with that, and need not be there.
#[test]
fn an_app_on_the_port_for_pages_is_a_phone_of_the_engine() {
    let site = Site::new("web");
    let engine = Behind::for_apps(&site);
    let front = Running::start(&site);
    let mut app = Client::of(&site).connect(front.at);
    app.send(AS_AN_APP.as_bytes());
    let asks = engine.next_asks();
    let (client, tls) = (app.local, Tls::V1_3);
    assert_eq!(asks.first, Preface { client, tls });
    let key = "6f0c6d1e".into();
    assert!(asks.who == Who::App { key });
    let mut passed = asks.hears(Answer::ComeIn);
    assert_eq!(app.receive(COME_IN.len()), COME_IN.as_bytes());
    // From here on there are frames, which are nothing to the front.
    app.send(ASKED);
    assert_eq!(passed.receive(ASKED.len()), ASKED);
    passed.send(ANSWERED);
    assert_eq!(app.receive(ANSWERED.len()), ANSWERED);
    assert!(front.all_ended().is_empty());

    // The server comes only now, and a page beside the app is for it as ever.
    let behind = Behind::new(&site);
    let mut browser = Client::of(&site).connect(front.at);
    browser.send(ASKED);
    let mut server = behind.next();
    assert_eq!(server.first.client, browser.local);
    assert_eq!(server.receive(ASKED.len()), ASKED);
    assert!(engine.gets_nothing(Duration::from_millis(200)));

    // The app ends. The engine gets the end, and can send nothing more.
    app.end();
    assert_eq!(passed.rest(), b"");
    assert!(passed.takes_nothing());
    assert_eq!(line(&front.end_of(app.local)), ("1.3", "closed"));
    // Neither the key nor anything that passed is in the log.
    let (well, said) = front.stop();
    assert!(well, "{said}");
    let secrets = ["6f0c6d1e", "Bearer", "ASKED", "ANSWERED", "GET /ws"];
    assert!(!secrets.iter().any(|it| said.contains(it)), "{said}");
}

/// Whoever may not be a phone hears why, in the words of HTTP, and the log says that it was
/// turned away. An engine that cannot be asked has another word, because that one is for
/// whoever maintains the system.
#[test]
fn whoever_may_not_be_a_phone_hears_why() {
    let site = Site::new("web");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    let client = Client::of(&site);
    let heard = |app: &mut Tried| {
        let (said, as_tls_ends) = app.rest();
        assert!(as_tls_ends);
        String::from_utf8(said).unwrap()
    };

    // The engine is not there yet. The app is told to come again, after a moment.
    let mut early = client.connect(front.at);
    early.send(AS_AN_APP.as_bytes());
    let said = heard(&mut early);
    let come_again = "HTTP/1.1 503 Service Unavailable\r\nRetry-After: 5\r\n";
    assert!(said.starts_with(come_again), "{said}");
    let ended = front.end_of(early.local);
    assert_eq!(line(&ended), ("1.3", "engine_away"));
    assert!((4.5..7.0).contains(&ended.lasted), "{ended:?}");

    let engine = Behind::for_apps(&site);
    let answers = [
        (Answer::Unknown, "401 Unauthorized", "turned_away"),
        (Answer::Forbidden, "403 Forbidden", "turned_away"),
        (Answer::TooMany, "429 Too Many Requests", "turned_away"),
        (Answer::NotNow, "503 Service Unavailable", "engine_away"),
    ];
    for (answer, hears, word) in answers {
        let mut app = client.connect(front.at);
        app.send(AS_AN_APP.as_bytes());
        let mut refused = engine.next_asks().hears(answer);
        let said = heard(&mut app);
        assert!(said.starts_with(&format!("HTTP/1.1 {hears}\r\n")), "{said}");
        assert!(said.ends_with("Connection: close\r\n\r\n"), "{said}");
        // Nothing is left of it at the engine.
        assert_eq!(refused.rest(), b"");
        let ended = front.end_of(app.local);
        assert_eq!(line(&ended), ("1.3", word));
        assert!(ended.lasted < 2.0, "{ended:?}");
    }

    // What is no request of an app or a page is answered by the front, and the engine never
    // hears of it: something behind the request, and a request that shows no key.
    let no_key = AS_AN_APP.replace("Authorization: Bearer 6f0c6d1e\r\n", "");
    assert_ne!(no_key, AS_AN_APP);
    let not_ours = [
        (format!("{AS_AN_APP}more"), "400 Bad Request"),
        (no_key, "401 Unauthorized"),
    ];
    for (asked, hears) in not_ours {
        let mut app = client.connect(front.at);
        app.send(asked.as_bytes());
        let said = heard(&mut app);
        assert!(said.starts_with(&format!("HTTP/1.1 {hears}\r\n")), "{said}");
        assert_eq!(line(&front.end_of(app.local)), ("1.3", "turned_away"));
    }
    assert!(engine.gets_nothing(Duration::from_millis(200)));

    // A request whose end does not come in time gets no answer at all.
    let mut slow = client.connect(front.at);
    let (most, _) = AS_AN_APP.split_at(AS_AN_APP.len() - 2);
    slow.send(most.as_bytes());
    assert_eq!(slow.rest(), (Vec::new(), false));
    let ended = front.end_of(slow.local);
    assert_eq!(line(&ended), ("1.3", "too_slow"));
    assert!((4.5..7.0).contains(&ended.lasted), "{ended:?}");
    assert!(engine.gets_nothing(Duration::from_millis(200)));
    // And the server has seen none of them.
    assert!(behind.gets_nothing(Duration::from_millis(200)));
}

#[test]
fn it_ends_when_it_is_asked_to() {
    let site = Site::new("phones");
    let behind = Behind::new(&site);
    let front = Running::start(&site);
    let at = front.at;
    let mut phone = Client::of(&site).connect(at);
    phone.send(ASKED);
    let mut engine = behind.next();
    assert_eq!(engine.receive(ASKED.len()), ASKED);
    let asked = Instant::now();
    let (well, said) = front.stop();
    assert!(well, "{said}");
    assert!(
        asked.elapsed() < Duration::from_secs(1),
        "{:?}",
        asked.elapsed()
    );
    assert!(
        said.contains("ends, and so do the connections that were open: 1"),
        "{said}"
    );
    // The port is shut, and both sides see that it is over.
    assert!(TcpStream::connect(at).is_err());
    assert_eq!(phone.rest(), (Vec::new(), false));
    let mut rest = Vec::new();
    let _ = engine.stream.read_to_end(&mut rest);
    assert_eq!(rest, b"");
}

/// What Docker asks a front in its container, and what it goes by when a new version takes the
/// place of an old one.
#[test]
fn it_is_well_when_it_has_run_for_a_while_and_finishes_a_handshake() {
    let now = now();
    // A front whose only certificate has expired shows that one, and is well: going back to
    // an older version has to work with it.
    let phones = Site::empty("phones");
    phones.put("roots.pem", &phones.authority.root());
    let old = phones.authority.issue(PHONES_NAME, now - 7200, now - 3600);
    phones.put("current.pem", &old.file());
    // One with nobody behind it is well too, because that is not its business.
    let pages = Site::new("web");
    // And one that has nothing to show is not.
    let bare = Site::empty("phones");
    let sites = [&phones, &pages, &bare];

    let behind = Behind::new(&phones);
    let before = Instant::now();
    let fronts = sites.map(Running::start);
    let started = Instant::now();
    let answers = || -> Vec<(bool, String)> {
        let both = sites.iter().zip(&fronts);
        both.map(|(site, front)| site.asked(front.at)).collect()
    };
    // The question comes from the first address of the machine, and so does this client.
    let mut own = Client::of(&phones);
    own.from = Ipv4Addr::LOCALHOST;
    own.believes_anything = true;

    // A front that has just started is not well yet, whatever it shows. So one that fails
    // soon after each start never is.
    loop {
        let early = own.try_connect(fronts[0].at);
        let answers = answers();
        if before.elapsed() >= SETTLED {
            // These came too late to say anything about the time before.
            break;
        }
        assert!(early.failed.is_some());
        for (well, said) in answers {
            assert!(!well, "{said}");
            assert!(said.contains("rusterisk-front: not well: "), "{said}");
        }
        thread::sleep(Duration::from_millis(500));
    }

    thread::sleep(SETTLED.saturating_sub(started.elapsed()));
    let answers = answers();
    let wells: Vec<bool> = answers.iter().map(|(well, _)| *well).collect();
    assert_eq!(wells, [true, true, false], "{answers:?}");
    assert_eq!(answers[0].1, "");
    assert!(
        answers[2].1.contains("rusterisk-front: not well: "),
        "{answers:?}"
    );

    // Whoever comes from that address gets as far as the question does: its handshake ends,
    // and then the front ends the connection. Nothing of it gets behind the front.
    let mut asking = own.connect(fronts[0].at);
    assert_eq!(asking.rest(), (Vec::new(), true));
    assert!(behind.gets_nothing(Duration::from_millis(300)));
    // Far more comes from that address than Docker asks. Each gets as far as the question
    // does, and the front says once that these cannot all be the question.
    for _ in 0..=2 * OWN_QUESTIONS {
        let mut asking = own.connect(fronts[0].at);
        assert_eq!(asking.rest(), (Vec::new(), true));
    }
    let too_many = " connections come from 127.0.0.1 far more often than anybody asks";
    until("the front says that this is not the question", || {
        fronts[0].said().contains(too_many).then_some(())
    });
    // And none of all that has a line in the log.
    for front in &fronts {
        assert!(front.all_ended().is_empty(), "{}", front.said());
    }

    // Everybody else is passed on as ever, and has a line.
    let mut client = Client::of(&phones);
    client.believes_anything = true;
    let mut phone = client.connect(fronts[0].at);
    phone.send(ASKED);
    let mut engine = behind.next();
    assert_eq!(engine.first.client, phone.local);
    assert_eq!(engine.receive(ASKED.len()), ASKED);
    phone.end();
    assert_eq!(engine.rest(), b"");
    drop(engine);
    assert_eq!(line(&fronts[0].end_of(phone.local)), ("1.3", "closed"));
    for (number, front) in fronts.into_iter().enumerate() {
        let (well, said) = front.stop();
        assert!(well, "{said}");
        assert!(
            said.contains("ends, and so do the connections that were open: 0"),
            "{said}"
        );
        if number == 0 {
            assert_eq!(said.matches(too_many).count(), 1, "{said}");
        }
    }
}

#[test]
fn it_knows_one_word_after_its_name_and_no_other() {
    let site = Site::new("phones");
    for words in [&["run"][..], &["healthcheck", "now"], &["--help"]] {
        let (well, said) = ended_by_itself(site.command().args(words));
        assert!(!well, "{said}");
        assert!(
            said.contains("rusterisk-front: it knows no word after its name but healthcheck"),
            "{said}"
        );
        assert!(!said.contains("ready as"), "{said}");
    }
}

#[test]
fn it_says_why_it_cannot_start() {
    let site = Site::new("phones");
    let cannot = |change: &dyn Fn(&mut Command)| {
        let mut command = site.command();
        change(&mut command);
        let (well, said) = ended_by_itself(&mut command);
        assert!(!well, "{said}");
        assert!(said.contains("rusterisk-front: cannot start: "), "{said}");
        assert!(!said.contains("ready as"), "{said}");
        said
    };
    let said = cannot(&|command| {
        command.env_remove("RUSTERISK_FRONT");
    });
    assert!(said.contains("RUSTERISK_FRONT: is not set"), "{said}");
    let said = cannot(&|command| {
        command.env("RUSTERISK_FRONT", "both");
    });
    assert!(
        said.contains("RUSTERISK_FRONT: has to be phones or web"),
        "{said}"
    );
    let said = cannot(&|command| {
        command.env_remove("RUSTERISK_PHONES_NAME");
    });
    assert!(said.contains("RUSTERISK_PHONES_NAME: is not set"), "{said}");
    let said = cannot(&|command| {
        command
            .env("RUSTERISK_FRONT", "web")
            .env_remove("RUSTERISK_NAME");
    });
    assert!(said.contains("RUSTERISK_NAME: is not set"), "{said}");
    let said = cannot(&|command| {
        command.env("RUSTERISK_PHONES_NAME", "192.0.2.1");
    });
    assert!(
        said.contains("RUSTERISK_PHONES_NAME: has to be a name"),
        "{said}"
    );

    // Its port belongs to another program.
    let front = Running::start(&site);
    let said = cannot(&|command| {
        command.env("RUSTERISK_TEST_LISTEN", front.at.to_string());
    });
    assert!(said.contains("cannot be opened"), "{said}");
}
