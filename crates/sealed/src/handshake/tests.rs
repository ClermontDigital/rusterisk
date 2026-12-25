use dimpl::{ProtocolVersion, crypto::Dtls13CipherSuite};

use super::*;

fn identity() -> Arc<Identity> {
    Arc::new(Identity::new(Instant::now()).unwrap())
}

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

/// Both sides, and what is between them.
struct Both {
    now: Duration,
    client: Handshake,
    server: Handshake,
    pairs: [Option<Pair>; 2],
}

impl Both {
    fn new(client: &Arc<Identity>, server: &Arc<Identity>) -> Self {
        Self {
            now: ms(5000),
            client: Handshake::begun(client, server.print()),
            server: Handshake::new(server, client.print()),
            pairs: [None, None],
        }
    }

    /// Until both have their keys, or one gives up. `loses` says of each packet whether it gets
    /// lost.
    fn run(&mut self, mut loses: impl FnMut(usize) -> bool) -> Result<usize, Failed> {
        let mut sent = 0;
        for _ in 0..200 {
            let mut to_server = Vec::new();
            let mut to_client = Vec::new();
            self.pairs[0] = self
                .client
                .due(self.now, &mut to_server)?
                .or(self.pairs[0].take());
            self.pairs[1] = self
                .server
                .due(self.now, &mut to_client)?
                .or(self.pairs[1].take());
            while !to_server.is_empty() || !to_client.is_empty() {
                for packet in std::mem::take(&mut to_server) {
                    sent += 1;
                    if !loses(sent) {
                        let pair = self.server.receive(self.now, &packet, &mut to_client)?;
                        self.pairs[1] = pair.or(self.pairs[1].take());
                    }
                }
                for packet in std::mem::take(&mut to_client) {
                    sent += 1;
                    if !loses(sent) {
                        let pair = self.client.receive(self.now, &packet, &mut to_server)?;
                        self.pairs[0] = pair.or(self.pairs[0].take());
                    }
                }
            }
            if self.pairs.iter().all(Option::is_some) {
                return Ok(sent);
            }
            self.now += ms(50);
        }
        panic!("nobody gives up");
    }

    fn has_agreed(&self) {
        let [Some(client), Some(server)] = &self.pairs else {
            panic!("no keys");
        };
        assert_eq!(
            (&client.ours, &client.theirs),
            (&server.theirs, &server.ours)
        );
        assert_ne!(client.ours, client.theirs);
        assert_ne!(client.ours.key, [0; 16]);
    }
}

#[test]
fn both_have_the_same_keys() {
    let mut both = Both::new(&identity(), &identity());
    both.run(|_| false).unwrap();
    both.has_agreed();
    // At once, without a wait for anything.
    assert_eq!(both.now, ms(5000));
    assert_eq!(
        both.server.dtls.protocol_version(),
        Some(ProtocolVersion::DTLS1_3)
    );
    // Nothing goes on in the background.
    let mut out = Vec::new();
    assert_eq!(both.server.due(both.now + ms(60_000), &mut out), Ok(None));
    assert_eq!(both.client.due(both.now + ms(60_000), &mut out), Ok(None));
}

/// Safari and older browsers.
#[test]
fn an_older_browser_has_them_too() {
    let [client, server] = [identity(), identity()];
    let mut both = Both::new(&client, &server);
    both.client = Handshake::made(&client, server.print(), true, Dtls::new_12);
    both.client.next = Some(Duration::ZERO);
    both.run(|_| false).unwrap();
    both.has_agreed();
    assert_eq!(
        both.server.dtls.protocol_version(),
        Some(ProtocolVersion::DTLS1_2)
    );
}

#[test]
fn a_lost_packet_comes_again() {
    let [client, server] = [identity(), identity()];
    let whole = Both::new(&client, &server).run(|_| false).unwrap();
    for lost in 1..=whole {
        let mut both = Both::new(&client, &server);
        both.run(|at| at == lost).unwrap();
        both.has_agreed();
        assert!(both.now < ms(5000) + ms(1000), "{lost}: {:?}", both.now);
    }
}

