//! Apps and pages, which come in through a connection. They show who they are before anything of
//! them comes here, and their network can change in the middle of a call.

use types::{OfficeId, Presence, Refusal, limits};

use super::{
    registering::{PEOPLE, SERVER, to, unregistered},
    *,
};

pub const PAGE: &str = "d00000000000000c3";
const APP: &str = "d00000000000000e5";
/// The connections of these tests.
const FIRST: &str = "app/9";
const SECOND: &str = "app/10";
/// Where the front has seen all of them. It could be the address of a phone in the office.
const OUT_THERE: &str = "192.168.1.12";
const HOUR: f64 = 60.0 * 60.0;

fn device(id: &str, kind: DeviceKind, password: Option<&str>) -> Device {
    let id = DeviceId::parse(id).unwrap();
    let password = password.map(|password| Secret::parse(password).unwrap());
    Device {
        digest: password.map(|password| SipDigest::new(&id, &password)),
        id,
        kind,
        connection_key: None,
        can_wake: false,
        office: None,
    }
}

/// Ben has one beside his phone.
pub fn with_a_page() -> Arc<Site> {
    let mut site = Site::clone(&site(PEOPLE));
    let devices = &mut site.extensions[1].devices;
    devices.push(device(PAGE, DeviceKind::Browser, None));
    Arc::new(site)
}

/// And an app.
fn with_an_app() -> Arc<Site> {
    let mut site = Site::clone(&with_a_page());
    let devices = &mut site.extensions[1].devices;
    devices.push(device(APP, DeviceKind::App, Some("the app's")));
    Arc::new(site)
}

impl World {
    fn opens(&mut self, connection: u64, id: &str) -> bool {
        let (device, mut is_good) = (DeviceId::parse(id).unwrap(), false);
        self.act(|sip, now, out| {
            is_good = sip.opened(now, connection, &device, OUT_THERE.parse().unwrap(), out);
        });
        is_good
    }

    /// By itself, or because the page says goodbye.
    fn closes(&mut self, connection: u64, has_left: bool) {
        self.act(|sip, now, out| sip.closed(now, connection, has_left, out));
    }

    #[track_caller]
    fn has_closed(&mut self, expected: &[(u64, Closing)]) {
        assert_eq!(std::mem::take(&mut self.closed), expected);
    }
}

/// An app or a page that follows the rules.
pub struct Far {
    phone: Phone,
    /// Its connection.
    at: &'static str,
}

impl Far {
    fn new(id: &'static str, password: &'static str) -> Self {
        Self {
            phone: Phone::new(id, password, "x7.invalid"),
            at: FIRST,
        }
    }

    pub fn page() -> Self {
        Self::new(PAGE, "")
    }

    fn says(&mut self, world: &mut World, method: &str, uri: &str, to: &str, more: &str) -> String {
        // It does not know where the office is, and signs what it says.
        let office = |text: &str| text.replace("192.168.1.2", "rusterisk.invalid");
        let request = self.phone.request(method, &office(uri), &office(to), more);
        let request = office(&request);
        let request = request.replace("SIP/2.0/UDP", "SIP/2.0/WSS");
        world.send(self.at, &request);
        request
    }

    fn registers(&mut self, world: &mut World) {
        let contact = "Contact: <sip:x@x7.invalid;transport=ws>\r\n";
        self.says(world, "REGISTER", SERVER, &to(self.phone.id), contact);
    }

    fn invites(&mut self, world: &mut World, number: &str) -> String {
        let uri = format!("sip:{number}@192.168.1.2");
        let more = "Contact: <sip:x@x7.invalid;transport=ws>\r\n".to_owned() + &with_body(OFFER);
        self.says(world, "INVITE", &uri, &format!("<{uri}>"), &more)
    }

    /// Comes in, and signs in. Then calls can reach it.
    pub fn is_here(&mut self, world: &mut World) -> ContactId {
        let Path::App { connection } = path(self.at) else {
            panic!("no connection");
        };
        assert!(world.opens(connection, self.phone.id));
        self.registers(world);
        world.got_one(self.at, "200");
        let SignalEvent::Registered {
            device,
            contact,
            address,
        } = world.event()
        else {
            panic!("not here");
        };
        assert_eq!(device.as_str(), self.phone.id);
        assert_eq!(address.to_string(), OUT_THERE);
        contact
    }

