use std::{fs, sync::Mutex, time::Instant};

use tempfile::TempDir;

use super::*;

const NAME: &str = "sip.example.com";
const FIRST: [u8; 4] = [203, 0, 113, 10];
const SECOND: [u8; 4] = [203, 0, 113, 11];
const NOTHING_OF_OURS: Own<'static> = Own {
    addresses: &[],
    networks: &[],
};

/// What a name server says to a question.
enum Reply {
    Addresses(Vec<[u8; 4]>),
    /// Priority, port and name.
    Services(Vec<(u16, u16, &'static str)>),
    /// Nothing but this code.
    Code(u8),
    Silence,
}

/// A name server in this test. It keeps what it was asked.
struct Server {
    address: SocketAddr,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Server {
    async fn new(says: fn(&str) -> Reply) -> Self {
        let socket = here().await;
        let address = socket.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = asked.clone();
        tokio::spawn(async move {
            loop {
                let (question, from) = receive(&socket).await;
                let words = words(&question);
                let reply = says(&words);
                kept.lock().unwrap().push(words);
                if let Some(packet) = packet(&question, &reply) {
                    socket.send_to(&packet, from).await.unwrap();
                }
            }
        });
        Self { address, asked }
    }

    /// In the order of the alphabet, because some are asked side by side.
    fn asked(&self) -> Vec<String> {
        let mut asked = self.asked.lock().unwrap().clone();
        asked.sort();
        asked
    }
}

async fn here() -> UdpSocket {
    UdpSocket::bind("127.0.0.1:0").await.unwrap()
}

/// What a name server has got, without the record at the end that says how much room there is
/// for the answer, and whether it had one.
async fn receive(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let (question, from, _) = receive_whole(socket).await;
    (question, from)
}

async fn receive_whole(socket: &UdpSocket) -> (Vec<u8>, SocketAddr, bool) {
    let mut packet = [0; 512];
    let (length, from) = socket.recv_from(&mut packet).await.unwrap();
    let mut question = packet[..length].to_vec();
    let room = [0, 0, 41, 4, 208, 0, 0, 0, 0, 0, 0];
    let has_room = question[11] == 1 && question.ends_with(&room);
    if has_room {
        question.truncate(length - room.len());
        question[11] = 0;
    }
    (question, from, has_room)
}

/// The question in words, such as `SRV _sip._udp.example.com`.
fn words(question: &[u8]) -> String {
    let (name, kind) = question[12..].split_at(question.len() - 12 - 4);
    let kind = match kind {
        [0, 1, 0, 1] => "A",
        [0, 33, 0, 1] => "SRV",
        other => panic!("{other:?}"),
    };
    let (mut parts, mut rest) = (Vec::new(), name);
    while let [length, more @ ..] = rest
        && *length > 0
    {
        let (part, more) = more.split_at((*length).into());
        parts.push(str::from_utf8(part).unwrap());
        rest = more;
    }
    format!("{kind} {}", parts.join("."))
}

fn packet(question: &[u8], reply: &Reply) -> Option<Vec<u8>> {
    let record = |kind: u8, data: &[u8]| {
        let length = u8::try_from(data.len()).unwrap();
        [&[0xc0, 12, 0, kind, 0, 1, 0, 0, 0, 60, 0, length], data].concat()
    };
    let (code, records): (u8, Vec<Vec<u8>>) = match reply {
        Reply::Addresses(all) => (0, all.iter().map(|it| record(1, it)).collect()),
        Reply::Services(all) => {
            let service = |(priority, port, name): &(u16, u16, &str)| {
                let mut data = [*priority, 0, *port].map(u16::to_be_bytes).concat();
                for part in name.split('.') {
                    data.push(part.len().try_into().unwrap());
                    data.extend(part.bytes());
                }
                data.push(0);
                record(33, &data)
            };
            (0, all.iter().map(service).collect())
        }
        Reply::Code(code) => (*code, Vec::new()),
        Reply::Silence => return None,
    };
    let mut packet = question.to_vec();
    packet[2..4].copy_from_slice(&[0x81, 0x80 | code]);
    packet[7] = records.len().try_into().unwrap();
    packet.extend(records.concat());
    Some(packet)
}

/// Asks these servers, each of which gets a part of this time.
fn asking(servers: &[SocketAddr], patience: Duration) -> Asking {
    Asking {
        servers: servers.into(),
        patience,
    }
}

/// A machine that asks this one.
fn machine(folder: &TempDir, server: SocketAddr) -> NameServers {
    let file = folder.path().join("resolv.conf");
    fs::write(&file, format!("nameserver {}\n", server.ip())).unwrap();
    NameServers {
        file,
        port: server.port(),
        patience: PATIENCE,
    }
}

/// Everything from the file to the addresses, with a server that says this.
async fn look_up(
    name: &str,
    port: Option<u16>,
    says: fn(&str) -> Reply,
) -> (Result<Vec<String>, NotFound>, Vec<String>) {
    let (folder, server) = (TempDir::new().unwrap(), Server::new(says).await);
    let machine = machine(&folder, server.address);
    let found = machine.look_up(name, port, NOTHING_OF_OURS).await;
    let written = |all: Vec<SocketAddr>| all.iter().map(SocketAddr::to_string).collect();
    (found.map(written), server.asked())
}

#[tokio::test]
async fn with_a_port_one_question_is_enough() {
    let says = |_: &str| Reply::Addresses(vec![SECOND, FIRST]);
    let (found, asked) = look_up("SIP.example.com.", Some(5080), says).await;
    assert_eq!(found.unwrap(), ["203.0.113.11:5080", "203.0.113.10:5080"]);
    assert_eq!(asked, ["A sip.example.com"]);
}

#[tokio::test]
async fn a_name_says_who_takes_its_calls() {
    let (found, asked) = look_up(NAME, None, |question| match question {
        "SRV _sip._udp.sip.example.com" => Reply::Services(vec![
            (20, 5060, "b.example.net"),
            (10, 5070, "a.example.net"),
            (30, 5060, "c.example.net"),
            (40, 5060, "b.example.net"),
        ]),
        "A a.example.net" => Reply::Addresses(vec![SECOND]),
        "A b.example.net" => Reply::Addresses(vec![FIRST, SECOND]),
        // One that does not work takes nothing from the others.
        "A c.example.net" => Reply::Code(2),
        other => panic!("{other}"),
    })
    .await;
    // The best first, and each of them once.
    let expected = [
        "203.0.113.11:5070",
        "203.0.113.10:5060",
        "203.0.113.11:5060",
    ];
    assert_eq!(found.unwrap(), expected);
    assert_eq!(
        asked,
        [
            "A a.example.net",
            "A b.example.net",
            "A b.example.net",
            "A c.example.net",
            "A c.example.net",
            "SRV _sip._udp.sip.example.com",
        ]
    );
}

#[tokio::test]
async fn a_name_that_does_not_say_it_takes_them_itself() {
    let no_such_name = |question: &str| match question {
        "A sip.example.com" => Reply::Addresses(vec![FIRST]),
        _ => Reply::Code(3),
    };
    let empty = |question: &str| match question {
        "A sip.example.com" => Reply::Addresses(vec![FIRST]),
        _ => Reply::Code(0),
    };
    for says in [no_such_name, empty] {
        let (found, asked) = look_up(NAME, None, says).await;
        assert_eq!(found.unwrap(), ["203.0.113.10:5060"]);
        assert_eq!(
            asked,
            ["A sip.example.com", "SRV _sip._udp.sip.example.com"]
        );
    }
}

/// Or whoever can disturb a name server decides which of its addresses are asked.
#[tokio::test]
async fn a_name_server_that_fails_says_nothing_about_the_name() {
    let (found, asked) = look_up(NAME, None, |question| match question {
        "A sip.example.com" => Reply::Addresses(vec![FIRST]),
        _ => Reply::Code(2),
    })
    .await;
    assert!(matches!(found, Err(NotFound::Said(NoAnswer::Refused(2)))));
    // It was asked a second time, and nobody has asked for an address.
    assert_eq!(asked, ["SRV _sip._udp.sip.example.com"; 2]);
}

#[tokio::test]
async fn a_name_can_lead_nowhere() {
    let nobody = |_: &str| Reply::Services(vec![(1, 5060, "x.invalid"), (1, 0, "a.example")]);
    let (found, asked) = look_up(NAME, None, nobody).await;
    assert!(matches!(found, Err(NotFound::NoService)), "{found:?}");
    assert_eq!(asked, ["SRV _sip._udp.sip.example.com"]);

    let (found, _) = look_up(NAME, Some(5060), |_| Reply::Code(3)).await;
    assert!(matches!(found, Err(NotFound::NoAddress)), "{found:?}");
}

#[tokio::test]
async fn nobody_is_asked_for_what_is_no_name() {
    for name in [
        "x.invalid",
        "x.invalid.",
        "x.INVALID",
        "x.Invalid.",
        "sip.example.invalid",
        "localhost",
        "sip",
        "203.0.113.10",
        "",
    ] {
        for port in [None, Some(5060)] {
            let (found, asked) = look_up(name, port, |_| Reply::Addresses(vec![FIRST])).await;
            assert!(matches!(found, Err(NotFound::NoName)), "{name}: {found:?}");
            assert!(asked.is_empty(), "{name}: {asked:?}");
        }
    }
}

#[tokio::test]
async fn no_name_leads_to_an_address_that_no_provider_can_have() {
    let all = |_: &str| {
        Reply::Addresses(vec![
            [127, 0, 0, 1],
            [169, 254, 169, 254],
            [192, 168, 1, 2],
            [100, 64, 0, 1],
            [0, 0, 0, 0],
            [198, 51, 100, 7],
            [198, 51, 100, 20],
            FIRST,
        ])
    };
    let own = Own {
        addresses: &["198.51.100.7".parse().unwrap()],
        networks: &["198.51.100.16/28".parse().unwrap()],
    };
    let (folder, server) = (TempDir::new().unwrap(), Server::new(all).await);
    let found = machine(&folder, server.address);
    let found = found.look_up(NAME, Some(5060), own).await.unwrap();
    assert_eq!(found, [SocketAddr::from((FIRST, 5060))]);

    let (found, _) = look_up(NAME, Some(5060), |_| Reply::Addresses(vec![[127, 0, 0, 1]])).await;
    assert!(matches!(found, Err(NotFound::NotAllowed)), "{found:?}");
}

#[tokio::test]
async fn at_most_eight_addresses_count() {
    let (found, _) = look_up(NAME, None, |question| match question {
        "A a.example.net" => Reply::Addresses((1..=8).map(|n| [203, 0, 113, n]).collect()),
        "A b.example.net" => Reply::Addresses(vec![[203, 0, 113, 99]]),
        _ => Reply::Services(vec![(1, 5060, "a.example.net"), (2, 5060, "b.example.net")]),
    })
    .await;
    let expected: Vec<_> = (1..=8).map(|n| format!("203.0.113.{n}:5060")).collect();
    assert_eq!(found.unwrap(), expected);
}

#[tokio::test]
async fn the_next_one_is_asked_if_a_name_server_is_no_help() {
    let name = WholeName::parse(NAME).unwrap();
    let good = Server::new(|_| Reply::Addresses(vec![FIRST])).await;
    let silent = Server::new(|_| Reply::Silence).await;
    let failing = Server::new(|_| Reply::Code(2)).await;
    // Nobody is there any more.
    let gone = here().await.local_addr().unwrap();
    for (first, asked) in [(silent.address, 1), (failing.address, 2), (gone, 3)] {
        let asking = asking(&[first, good.address], Duration::from_secs(4));
        let found = asking.addresses(&name, 5060).await.unwrap();
        assert_eq!(found, [SocketAddr::from((FIRST, 5060))]);
        assert_eq!(good.asked().len(), asked);
    }
    assert_eq!((silent.asked().len(), failing.asked().len()), (1, 1));
}

#[tokio::test]
async fn silence_comes_to_an_end() {
    let name = WholeName::parse(NAME).unwrap();
    let silent = Server::new(|question| match question {
        "SRV _sip._udp.sip.example.com" => Reply::Services(vec![(1, 5060, "a.example.net"); MOST]),
        _ => Reply::Silence,
    })
    .await;
    let begin = Instant::now();
    let patience = Duration::from_millis(600);
    let found = asking(&[silent.address], patience).anywhere(&name).await;
    assert!(matches!(found, Err(NotFound::Silent)), "{found:?}");
    // The eight are asked side by side. One after the other, it would be eight times as long.
    let took = begin.elapsed();
    assert!((patience..4 * patience).contains(&took), "{took:?}");
    assert_eq!(silent.asked().len(), 1 + MOST * ROUNDS as usize);
}

/// Somebody who does not see the question sends many answers and hopes that one fits.
#[tokio::test]
async fn whoever_guesses_gets_no_second_chance_on_the_same_socket() {
    for (wrong, tries) in [(0, 1), (WRONG_PACKETS - 1, 1), (WRONG_PACKETS, 2)] {
        let socket = here().await;
        let address = socket.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut asked = Vec::new();
            loop {
                let (question, from) = receive(&socket).await;
                let good = packet(&question, &Reply::Addresses(vec![FIRST])).unwrap();
                let mut bad = packet(&question, &Reply::Addresses(vec![SECOND])).unwrap();
                bad[0] ^= 1;
                // Only the first try is disturbed.
                for _ in 0..if asked.is_empty() { wrong } else { 0 } {
                    socket.send_to(&bad, from).await.unwrap();
                }
                socket.send_to(&good, from).await.unwrap();
                asked.push((from, [question[0], question[1]]));
                if asked.len() == tries {
                    return asked;
                }
            }
        });
        let name = WholeName::parse(NAME).unwrap();
        let found = asking(&[address], PATIENCE).addresses(&name, 5060).await;
        assert_eq!(found.unwrap(), [SocketAddr::from((FIRST, 5060))], "{wrong}");
        let mut asked = server.await.unwrap();
        // Another port or another number each time, and mostly both.
        asked.dedup();
        assert_eq!(asked.len(), tries);
    }
}

/// An old name server says that it cannot read a question that tells how much room there is.
/// Then it is asked without that, with another number.
#[tokio::test]
async fn a_name_server_that_knows_no_room_is_asked_plainly() {
    let socket = here().await;
    let address = socket.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (question, from, has_room) = receive_whole(&socket).await;
        assert!(has_room);
        let cannot = packet(&question, &Reply::Code(1)).unwrap();
        socket.send_to(&cannot, from).await.unwrap();
        let (plain, from, has_room) = receive_whole(&socket).await;
        assert!(!has_room);
        assert_eq!(words(&plain), words(&question));
        let good = packet(&plain, &Reply::Addresses(vec![FIRST])).unwrap();
        socket.send_to(&good, from).await.unwrap();
        [question[..2].to_vec(), plain[..2].to_vec()]
    });
    let name = WholeName::parse(NAME).unwrap();
    let found = asking(&[address], PATIENCE).addresses(&name, 5060).await;
    assert_eq!(found.unwrap(), [SocketAddr::from((FIRST, 5060))]);
    let [first, second] = server.await.unwrap();
    assert_ne!(first, second);
}

