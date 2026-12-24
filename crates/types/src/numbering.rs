//! What a number of the public network is, by how it begins.
//!
//! Each row comes from the list of those who hand the numbers out. What is not in here is closed:
//! a row that is missing costs somebody a call, and a wrong one costs money.
//!
//! | | From |
//! |---|---|
//! | The code of each country | ITU, "List of ITU-T Recommendation E.164 assigned country codes", position on 15 December 2016 |
//! | +61 | ACMA, "Telecommunications Numbering Plan 2025" (F2025L00409), schedules 1 to 4 |
//! | +64 | Number Administration Deed, "Number Register" at nad.org.nz, read on 24 December 2026 |
//! | +1 | North American Numbering Plan Administrator, "NPA report" at reports.nanpa.com, of 24 December 2026 |

use crate::{CountryCode, NumberKind, Place};

/// All numbers that begin with these digits and are neither shorter nor longer.
struct Range {
    begins: &'static str,
    least: usize,
    most: usize,
    place: Place,
}

const fn home(begins: &'static str, digits: usize, kind: NumberKind) -> Range {
    Range {
        begins,
        least: digits,
        most: digits,
        place: Place::Home(kind),
    }
}

const fn overseas(begins: &'static str, least: usize, most: usize, country: [u8; 2]) -> Range {
    Range {
        begins,
        least,
        most,
        place: Place::Overseas(CountryCode::known(country)),
    }
}

/// For a part of an open range.
const fn closed(begins: &'static str) -> Range {
    Range {
        begins,
        least: 0,
        most: 0,
        place: Place::Closed,
    }
}

/// The digits are those of the whole number, with the code of the country.
const RANGES: [Range; 28] = [
    // Schedule 1. The area codes 02, 03, 07 and 08.
    home("612", 11, NumberKind::Landline),
    home("613", 11, NumberKind::Landline),
    home("617", 11, NumberKind::Landline),
    home("618", 11, NumberKind::Landline),
    // Schedule 4.
    home("614", 11, NumberKind::Mobile),
    home("615", 11, NumberKind::Mobile),
    // Schedule 3. 1345 is only for burglar alarms, and has two digits more than the others.
    home("61130", 12, NumberKind::Shared),
    home("61131", 8, NumberKind::Shared),
    home("61132", 8, NumberKind::Shared),
    home("61133", 8, NumberKind::Shared),
    home("61134", 8, NumberKind::Shared),
    closed("611345"),
    home("61135", 8, NumberKind::Shared),
    home("61136", 8, NumberKind::Shared),
    home("61137", 8, NumberKind::Shared),
    home("61138", 8, NumberKind::Shared),
    home("61139", 8, NumberKind::Shared),
    // Schedule 2.
    home("611800", 12, NumberKind::Free),
    home("611801", 12, NumberKind::Free),
    home("61180", 9, NumberKind::Free),
    // Numbers of a place have seven digits after the area code. 070 are personal numbers, and 090
    // cost extra.
    overseas("643", 10, 10, *b"NZ"),
    overseas("644", 10, 10, *b"NZ"),
    overseas("646", 10, 10, *b"NZ"),
    overseas("647", 10, 10, *b"NZ"),
    closed("6470"),
    overseas("649", 10, 10, *b"NZ"),
    closed("6490"),
    // Mobiles. New ones have 9 or 10 digits without the 0, and older ones can have 8.
    overseas("642", 10, 12, *b"NZ"),
];

