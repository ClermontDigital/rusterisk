use proptest::prelude::*;

use super::*;
use crate::g711::Converter;

mod apps;

const PCMA: Codec = Codec::Pcma;
const PCMU: Codec = Codec::Pcmu;
const DIGITS: Codec = Codec::Digits;

/// What a desk phone says.
fn read(text: &str) -> Result<Theirs, Unusable> {
    super::read(text, By::Phone)
}

/// What we say to one.
fn write(origin: &Origin, ours: &Ours, offer: Option<&Theirs>) -> String {
    super::write(origin, ours, offer, None)
}

/// A description with one stream of sound, and the lines that follow it.
fn sound(rest: &str) -> String {
    format!("v=0\no=- 1 1 IN IP4 192.168.1.20\ns=-\nc=IN IP4 192.168.1.20\nt=0 0\nm=audio {rest}\n")
}

fn formats(rest: &str) -> Vec<(u8, Codec)> {
    read(&sound(rest)).unwrap().formats.0
}

fn origin() -> Origin {
    Origin {
        address: "192.168.1.10".parse().unwrap(),
        port: 10000,
        session: 7,
        version: 1,
    }
}

fn answer(offer: &str, like: Option<&Formats>) -> String {
    let theirs = read(offer).unwrap();
    let formats = Formats::to_answer(&theirs.formats, like, None).unwrap();
    let length = 20;
    write(&origin(), &Ours { formats, length }, Some(&theirs))
}

fn streams(text: &str) -> Vec<&str> {
    text.lines().filter(|line| line.starts_with("m=")).collect()
}

#[test]
fn an_offer() {
    let formats = Formats::to_offer(None, false);
    let length = 30;
    let text = write(&origin(), &Ours { formats, length }, None);
    let expected = "v=0\r\n\
        o=- 7 1 IN IP4 192.168.1.10\r\n\
        s=-\r\n\
        c=IN IP4 192.168.1.10\r\n\
        t=0 0\r\n\
        m=audio 10000 RTP/AVP 8 0 101\r\n\
        a=rtpmap:8 PCMA/8000\r\n\
        a=rtpmap:0 PCMU/8000\r\n\
        a=rtpmap:101 telephone-event/8000\r\n\
        a=fmtp:101 0-15\r\n\
        a=ptime:30\r\n\
        a=sendrecv\r\n";
    assert_eq!(text, expected);

    let address = "2001:db8::1".parse().unwrap();
    let formats = Formats::to_offer(None, false);
    let origin = Origin {
        address,
        ..origin()
    };
    let text = write(&origin, &Ours { formats, length }, None);
    assert!(text.contains("c=IN IP6 2001:db8::1\r\n"), "{text}");
}

#[test]
fn codecs_in_the_order_of_the_phone() {
    // Numbers without an explanation.
    assert_eq!(formats("5004 RTP/AVP 0 8"), [(0, PCMU), (8, PCMA)]);
    assert_eq!(formats("5004 RTP/AVP 8 0"), [(8, PCMA), (0, PCMU)]);
    // A phone that can do a lot.
    let many = "5004 RTP/AVP 107 9 18 8 3 0 98 96 13\n\
        a=rtpmap:107 opus/48000/2\n\
        a=fmtp:107 useinbandfec=1\n\
        a=rtpmap:9 G722/8000\n\
        a=rtpmap:18 G729/8000\n\
        a=fmtp:18 annexb=no\n\
        a=rtpmap:8 PCMA/8000\n\
        a=rtpmap:0 PCMU/8000\n\
        a=rtpmap:98 telephone-event/48000\n\
        a=rtpmap:96 telephone-event/8000\n\
        a=rtpmap:13 CN/8000";
    assert_eq!(formats(many), [(8, PCMA), (0, PCMU), (96, DIGITS)]);
}

