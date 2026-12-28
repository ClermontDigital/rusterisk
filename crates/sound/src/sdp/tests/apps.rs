//! What apps and browsers say, and what they are told.

use super::*;

const PRINT: &str = "12:34:56:78:9A:BC:DE:F0:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:01:02:03:04:05:06:07:08";

/// As Chrome says it when it calls somebody.
fn chrome() -> String {
    format!(
        "v=0\r\n\
         o=- 4611731400430051336 2 IN IP4 127.0.0.1\r\n\
         s=-\r\n\
         t=0 0\r\n\
         a=group:BUNDLE 0\r\n\
         a=extmap-allow-mixed\r\n\
         a=msid-semantic: WMS 5c1e\r\n\
         m=audio 9 UDP/TLS/RTP/SAVPF 111 63 9 0 8 13 110 126\r\n\
         c=IN IP4 0.0.0.0\r\n\
         a=rtcp:9 IN IP4 0.0.0.0\r\n\
         a=ice-ufrag:F7gI\r\n\
         a=ice-pwd:x9cml/YzichV2+XlhiMu8g12\r\n\
         a=ice-options:trickle\r\n\
         a=fingerprint:sha-256 {PRINT}\r\n\
         a=setup:actpass\r\n\
         a=mid:0\r\n\
         a=extmap:1 urn:ietf:params:rtp-hdrext:ssrc-audio-level\r\n\
         a=sendrecv\r\n\
         a=msid:5c1e 77aa\r\n\
         a=rtcp-mux\r\n\
         a=rtcp-rsize\r\n\
         a=rtpmap:111 opus/48000/2\r\n\
         a=rtcp-fb:111 transport-cc\r\n\
         a=fmtp:111 minptime=10;useinbandfec=1\r\n\
         a=rtpmap:63 red/48000/2\r\n\
         a=fmtp:63 111/111\r\n\
         a=rtpmap:9 G722/8000\r\n\
         a=rtpmap:0 PCMU/8000\r\n\
         a=rtpmap:8 PCMA/8000\r\n\
         a=rtpmap:13 CN/8000\r\n\
         a=rtpmap:110 telephone-event/48000\r\n\
         a=rtpmap:126 telephone-event/8000\r\n\
         a=ssrc:1741025103 cname:8xqW\r\n"
    )
}

/// As Firefox says it. Much of it stands in front of all streams.
fn firefox() -> String {
    format!(
        "v=0\r\n\
         o=mozilla...THIS_IS_SDPARTA-99.0 5711 0 IN IP4 0.0.0.0\r\n\
         s=-\r\n\
         t=0 0\r\n\
         a=sendrecv\r\n\
         a=fingerprint:sha-256 {PRINT}\r\n\
         a=group:BUNDLE 0\r\n\
         a=ice-options:trickle\r\n\
         a=msid-semantic:WMS *\r\n\
         m=audio 9 UDP/TLS/RTP/SAVPF 109 9 0 8 101\r\n\
         c=IN IP4 0.0.0.0\r\n\
         a=sendrecv\r\n\
         a=extmap:1 urn:ietf:params:rtp-hdrext:ssrc-audio-level\r\n\
         a=fmtp:109 maxplaybackrate=48000;stereo=1;useinbandfec=1\r\n\
         a=fmtp:101 0-15\r\n\
         a=ice-pwd:0f3c9b1d2e4a5f60718293a4b5c6d7e8\r\n\
         a=ice-ufrag:9f8e7d6c\r\n\
         a=mid:0\r\n\
         a=rtcp-mux\r\n\
         a=rtpmap:109 opus/48000/2\r\n\
         a=rtpmap:9 G722/8000/1\r\n\
         a=rtpmap:0 PCMU/8000\r\n\
         a=rtpmap:8 PCMA/8000\r\n\
         a=rtpmap:101 telephone-event/8000/1\r\n\
         a=setup:actpass\r\n"
    )
}

fn read(text: &str) -> Result<Theirs, Unusable> {
    super::super::read(text, By::App)
}

fn words() -> Words {
    Words {
        name: "ourname1".into(),
        password: "ourpasswordof24signs/123".into(),
    }
}

fn print() -> Print {
    Print::read(PRINT).unwrap()
}

/// As Chrome says it with a camera.
fn with_camera() -> String {
    let sound = chrome().replace("a=group:BUNDLE 0\r\n", "a=group:BUNDLE 0 1\r\n");
    format!(
        "{sound}\
         m=video 9 UDP/TLS/RTP/SAVPF 96 97\r\n\
         c=IN IP4 0.0.0.0\r\n\
         a=mid:1\r\n\
         a=sendrecv\r\n\
         a=rtcp-mux\r\n\
         a=rtpmap:96 VP8/90000\r\n"
    )
}

/// What we say to one whose offer this is.
fn write(offer: Option<&Theirs>, also: Option<&str>) -> String {
    say(offer, also, false)
}

/// What we offer to one who said this last.
fn write_again(last: &Theirs) -> String {
    say(Some(last), None, true)
}