/// Patience for one name server that gets a second for each of its two turns: one to say nothing
/// in, and one in which a busy machine still gets its answer.
const TWO_TURNS: Duration = Duration::from_secs(2);

/// A name server, or something in front of it, that drops what it cannot read says nothing at
/// all. The second time it is asked without the word for room.
#[tokio::test]
async fn a_name_server_that_says_nothing_is_asked_plainly_the_second_time() {
    let socket = here().await;
    let address = socket.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (question, _, has_room) = receive_whole(&socket).await;
        assert!(has_room);
        let (plain, from, has_room) = receive_whole(&socket).await;
        assert!(!has_room);
        assert_eq!(words(&plain), words(&question));
        let good = packet(&plain, &Reply::Addresses(vec![FIRST])).unwrap();
        socket.send_to(&good, from).await.unwrap();
    });
    let name = WholeName::parse(NAME).unwrap();
    let found = asking(&[address], TWO_TURNS).addresses(&name, 5060).await;
    assert_eq!(found.unwrap(), [SocketAddr::from((FIRST, 5060))]);
    server.await.unwrap();
}

/// One that was only late has a long answer as well, and a plain question has no room for it.
#[tokio::test]
async fn a_long_answer_to_a_plain_question_is_asked_for_with_room() {
    let socket = here().await;
    let address = socket.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (_, _, has_room) = receive_whole(&socket).await;
        assert!(has_room);
        let (plain, from, has_room) = receive_whole(&socket).await;
        assert!(!has_room);
        let mut cut_off = packet(&plain, &Reply::Addresses(Vec::new())).unwrap();
        cut_off[2] |= 0b10;
        socket.send_to(&cut_off, from).await.unwrap();
        let (question, from, has_room) = receive_whole(&socket).await;
        assert!(has_room);
        let good = packet(&question, &Reply::Addresses(vec![FIRST])).unwrap();
        socket.send_to(&good, from).await.unwrap();
    });
    let name = WholeName::parse(NAME).unwrap();
    let found = asking(&[address], TWO_TURNS).addresses(&name, 5060).await;
    assert_eq!(found.unwrap(), [SocketAddr::from((FIRST, 5060))]);
    server.await.unwrap();
}