    /// Calls Anna, who has not answered yet.
    fn calls(&mut self, world: &mut World) -> (LegId, String) {
        let invite = self.invites(world, "101");
        world.got_one(self.at, "100");
        let SignalEvent::Called { leg, .. } = world.event() else {
            panic!("no call");
        };
        (leg, invite)
    }

    /// Our answer has come, and it says so.
    fn is_answered(&self, world: &mut World, leg: LegId, invite: String) -> Got {
        let ok = world.got_one(self.at, "200");
        self.within(world, (leg, invite), "ACK", &ok);
        assert_eq!(world.event(), SignalEvent::Confirmed { leg });
        ok
    }

    fn within(&self, world: &mut World, (leg, invite): (LegId, String), method: &str, ok: &Got) {
        let phone = Phone::new(self.phone.id, "", "x7.invalid");
        let caller = Caller { phone, invite, leg };
        world.send(self.at, &caller.within(method, ok, ""));
    }

    fn talks(&mut self, world: &mut World) -> LegId {
        let (leg, invite) = self.calls(world);
        answer(world, leg);
        self.is_answered(world, leg, invite);
        leg
    }
}

/// The page is at `FIRST`, and has signed in.
fn page_is_here() -> (World, Far, ContactId) {
    let (mut world, mut page) = (World::with(with_a_page()), Far::page());
    let contact = page.is_here(&mut world);
    (world, page, contact)
}

fn page_talks() -> (World, Far, LegId) {
    let (mut world, mut page, _) = page_is_here();
    let leg = page.talks(&mut world);
    (world, page, leg)
}

/// Rings the page, and gives what it got.
fn rings(world: &mut World, contact: ContactId) -> Got {
    let device = DeviceId::parse(PAGE).unwrap();
    world.order(SignalOrder::Call {
        leg: leg(1),
        record: record(),
        to: Destination::Contact { device, contact },
        shown: Shown {
            number: Some("101".into()),
            name: None,
        },
        call: None,
        may_be_help: false,
        sdp: sdp(OFFER),
    });
    let invite = world.got_one(FIRST, "INVITE");
    world.send(FIRST, &invite.reply("180 Ringing", "page", ""));
    assert!(matches!(world.event(), SignalEvent::Rings { .. }));
    invite
}

fn asked(leg: LegId, phone: Presence) -> SignalEvent {
    SignalEvent::Asked { leg, phone }
}

#[test]
fn a_page_stays_as_long_as_its_connection() {
    let (mut world, mut page, _) = page_is_here();
    let phones = world.phones();
    let [phone] = &phones[..] else {
        panic!("{phones:?}");
    };
    let whence = Where::Front(OUT_THERE.parse().unwrap());
    assert_eq!((phone.address, phone.replies), (whence, None));
    // Nobody asks whether it is there, and it need not say so again.
    world.phones_say_yes = false;
    world.wait(12.0 * HOUR - 1.0);
    world.nothing_went_out();
    world.no_event();
    assert_eq!(world.phones().len(), 1);
    page.registers(&mut world);
    world.got_one(FIRST, "200");
    assert!(matches!(world.event(), SignalEvent::Registered { .. }));
    // Then its own server is asked again whether this person may still call.
    world.wait(1.0);
    world.has_closed(&[(9, Closing::Over)]);
    world.events(&[unregistered(PAGE)]);
    // Its last request is known for a moment longer, and nothing else of it.
    world.wait(32.0);
    world.no_event();
    assert_eq!(world.sip.next_due(), None);

    let (mut world, ..) = page_is_here();
    world.closes(9, false);
    world.events(&[unregistered(PAGE)]);
    assert_eq!(world.phones(), []);
    // The network says it once more.
    world.closes(9, true);
    world.no_event();
    world.nothing_went_out();
}

#[test]
fn only_apps_and_pages_have_connections() {
    let mut world = World::with(with_a_page());
    for id in [ANNA, BEN, APP] {
        assert!(!world.opens(9, id), "{id}");
    }
    // Nor is anybody heard who has none.
    Far::page().registers(&mut world);
    world.nothing_went_out();
    world.no_event();
}