#[test]
fn explanations_of_numbers() {
    for name in ["PCMA/8000", "pcma/8000", "PCMA/8000/1", " PCMA/8000 "] {
        let text = format!("5004 RTP/AVP 97 0\na=rtpmap:97 {name}");
        assert_eq!(formats(&text), [(97, PCMA), (0, PCMU)], "{name}");
    }
    for name in ["PCMA/16000", "PCMA/8000/2", "PCMA", "PCMAX/8000", "PCMA/"] {
        let text = format!("5004 RTP/AVP 97 0\na=rtpmap:97 {name}");
        assert_eq!(formats(&text), [(0, PCMU)], "{name}");
    }
    // An explanation counts more than what a number usually means.
    let turned = "5004 RTP/AVP 0 8\na=rtpmap:0 PCMA/8000\na=rtpmap:8 G729/8000";
    assert_eq!(formats(turned), [(0, PCMA)]);
    // Odd ones are left out.
    let odd = "5004 RTP/AVP 0 128 300 x -1\n\
        a=rtpmap:128 PCMA/8000\na=rtpmap:300 PCMA/8000\na=rtpmap:\na=rtpmap:8\na=rtpmap:x PCMA/8000";
    assert_eq!(formats(odd), [(0, PCMU)]);
    // Each codec once.
    let double = "5004 RTP/AVP 0 0 97 8 98 99\n\
        a=rtpmap:97 PCMU/8000\na=rtpmap:98 telephone-event/8000\na=rtpmap:99 telephone-event/8000";
    assert_eq!(formats(double), [(0, PCMU), (8, PCMA), (98, DIGITS)]);
}

#[test]
fn an_explanation_belongs_to_its_own_stream() {
    let text = sound("5004 RTP/AVP 97\nm=audio 5006 RTP/AVP 97 0\na=rtpmap:97 PCMA/8000");
    let theirs = read(&text).unwrap();
    assert_eq!(theirs.port, 5006);
    assert_eq!(theirs.formats.0, [(97, PCMA), (0, PCMU)]);
}

#[test]
fn where_reports_go() {
    let port = |rest: &str| read(&sound(rest)).unwrap().reports_port;
    assert_eq!(port("5004 RTP/AVP 0"), Some(5005));
    assert_eq!(port("5004/2 RTP/AVP 0"), Some(5005));
    assert_eq!(port("5004 RTP/AVP 0\na=rtcp:6000"), Some(6000));
    let with_address = "5004 RTP/AVP 0\na=rtcp:6000 IN IP4 8.8.8.8";
    assert_eq!(port(with_address), Some(6000));
    assert_eq!(port("5004 RTP/AVP 0\na=rtcp:0"), Some(5005));
    assert_eq!(port("5004 RTP/AVP 0\na=rtcp:70000"), Some(5005));
    assert_eq!(port("65535 RTP/AVP 0"), None);
}

#[test]
fn length_of_packets() {
    let length = |rest: &str| {
        let text = sound(&format!("5004 RTP/AVP 0\n{rest}"));
        read(&text).unwrap().length
    };
    assert_eq!(length(""), 20);
    for (text, expected) in [("10", 10), ("20", 20), ("30", 30), ("40", 40), ("100", 100)] {
        assert_eq!(length(&format!("a=ptime:{text}")), expected);
    }
    for odd in ["0", "5", "101", "300", "-20", "x", "", "20.5"] {
        assert_eq!(length(&format!("a=ptime:{odd}")), 20, "{odd}");
    }
    assert_eq!(length("a=ptime:30\na=maxptime:20"), 20);
    assert_eq!(length("a=maxptime:10"), 10);
    assert_eq!(length("a=ptime:30\na=maxptime:150"), 30);
}

#[test]
fn directions_and_their_answers() {
    for (theirs, sends, hears, ours) in [
        ("sendrecv", true, true, "sendrecv"),
        ("sendonly", true, false, "recvonly"),
        ("recvonly", false, true, "sendonly"),
        ("inactive", false, false, "inactive"),
    ] {
        let expected = Direction { sends, hears };
        let at_the_stream = sound(&format!("5004 RTP/AVP 0\na={theirs}"));
        let at_the_top = at_the_stream.replace("t=0 0\n", &format!("t=0 0\na={theirs}\n"));
        let at_the_top = at_the_top.replace(&format!("RTP/AVP 0\na={theirs}"), "RTP/AVP 0");
        for text in [at_the_stream, at_the_top] {
            assert_eq!(read(&text).unwrap().direction, expected, "{text}");
            assert!(answer(&text, None).ends_with(&format!("a={ours}\r\n")));
        }
    }
    let both = sound("5004 RTP/AVP 0\na=sendrecv").replace("t=0 0", "t=0 0\na=inactive");
    assert_eq!(read(&both).unwrap().direction, Direction::BOTH);
}