/// One that has said something reads questions with room, whatever it said.
#[tokio::test]
async fn a_name_server_that_has_failed_is_asked_with_room_again() {
    let socket = here().await;
    let address = socket.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (question, from, has_room) = receive_whole(&socket).await;
        assert!(has_room);
        let fails = packet(&question, &Reply::Code(2)).unwrap();
        socket.send_to(&fails, from).await.unwrap();
        let (question, from, has_room) = receive_whole(&socket).await;
        assert!(has_room);
        let good = packet(&question, &Reply::Addresses(vec![FIRST])).unwrap();
        socket.send_to(&good, from).await.unwrap();
    });
    let name = WholeName::parse(NAME).unwrap();
    let found = asking(&[address], TWO_TURNS).addresses(&name, 5060).await;
    assert_eq!(found.unwrap(), [SocketAddr::from((FIRST, 5060))]);
    server.await.unwrap();
}

#[tokio::test]
async fn only_the_one_who_was_asked_can_answer() {
    let (socket, stranger) = (here().await, here().await);
    let address = socket.local_addr().unwrap();
    tokio::spawn(async move {
        let (question, from) = receive(&socket).await;
        let forged = packet(&question, &Reply::Addresses(vec![SECOND])).unwrap();
        stranger.send_to(&forged, from).await.unwrap();
        let good = packet(&question, &Reply::Addresses(vec![FIRST])).unwrap();
        socket.send_to(&good, from).await.unwrap();
    });
    let name = WholeName::parse(NAME).unwrap();
    let found = asking(&[address], PATIENCE).addresses(&name, 5060).await;
    assert_eq!(found.unwrap(), [SocketAddr::from((FIRST, 5060))]);
}

