//! The engine as it is, with a server that changes what it works with. Outside of this program
//! that needs the user ID of the server.

#[path = "../../tests/support/phone.rs"]
#[allow(dead_code)]
mod phone;

use std::net::UdpSocket as Socket;

use ::link::{Allow, Event, Order};
use tempfile::TempDir;
use types::{DeviceId, Secret, SipDigest};

use self::phone::{Phone, id_of, password_of};
use super::*;
use crate::test_support::Server;

struct Office {
    folder: TempDir,
    phones: SocketAddr,
    ask: mpsc::Sender<()>,
    engine: thread::JoinHandle<Result<(), EngineError>>,
}

/// Every phone has the password that `Phone` knows.
fn site(revision: u64, numbers: &[&str]) -> Site {
    let extensions = numbers.iter().map(|number| {
        let id = DeviceId::parse(&id_of(number)).unwrap();
        let digest = SipDigest::new(&id, &Secret::parse(&password_of(number)).unwrap());
        serde_json::json!({
            "number": number, "name": number, "mailbox": null, "devices": [{
                "id": id, "kind": "Desk", "digest": digest.expose(), "connection_key": null,
                "can_wake": false, "may_listen": false
            }]
        })
    });
    let site = serde_json::json!({
        "format": 1, "database": "5f0c6d1e2b3a49788796a5b4c3d2e1f0", "revision": revision,
        "zone": "Australia/Brisbane", "trunks": [], "emergency": [],
        "extensions": extensions.collect::<Vec<_>>()
    });
    serde_json::from_value(site).unwrap()
}

impl Office {
    /// With a site from a file, or without any.
    fn open(site: Option<Site>) -> Self {
        let folder = TempDir::new().unwrap();
        let site_file = site.map(|site| {
            let file = folder.path().join("site.json");
            std::fs::write(&file, serde_json::to_vec(&site).unwrap()).unwrap();
            file
        });
        let (ports, sound_ports) = free_ports(8);
        drop(ports);
        let free = Socket::bind((HERE, 0)).unwrap();
        let phones = free.local_addr().unwrap();
        drop(free);
        let settings = Settings {
            site_file,
            address: Some(HERE),
            listen: None,
            local: vec!["127.0.0.0/8".parse().unwrap()],
            emergency_without_sign_in: true,
            log: "off".parse().unwrap(),
            phone_port: phones.port(),
            sound_ports,
            socket: folder.path().join("engine.sock"),
            calls: calls::Settings::default(),
        };
        let (ask, asked) = mpsc::channel(2);
        let engine = thread::spawn(move || {
            let runtime = new_runtime()?;
            let engine = Engine::open(&settings, &runtime, own_user())?;
            let threads = engine.start(runtime, Duration::from_millis(100))?;
            new_runtime()?.block_on(threads.watch(asked, PATIENCE))
        });
        Self {
            folder,
            phones,
            ask,
            engine,
        }
    }

    fn server(&self) -> (Server, Option<Event>) {
        let mut server = Server::connect(&self.folder.path().join("engine.sock"));
        let hello = server.hear();
        server.greet();
        (server, hello)
    }

    fn close(self) {
        self.ask.try_send(()).unwrap();
        self.engine.join().unwrap().unwrap();
    }
}

fn apply(server: &mut Server, site: Site, allow: Allow) -> Option<Event> {
    let site = Box::new(site);
    server.say(&Order::Apply { site, allow });
    server.hear()
}

fn applied(revision: u64) -> Option<Event> {
    let saved = false;
    Some(Event::Applied { revision, saved })
}

/// The phones that have signed in, and what the status warns of.
fn status(server: &mut Server) -> (Vec<String>, usize) {
    server.say(&Order::Status);
    let Some(Event::Status(status)) = server.hear() else {
        panic!("not a status");
    };
    let registered = status.registered.iter().map(ToString::to_string);
    let mut registered: Vec<_> = registered.collect();
    registered.sort();
    (registered, status.warnings.len())
}

#[test]
fn an_office_without_a_file_works_as_soon_as_the_server_has_sent_a_site() {
    let office = Office::open(None);
    let (mut server, _) = office.server();
    assert_eq!(status(&mut server), (vec![], 1));
    let [mut first, mut second] = ["101", "102"].map(|number| Phone::new(number, office.phones));
    first.is_refused();

    let new = site(1, &["101", "102"]);
    assert_eq!(apply(&mut server, new, Allow::default()), applied(1));
    first.sign_in();
    second.sign_in();
    let both = ["101", "102"].map(id_of).to_vec();
    assert_eq!(status(&mut server), (both, 0));
    // Without the server, calls go on.
    drop(server);
    first.call("102");
    second.expect("INVITE ");
    office.close();
}

#[test]
fn a_site_of_the_server_takes_the_place_of_the_one_from_the_file() {
    let office = Office::open(Some(site(5, &["101", "102"])));
    let (mut server, hello) = office.server();
    let Some(Event::Hello { revision: 5, .. }) = hello else {
        panic!("{hello:?}");
    };
    let [mut first, mut second] = ["101", "102"].map(|number| Phone::new(number, office.phones));
    first.sign_in();
    second.sign_in();

    // By the same rules as every later one.
    let refused = apply(&mut server, site(6, &[]), Allow::default());
    assert!(
        matches!(refused, Some(Event::Rejected { .. })),
        "{refused:?}"
    );
    let mut other = site(6, &["101", "103"]);
    other.database = DatabaseId::generate(&mut types::Repeatable::new(1));
    let refused = apply(&mut server, other.clone(), Allow::default());
    assert!(
        matches!(refused, Some(Event::Rejected { .. })),
        "{refused:?}"
    );
    let both = ["101", "102"].map(id_of).to_vec();
    assert_eq!(status(&mut server).0, both);

    let allow = Allow {
        other_database: true,
        ..Allow::default()
    };
    assert_eq!(apply(&mut server, other, allow), applied(6));
    // The phone that is not in it is out at once, and the new one gets in.
    assert_eq!(status(&mut server).0, [id_of("101")]);
    second.is_refused();
    let mut third = Phone::new("103", office.phones);
    third.sign_in();
    first.call("103");
    third.expect("INVITE ");
    office.close();
}