#[test]
fn on_hold_the_old_way() {
    let on_hold = Direction {
        sends: true,
        hears: false,
    };
    let at_the_stream = sound("5004 RTP/AVP 0\nc=IN IP4 0.0.0.0");
    let at_the_top = sound("5004 RTP/AVP 0").replace("c=IN IP4 192.168.1.20", "c=IN IP4 0.0.0.0");
    for text in [&at_the_stream, &at_the_top] {
        assert_eq!(read(text).unwrap().direction, on_hold, "{text}");
        assert!(answer(text, None).contains("a=recvonly\r\n"));
    }
    // The address of the stream counts more.
    let not_held = at_the_top + "c=IN IP4 192.168.1.20\n";
    assert_eq!(read(&not_held).unwrap().direction, Direction::BOTH);
    // An address that we cannot read does no harm.
    for address in ["IN IP4 phone.example.com", "IN IP4 224.2.1.1/127", "", "IN"] {
        let text = sound(&format!("5004 RTP/AVP 0\nc={address}"));
        assert_eq!(read(&text).unwrap().direction, Direction::BOTH);
    }
}

#[test]
fn the_address_for_sound() {
    let address = |text: &str| read(text).unwrap().address.map(|ip| ip.to_string());
    let at_the_top = sound("5004 RTP/AVP 0");
    let some = |ip: &str| Some(ip.to_owned());
    assert_eq!(address(&at_the_top), some("192.168.1.20"));
    for (line, expected) in [
        ("IN IP4 192.168.1.31", some("192.168.1.31")),
        ("IN IP4 224.2.1.1/127", some("224.2.1.1")),
        ("IN IP6 fd00::1", some("fd00::1")),
        // An IPv4 address counts as what it is.
        ("IN IP6 ::ffff:192.168.1.31", some("192.168.1.31")),
        // The one at the top is not for this stream, even if we cannot read its own.
        ("IN IP4 phone.example.com", None),
        ("", None),
    ] {
        let text = format!("{at_the_top}c={line}\r\n");
        assert_eq!(address(&text), expected, "{line}");
    }
    assert_eq!(address("v=0\r\nm=audio 5004 RTP/AVP 0\r\n"), None);
}

#[test]
fn an_answer_refuses_all_other_streams_in_their_places() {
    let offer = "v=0\r\n\
        o=phone 1 1 IN IP4 192.168.1.20\r\n\
        s=A call\r\n\
        c=IN IP4 192.168.1.20\r\n\
        t=0 0\r\n\
        m=video 5010 RTP/AVP 99 34\r\n\
        a=rtpmap:99 H264/90000\r\n\
        m=audio 5004 RTP/SAVP 0 8\r\n\
        a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:x\r\n\
        m=audio 0 RTP/AVP 0\r\n\
        m=audio 5004 RTP/AVPF 18 8 0 96\r\n\
        a=rtpmap:96 telephone-event/8000\r\n\
        a=sendonly\r\n\
        m=audio 5020 RTP/AVP 0\r\n\
        m=image 5030 udptl t38\r\n\
        a=T38FaxVersion:0\r\n\
        m=application 9 UDP/BFCP\r\n";
    let answer = answer(offer, None);
    let expected = [
        "m=video 0 RTP/AVP 99",
        "m=audio 0 RTP/SAVP 0",
        "m=audio 0 RTP/AVP 0",
        "m=audio 10000 RTP/AVPF 8 0 96",
        "m=audio 0 RTP/AVP 0",
        "m=image 0 udptl t38",
        "m=application 0 UDP/BFCP 0",
    ];
    assert_eq!(streams(&answer), expected);
    let ours = "m=audio 10000 RTP/AVPF 8 0 96\r\n\
        a=rtpmap:8 PCMA/8000\r\n\
        a=rtpmap:0 PCMU/8000\r\n\
        a=rtpmap:96 telephone-event/8000\r\n\
        a=fmtp:96 0-15\r\n\
        a=ptime:20\r\n\
        a=recvonly\r\n\
        m=audio 0";
    assert!(answer.contains(ours), "{answer}");
}