#[test]
fn the_file_can_name_several() {
    let text = "# nameserver 192.0.2.1\n; nameserver 192.0.2.2\nsearch example.com\n\
                nameserver 192.0.2.3 # ours\n\tnameserver\t127.0.0.53\nnameserver\nnameserver x\n\
                nameservers 192.0.2.4\noptions edns0\nnameserver 2001:db8::1\nnameserver 192.0.2.5\n";
    let named: Vec<_> = named_in(text).map(|it| it.to_string()).collect();
    assert_eq!(
        named,
        ["192.0.2.3", "127.0.0.53", "2001:db8::1", "192.0.2.5"]
    );

    let folder = TempDir::new().unwrap();
    let servers = machine(&folder, "127.0.0.1:5353".parse().unwrap());
    fs::write(&servers.file, text).unwrap();
    let read: Vec<_> = servers
        .read()
        .unwrap()
        .iter()
        .map(SocketAddr::to_string)
        .collect();
    assert_eq!(
        read,
        ["192.0.2.3:5353", "127.0.0.53:5353", "[2001:db8::1]:5353"]
    );
}

/// Other programs try 127.0.0.1 then. A stranger could be there.
#[tokio::test]
async fn the_file_is_read_each_time_and_names_everybody_who_is_asked() {
    let (folder, server) = (
        TempDir::new().unwrap(),
        Server::new(|_| Reply::Addresses(vec![FIRST])).await,
    );
    let machine = machine(&folder, server.address);
    let good = fs::read_to_string(&machine.file).unwrap();
    for text in [None, Some(""), Some("search example.com\n")] {
        match text {
            None => fs::remove_file(&machine.file).unwrap(),
            Some(text) => fs::write(&machine.file, text).unwrap(),
        }
        let found = machine.look_up(NAME, None, NOTHING_OF_OURS).await;
        assert!(matches!(found, Err(NotFound::NoServer)), "{found:?}");
    }
    assert!(server.asked().is_empty());
    fs::write(&machine.file, good).unwrap();
    let found = machine.look_up(NAME, Some(5060), NOTHING_OF_OURS).await;
    assert_eq!(found.unwrap(), [SocketAddr::from((FIRST, 5060))]);
}

#[test]
fn this_machine_is_asked_at_the_usual_port() {
    let servers = NameServers::of_this_machine();
    assert_eq!(servers.file.to_str(), Some("/etc/resolv.conf"));
    assert_eq!((servers.port, servers.patience), (53, PATIENCE));
}
