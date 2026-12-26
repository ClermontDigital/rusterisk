//! What the engine has when it cannot use any site as it is: the small one that it keeps for calls to
//! emergency services, and the list of desk phones. That has to be enough, whatever the site was.

use std::{collections::BTreeSet, net::IpAddr};

use link::{
    DeskPhones, Site, Store,
    sample::{largest, random},
};
use office::{Setup, Weather};
use types::{DeviceKind, FileSum, limits::SENTENCE_AFTER};

use crate::common::{SECOND, close, hears_the_engine, open};

/// Two phones of `newest` call for help, one of its first extension and one of its last. The small
/// site comes from `older`, which can be the same.
///
/// Nobody looks up the names of lines here, so those are tried in vain. That has an entry for each
/// phone and line, or one for each phone if there is no line. Where a line has an address, our call
/// goes there, and nobody replies.
fn both_can_call_for_help(older: Site, mut newest: Site) {
    let entries = 2 * older.trunks.len().max(1);
    let mut servers = older.trunks.iter().map(|line| &line.server);
    let has_address = servers.any(|it| it.parse::<IpAddr>().is_ok());
    let change = move |office: Site| {
        let last = newest.extensions.len() - 1;
        for (place, ours) in [0, last].into_iter().zip(office.extensions) {
            newest.extensions[place].devices.extend(ours.devices);
        }
        link::check(&newest).expect("a site that follows the rules");
        let list = DeskPhones::of(&newest, FileSum::of(b"the newest site")).unwrap();
        older.with_desk_phones(&list).0
    };
    let mut office = open(Setup {
        change: Box::new(change),
        ..Setup::default()
    });
    let uri = "sip:000@192.168.1.2";
    for phone in [0, 1] {
        office.call_for_help(phone, uri);
        let patience = SENTENCE_AFTER + SECOND;
        office.wait("the voice", patience, |it| it.heard_recording(phone) > 0);
        assert!(hears_the_engine(&mut office, phone, Weather::Fine));
    }
    let stores = office.journal.iter().map(|(store, _)| *store);
    let written = stores.filter(|store| *store == Store::Emergency).count();
    let sent = office.to_lines.iter();
    let calls = sent.filter(|(_, message)| message.starts_with(b"INVITE sip:000@"));
    let names = calls.filter_map(|(_, message)| {
        let text = String::from_utf8_lossy(message);
        let mut lines = text.lines().map(str::to_ascii_lowercase);
        lines.find(|line| line.starts_with("call-id:"))
    });
    let names: BTreeSet<_> = names.collect();
    if has_address {
        assert!(written >= 2, "{written} entries");
        assert!(names.len() >= 2, "{names:?}");
    } else {
        assert_eq!((written, names.len()), (entries, 0));
    }
    close(office);
}

/// As many desk phones as a site can have, and two of them are the ones that call.
#[test]
fn from_the_largest_site_both_can_call_for_help() {
    let mut site = largest();
    let last = site.extensions.len() - 1;
    for place in [0, last] {
        site.extensions[place].devices.pop();
    }
    for device in site.extensions.iter_mut().flat_map(|it| &mut it.devices) {
        (device.kind, device.connection_key) = (DeviceKind::Desk, None);
    }
    both_can_call_for_help(site.clone(), site);
}

/// Each of them once as the newest one, and once with a list that is newer than it.
#[test]
fn from_a_thousand_sites_both_can_call_for_help() {
    for n in 1..=1000 {
        println!("site {n}");
        both_can_call_for_help(random(n), random(n));
        both_can_call_for_help(random(n), random(n + 1));
    }
}