/// Neither the page nor an app has to know which address we have in the office.
#[test]
fn nobody_out_there_hears_where_the_office_is() {
    let (mut world, mut page, contact) = page_is_here();
    let invite = rings(&mut world, contact);
    let via = invite.header("Via");
    let is_ours = "SIP/2.0/WSS rusterisk.invalid;rport;branch=";
    assert!(via.starts_with(is_ours), "{via}");
    let ours = "<sip:rusterisk@rusterisk.invalid;transport=ws>";
    assert_eq!(invite.header("Contact"), ours);
    world.send(FIRST, &invite.reply("200 OK", "page", ANSWER));
    let ack = world.got_one(FIRST, "ACK");
    world.event();
    world.end(leg(1), Cause::HungUp);
    let bye = world.got_one(FIRST, "BYE");
    world.send(FIRST, &bye.reply("200 OK", "", ""));

    let (its, request) = page.calls(&mut world);
    let shown = Shown {
        number: Some("101".into()),
        name: Some("Anna".into()),
    };
    answer_with(&mut world, its, Some(shown));
    let mut got = world.got_all(FIRST, &["180", "200"]);
    let (ok, rings) = (got.remove(1), got.remove(0));
    page.within(&mut world, (its, request), "ACK", &ok);
    assert_eq!(world.event(), SignalEvent::Confirmed { leg: its });
    assert_eq!(ok.header("Contact"), ours);
    for got in [invite, ack, bye, rings, ok] {
        assert!(!got.text.contains("192.168.1.2"), "{}", got.text);
    }
}

/// The ticket was for this one only.
#[test]
fn a_page_cannot_be_somebody_else() {
    let (mut world, mut page, _) = page_is_here();
    page.phone.id = ANNA;
    page.registers(&mut world);
    world.got_one(FIRST, "403");
    page.invites(&mut world, "102");
    world.got_one(FIRST, "403");
    world.no_event();
    assert_eq!(world.phones().len(), 1);
}

/// It signs, like a desk phone. But its key is for this one app.
#[test]
fn an_app_signs_in_with_its_own_password() {
    let mut world = World::with(with_an_app());
    assert!(world.opens(9, APP));
    for (id, password, what) in [
        (ANNA, "anna's", "403"),
        (APP, "a wrong one", "401"),
        (PAGE, "", "401"),
        (APP, "the app's", "200"),
    ] {
        let mut app = Far::new(id, password);
        app.registers(&mut world);
        let challenge = world.got_one(FIRST, "401");
        app.phone.take_challenge(&challenge);
        world.no_event();
        app.registers(&mut world);
        world.got_one(FIRST, what);
    }
    let SignalEvent::Registered { device, .. } = world.event() else {
        panic!("not here");
    };
    assert_eq!(device.as_str(), APP);
}

/// Whatever its address looks like, nobody at the other end of a connection is in the office.
#[test]
fn a_call_for_help_through_a_connection() {
    let mut world = World::with(with_an_app());
    assert!(world.opens(9, APP));
    let mut app = Far::new(APP, "a wrong one");
    app.invites(&mut world, "000");
    let challenge = world.got_one(FIRST, "401");
    app.phone.take_challenge(&challenge);
    app.invites(&mut world, "000");
    world.got_one(FIRST, "401");
    world.no_event();

    // It has not signed in, and it does not say where it is.
    assert!(world.opens(10, PAGE));
    let mut page = Far::page();
    page.at = SECOND;
    let uri = "sip:000@192.168.1.2";
    page.says(
        &mut world,
        "INVITE",
        uri,
        &format!("<{uri}>"),
        &with_body(OFFER),
    );
    world.got_one(SECOND, "100");
    let SignalEvent::Called { leg, from, .. } = world.event() else {
        panic!("no call");
    };
    assert_eq!(leg.lane, Lane::Emergency);
    assert_eq!(from, types::Caller::Device(DeviceId::parse(PAGE).unwrap()));
    answer(&mut world, leg);
    let ok = world.got_one(SECOND, "200");
    let request = page.phone.request("ACK", uri, ok.header("To"), "");
    let ack = Got { text: request };
    assert_eq!(ack.what(), "ACK");
}

#[test]
fn a_call_goes_with_its_page_to_another_network() {
    let (mut world, mut page, leg) = page_talks();
    world.closes(9, false);
    world.events(&[unregistered(PAGE)]);
    world.wait(29.0);
    world.nothing_went_out();
    world.no_event();
    page.at = SECOND;
    page.is_here(&mut world);
    // It does not matter any more how long that took.
    world.wait(100.0);
    world.no_event();
    world.end(leg, Cause::HungUp);
    let bye = world.got_one(SECOND, "BYE");
    world.send(SECOND, &bye.reply("200 OK", "", ""));
    world.wait(100.0);
    world.nothing_went_out();
    world.no_leg_is_left();
}