fn say(theirs: Option<&Theirs>, also: Option<&str>, is_again: bool) -> String {
    let offer = theirs.filter(|_| !is_again);
    let formats = match offer {
        Some(offer) => Formats::to_answer(&offer.formats, None, None).unwrap(),
        None => Formats::to_offer(None, false),
    };
    let origin = Origin {
        address: "203.0.113.1".parse().unwrap(),
        port: 3478,
        ..origin()
    };
    let words = words();
    let seal = Seal {
        words: &words,
        print: print(),
        also: also.map(|also| also.parse().unwrap()),
    };
    let ours = Ours {
        formats,
        length: 20,
    };
    match theirs.filter(|_| is_again) {
        Some(last) => super::super::write_again(&origin, &ours, last, Some(seal)),
        None => super::super::write(&origin, &ours, offer, Some(seal)),
    }
}

/// A browser looks for each name of its offer in the answer, and takes none that leaves one out.
#[test]
fn a_stream_that_is_refused_keeps_its_name() {
    let theirs = read(&with_camera()).unwrap();
    let answer = write(Some(&theirs), None);
    let end = "a=end-of-candidates\r\nm=video 0 UDP/TLS/RTP/SAVPF 96\r\na=mid:1\r\n";
    assert!(answer.ends_with(end), "{answer}");
    // Only ours is on the one way.
    assert!(answer.contains("a=group:BUNDLE 0\r\nm=audio"), "{answer}");
    assert_eq!(answer.matches("a=mid:").count(), 2);

    // The same with the camera first and names of another kind.
    let text = with_camera();
    let (start, streams) = text.split_at(text.find("m=audio").unwrap());
    let (sound, film) = streams.split_at(streams.find("m=video").unwrap());
    let text = format!("{start}{film}{sound}");
    let text = text.replace("a=mid:1\r\n", "a=mid:film\r\n");
    let text = text.replace("a=mid:0\r\n", "a=mid:sound\r\n");
    let text = text.replace("BUNDLE 0 1\r\n", "BUNDLE film sound\r\n");
    let theirs = read(&text).unwrap();
    let answer = write(Some(&theirs), None);
    let begin = "a=group:BUNDLE sound\r\n\
        m=video 0 UDP/TLS/RTP/SAVPF 96\r\n\
        a=mid:film\r\n\
        m=audio 3478 UDP/TLS/RTP/SAVPF 0 8 126\r\n";
    assert!(answer.contains(begin), "{answer}");
    assert!(answer.contains("a=ptime:20\r\na=sendrecv\r\na=mid:sound\r\n"));

    // A later offer of ours has the same streams with the same names.
    let again = write_again(&theirs);
    let begin = begin.replace("0 8 126", "8 0 101");
    assert!(again.contains(&begin), "{again}");
    assert!(again.contains("a=sendrecv\r\na=mid:sound\r\na=rtcp-mux\r\na=setup:actpass\r\n"));
    assert_eq!(again.matches("a=mid:").count(), 2);

    // After an answer that named nothing, ours has the usual name again.
    let plain = chrome().replace("a=mid:0\r\n", "");
    let again = write_again(&read(&plain).unwrap());
    assert!(again.contains("a=group:BUNDLE 0\r\nm=audio"), "{again}");
    assert!(again.contains("a=mid:0\r\n"), "{again}");
}

#[test]
fn browsers_say_what_we_need() {
    for (text, name, password, digits) in [
        (chrome(), "F7gI", "x9cml/YzichV2+XlhiMu8g12", 126),
        (
            firefox(),
            "9f8e7d6c",
            "0f3c9b1d2e4a5f60718293a4b5c6d7e8",
            101,
        ),
    ] {
        let theirs = read(&text).unwrap();
        assert_eq!(theirs.formats.0, [(0, PCMU), (8, PCMA), (digits, DIGITS)]);
        // Nowhere is where a browser is before it has looked, and it hears all the same.
        assert_eq!(theirs.direction, Direction::BOTH);
        let sealed = theirs.sealed.unwrap();
        assert_eq!(sealed.words.name, name);
        assert_eq!(sealed.words.password, password);
        assert_eq!(sealed.print, print());
        assert_eq!(
            (sealed.name.as_deref(), sealed.is_bundled),
            (Some("0"), true)
        );
        // For a desk phone that is nothing.
        assert_eq!(super::read(&text), Err(Unusable::NoCommonCodec));
    }
    assert_eq!(read(&sound("5004 RTP/AVP 8")), Err(Unusable::NoCommonCodec));
}