/// RFC 3264, section 8: a later offer has every stream of the earlier ones, in the same order.
#[test]
fn a_later_offer_of_ours_refuses_the_same_streams_again() {
    let offer = "v=0\r\n\
        o=phone 1 1 IN IP4 192.168.1.20\r\n\
        s=A call\r\n\
        c=IN IP4 192.168.1.20\r\n\
        t=0 0\r\n\
        m=video 5010 RTP/AVP 99 34\r\n\
        a=rtpmap:99 H264/90000\r\n\
        a=mid:film\r\n\
        m=audio 5004 RTP/AVPF 8 0\r\n\
        a=sendonly\r\n\
        m=image 5030 udptl t38\r\n";
    let theirs = read(offer).unwrap();
    let formats = Formats::to_offer(None, false);
    let ours = Ours {
        formats,
        length: 20,
    };
    let again = super::write_again(&origin(), &ours, &theirs, None);
    let expected = [
        "m=video 0 RTP/AVP 99",
        "m=audio 10000 RTP/AVPF 8 0 101",
        "m=image 0 udptl t38",
    ];
    assert_eq!(streams(&again), expected);
    // It is an offer, so it asks for both ways, whatever the phone wanted last. And a desk phone
    // is told no names.
    assert!(again.contains("a=sendrecv\r\n"), "{again}");
    assert!(
        !again.contains("a=mid") && !again.contains("sendonly"),
        "{again}"
    );

    // The phone answers in the same places, and the offer after that has them as well.
    let answer = again.replace("m=audio 10000", "m=audio 5004");
    let theirs = read(&answer).unwrap();
    let again = super::write_again(&origin(), &ours, &theirs, None);
    assert_eq!(streams(&again), expected);

    // The first offer of ours has one stream, and so has every later one to such a phone.
    let theirs = read(&sound("5004 RTP/AVP 8")).unwrap();
    let again = super::write_again(&origin(), &ours, &theirs, None);
    assert_eq!(again, write(&origin(), &ours, None));
}

#[test]
fn what_we_cannot_use() {
    for (rest, why) in [
        // Only codecs that we do not have.
        (
            "5004 RTP/AVP 18 9\na=rtpmap:9 G722/8000",
            Unusable::NoCommonCodec,
        ),
        // Digits alone are no call.
        (
            "5004 RTP/AVP 101\na=rtpmap:101 telephone-event/8000",
            Unusable::NoCommonCodec,
        ),
        ("0 RTP/AVP 0 8", Unusable::NoCommonCodec),
        ("5004 RTP/SAVP 0 8", Unusable::NoCommonCodec),
        ("5004 RTP/AVP", Unusable::NoCommonCodec),
        ("5004", Unusable::Malformed),
        ("70000 RTP/AVP 0", Unusable::Malformed),
        ("-1 RTP/AVP 0", Unusable::Malformed),
        ("x RTP/AVP 0", Unusable::Malformed),
        // The second stream is broken, so an answer could not have a line for it.
        ("5004 RTP/AVP 0\nm=video", Unusable::Malformed),
    ] {
        assert_eq!(read(&sound(rest)), Err(why), "{rest}");
    }
    for text in [
        "",
        "\r\n",
        "hello",
        "v=1\nm=audio 5004 RTP/AVP 0",
        "m=audio 5004 RTP/AVP 0",
        "v=0",
        "v=0\ns=no streams\n",
    ] {
        assert_eq!(read(text), Err(Unusable::Malformed), "{text}");
    }
}

#[test]
fn line_ends_and_unknown_lines() {
    let theirs = read(&sound("5004 RTP/AVP 0 8\na=ptime:30")).unwrap();
    let odd = "\r\nv=0  \r\no\r\n=\r\nz\r\nx=?\r\n\r\nm=audio  5004 \t rtp/avp 0  8 \r\n\
        c=IN  IP4 \t192.168.1.20 \r\na=ptime:30 \r\na=\r\na\r\nb=AS:64\r\na=what:is this\r\n\r\n";
    assert_eq!(read(odd), Ok(theirs));
}