/// A page that the person has stopped goes on with the call that it has, and signs in nowhere.
/// And a page whose network changes can speak about its call before it has signed in again.
#[test]
fn a_call_follows_a_page_that_has_not_signed_in_again() {
    for is_stopped in [true, false] {
        let (mut world, mut page, _) = page_is_here();
        let (leg, invite) = page.calls(&mut world);
        answer(&mut world, leg);
        let ok = page.is_answered(&mut world, leg, invite.clone());
        if is_stopped {
            let leaves = "Contact: *\r\nExpires: 0\r\n";
            page.says(&mut world, "REGISTER", SERVER, &to(PAGE), leaves);
            world.got_one(FIRST, "200");
            world.events(&[unregistered(PAGE)]);
        }
        world.closes(9, false);
        if !is_stopped {
            world.events(&[unregistered(PAGE)]);
        }
        world.no_event();
        assert!(world.opens(10, PAGE));
        // The sound has to find a new way, and it asks for one at once.
        let caller = Caller {
            phone: Phone::new(PAGE, "", "x7.invalid"),
            invite,
            leg,
        };
        world.send(SECOND, &caller.within("INVITE", &ok, &with_body(OFFER)));
        world.got_one(SECOND, "100");
        let SignalEvent::Offered { id, .. } = world.event() else {
            panic!("no offer");
        };
        let sdp = sdp(ANSWER);
        world.order(SignalOrder::Accept { leg, id, sdp });
        let ok = world.got_one(SECOND, "200");
        world.send(SECOND, &caller.within("ACK", &ok, ""));
        // And what we say goes there from now on.
        world.end(leg, Cause::HungUp);
        world.got_one(SECOND, "BYE");
        world.no_event();
    }
}

/// What names a call can be read on its way, so it proves nothing. Only from where the device of
/// a call is can anything be said about it.
#[test]
fn nobody_else_speaks_about_the_call_of_a_page() {
    let mut world = World::with(with_an_app());
    let mut page = Far::page();
    page.is_here(&mut world);
    let (leg, invite) = page.calls(&mut world);
    answer(&mut world, leg);
    let ok = page.is_answered(&mut world, leg, invite.clone());
    // The app of the same person, on a connection of its own, with every name of the call.
    assert!(world.opens(10, APP));
    let mut app = Far::new(APP, "the app's");
    app.at = SECOND;
    signs_in(&mut world, &mut app);
    let mut other = Far::page();
    other.at = SECOND;
    for method in ["INVITE", "BYE"] {
        other.within(&mut world, (leg, invite.clone()), method, &ok);
        world.got_one(SECOND, "481");
        world.no_event();
    }
    // Also while the page is away: the app is another device.
    world.closes(9, false);
    world.events(&[unregistered(PAGE)]);
    other.within(&mut world, (leg, invite.clone()), "BYE", &ok);
    world.got_one(SECOND, "481");
    world.no_event();
    // The page itself, back on a new connection, is heard.
    assert!(world.opens(11, PAGE));
    page.at = "app/11";
    page.within(&mut world, (leg, invite), "BYE", &ok);
    world.got_one("app/11", "200");
    assert_eq!(world.event(), gone(leg, Gone::HungUp));
}

/// A page cannot see the pings of its connection, so it asks now and then whether we are here.
#[test]
fn a_page_that_asks_whether_we_are_here_hears_yes() {
    let office = "<sip:rusterisk.invalid>";
    let (mut world, mut page, _) = page_is_here();
    for _ in 0..3 {
        page.says(&mut world, "OPTIONS", SERVER, office, "");
        world.got_one(FIRST, "200");
        world.no_event();
    }
    // The same during a call, which goes on.
    let leg = page.talks(&mut world);
    page.says(&mut world, "OPTIONS", SERVER, office, "");
    world.got_one(FIRST, "200");
    world.no_event();
    world.end(leg, Cause::HungUp);
    world.got_one(FIRST, "BYE");

    // And before it has said that it wants to be rung, which it then still does not.
    let mut world = World::with(with_a_page());
    let mut page = Far::page();
    assert!(world.opens(9, PAGE));
    page.says(&mut world, "OPTIONS", SERVER, office, "");
    world.got_one(FIRST, "200");
    world.no_event();
}

