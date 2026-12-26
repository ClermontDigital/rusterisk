//! The first words of a client on the port for pages, as far as they say where it goes.
//!
//! An app, and a page that wants to be a phone, ask for `/ws`, and they are for the engine. Of such
//! a request the front reads the head and nothing else. Who somebody says they are goes to the
//! engine in one line, the engine says whether they may come in, and only after its yes does the
//! client hear one. From then on the front passes bytes on, as it does for everybody.
//!
//! Every other client is for the server. Nothing is taken from it here: what it has sent lies in
//! `rustls` until the server takes it. A client whose first piece is too short to say what it
//! asks for is one of these, and the server knows no `/ws`.

use std::{io, path::Path, pin::Pin};

use aws_lc_rs::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
use preface::{
    Preface,
    app::{self, Answer, Visitor},
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    time::{Instant, timeout_at},
};
use webs::opening::{self, Opening, Refused};

use crate::{
    Front,
    connection::{Client, reach, size},
    limits,
    tls::{End, end_of},
};

/// Where a client goes after its first words.
pub enum Sorted {
    /// To the server. Nothing was taken from it.
    Page,
    /// To the engine, which has let it in. The client has heard yes.
    Phone(UnixStream),
    /// Nowhere. With it comes whether the client was told that this is the end.
    Over(End, bool),
}

/// What it is called when reading from a client fails before it has said anything.
fn failed(front: &Front, error: &io::Error) -> End {
    // It has gone without saying so, as many do.
    if error.kind() == io::ErrorKind::UnexpectedEof {
        return End::Closed;
    }
    let (end, refusal) = end_of(error);
    // A client may say only now that it does not take our certificate.
    if let Some(refusal) = refusal {
        front.refused(refusal);
    }
    end
}

/// The next piece that the client has sent, when it comes in time. It stays where it is.
async fn piece<'a>(
    front: &Front,
    client: &'a mut Client,
    until: Instant,
    late: End,
) -> Result<&'a [u8], End> {
    match timeout_at(until, client.fill_buf()).await {
        Err(_) => Err(late),
        Ok(Err(error)) => Err(failed(front, &error)),
        Ok(Ok([])) => Err(End::Closed),
        Ok(Ok(piece)) => Ok(piece),
    }
}

/// Says no, and that this is the end. Gives whether the kernel has taken all of it.
async fn turn_away(client: &mut Client, text: &str, end: End) -> Sorted {
    let until = Instant::now() + limits::OPENING_ANSWER;
    let said = async {
        client.write_all(text.as_bytes()).await?;
        client.shutdown().await
    };
    let told = matches!(timeout_at(until, said).await, Ok(Ok(())));
    Sorted::Over(end, told)
}

/// Asks the engine whether this one may come in. An engine that is away, or that says nothing in
/// time or nothing that is an answer, cannot say it now.
async fn ask(front: &Front, apps: &Path, line: &str) -> (Answer, Option<UnixStream>) {
    let Some(mut engine) = reach(apps).await else {
        return (Answer::NotNow, None);
    };
    if let Err(error) = size(&engine, front.numbers) {
        let what = "the size of what waits between it and the front";
        front.kernel_refused(&front.no_size, what, error);
    }
    let until = Instant::now() + limits::AWAY;
    let asked = async {
        engine.write_all(line.as_bytes()).await?;
        let mut said = Vec::with_capacity(app::LONGEST_ANSWER);
        loop {
            // One byte at a time: what the engine says behind its answer is for the client.
            said.push(engine.read_u8().await?);
            match Answer::read(&said) {
                Ok(Some((answer, _))) => return Ok(answer),
                Ok(None) => {}
                Err(_) => return Err(io::Error::from(io::ErrorKind::InvalidData)),
            }
        }
    };
    match timeout_at(until, asked).await {
        Ok(Ok(answer)) => (answer, Some(engine)),
        Ok(Err(_)) | Err(_) => (Answer::NotNow, None),
    }
}