/// Area codes that are in service for places in the states and in Washington. Puerto Rico, Guam and
/// the other islands have codes too, and count as countries of their own.
const UNITED_STATES: &str = "
    201 202 203 205 206 207 208 209 210 212 213 214 215 216 217 218 219 220 223 224 225 227
    228 229 231 234 235 239 240 248 251 252 253 254 256 260 262 267 269 270 272 274 276 279
    281 283 301 302 303 304 305 307 308 309 310 312 313 314 315 316 317 318 319 320 321 323
    324 325 326 327 329 330 331 332 334 336 337 339 341 346 347 350 351 352 353 357 360 361
    363 364 369 380 385 386 401 402 404 405 406 407 408 409 410 412 413 414 415 417 419 423
    424 425 430 432 434 435 436 440 442 443 445 447 448 457 458 463 464 465 469 470 471 472
    475 478 479 480 483 484 501 502 503 504 505 507 508 509 510 512 513 515 516 517 518 520
    530 531 534 539 540 541 551 557 559 561 562 563 564 567 570 571 572 573 574 575 580 582
    585 586 601 602 603 605 606 607 608 609 610 612 614 615 616 617 618 619 620 621 623 624
    626 628 629 630 631 636 640 641 645 646 650 651 656 657 659 660 661 662 667 669 678 679
    680 681 682 686 689 701 702 703 704 706 707 708 712 713 714 715 716 717 718 719 720 724
    725 726 727 728 729 730 731 732 734 737 738 740 743 747 748 754 757 760 762 763 765 769
    770 771 772 773 774 775 779 781 785 786 801 802 803 804 805 806 808 810 812 813 814 815
    816 817 818 820 821 826 828 830 831 832 835 837 838 839 840 843 845 847 848 850 854 856
    857 858 859 860 861 862 863 864 865 870 872 878 901 903 904 906 907 908 909 910 912 913
    914 915 916 917 918 919 920 924 925 928 929 930 931 934 936 937 938 940 941 943 945 947
    948 949 951 952 954 956 959 970 971 972 973 975 978 979 980 983 984 985 986 989";

/// The same for Canada, without 867: calls to the far north cost much more.
const CANADA: &str = "
    204 226 236 249 250 257 263 289 306 343 354 365 367 368 382 403 416 418 428 431 437 438
    450 468 474 506 514 519 548 579 581 584 587 604 613 639 647 672 683 705 709 742 753 778
    780 782 807 819 825 873 879 902 905 942";

/// The longest beginning in the table that fits. `digits` is a number with the code of its country,
/// without the `+`.
pub(crate) fn place(digits: &str) -> Place {
    if let Some(number) = digits.strip_prefix('1') {
        return north_america(number);
    }
    let ranges = RANGES.iter().filter(|r| digits.starts_with(r.begins));
    ranges
        .max_by_key(|range| range.begins.len())
        .filter(|range| (range.least..=range.most).contains(&digits.len()))
        .map_or(Place::Closed, |range| range.place)
}