/// Another page of the same person knows nothing of the call.
#[test]
fn a_call_does_not_go_to_another_page() {
    let (mut world, mut page, leg) = page_talks();
    world.closes(9, false);
    world.events(&[unregistered(PAGE)]);
    page.phone.starts += 1;
    page.at = SECOND;
    page.is_here(&mut world);
    world.end(leg, Cause::HungUp);
    world.got_one(FIRST, "BYE");
    world.no_event();
}

/// The exchange asks when it is quiet, and a call without a connection is quiet.
#[test]
fn a_page_that_is_cut_off_is_asked_when_it_is_back() {
    let (mut world, mut page, leg) = page_talks();
    world.closes(9, false);
    world.events(&[unregistered(PAGE)]);
    world.order(SignalOrder::Ask { leg });
    world.wait(20.0);
    world.nothing_went_out();
    page.at = SECOND;
    assert!(world.opens(10, PAGE));
    page.registers(&mut world);
    let got = world.got_all(SECOND, &["200", "OPTIONS"]);
    assert!(matches!(world.event(), SignalEvent::Registered { .. }));
    world.send(SECOND, &got[1].reply("200 OK", "", ""));
    world.events(&[asked(leg, Presence::Replied)]);

    // The question was on its way when the connection ended.
    world.order(SignalOrder::Ask { leg });
    world.got_one(SECOND, "OPTIONS");
    world.closes(10, false);
    world.events(&[unregistered(PAGE)]);
    let since = world.now;
    while world.events.is_empty() {
        world.wait(0.1);
    }
    world.events(&[asked(leg, Presence::Gone)]);
    assert_eq!((world.now - since).as_secs(), 30);
    // From now on it is known at once.
    world.packets.clear();
    world.order(SignalOrder::Ask { leg });
    world.events(&[asked(leg, Presence::Gone)]);
    world.nothing_went_out();
}

/// It says so before it closes the connection, and the call need not wait for it.
#[test]
fn a_page_that_is_closed_hangs_up() {
    let (mut world, _, leg) = page_talks();
    world.packets.clear();
    world.closes(9, true);
    world.events(&[unregistered(PAGE), gone(leg, Gone::HungUp)]);
    // Nobody is there to hear anything more of it.
    world.wait(60.0);
    world.no_event();
    world.nothing_went_out();

    let (mut world, mut page, _) = page_is_here();
    let (leg, _) = page.calls(&mut world);
    world.packets.clear();
    world.closes(9, true);
    world.events(&[unregistered(PAGE), gone(leg, Gone::HungUp)]);
    world.wait(60.0);
    world.no_event();
    world.nothing_went_out();

    // Neither of a call that we have ended a moment before.
    let (mut world, _, leg) = page_talks();
    world.packets.clear();
    world.end(leg, Cause::HungUp);
    world.got_one(FIRST, "BYE");
    world.closes(9, true);
    world.events(&[unregistered(PAGE)]);
    world.wait(60.0);
    world.no_event();
    world.nothing_went_out();
}

#[test]
fn whoever_calls_and_is_cut_off_has_half_a_minute() {
    let (mut world, mut page, _) = page_is_here();
    let (leg, _) = page.calls(&mut world);
    world.closes(9, false);
    world.events(&[unregistered(PAGE)]);
    world.wait(29.9);
    world.no_event();
    world.wait(0.1);
    world.events(&[gone(leg, Gone::Cancelled)]);

    // Somebody answers while it is away.
    let (mut world, mut page, _) = page_is_here();
    let (leg, invite) = page.calls(&mut world);
    world.closes(9, false);
    world.events(&[unregistered(PAGE)]);
    answer(&mut world, leg);
    world.wait(3.0);
    world.packets.clear();
    page.at = SECOND;
    page.is_here(&mut world);
    world.wait(4.0);
    page.is_answered(&mut world, leg, invite);
    world.wait(100.0);
    world.no_event();
}

