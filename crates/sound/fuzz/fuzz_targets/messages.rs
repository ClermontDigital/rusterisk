//! The parsers get any bytes. What we write from them says the same, and nothing but that.

#![no_main]

use std::{net::IpAddr, time::Duration};

use libfuzzer_sys::{
    arbitrary::{Result, Unstructured},
    fuzz_target,
};
use types::{Now, Timestamp, limits::SOUND_PACKET_BYTES};

use crate::{
    common::{Speaker, Stream},
    rtp::{Frame, Header, Incoming, Outgoing},
    sdp::{By, Codec, Direction, Formats, Origin, Ours, Seal, Theirs},
};

#[allow(dead_code)]
mod common;

// Nobody outside of `sound` can reach these, so they are taken from their files. Rustfmt would look
// for their tests in the wrong place.
#[allow(dead_code)]
#[path = "../../src/rtcp.rs"]
#[rustfmt::skip]
mod rtcp;
#[allow(dead_code)]
#[path = "../../src/rtp.rs"]
#[rustfmt::skip]
mod rtp;
#[allow(dead_code)]
#[path = "../../src/sdp.rs"]
#[rustfmt::skip]
mod sdp;

/// What we are called in the sound that we send.
const US: u32 = 0x5253_4b31;

fuzz_target!(|bytes: &[u8]| {
    let Some((kind, bytes)) = bytes.split_first() else {
        return;
    };
    let mut input = Unstructured::new(bytes);
    // An error says that the input has ended in the middle of something.
    let _ = match kind % 5 {
        0 => describe(&String::from_utf8_lossy(bytes), &mut input),
        1 => common::description(&mut input, "192.168.1.20", 5004)
            .and_then(|text| describe(&text, &mut input)),
        2 => {
            let _ = rtcp::read(bytes);
            Ok(())
        }
        3 => common::description(&mut input, "192.168.1.20", 5004)
            .and_then(|text| describe_app(&as_from_an_app(&text), &mut input)),
        _ => talk(&mut input),
    };
});

/// Answers an offer, and offers somebody else the same.
fn describe(text: &str, input: &mut Unstructured<'_>) -> Result<()> {
    let Ok(theirs) = sdp::read(text, By::Phone) else {
        return Ok(());
    };
    assert_ne!(theirs.port, 0, "no sound can go there");
    assert_ne!(theirs.reports_port, Some(0), "no report can go there");
    let offer = Formats::to_offer(Some(&theirs.formats), false);
    let answer = Formats::to_answer(&theirs.formats, None, None).expect("it has a codec");
    let origin = Origin {
        address: *input.choose(&[
            IpAddr::from([192, 168, 1, 10]),
            IpAddr::from([0xfd00, 0, 0, 0, 0, 0, 0, 0x10]),
        ])?,
        port: input.arbitrary::<u16>()? & !1 | 2,
        session: input.arbitrary()?,
        version: input.arbitrary()?,
    };
    let length = theirs.length;
    let write = |formats, offer| {
        let ours = Ours { formats, length };
        let written = sdp::write(&origin, &ours, offer, None);
        check_description(&written, &origin, &ours, offer);
        written
    };
    write(offer, None);
    let answer = write(answer, Some(&theirs));

    // A line for each stream of the offer, in the same order, and all but one are refused.
    let kinds = |text: &str| -> Vec<String> {
        let kinds = streams(text).map(|(kind, _)| kind.to_owned());
        kinds.collect()
    };
    assert_eq!(kinds(text), kinds(&answer));

    // A later offer of ours has them in the same places as well.
    let formats = Formats::to_offer(None, false);
    let ours = Ours { formats, length };
    let again = sdp::write_again(&origin, &ours, &theirs, None);
    check_description(&again, &origin, &ours, None);
    assert_eq!(kinds(text), kinds(&again));
    Ok(())
}

/// The same text with what only an app says, so that not each input has to find all of it.
fn as_from_an_app(text: &str) -> String {
    let print = ["7F"; 32].join(":");
    let more = format!(
        "a=ice-ufrag:abcd\r\na=ice-pwd:abcdefghijklmnopqrstuv\r\na=fingerprint:sha-256 {print}\r\n\
         a=setup:actpass\r\n"
    );
    let text = text.replacen("RTP/AVP", "UDP/TLS/RTP/SAVPF", 1);
    let at = text.find("m=").unwrap_or(text.len());
    let (before, after) = text.split_at(at);
    format!("{before}{more}{after}a=rtcp-mux\r\n")
}