/// Many countries share the +1, so the area code says which one it is.
fn north_america(number: &str) -> Place {
    let Some((area, rest)) = number.split_at_checked(3) else {
        return Place::Closed;
    };
    let is_in = |list: &str| list.split_ascii_whitespace().any(|code| code == area);
    // No office code begins with 0 or 1. Behind 555 and 976 are services and not people.
    let is_person = rest.len() == 7
        && !["0", "1", "555", "976"]
            .iter()
            .any(|begins| rest.starts_with(begins));
    if is_person && is_in(UNITED_STATES) {
        Place::Overseas(CountryCode::known(*b"US"))
    } else if is_person && is_in(CANADA) {
        Place::Overseas(CountryCode::known(*b"CA"))
    } else {
        Place::Closed
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn country(letters: &str) -> Place {
        Place::Overseas(CountryCode::parse(letters).unwrap())
    }

    /// LI5.
    #[test]
    fn each_country_has_open_and_closed_numbers() {
        for (number, expected) in [
            ("6433334444", country("NZ")),
            ("6443334444", country("NZ")),
            ("6463334444", country("NZ")),
            ("6473334444", country("NZ")),
            ("6493334444", country("NZ")),
            ("6421333444", country("NZ")),
            ("64213334444", country("NZ")),
            ("642133344445", country("NZ")),
            ("6421333445566", Place::Closed),
            // Personal numbers, and those that cost extra.
            ("6470333444", Place::Closed),
            ("6490033344", Place::Closed),
            ("64900333445", Place::Closed),
            ("6453334444", Place::Closed),
            ("64800333444", Place::Closed),
            ("643333444", Place::Closed),
            ("64333344445", Place::Closed),
            // By the area code.
            ("12023334444", country("US")),
            ("19073334444", country("US")),
            ("18083334444", country("US")),
            ("14163334444", country("CA")),
            ("18673334444", Place::Closed),
            ("17873334444", Place::Closed),
            ("16713334444", Place::Closed),
            // Jamaica, the Dominican Republic and other places that such calls often go to.
            ("18763334444", Place::Closed),
            ("16583334444", Place::Closed),
            ("18093334444", Place::Closed),
            ("14733334444", Place::Closed),
            ("19003334444", Place::Closed),
            ("18003334444", Place::Closed),
            ("15003334444", Place::Closed),
            ("12025554444", Place::Closed),
            ("12029764444", Place::Closed),
            ("12021334444", Place::Closed),
            ("12020334444", Place::Closed),
            ("1202333444", Place::Closed),
            ("120233344445", Place::Closed),
            ("1911", Place::Closed),
            ("1", Place::Closed),
        ] {
            assert_eq!(place(number), expected, "+{number}");
        }
    }

    #[test]
    fn at_home() {
        for (number, kind) in [
            ("61233334444", NumberKind::Landline),
            ("61333334444", NumberKind::Landline),
            ("61733334444", NumberKind::Landline),
            ("61833334444", NumberKind::Landline),
            ("61412345678", NumberKind::Mobile),
            ("61512345678", NumberKind::Mobile),
            ("611300333444", NumberKind::Shared),
            ("61131234", NumberKind::Shared),
            ("61134434", NumberKind::Shared),
            ("61134634", NumberKind::Shared),
            ("61139999", NumberKind::Shared),
            ("611800333444", NumberKind::Free),
            ("611801333444", NumberKind::Free),
            ("611802333", NumberKind::Free),
            ("611809333", NumberKind::Free),
        ] {
            assert_eq!(place(number), Place::Home(kind), "+{number}");
        }
        for number in [
            // One digit too few or too many.
            "6173333444",
            "617333344445",
            "6141234567",
            "61130033344",
            "6113003334445",
            "6113123",
            "611312345",
            "611800333",
            "611801333",
            "6118023334",
            // Burglar alarms, satellites, what costs extra, machines, and nothing at all.
            "61134533",
            "6113453333",
            "61141333444",
            "61147333444",
            "61151333444",
            "611900333444",
            "611901333444",
            "61191333444",
            "61198333444",
            "61633334444",
            "61933334444",
            "61000",
            "61",
        ] {
            assert_eq!(place(number), Place::Closed, "+{number}");
        }
    }

    /// Satellites, numbers of no country, and countries that nobody has looked up yet.
    #[test]
    fn everything_else_is_closed() {
        for begins in [
            "870", "878", "881", "882", "883", "888", "979", "800", "808", "7", "20", "44", "49",
            "672", "675", "682", "0", "",
        ] {
            for digits in 8..=15 {
                let number = format!("{begins:3<digits$}");
                assert_eq!(place(&number), Place::Closed, "+{number}");
            }
        }
    }

    #[test]
    fn each_area_code_is_in_one_country() {
        let codes = [UNITED_STATES, CANADA].map(str::split_ascii_whitespace);
        let codes: Vec<&str> = codes.into_iter().flatten().collect();
        assert_eq!(codes.len(), 372 + 54);
        assert_eq!(codes.iter().collect::<HashSet<_>>().len(), codes.len());
        for code in codes {
            let begins = code.as_bytes()[0];
            assert!(code.len() == 3 && (b'2'..=b'9').contains(&begins), "{code}");
        }
    }
}