/// The others go on ringing.
#[test]
fn nobody_waits_for_a_page_that_rings() {
    let (mut world, mut page, contact) = page_is_here();
    rings(&mut world, contact);
    world.closes(9, false);
    let (leg, code, why) = (leg(1), 0, Refusal::Unavailable);
    let refused = SignalEvent::Refused { leg, code, why };
    world.events(&[unregistered(PAGE), refused]);
    world.got_one(FIRST, "CANCEL");
    // It is back after a moment, and would ring for nobody.
    page.at = SECOND;
    page.is_here(&mut world);
    world.wait(1.0);
    let cancel = world.got_one(SECOND, "CANCEL");
    world.send(SECOND, &cancel.reply("200 OK", "page", ""));
    world.no_event();
}

/// Somebody has opened the page a second time.
#[test]
fn the_newest_page_is_the_phone() {
    let (mut world, mut page, _) = page_is_here();
    assert!(world.opens(10, PAGE));
    world.has_closed(&[(9, Closing::Replaced)]);
    world.events(&[unregistered(PAGE)]);
    page.registers(&mut world);
    world.nothing_went_out();

    // The first one still talks.
    let (mut world, mut page, leg) = page_talks();
    let mut second = Far::page();
    (second.at, second.phone.starts) = (SECOND, 2);
    second.is_here(&mut world);
    world.has_closed(&[]);
    // It does not take the place back, and calls nobody.
    page.registers(&mut world);
    world.got_one(FIRST, "403");
    page.invites(&mut world, "101");
    world.got_one(FIRST, "403");
    world.wait(100.0);
    world.no_event();
    world.end(leg, Cause::HungUp);
    let bye = world.got_one(FIRST, "BYE");
    world.send(FIRST, &bye.reply("200 OK", "", ""));
    world.wait(1.0);
    world.has_closed(&[(9, Closing::Replaced)]);
    // The second one is still here.
    world.no_event();
    assert_eq!(world.phones().len(), 1);
}

/// While its network changes, an app can have two. Once it has signed in through the new one, the
/// old one is closed: a dead one says nothing by itself.
#[test]
fn an_app_can_have_more_than_one_connection_until_it_has_signed_in() {
    let mut world = World::with(with_an_app());
    assert!(world.opens(9, APP) && world.opens(10, APP));
    world.wait(24.0 * HOUR);
    world.nothing_went_out();
    let mut app = Far::new(APP, "the app's");
    app.registers(&mut world);
    app.phone.take_challenge(&world.got_one(FIRST, "401"));
    // What it has signed with before is still good through the next connection.
    for at in [FIRST, SECOND] {
        app.at = at;
        app.registers(&mut world);
        world.got_one(at, "200");
        assert!(matches!(world.event(), SignalEvent::Registered { .. }));
        let closed: &[_] = match at {
            FIRST => &[],
            _ => &[(9, Closing::Over)],
        };
        world.has_closed(closed);
    }
    // The engine hears of its end later, when nobody asks any more.
    world.closes(9, false);
    world.no_event();
    assert_eq!(world.phones().len(), 1);
    // One that has not signed in yet takes nothing from the one that has.
    assert!(world.opens(11, APP));
    app.registers(&mut world);
    world.got_one(SECOND, "200");
    assert!(matches!(world.event(), SignalEvent::Registered { .. }));
    world.has_closed(&[]);
}

#[test]
fn a_call_holds_a_connection_whose_time_is_over() {
    let (mut world, mut page, _) = page_is_here();
    world.wait(12.0 * HOUR - 60.0);
    let leg = page.talks(&mut world);
    world.wait(HOUR);
    world.nothing_went_out();
    world.no_event();
    world.end(leg, Cause::HungUp);
    let bye = world.got_one(FIRST, "BYE");
    world.send(FIRST, &bye.reply("200 OK", "", ""));
    world.wait(1.0);
    world.has_closed(&[(9, Closing::Over)]);
    world.events(&[unregistered(PAGE)]);
}

/// A page says it in words. A desk phone would show nothing of it.
#[test]
fn a_page_hears_why_it_cannot_call() {
    for (why, says) in [
        (Cause::LimitReached, Some("limit")),
        (Cause::NotAllowed, Some("not_open")),
        (Cause::Busy, None),
    ] {
        let (mut world, mut page, _) = page_is_here();
        let (leg, _) = page.calls(&mut world);
        world.end(leg, why);
        let [refusal] = &world.got(FIRST)[..] else {
            panic!("{why:?}");
        };
        let expected: Vec<&str> = says.into_iter().collect();
        assert_eq!(refusal.all("X-Rusterisk-Why"), expected);

        let mut world = World::new();
        let anna = super::Caller::calls(&mut world, "102");
        world.end(anna.leg, why);
        let [refusal] = &world.got(ANNA_AT)[..] else {
            panic!("{why:?}");
        };
        assert_eq!(refusal.all("X-Rusterisk-Why"), [""; 0]);
    }
}