#[test]
fn the_answer_for_a_browser() {
    let theirs = read(&chrome()).unwrap();
    let expected = format!(
        "v=0\r\n\
         o=- 7 1 IN IP4 203.0.113.1\r\n\
         s=-\r\n\
         c=IN IP4 203.0.113.1\r\n\
         t=0 0\r\n\
         a=ice-lite\r\n\
         a=group:BUNDLE 0\r\n\
         m=audio 3478 UDP/TLS/RTP/SAVPF 0 8 126\r\n\
         a=rtpmap:0 PCMU/8000\r\n\
         a=rtpmap:8 PCMA/8000\r\n\
         a=rtpmap:126 telephone-event/8000\r\n\
         a=fmtp:126 0-15\r\n\
         a=ptime:20\r\n\
         a=sendrecv\r\n\
         a=mid:0\r\n\
         a=rtcp-mux\r\n\
         a=setup:passive\r\n\
         a=fingerprint:sha-256 {PRINT}\r\n\
         a=ice-ufrag:ourname1\r\n\
         a=ice-pwd:ourpasswordof24signs/123\r\n\
         a=candidate:1 1 udp 2130706431 203.0.113.1 3478 typ host\r\n\
         a=end-of-candidates\r\n"
    );
    assert_eq!(write(Some(&theirs), None), expected);
}

/// A browser that is called takes only an offer that leaves it open who begins the handshake.
#[test]
fn an_offer_for_an_app() {
    let text = write(None, Some("192.168.1.10"));
    let lines: Vec<&str> = text.lines().collect();
    for expected in [
        "a=group:BUNDLE 0",
        "m=audio 3478 UDP/TLS/RTP/SAVPF 8 0 101",
        "a=mid:0",
        "a=setup:actpass",
        "a=candidate:1 1 udp 2130706431 203.0.113.1 3478 typ host",
        "a=candidate:2 1 udp 2130706175 192.168.1.10 3478 typ host",
    ] {
        assert!(lines.contains(&expected), "{expected} is not in {text}");
    }
}

/// Without a name for the stream, or without a group, the answer has none.
#[test]
fn the_answer_names_what_the_offer_has_named() {
    let without = |line: &str| chrome().replace(&format!("{line}\r\n"), "");
    let answer = |offer: &str| write(Some(&read(offer).unwrap()), None);
    let answered = answer(&without("a=group:BUNDLE 0"));
    assert!(answered.contains("a=mid:0\r\n") && !answered.contains("a=group"));
    let answered = answer(&without("a=mid:0"));
    assert!(!answered.contains("a=mid") && !answered.contains("a=group"));
}

/// Everything here would leave sound that anybody can hear or change, or no sound at all.
#[test]
fn what_an_app_must_not_leave_out() {
    for (from, to) in [
        ("a=rtcp-mux\r\n", ""),
        ("a=ice-ufrag:F7gI\r\n", ""),
        ("a=ice-ufrag:F7gI\r\n", "a=ice-ufrag:F7\r\n"),
        ("a=ice-ufrag:F7gI\r\n", "a=ice-ufrag:F7gI:\r\n"),
        ("a=ice-pwd:x9cml/YzichV2+XlhiMu8g12\r\n", ""),
        (
            "a=ice-pwd:x9cml/YzichV2+XlhiMu8g12\r\n",
            "a=ice-pwd:x9cml\r\n",
        ),
        ("a=fingerprint:sha-256", "a=fingerprint:sha-1"),
        ("a=fingerprint:sha-256 12:34", "a=fingerprint:sha-256 34"),
        ("a=fingerprint:sha-256 12:34", "a=fingerprint:sha-256 1G:34"),
        // It would wait for us to begin, and we never do.
        ("a=setup:actpass", "a=setup:passive"),
        ("UDP/TLS/RTP/SAVPF", "RTP/SAVPF"),
        ("UDP/TLS/RTP/SAVPF", "RTP/AVP"),
    ] {
        let text = chrome().replacen(from, to, 1);
        assert_ne!(text, chrome(), "{from}");
        assert_eq!(read(&text), Err(Unusable::NoCommonCodec), "{from} {to}");
    }
}

/// On hold it says so. The address alone does not mean it.
#[test]
fn a_browser_holds_the_call() {
    for (word, sends, hears) in [("sendonly", true, false), ("inactive", false, false)] {
        let text = chrome().replace("a=sendrecv", &format!("a={word}"));
        let theirs = read(&text).unwrap();
        assert_eq!(theirs.direction, Direction { sends, hears });
    }
}

proptest! {
    /// Whatever it says, it gets an answer line for line or a no, and never a panic.
    #[test]
    fn anything_from_an_app(
        lines in prop::collection::vec(prop_oneof![
            4 => (0..34_usize).prop_map(Ok),
            1 => "[ -~]{0,30}".prop_map(Err),
        ], 0..60),
    ) {
        let all = chrome();
        let known: Vec<&str> = all.lines().collect();
        let mut text = String::from("v=0\r\n");
        for line in &lines {
            text.push_str(match line {
                Ok(at) => known[at % known.len()],
                Err(other) => other,
            });
            text.push_str("\r\n");
        }
        if let Ok(theirs) = read(&text) {
            let answer = write(Some(&theirs), None);
            prop_assert_eq!(streams(&answer).len(), streams(&text).len());
            prop_assert!(answer.lines().all(|line| line.as_bytes().get(1) == Some(&b'=')));
        }
    }
}