#[test]
fn nobody_else_can_take_the_place_of_either() {
    let [client, server, other] = [identity(), identity(), identity()];
    let mut both = Both::new(&client, &server);
    both.server = Handshake::new(&server, other.print());
    assert_eq!(both.run(|_| false), Err(Failed::WrongCertificate));
    assert_eq!(both.pairs[1], None);
    // It stays like that.
    let mut out = Vec::new();
    assert_eq!(both.server.receive(both.now, &[22; 50], &mut out), Ok(None));
    assert!(out.is_empty());

    let mut both = Both::new(&client, &server);
    both.client = Handshake::begun(&client, other.print());
    assert_eq!(both.run(|_| false), Err(Failed::WrongCertificate));
    assert_eq!(both.pairs[0], None);
}

#[test]
fn without_a_cipher_for_sound_there_is_no_call() {
    let none = Identity::with(Instant::now(), |builder| builder.srtp_profiles(&[]));
    let mut both = Both::new(&Arc::new(none.unwrap()), &identity());
    assert_eq!(both.run(|_| false), Err(Failed::Handshake));
}

#[test]
fn it_ends_when_the_other_side_has_gone() {
    let mut both = Both::new(&identity(), &identity());
    let mut out = Vec::new();
    both.client.due(both.now, &mut out).unwrap();
    let mut replies = Vec::new();
    for packet in &out {
        both.server.receive(both.now, packet, &mut replies).unwrap();
    }
    assert!(!replies.is_empty());
    let begun = both.now;
    let result = loop {
        let next = both.server.next_due().unwrap();
        assert!(next > both.now, "{next:?}");
        both.now = next;
        match both.server.due(both.now, &mut replies) {
            Ok(pair) => assert_eq!(pair, None),
            Err(why) => break why,
        }
    };
    assert_eq!(result, Failed::Handshake);
    let took = both.now - begun;
    assert!((ms(5000)..=LONGEST + ms(1000)).contains(&took), "{took:?}");
    assert_eq!(both.server.next_due(), None);
}

/// Who has nothing but the address can send something in its name.
#[test]
fn rubbish_in_front_does_not_end_it() {
    let [client, server] = [identity(), identity()];
    let mut broken = Vec::new();
    for rubbish in [
        vec![22; 5],
        vec![22; 80],
        // An alert that ends everything.
        [&[21, 254, 253, 0, 0, 0, 0, 0, 0, 0, 9, 0, 2, 2, 40][..]].concat(),
        // One that begins as a handshake does.
        [
            &[22, 254, 253, 0, 0, 0, 0, 0, 0, 0, 1, 0, 30, 1, 0, 0, 18][..],
            &[0; 26],
        ]
        .concat(),
    ] {
        let tried = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut both = Both::new(&client, &server);
            let mut out = Vec::new();
            let done = both.server.receive(both.now, &rubbish, &mut out);
            assert_eq!(done, Ok(None), "{rubbish:?}");
            both.run(|_| false).unwrap();
            both.has_agreed();
            // Nor afterwards.
            let done = both.server.receive(both.now, &rubbish, &mut out);
            assert_eq!(done, Ok(None), "{rubbish:?}");
        }));
        if tried.is_err() {
            broken.push(rubbish.len());
        }
    }
    assert!(broken.is_empty(), "{broken:?}");
}

#[test]
fn a_print_is_written_as_in_an_sdp() {
    let print = Print::of(b"abc");
    let text = print.to_string();
    assert!(text.starts_with("BA:78:16:BF:8F:01:CF:EA"), "{text}");
    assert_eq!(text.len(), 32 * 3 - 1);
    assert_eq!(Print::read(&text), Some(print));
    assert_eq!(Print::read(&text.to_lowercase()), Some(print));
    let short = &text[3..];
    for bad in [
        "",
        short,
        &format!("{text}:00"),
        &format!("+0:{short}"),
        &format!("0:{short}"),
        &format!("0G:{short}"),
        &text.replace(':', ""),
        &text.replace(':', "-"),
    ] {
        assert_eq!(Print::read(bad), None, "{bad}");
    }
}

/// It names the ciphers that both have, as a browser does.
#[test]
fn everything_that_a_browser_can_offer_is_known() {
    let all = Identity::new(Instant::now()).unwrap().config;
    let known: Vec<_> = all
        .dtls13_cipher_suites()
        .map(|suite| suite.suite())
        .collect();
    assert!(
        known.contains(&Dtls13CipherSuite::AES_128_GCM_SHA256),
        "{known:?}"
    );
}