/// Answers an app. That one says who it is and what it can do, or it gets no answer.
fn describe_app(text: &str, input: &mut Unstructured<'_>) -> Result<()> {
    let Ok(theirs) = sdp::read(text, By::App) else {
        return Ok(());
    };
    let sealed = theirs.sealed.as_ref().expect("it can encrypt");
    let words = sealed.words.clone();
    assert!(words.name.len() >= 4 && words.password.len() >= 22);
    let origin = Origin {
        address: IpAddr::from([203, 0, 113, 1]),
        port: 3478,
        session: input.arbitrary()?,
        version: input.arbitrary()?,
    };
    let also = Some(IpAddr::from([192, 168, 1, 10])).filter(|_| words.name.len() % 2 == 0);
    let seal = Seal {
        words: &words,
        print: sealed.print,
        also,
    };
    let formats = Formats::to_answer(&theirs.formats, None, None).expect("it has a codec");
    let length = theirs.length;
    let ours = Ours { formats, length };
    let answer = sdp::write(&origin, &ours, Some(&theirs), Some(seal));
    check_lines(&answer);
    assert!(answer.contains("a=setup:passive\r\n"));
    assert_eq!(streams(text).count(), streams(&answer).count());

    // A later offer of ours has the same streams, and leaves open who begins the handshake.
    let formats = Formats::to_offer(None, false);
    let ours = Ours { formats, length };
    let again = sdp::write_again(&origin, &ours, &theirs, Some(seal));
    check_lines(&again);
    assert!(again.contains("a=setup:actpass\r\n"));
    assert_eq!(streams(text).count(), streams(&again).count());
    let open = streams(&again).filter(|(_, port)| *port != "0");
    assert_eq!(open.count(), 1);
    Ok(())
}

fn check_lines(text: &str) {
    let lines = text.strip_suffix("\r\n").expect("the last line ends");
    for line in lines.split("\r\n") {
        assert!(!line.contains(['\r', '\n']), "half of a line end: {line:?}");
        assert_eq!(line.as_bytes().get(1), Some(&b'='), "no line: {line:?}");
    }
    let taken = streams(text).filter(|(_, port)| *port != "0").count();
    assert_eq!(taken, 1, "we have one port");
}

fn check_description(text: &str, origin: &Origin, ours: &Ours, offer: Option<&Theirs>) {
    check_lines(text);
    let said = sdp::read(text, By::Phone).expect("we can read what we write");
    assert_eq!(said.formats, ours.formats);
    assert_eq!(said.length, ours.length);
    assert_eq!(said.address, Some(origin.address));
    assert_eq!(said.port, origin.port);
    assert_eq!(said.reports_port, origin.port.checked_add(1));
    // What one side sends, the other one hears.
    let theirs = offer.map_or(Direction::BOTH, |offer| offer.direction);
    let as_they_see_us = Direction {
        sends: said.direction.hears,
        hears: said.direction.sends,
    };
    assert_eq!(as_they_see_us, theirs);
}

/// The kind of each stream and its port.
fn streams(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let streams = text.lines().filter_map(|line| line.strip_prefix("m="));
    streams.map(|stream| {
        let mut words = stream.split_ascii_whitespace();
        let mut word = || words.next().unwrap_or_default();
        (word(), word())
    })
}

/// One phone talks and sends reports, and another one hears it.
fn talk(input: &mut Unstructured<'_>) -> Result<()> {
    let mut now = Duration::from_secs(1);
    let mut incoming = Incoming::default();
    let mut outgoing = Outgoing::new(now, US, input.arbitrary()?, input.arbitrary()?);
    let mut speaker = Speaker::new(7);
    let mut stream = Stream::from_us(US);
    while !input.is_empty() {
        now += Duration::from_millis(*input.choose(&[20, 20, 0, 1, 1_000, 100_000_000])?);
        let mut packet = match input.int_in_range(0..=9u8)? {
            0 => common::some_bytes(input, 40)?.to_vec(),
            1 => {
                outgoing.change_speaker();
                stream.another_speaker();
                continue;
            }
            2 => {
                report(now, &mut incoming, &outgoing, input)?;
                continue;
            }
            _ => speaker.any_packet(input)?,
        };
        if packet.len() > SOUND_PACKET_BYTES {
            continue;
        }
        let said = packet.clone();
        let Some((header, sound)) = Header::read(&packet) else {
            continue;
        };
        let codec = *input.choose(&[Codec::Pcma, Codec::Pcmu, Codec::Digits])?;
        let Some(place) = incoming.take(now, &header, codec.ticks(sound.len())) else {
            continue;
        };
        let frame = Frame {
            place,
            header,
            codec,
            sound,
        };
        if let Some(header) = outgoing.pass(now, &frame, 8) {
            let heard = header.write(&mut packet, &frame.sound);
            stream.check(&said, &heard.expect("there was a header before the sound"));
        }
    }
    Ok(())
}

/// The phone sends a report, and we write one, which has to be such that we could read it.
fn report(
    now: Duration,
    incoming: &mut Incoming,
    outgoing: &Outgoing,
    input: &mut Unstructured<'_>,
) -> Result<()> {
    if let Some(Some(clock)) = rtcp::read(&common::report(input, 7)?) {
        incoming.take_clock(now, clock);
    }
    let (sent, heard) = (outgoing.report(now), incoming.report(now));
    let walls = [Timestamp::UNIX_EPOCH, Timestamp::MIN, Timestamp::MAX];
    let now = Now {
        since_start: now,
        wall: *input.choose(&walls)?,
    };
    let is_last = input.arbitrary()?;
    let report = rtcp::write(now, (US, 1), sent, heard, is_last);
    Stream::from_us(US).check_report(&report);
    let clock = rtcp::read(&report).expect("we can read what we write");
    assert_eq!(clock.map(|clock| clock.source), sent.map(|_| US));
    Ok(())
}
