use link::{TrunkPassword, TrunkSignIn, sample};
use types::{EMERGENCY_NUMBERS, Secret};

use super::*;
use crate::message::{Parsed, parse};

const MAIN: &str = "+61733334444";
const SECOND: &str = "+61733335555";
/// None of the site.
const OTHER: &str = "0733336666";

/// The first line, `To`, and what comes with it.
fn call(uri: &str, to: &str, more: &str) -> Request {
    let text = format!(
        "INVITE {uri} SIP/2.0\r\nVia: SIP/2.0/UDP a;branch=z9hG4bK1\r\nTo: {to}\r\n\
         Call-ID: 3\r\nCSeq: 4 INVITE\r\n{more}\r\n"
    );
    match parse(text.as_bytes(), None) {
        Ok(Parsed::Request(request)) => *request,
        other => panic!("{other:?} for {text}"),
    }
}

/// Its line signs in with this name.
fn site(user: &str) -> Site {
    let mut site = sample::small();
    site.trunks[0].sign_in = Some(TrunkSignIn {
        user: user.into(),
        password: TrunkPassword::This(Secret::parse("example").unwrap()),
        register: true,
    });
    site
}

/// Which of ours it is, and what was named otherwise.
fn found(site: &Site, uri: &str, to: &str) -> (String, Option<String>) {
    let request = call(uri, to, "From: <sip:0491570156@b>;tag=1\r\n");
    let CalledNumber { ours, unknown } = called(&request, &site.trunks[0], site);
    let unknown = unknown.map(|number| number.as_str().to_owned());
    (ours.as_str().to_owned(), unknown)
}

#[test]
fn which_of_our_numbers() {
    let site = site("line7");
    for (uri, to, ours, unknown) in [
        // In the first line, in each form that providers have.
        ("sip:0733335555@a", "<sip:0733334444@b>", SECOND, None),
        ("sip:733335555@a", "<sip:0733334444@b>", SECOND, None),
        ("sip:61733335555@a", "<sip:0733334444@b>", SECOND, None),
        ("sip:+61733335555@a", "<sip:0733334444@b>", SECOND, None),
        ("sip:%2B61733335555@a:5062", "<sip:x@b>", SECOND, None),
        ("sip:33335555;x=y@a;user=phone", "<sip:x@b>", SECOND, None),
        ("tel:+61-7-3333-5555", "<sip:x@b>", SECOND, None),
        // It was passed on to us, so `To` has the number that was called at first.
        ("sip:0733335555@a", "<sip:0733336666@b>", SECOND, None),
        // The name that signs in, or no number at all.
        ("sip:line7@a", "<sip:0733335555@b>", SECOND, None),
        ("sip:line7@a", "\"Us\" <tel:+61733335555>", SECOND, None),
        ("sip:line7@a", "sip:0733335555@b", SECOND, None),
        ("sip:a", "<sip:0733335555@b>", SECOND, None),
        ("sip:0733336666@a", "<sip:0733335555@b>", SECOND, None),
        // Nowhere.
        ("sip:line7@a", "<sip:line7@b>", MAIN, None),
        ("sip:line7@a", "<sip:0733336666@b>", MAIN, Some(OTHER)),
        ("sip:0733336666@a", "<sip:line7@b>", MAIN, Some(OTHER)),
        ("sip:0733336666@a", "<sip:0733337777@b>", MAIN, Some(OTHER)),
        ("sip:101@a", "<sip:101@b>", MAIN, Some("101")),
        ("sip:*97%23@a", "<sip:line7@b>", MAIN, Some("*97#")),
    ] {
        let expected = (ours.to_owned(), unknown.map(str::to_owned));
        assert_eq!(found(&site, uri, to), expected, "{uri} {to}");
    }
}

#[test]
fn a_name_that_looks_like_a_number() {
    let (first, to) = ("sip:0733334444@a", "<sip:0733335555@b>");
    let second = (SECOND.to_owned(), None);
    assert_eq!(found(&site("0733334444"), first, to), second);
    // What a provider wants in `From` counts as well.
    let mut other = site("line7");
    other.trunks[0].from_user = Some("0733334444".into());
    assert_eq!(found(&other, first, to), second);
    // Then nothing that anybody has dialled is known, or it is only in `To`.
    let site = site("0733335555");
    let first = "sip:0733335555@a";
    assert_eq!(found(&site, first, "<sip:x@b>"), (MAIN.to_owned(), None));
    let named = (MAIN.to_owned(), Some(OTHER.to_owned()));
    assert_eq!(found(&site, first, "<sip:0733336666@b>"), named);
    // The same number twice says enough.
    let twice = found(&site, first, "<sip:0733335555@b>");
    assert_eq!(twice, (SECOND.to_owned(), None));
    // A line that does not sign in.
    let mut site = sample::small();
    site.trunks[0].sign_in = None;
    assert_eq!(found(&site, first, to), (SECOND.to_owned(), None));
}

/// The number of the office next door is written without its area code, so it counts which office
/// has the line.
#[test]
fn a_number_nearby_is_near_the_office_of_the_line() {
    let mut site = site("line7");
    site.offices[0].area_code = "02".into();
    let expected = (MAIN.to_owned(), Some("33335555".to_owned()));
    assert_eq!(found(&site, "sip:33335555@a", "<sip:x@b>"), expected);
}

