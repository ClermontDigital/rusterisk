use super::*;

fn sheet() -> Sheet {
    Sheet {
        left_at: "2026-01-31T09:30:00Z".parse().unwrap(),
        seconds: 42,
        number: Some("+61491570156".into()),
        device: None,
        heard: false,
    }
}

#[test]
fn it_is_written_as_the_server_reads_it() {
    let text = String::from_utf8(sheet().write()).unwrap();
    assert_eq!(
        text,
        r#"{"left_at":"2026-01-31T09:30:00Z","seconds":42,"number":"+61491570156","device":null,"heard":false}"#
    );
    assert_eq!(Sheet::read(text.as_bytes()), Some(sheet()));
}

#[test]
fn what_makes_no_sense_is_no_sheet() {
    let text = String::from_utf8(sheet().write()).unwrap();
    for bad in [
        "",
        "{}",
        "[]",
        &text[1..],
        &text.replace("42", "-1"),
        &text.replace("false", "0"),
    ] {
        assert_eq!(Sheet::read(bad.as_bytes()), None, "{bad}");
    }
}

#[test]
fn only_a_number_is_kept() {
    for good in ["101", "+61491570156", "12345678901234567890"] {
        assert_eq!(Sheet::number(good).as_deref(), Some(good));
    }
    for bad in [
        "",
        "+",
        "++61",
        "123456789012345678901",
        "0491 570 156",
        "../../greeting",
        "Police",
        "٠١٢",
    ] {
        assert_eq!(Sheet::number(bad), None, "{bad}");
    }
}