/// A vertical tab is a space in Unicode, but not in ASCII. If only one end of our parser takes it for
/// one, we cannot read the line with which we refuse such a stream.
#[test]
fn the_same_characters_are_spaces_everywhere() {
    let offer = "v=0\r\nm=x 1 \u{b} \u{b} 9\r\nm=audio 5004 RTP/AVP 8\r\n";
    let answer = answer(offer, None);
    let expected = ["m=x 0 \u{b} \u{b}", "m=audio 10000 RTP/AVP 8"];
    assert_eq!(streams(&answer), expected);
    assert_eq!(read(&answer).unwrap().port, 10000);
}

#[test]
fn offers_have_both_kinds_of_g711_and_else_only_what_the_other_phone_can_do() {
    let known = |rest: &str| read(&sound(rest)).unwrap().formats;
    let like = |rest: &str| Formats::to_offer(Some(&known(rest)), false).0;
    // With the numbers that we always use, and the sound first.
    let digits = "a=rtpmap:96 telephone-event/8000";
    let all = like(&format!("5004 RTP/AVP 96 0 8\n{digits}"));
    assert_eq!(all, [(0, PCMU), (8, PCMA), (101, DIGITS)]);
    assert_eq!(like("5004 RTP/AVP 8"), [(8, PCMA), (0, PCMU)]);
    assert_eq!(like("5004 RTP/AVP 0"), [(0, PCMU), (8, PCMA)]);
    // It can have keys all the same.
    let offer = Formats::to_offer(Some(&known("5004 RTP/AVP 0")), true);
    assert_eq!(offer.0, [(0, PCMU), (8, PCMA), (101, DIGITS)]);
}

/// Two codecs count as one only if we can turn each of them into the other.
#[test]
fn what_counts_as_one_is_what_we_exchange() {
    for one in Codec::ALL {
        for other in Codec::ALL {
            let is_exchanged = Converter::new(one, other).is_some();
            assert_eq!(one.counts_as(other), is_exchanged, "{one:?} {other:?}");
        }
    }
}

#[test]
fn an_answer_has_all_that_both_can_do() {
    let known = |list: &[(u8, Codec)]| Formats(list.to_vec());
    let offered = known(&[(0, PCMU), (97, PCMA), (96, DIGITS)]);
    let answer = |like: &[(u8, Codec)], before: Option<&Formats>| {
        Formats::to_answer(&offered, Some(&known(like)), before).map(|formats| formats.0)
    };
    let both = [(8, PCMA), (0, PCMU), (101, DIGITS)];
    // In the order of the phone that answered, with the numbers of the one that called.
    let expected = vec![(97, PCMA), (0, PCMU), (96, DIGITS)];
    assert_eq!(answer(&both, None), Some(expected));
    assert_eq!(answer(&[(0, PCMU)], None), Some(vec![(0, PCMU)]));
    assert_eq!(answer(&[(101, DIGITS)], None), None);
    // Sound comes first. Whoever takes the first one could not talk otherwise.
    let expected = vec![(0, PCMU), (96, DIGITS)];
    let answered = answer(&[(101, DIGITS), (0, PCMU)], None);
    assert_eq!(answered, Some(expected));
    // What we have said first stays there if it can.
    let before = known(&[(0, PCMU), (96, DIGITS)]);
    let expected = vec![(0, PCMU), (97, PCMA), (96, DIGITS)];
    assert_eq!(answer(&both, Some(&before)), Some(expected.clone()));
    // The keys stay as well, but no other codec.
    let expected_keys = vec![(97, PCMA), (96, DIGITS)];
    assert_eq!(answer(&[(8, PCMA)], Some(&before)), Some(expected_keys));
    let without = known(&[(0, PCMU)]);
    assert_eq!(answer(&[(8, PCMA)], Some(&without)), Some(vec![(97, PCMA)]));
    // Without another phone, the order of the offer counts.
    let alone = Formats::to_answer(&offered, None, None).unwrap().0;
    assert_eq!(alone, expected);
    // If each has only one kind of G.711, and not the same one, this phone keeps its own.
    let offered = known(&[(96, DIGITS), (97, PCMA)]);
    let answer = Formats::to_answer(&offered, Some(&known(&[(0, PCMU), (101, DIGITS)])), None);
    assert_eq!(answer, Some(known(&[(97, PCMA), (96, DIGITS)])));
    // Whoever does not offer keys any more has none.
    let answer = Formats::to_answer(&without, Some(&before), Some(&before));
    assert_eq!(answer, Some(without));
}