/// A removed phone keeps its call for help, so what came through a connection keeps that
/// connection for as long, and can do nothing else with it.
#[test]
fn whoever_is_removed_keeps_the_connection_for_a_call_for_help() {
    let mut world = World::with(with_a_page());
    assert!(world.opens(9, PAGE));
    let mut page = Far::page();
    let invite = page.invites(&mut world, "000");
    world.got_one(FIRST, "100");
    let SignalEvent::Called { leg, .. } = world.event() else {
        panic!("no call");
    };
    assert_eq!(leg.lane, Lane::Emergency);

    // It still rings when somebody removes the page.
    world.act(|sip, now, out| sip.site(now, site(PEOPLE), out));
    world.wait(60.0);
    world.has_closed(&[]);
    world.no_event();
    world.packets.clear();
    // It hears the answer.
    answer(&mut world, leg);
    let ok = page.is_answered(&mut world, leg, invite.clone());
    // And begins nothing new there.
    page.invites(&mut world, "101");
    world.got_one(FIRST, "403");
    page.registers(&mut world);
    world.got_one(FIRST, "403");
    // Whatever its `To` says.
    let contact = "Contact: <sip:x@x7.invalid;transport=ws>\r\n";
    let tagged = to(page.phone.id) + ";tag=made-up";
    page.says(&mut world, "REGISTER", SERVER, &tagged, contact);
    world.got_one(FIRST, "403");
    // A second call for help is told to try another way.
    page.invites(&mut world, "000");
    world.got_one(FIRST, "503");
    world.no_event();
    world.has_closed(&[]);
    // Once it has hung up, the connection goes.
    page.within(&mut world, (leg, invite), "BYE", &ok);
    world.got_one(FIRST, "200");
    assert_eq!(world.event(), gone(leg, Gone::HungUp));
    world.wait(2.0);
    world.has_closed(&[(9, Closing::Over)]);
    world.no_event();
}

/// Signs in through the connection that it has now, with a new challenge if it is given one.
fn signs_in(world: &mut World, app: &mut Far) {
    app.registers(world);
    let mut replies = world.got(app.at);
    if replies.first().is_some_and(|reply| reply.what() == "401") {
        app.phone.take_challenge(&replies.remove(0));
        app.registers(world);
        replies = world.got(app.at);
    }
    let all: Vec<&str> = replies.iter().map(Got::what).collect();
    assert_eq!(all, ["200"]);
    assert!(matches!(world.event(), SignalEvent::Registered { .. }));
}

/// What signs for an app is in the database and in what the engine keeps on its disk, and of the
/// key of its connection there is only a hash. So where desk phones sign in, the password of an
/// app is worth what a wrong one is. A call for help is taken there all the same.
#[test]
fn an_app_signs_in_only_through_a_connection() {
    let mut world = World::with(with_an_app());
    let at = "192.168.1.12:5060";
    let mut app = Phone::new(APP, "the app's", at);
    let to = format!("<sip:{APP}@192.168.1.2>");
    let here = format!("Contact: <sip:{APP}@{at}>\r\n");
    for _ in 0..limits::FAILURES {
        app.nonce.clear();
        app.signed(&mut world, "REGISTER", SERVER, &to, &here);
        world.got_one(at, "401");
        world.no_event();
    }
    // As after so many wrong passwords, the next one is not looked at.
    app.nonce.clear();
    app.signed(&mut world, "REGISTER", SERVER, &to, &here);
    world.nothing_went_out();
    world.no_event();
    world.act(|sip, now, _| assert_eq!(sip.registrations(now), []));

    app.nonce.clear();
    app.invite(&mut world, "000");
    world.got_one(at, "100");
    let SignalEvent::Called { leg, .. } = world.event() else {
        panic!("no call");
    };
    assert_eq!(leg.lane, Lane::Emergency);
}