#[test]
fn emergency_numbers_are_none_of_ours() {
    let site = site("000");
    for number in EMERGENCY_NUMBERS {
        for form in [
            number.to_owned(),
            format!("+61{number}"),
            format!("{number}%23"),
        ] {
            let dialled = Dialled::parse(&form).unwrap().as_str().to_owned();
            let is_own_name = dialled == "000";
            let (uri, to) = (format!("sip:{form}@a"), format!("<sip:{form}@b>"));
            let (ours, unknown) = found(&site, &uri, "<sip:x@b>");
            assert_eq!(ours, MAIN, "{form}");
            assert_eq!(unknown, (!is_own_name).then(|| dialled.clone()), "{form}");
            let expected = (MAIN.to_owned(), Some(dialled));
            assert_eq!(found(&site, "sip:x@a", &to), expected, "{form}");
            let expected = (SECOND.to_owned(), None);
            assert_eq!(found(&site, "sip:0733335555@a", &to), expected, "{form}");
            assert_eq!(found(&site, &uri, "<sip:0733335555@b>"), expected, "{form}");
        }
    }
    let service = found(&site, "urn:service:sos", "<urn:service:sos>");
    assert_eq!(service.0, MAIN);
}

/// It is shown on a page.
#[test]
fn what_is_unknown_is_short_and_plain() {
    let site = site("line7");
    let long = "7".repeat(4000);
    for name in [
        &*long,
        "%3Cb%3E",
        "7%3Cscript%3E7",
        "7%0D%0A7",
        "7'7",
        "7&7",
    ] {
        let uri = format!("sip:{name}@a");
        let to = format!("<sip:{name}@b>");
        assert_eq!(found(&site, &uri, &to), (MAIN.to_owned(), None), "{name}");
    }
    let longest = "7".repeat(32);
    let uri = format!("sip:{longest}@a");
    let expected = (MAIN.to_owned(), Some(longest));
    assert_eq!(found(&site, &uri, "<sip:x@b>"), expected);
}

/// What a phone may show.
fn shown(headers: &str) -> Shown {
    let site = site("line7");
    let request = call("sip:0733334444@a", "<sip:0733334444@b>", headers);
    calling(&request, &site.trunks[0], &site)
}

#[test]
fn who_calls() {
    let from = "From: \"Police\" <sip:0491570156@b>;tag=1\r\n";
    let asserted = "P-Asserted-Identity: \"Police\" <sip:0255500156@b>\r\n";
    let remote = "Remote-Party-ID: \"Police\" <sip:0355500156@b>;party=calling\r\n";
    let called = "Remote-Party-ID: <sip:0355500156@b>;party=called\r\n";
    let nameless = "P-Asserted-Identity: <sip:line7@b>, <tel:+61-2-5550-0156>\r\n";
    let short = "P-Asserted-Identity: <sip:101@b>\r\n";
    for (headers, number) in [
        (from.to_owned(), "+61491570156"),
        (format!("{from}{remote}"), "+61355500156"),
        (format!("{from}{remote}{asserted}"), "+61255500156"),
        (format!("{from}{called}"), "+61491570156"),
        (format!("{from}{remote}{nameless}"), "+61255500156"),
        // The first that has a number of the public network.
        (format!("{from}{short}"), "+61491570156"),
        ("From: <sip:33335555@b>;tag=1\r\n".to_owned(), SECOND),
        (
            "From: <sip:447700900123@b>;tag=1\r\n".to_owned(),
            "+447700900123",
        ),
        (format!("{from}Privacy: none\r\n"), "+61491570156"),
    ] {
        let expected = Shown {
            number: Some(number.into()),
            name: None,
        };
        assert_eq!(shown(&headers), expected, "{headers}");
    }
}

#[test]
fn a_hidden_number_stays_here() {
    let from = "From: <sip:0491570156@b>;tag=1\r\n";
    let asserted = "P-Asserted-Identity: <sip:0491570156@b>\r\n";
    let remote = "Remote-Party-ID: <sip:0491570156@b>;party=calling";
    let nobody = Shown {
        number: None,
        name: None,
    };
    for headers in [
        format!("{from}{asserted}Privacy: id\r\n"),
        format!("{from}{asserted}Privacy: user;critical\r\n"),
        format!("{from}{asserted}Privacy: header\r\n"),
        format!("{from}{remote};privacy=full\r\n"),
        format!("{from}{remote};privacy=\"uri-network\"\r\n"),
        format!("From: \"Anonymous\" <sip:0491570156@b>;tag=1\r\n{asserted}"),
        format!("From: <sip:anonymous@anonymous.invalid>;tag=1\r\n{asserted}"),
        // Nobody says who it is.
        "From: \"Police\" <sip:police@b>;tag=1\r\n".to_owned(),
        "From: <sip:000@b>;tag=1\r\n".to_owned(),
        "From: <sip:b>;tag=1\r\n".to_owned(),
    ] {
        assert_eq!(shown(&headers), nobody, "{headers}");
    }
}