/// Waits for the first words of a client, and says where it goes. `apps` is the socket of the
/// engine for those who want to be phones.
pub async fn sort(front: &Front, apps: &Path, preface: Preface, client: &mut Client) -> Sorted {
    // Until it says something, it has as long as a connection on which nothing passes.
    let silent = Instant::now() + front.numbers.silence;
    let is_meant = match piece(front, client, silent, End::Silent).await {
        Ok(first) => opening::is_meant(first),
        Err(end) => return Sorted::Over(end, false),
    };
    if is_meant != Some(true) {
        return Sorted::Page;
    }

    let until = Instant::now() + limits::OPENING;
    let mut head = Vec::new();
    let asked = loop {
        let next = match piece(front, client, until, End::TooSlow).await {
            Ok(next) => next,
            Err(end) => return Sorted::Over(end, false),
        };
        // Never more than one byte beyond the longest head, which is enough to refuse it.
        let room = (opening::LONGEST + 1).saturating_sub(head.len());
        head.extend_from_slice(next.get(..room).unwrap_or(next));
        let taken = next.len();
        Pin::new(&mut *client).consume(taken);
        match opening::read(&head) {
            Ok(Some(asked)) => break asked,
            Ok(None) => {}
            Err(refused) => return turn_away(client, &opening::no(refused), End::TurnedAway).await,
        }
    };

    let who = asked.who.clone();
    let Some(line) = app::write(&Visitor { preface, who }) else {
        let no = opening::no(Refused::NotOurs);
        return turn_away(client, &no, End::TurnedAway).await;
    };
    let (engine, hash) = match ask(front, apps, &line).await {
        (Answer::ComeIn, Some(engine)) => {
            // It protects nothing, and only shows that we know what a WebSocket is.
            let hash = digest(&SHA1_FOR_LEGACY_USE_ONLY, asked.to_hash().as_bytes());
            (engine, <[u8; 20]>::try_from(hash.as_ref()))
        }
        (answer, _) => {
            let end = match answer == Answer::NotNow {
                true => End::EngineAway,
                false => End::TurnedAway,
            };
            let no = opening::refusal(answer).unwrap_or_else(|| opening::no(Refused::NotOurs));
            return turn_away(client, &no, end).await;
        }
    };
    let Ok(hash) = hash else {
        return Sorted::Over(End::Fault, false);
    };
    let yes = Opening::yes(hash);
    let until = Instant::now() + limits::OPENING_ANSWER;
    let said = async {
        client.write_all(yes.as_bytes()).await?;
        client.flush().await
    };
    match timeout_at(until, said).await {
        Ok(Ok(())) => Sorted::Phone(engine),
        Ok(Err(error)) => Sorted::Over(failed(front, &error), false),
        Err(_) => Sorted::Over(End::TooSlow, false),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, SocketAddrV4},
        os::unix::net::UnixListener,
        path::PathBuf,
        thread,
        time::Duration,
    };

    use preface::{Tls, app::Who};
    use tokio::runtime::{self, Runtime};

    use super::*;
    use crate::{
        passing::{
            pass,
            tests::{LONG, Speaks, a_front, greeted, place},
        },
        settings::Role,
    };

    /// The key of RFC 6455, 1.3, and what is answered to it there.
    const KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";
    const ACCEPT: &str = "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=";
    const TICKET: &str = "rusterisk.ticket.0123456789abcdefghijABCDEFGHIJ0123456789-_x";
    /// What the front has seen of the client itself.
    const SEEN: Preface = Preface {
        client: SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 7), 40_000),
        tls: Tls::V1_3,
    };

    fn a_runtime() -> Runtime {
        let runtime = runtime::Builder::new_current_thread().enable_all().build();
        runtime.unwrap()
    }

    /// A request for the WebSocket with these lines behind what every such request has.
    fn request(more: &[&str]) -> String {
        let key = format!("Sec-WebSocket-Key: {KEY}");
        let mut lines = vec![
            "GET /ws HTTP/1.1",
            "Host: pbx.example",
            "Connection: Upgrade",
            "Upgrade: websocket",
            "Sec-WebSocket-Version: 13",
            key.as_str(),
        ];
        lines.extend(more);
        lines.join("\r\n") + "\r\n\r\n"
    }

    fn of_an_app() -> String {
        request(&[
            "Sec-WebSocket-Protocol: sip",
            "Authorization: Bearer 6f0c6d1e",
        ])
    }

    fn of_a_page() -> String {
        let protocols = format!("Sec-WebSocket-Protocol: sip, {TICKET}");
        request(&["Origin: https://office.example.com", protocols.as_str()])
    }

    /// What a client gets until the front says that this is the end, as TLS has it.
    fn all_that_comes(tls: &mut Speaks<'_>) -> String {
        let mut came = String::new();
        tls.read_to_string(&mut came).unwrap();
        came
    }

    /// The answer to a request, up to the empty line that ends it.
    fn head_of_the_answer(tls: &mut Speaks<'_>) -> String {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            tls.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        String::from_utf8(head).unwrap()
    }

    /// Stands where the engine listens for apps and pages that want to be phones.
    struct Engine {
        folder: tempfile::TempDir,
        listener: UnixListener,
    }

    impl Engine {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let listener = UnixListener::bind(folder.path().join("ws.sock")).unwrap();
            Self { folder, listener }
        }

        fn socket(&self) -> PathBuf {
            self.folder.path().join("ws.sock")
        }

        /// Whether nobody has come to it.
        fn was_not_asked(&self) -> bool {
            self.listener.set_nonblocking(true).unwrap();
            self.listener.accept().is_err()
        }

        /// Takes the next one, says this to it, and reads until that one ends. Gives who it
        /// was, by the front's line, and what came behind that line.
        fn takes_one(&self, says: &'static [u8]) -> thread::JoinHandle<(Visitor, Vec<u8>)> {
            let listener = self.listener.try_clone().unwrap();
            thread::spawn(move || {
                let (mut front, _) = listener.accept().unwrap();
                front.set_read_timeout(Some(LONG)).unwrap();
                let mut line = Vec::new();
                let visitor = loop {
                    let mut byte = [0];
                    front.read_exact(&mut byte).unwrap();
                    line.push(byte[0]);
                    if let Some(visitor) = app::read(&line).unwrap() {
                        break visitor;
                    }
                };
                front.write_all(says).unwrap();
                let mut rest = Vec::new();
                // The front can be gone before it has read all of that, which Linux calls a reset.
                if let Err(error) = front.read_to_end(&mut rest) {
                    assert_eq!(error.kind(), io::ErrorKind::ConnectionReset, "{error}");
                }
                (visitor, rest)
            })
        }
    }

    /// Whoever does not ask for the WebSocket is for the server, with every byte that it has
    /// sent. So is one whose first piece is too short to tell, and the engine hears of none.
    #[test]
    fn whoever_asks_for_something_else_is_for_the_server_with_all_that_it_said() {
        let front = a_front(Role::Web);
        let engine = Engine::new();
        let asked = [
            "GET / HTTP/1.1\r\nHost: pbx.example\r\n\r\n",
            "GET /wsx HTTP/1.1\r\nHost: pbx.example\r\n\r\n",
            "GET /ws/ HTTP/1.1\r\nHost: pbx.example\r\n\r\n",
            "POST /ws HTTP/1.1\r\nHost: pbx.example\r\n\r\n",
            "GET /ws",
            "G",
            "\r\n",
        ];
        a_runtime().block_on(async {
            for asked in asked {
                let (mut client, browser) = greeted(&front, None, move |tls| {
                    tls.write_all(asked.as_bytes()).unwrap();
                    tls.flush().unwrap();
                    // Until the front lets go of it.
                    let _ = tls.read_to_end(&mut Vec::new());
                })
                .await;
                let sorted = sort(&front, &engine.socket(), SEEN, &mut client).await;
                assert!(matches!(sorted, Sorted::Page), "{asked:?}");
                let mut came = vec![0; asked.len()];
                client.read_exact(&mut came).await.unwrap();
                assert_eq!(came, asked.as_bytes());
                drop(client);
                browser.join().unwrap();
            }
        });
        assert!(engine.was_not_asked());
    }

    /// The engine hears who the app says it is, and where it comes from. After its yes the app
    /// hears one, and from then on bytes pass both ways: also what the engine says at once.
    #[test]
    fn an_app_that_the_engine_lets_in_is_a_phone() {
        let front = a_front(Role::Web);
        let engine = Engine::new();
        let behind = engine.takes_one(b"ok\nthe first frame");
        a_runtime().block_on(async {
            let (mut client, app) = greeted(&front, None, |tls| {
                tls.write_all(of_an_app().as_bytes()).unwrap();
                let head = head_of_the_answer(tls);
                tls.write_all(b"a frame").unwrap();
                let mut came = [0; 15];
                tls.read_exact(&mut came).unwrap();
                tls.conn.send_close_notify();
                tls.flush().unwrap();
                (head, came)
            })
            .await;
            let sorted = sort(&front, &engine.socket(), SEEN, &mut client).await;
            let Sorted::Phone(backend) = sorted else {
                panic!("it was not let in");
            };
            let (end, _) = pass(&front, &place(&front), client, backend, true).await;
            assert_eq!(end, End::Closed);

            let (head, came) = app.join().unwrap();
            let yes = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
                 Connection: Upgrade\r\nSec-WebSocket-Accept: {ACCEPT}\r\n\
                 Sec-WebSocket-Protocol: sip\r\n\r\n"
            );
            assert_eq!(head, yes);
            assert_eq!(&came, b"the first frame");
        });
        let (visitor, rest) = behind.join().unwrap();
        let who = Who::App {
            key: "6f0c6d1e".into(),
        };
        assert_eq!(visitor.preface, SEEN);
        assert!(visitor.who == who);
        assert_eq!(rest, b"a frame");
    }

    /// A page shows a ticket and says from which page it comes. Its request may come in
    /// pieces, as long as all of it comes in time.
    #[test]
    fn a_page_is_let_in_as_well_and_may_ask_in_pieces() {
        let front = a_front(Role::Web);
        let engine = Engine::new();
        let behind = engine.takes_one(b"ok\n");
        a_runtime().block_on(async {
            let (mut client, page) = greeted(&front, None, |tls| {
                let asked = of_a_page();
                for piece in asked.as_bytes().chunks(40) {
                    tls.write_all(piece).unwrap();
                    tls.flush().unwrap();
                    thread::sleep(Duration::from_millis(5));
                }
                head_of_the_answer(tls)
            })
            .await;
            let sorted = sort(&front, &engine.socket(), SEEN, &mut client).await;
            assert!(matches!(sorted, Sorted::Phone(_)));
            assert!(page.join().unwrap().starts_with("HTTP/1.1 101 "));
        });
        let (visitor, rest) = behind.join().unwrap();
        let who = Who::Browser {
            origin: "https://office.example.com".into(),
            ticket: TICKET.trim_start_matches("rusterisk.ticket.").into(),
        };
        assert!(visitor.who == who);
        assert_eq!(rest, b"");
    }

    /// The engine says no in four ways, and each has its answer. The client is told that this
    /// is the end, and the log says whether somebody was turned away or the engine was not
    /// there to ask.
    #[test]
    fn whoever_the_engine_refuses_hears_why() {
        let front = a_front(Role::Web);
        let said: [(&'static [u8], &str, End); 6] = [
            (b"401\n", "HTTP/1.1 401 Unauthorized\r\n", End::TurnedAway),
            (b"403\n", "HTTP/1.1 403 Forbidden\r\n", End::TurnedAway),
            (
                b"429\n",
                "HTTP/1.1 429 Too Many Requests\r\n",
                End::TurnedAway,
            ),
            (
                b"503\n",
                "HTTP/1.1 503 Service Unavailable\r\n",
                End::EngineAway,
            ),
            // An engine that says something else, or nothing in time, cannot say it now.
            (
                b"yes\n",
                "HTTP/1.1 503 Service Unavailable\r\n",
                End::EngineAway,
            ),
            (b"", "HTTP/1.1 503 Service Unavailable\r\n", End::EngineAway),
        ];
        a_runtime().block_on(async {
            for (says, hears, ends) in said {
                let engine = Engine::new();
                let behind = engine.takes_one(says);
                let (mut client, app) = greeted(&front, None, |tls| {
                    tls.write_all(of_an_app().as_bytes()).unwrap();
                    all_that_comes(tls)
                })
                .await;
                let sorted = sort(&front, &engine.socket(), SEEN, &mut client).await;
                let Sorted::Over(end, told) = sorted else {
                    panic!("it was not turned away");
                };
                assert_eq!((end, told), (ends, true), "{hears}");
                // Nothing is left of it at the engine.
                assert_eq!(behind.join().unwrap().1, b"");
                let came = app.join().unwrap();
                drop(client);
                assert!(came.starts_with(hears), "{came}");
                assert!(
                    came.ends_with("Content-Length: 0\r\nConnection: close\r\n\r\n"),
                    "{came}"
                );
                assert!(!came.contains("101"), "{came}");
            }
        });
    }

    /// What is no request of an app or a page is refused here, and the engine never hears of
    /// it: not a wrong one, not one with something behind it, and not one that is too long.
    #[test]
    fn what_is_no_such_request_is_refused_without_asking_the_engine() {
        let front = a_front(Role::Web);
        let engine = Engine::new();
        let long = format!("X-More: {}", "a".repeat(opening::LONGEST));
        let endless = format!("GET /ws HTTP/1.1\r\nX-More: {}", "a".repeat(2 * 8192));
        let with_a_ticket = format!("Sec-WebSocket-Protocol: sip, {TICKET}");
        let asked = [
            (request(&[]), "HTTP/1.1 400 "),
            (request(&["Sec-WebSocket-Protocol: sip"]), "HTTP/1.1 401 "),
            (request(&[with_a_ticket.as_str()]), "HTTP/1.1 403 "),
            (
                request(&["Sec-WebSocket-Protocol: sip", "Authorization: Basic YTpi"]),
                "HTTP/1.1 401 ",
            ),
            ("GET /ws HTTP/1.0\r\n\r\n".into(), "HTTP/1.1 400 "),
            (
                "GET /ws?key=6f0c6d1e HTTP/1.1\r\n\r\n".into(),
                "HTTP/1.1 400 ",
            ),
            (of_an_app() + "and more", "HTTP/1.1 400 "),
            (request(&[long.as_str()]), "HTTP/1.1 400 "),
            (endless, "HTTP/1.1 400 "),
        ];
        a_runtime().block_on(async {
            for (asked, hears) in asked {
                let begins: String = asked.chars().take(60).collect();
                let (mut client, app) = greeted(&front, None, move |tls| {
                    // The front may answer before it has all of it, and end. What it said
                    // until then is what counts.
                    let _ = tls.write_all(asked.as_bytes());
                    let mut came = String::new();
                    let _ = tls.read_to_string(&mut came);
                    came
                })
                .await;
                let sorted = sort(&front, &engine.socket(), SEEN, &mut client).await;
                let Sorted::Over(end, told) = sorted else {
                    panic!("it was not turned away: {begins}");
                };
                assert_eq!((end, told), (End::TurnedAway, true), "{begins}");
                let came = app.join().unwrap();
                drop(client);
                assert!(came.starts_with(hears), "{begins}: {came}");
            }
        });
        assert!(engine.was_not_asked());
    }

    /// With no engine there, an app hears after a moment that it should come again. And a
    /// request whose end does not come in time gets no answer at all.
    #[test]
    fn nobody_waits_for_long() {
        let front = a_front(Role::Web);
        let folder = tempfile::tempdir().unwrap();
        let nowhere = folder.path().join("ws.sock");
        a_runtime().block_on(async {
            let began = Instant::now();
            let (mut client, app) = greeted(&front, None, |tls| {
                tls.write_all(of_an_app().as_bytes()).unwrap();
                all_that_comes(tls)
            })
            .await;
            let sorted = sort(&front, &nowhere, SEEN, &mut client).await;
            assert!(matches!(sorted, Sorted::Over(End::EngineAway, true)));
            let came = app.join().unwrap();
            drop(client);
            assert!(
                came.starts_with("HTTP/1.1 503 Service Unavailable\r\nRetry-After: 5\r\n"),
                "{came}"
            );
            // The last try is a pause before the time is up.
            let waited = began.elapsed();
            let least = limits::AWAY - limits::AWAY_PAUSE;
            assert!(
                waited >= least && waited < limits::AWAY + LONG,
                "{waited:?}"
            );

            let began = Instant::now();
            let (mut client, app) = greeted(&front, None, |tls| {
                let asked = of_an_app();
                let (most, _) = asked.split_at(asked.len() - 2);
                tls.write_all(most.as_bytes()).unwrap();
                tls.flush().unwrap();
                tls.read_to_end(&mut Vec::new()).is_err()
            })
            .await;
            let sorted = sort(&front, &nowhere, SEEN, &mut client).await;
            assert!(matches!(sorted, Sorted::Over(End::TooSlow, false)));
            let waited = began.elapsed();
            assert!(waited >= limits::OPENING && waited < limits::OPENING + LONG);
            drop(client);
            // It was let go of without a word.
            assert!(app.join().unwrap());

            // And one that goes before the end of its request is gone, and nothing else.
            let (mut client, app) = greeted(&front, None, |tls| {
                tls.write_all(b"GET /ws HTTP/1.1\r\n").unwrap();
                tls.conn.send_close_notify();
                tls.flush().unwrap();
            })
            .await;
            let sorted = sort(&front, &nowhere, SEEN, &mut client).await;
            assert!(matches!(sorted, Sorted::Over(End::Closed, false)));
            app.join().unwrap();
        });
    }
}