/// What else is new about an app leaves it signed in, as it does a desk phone.
#[test]
fn only_a_new_password_or_kind_signs_an_app_out() {
    for change in 0..3 {
        let mut world = World::with(with_an_app());
        assert!(world.opens(9, APP));
        let mut app = Far::new(APP, "the app's");
        signs_in(&mut world, &mut app);
        let leg = app.talks(&mut world);

        let mut new = Site::clone(&with_an_app());
        new.revision = 2;
        let device = new.extensions[1].devices.last_mut().unwrap();
        device.can_wake = true;
        device.office = Some(OfficeId(2));
        world.act(|sip, now, out| sip.site(now, Arc::new(new.clone()), out));
        world.no_event();
        world.nothing_went_out();

        new.revision = 3;
        let device = new.extensions[1].devices.last_mut().unwrap();
        match change {
            0 => {
                let password = Secret::parse("a new one").unwrap();
                device.digest = Some(SipDigest::new(&device.id, &password));
            }
            1 => device.kind = DeviceKind::Desk,
            _ => (device.kind, device.digest) = (DeviceKind::Browser, None),
        }
        world.act(|sip, now, out| sip.site(now, Arc::new(new), out));
        world.events(&[unregistered(APP), gone(leg, Gone::Lost)]);
        let got = world.got(FIRST);
        assert!(got.iter().any(|it| it.what() == "BYE"), "{change}");
    }
}

/// An app that is in the site again while its call for help is up, such as after a site that was
/// set aside, signs in through a new connection. The one of the call is left alone.
#[test]
fn an_app_that_signs_in_again_keeps_the_connection_of_its_call_for_help() {
    let mut world = World::with(with_an_app());
    assert!(world.opens(9, APP));
    let mut app = Far::new(APP, "the app's");
    signs_in(&mut world, &mut app);
    app.invites(&mut world, "000");
    world.got_one(FIRST, "100");
    let SignalEvent::Called { leg, .. } = world.event() else {
        panic!("no call");
    };
    assert_eq!(leg.lane, Lane::Emergency);

    world.act(|sip, now, out| sip.site(now, site(PEOPLE), out));
    world.events(&[unregistered(APP)]);
    world.act(|sip, now, out| sip.site(now, with_an_app(), out));
    world.no_event();
    world.has_closed(&[]);
    assert!(world.opens(10, APP));
    app.at = SECOND;
    signs_in(&mut world, &mut app);
    world.has_closed(&[]);
    world.no_event();
    // The call is answered where it came from.
    answer(&mut world, leg);
    world.got_one(FIRST, "200");
}

/// Half a minute is for those who can call again.
#[test]
fn whoever_calls_for_help_and_is_cut_off_is_not_given_up() {
    let mut world = World::with(with_a_page());
    assert!(world.opens(9, PAGE));
    let mut page = Far::page();
    page.invites(&mut world, "000");
    world.got_one(FIRST, "100");
    assert!(matches!(world.event(), SignalEvent::Called { .. }));
    world.closes(9, false);
    world.wait(120.0);
    world.no_event();
}

#[test]
fn a_page_that_is_removed_loses_its_connection_and_its_call() {
    let (mut world, _, contact) = page_is_here();
    let invite = rings(&mut world, contact);
    world.send(FIRST, &invite.reply("200 OK", "page", ANSWER));
    world.got_one(FIRST, "ACK");
    assert!(matches!(world.event(), SignalEvent::Answered { .. }));
    let (bens, _) = talk_to_ben(&mut world, 2);

    world.act(|sip, now, out| sip.site(now, site(PEOPLE), out));
    world.has_closed(&[(9, Closing::Over)]);
    world.events(&[unregistered(PAGE), gone(leg(1), Gone::Lost)]);
    world.got_one(FIRST, "BYE");
    let page = DeviceId::parse(PAGE).unwrap();
    assert!(world.sip.registrar.find(&page).is_none());

    // Ben's phone has not noticed anything.
    let ben = DeviceId::parse(BEN).unwrap();
    assert!(world.sip.registrar.find(&ben).is_some());
    world.end(bens, Cause::HungUp);
    world.got_one(BEN_AT, "BYE");
    world.no_event();

    // One that has not signed in yet.
    let mut world = World::with(with_a_page());
    assert!(world.opens(9, PAGE));
    world.act(|sip, now, out| sip.site(now, site(PEOPLE), out));
    world.has_closed(&[(9, Closing::Over)]);
    world.no_event();
}