fn words() -> impl Strategy<Value = String> {
    let word = prop::sample::select(vec![
        "0",
        "8",
        "18",
        "96",
        "101",
        "128",
        "x",
        "5004",
        "4/2",
        "IN",
        "IP4",
        "0.0.0.0",
        "::",
        "-",
        "192.168.1.20",
        "PCMA/8000",
        "pcmu/8000/1",
        "telephone-event/8000",
        "\u{e4}",
        "\t",
        "t38",
    ]);
    prop::collection::vec(word, 0..6).prop_map(|words| words.join(" "))
}

/// Lines that phones send, whole and broken.
fn line() -> impl Strategy<Value = String> {
    let start = prop::sample::select(vec![
        "a=rtpmap:",
        "a=rtpmap:96 ",
        "a=ptime:",
        "a=maxptime:",
        "a=rtcp:",
        "a=sendonly",
        "a=inactive",
        "a=",
        "c=",
        "c=IN IP4 ",
        "v=0",
        "b=",
        "",
        "=",
    ]);
    (start, words()).prop_map(|(start, words)| start.to_owned() + &words)
}

/// The start of a stream. Only the numbers of its codecs can be broken.
fn stream() -> impl Strategy<Value = String> {
    let start = prop::sample::select(vec![
        "m=audio 5004 RTP/AVP ",
        "m=audio 65535 rtp/avpf ",
        "m=audio 5004 RTP/SAVP ",
        "m=audio 0 RTP/AVP ",
        "m=video 5006/2 RTP/AVP ",
        "m=image 5008 udptl ",
        "m=\u{e4} 1 - ",
    ]);
    (start, words()).prop_map(|(start, words)| start.to_owned() + &words)
}

proptest! {
    #[test]
    fn any_text_is_read_or_refused(text in any::<String>()) {
        let _ = read(&text);
        let _ = read(&format!("v=0\n{text}"));
        let _ = read(&format!("v=0\nm=audio 5004 RTP/AVP 0 {text}"));
    }

    #[test]
    fn any_mix_of_lines_is_read_or_refused(
        lines in prop::collection::vec(prop_oneof![
            line(), stream(), words(), words().prop_map(|words| format!("m={words}")),
        ], 0..20),
    ) {
        let _ = read(&format!("v=0\n{}", lines.join("\n")));
    }

    /// An answer has a line for each stream of the offer, and only ours is open. What we write, we
    /// can read.
    #[test]
    fn answers_follow_their_offers(
        before in prop::collection::vec(prop_oneof![3 => line(), 1 => stream()], 0..12),
        after in prop::collection::vec(prop_oneof![3 => line(), 1 => stream()], 0..12),
    ) {
        // One that works, so that there is an answer.
        let (before, after) = (before.join("\r\n"), after.join("\r\n"));
        let offer = format!("v=0\r\n{before}\r\nm=audio 5004 RTP/AVP 0 97 8\r\n{after}\r\n");
        let Ok(theirs) = read(&offer) else {
            // Only an explanation that takes every codec away does this.
            prop_assert!(after.contains("a=rtpmap:"), "{}", offer);
            return Ok(());
        };
        let formats = Formats::to_answer(&theirs.formats, None, None).unwrap();
        prop_assert!(formats.0.iter().all(|format| theirs.formats.0.contains(format)));
        prop_assert_eq!(formats.0.len(), theirs.formats.0.len());
        let ours = Ours { formats, length: theirs.length };
        let answer = write(&origin(), &ours, Some(&theirs));

        let (asked, told) = (streams(&offer), streams(&answer));
        prop_assert_eq!(asked.len(), told.len());
        for (asked, told) in asked.iter().zip(&told) {
            prop_assert_eq!(asked[2..].split_ascii_whitespace().next(), told[2..].split(' ').next());
        }
        let open = told.iter().filter(|line| line.split(' ').nth(1) != Some("0"));
        prop_assert_eq!(open.count(), 1);

        let back = read(&answer).unwrap();
        prop_assert_eq!(back.formats, ours.formats);
        prop_assert_eq!(back.port, 10000);
        prop_assert_eq!(back.length, ours.length);
        prop_assert_eq!(back.direction, theirs.direction.mirrored());
    }
}
