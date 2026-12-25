//! A phone that sends back all sound that it hears. It answers every call, and does what it is told
//! on its standard input:
//!
//!     call 101 | hold | resume | only 0 | packets 40 | speak | hang up | heard
//!
//! `only` offers this codec and no other one. `packets` asks for packets of so many milliseconds,
//! and its own stay as they are. After `speak`, it sends sound of its own until the end of the call,
//! and not what it hears.
//!
//! On its standard output it says what happens, one line each: `signed in`, `talking`, `refused 486`,
//! `changed 200 8 0`, `other side sendonly 8 0`, `speaking`, `heard 150 0`, `ended`. The numbers
//! after a change are the codecs that the other side has named. Those of `heard` are the packets from
//! the right place and those from anywhere else, since the last time.

use std::{
    env,
    error::Error,
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
    time::Duration,
};

use rsipstack::{
    EndpointBuilder,
    dialog::{
        authenticate::Credential,
        dialog::{Dialog, DialogState, DialogStateReceiver, DialogStateSender},
        dialog_layer::DialogLayer,
        invitation::InviteOption,
        invite_dialog::InviteDialog,
        registration::Registration,
    },
    sip::{ContentType, Header, Method, StatusCode, Uri},
    transaction::{Transaction, TransactionReceiver, key::TransactionRole},
    transport::{TransportLayer, udp::UdpConnection},
};
use tokio::{
    io::{AsyncBufReadExt, BufReader, stdin},
    net::UdpSocket,
    time::interval,
};
use tokio_util::sync::CancellationToken;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

const USE: &str = "use: rsip <our address> <server> <user>, with the password in RSIP_PASSWORD";
const DESCRIPTION: &str = "application/sdp";
/// PCMA and PCMU, the better one first.
const CODECS: [u8; 2] = [8, 0];

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [ours, server, user] = args.as_slice() else {
        return Err(USE.into());
    };
    let ours: IpAddr = ours.parse()?;
    let credential = Credential {
        username: user.clone(),
        password: env::var("RSIP_PASSWORD")?,
        realm: None,
        auth_username: None,
    };

    let cancel = CancellationToken::new();
    let transport = TransportLayer::new(cancel.clone());
    let any = SocketAddr::new(ours, 0);
    let udp = UdpConnection::create_connection(any, None, Some(cancel.child_token())).await?;
    let address = udp.get_addr().clone();
    transport.add_transport(udp.into());
    let endpoint = EndpointBuilder::new()
        .with_cancel_token(cancel)
        .with_transport_layer(transport)
        .build();
    let requests = endpoint.incoming_transactions()?;
    let inner = endpoint.inner.clone();
    tokio::spawn(async move { inner.serve().await });

    let contact = Registration::create_nat_aware_contact(user, None, &address);
    let mut registration = Registration::new(endpoint.inner.clone(), Some(credential.clone()));
    registration.contact = Some(contact.clone());
    let server_uri = format!("sip:{server}");
    let reply = registration.register(uri(&server_uri)?, Some(300)).await?;
    if reply.status_code != StatusCode::OK {
        return Err(format!("could not sign in: {}", reply.status_code).into());
    }

    let dialogs = DialogLayer::new(endpoint.inner.clone());
    let (changes, happens) = dialogs.new_dialog_state_channel();
    let phone = Arc::new(Phone {
        sound: UdpSocket::bind(any).await?,
        user: user.clone(),
        server: server.clone(),
        contact: contact.uri,
        credential,
        dialogs,
        changes,
        version: AtomicU32::new(0),
        call: Mutex::default(),
    });
    tokio::spawn(phone.clone().answer_requests(requests));
    tokio::spawn(phone.clone().follow(happens));
    tokio::spawn(phone.clone().send_back());
    tokio::spawn(phone.clone().speak());
    say("signed in");

    let mut orders = BufReader::new(stdin()).lines();
    while let Some(order) = orders.next_line().await? {
        phone.obey(&order).await?;
    }
    Ok(())
}

fn say(what: impl std::fmt::Display) {
    println!("{what}");
}

fn uri(text: &str) -> Result<Uri> {
    Uri::try_from(text).map_err(|e| format!("{text}: {e}").into())
}

struct Phone {
    sound: UdpSocket,
    user: String,
    server: String,
    contact: Uri,
    credential: Credential,
    dialogs: DialogLayer,
    changes: DialogStateSender,
    /// Of what we say about our sound.
    version: AtomicU32,
    call: Mutex<Call>,
}

/// The last one. There is only one at a time.
#[derive(Default)]
struct Call {
    dialog: Option<InviteDialog>,
    /// Where our sound goes, and where theirs has to come from.
    other: Option<SocketAddr>,
    /// The one that they like best.
    codec: u8,
    /// Sends sound of its own.
    speaks: bool,
    heard: u32,
    strays: u32,
}

impl Phone {
    fn call(&self) -> MutexGuard<'_, Call> {
        self.call.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn obey(&self, order: &str) -> Result<()> {
        match order.split_once(' ') {
            Some(("call", number)) => self.dial(number).await,
            Some(("hang", "up")) => Ok(self.dialog()?.bye().await?),
            Some(("only", codec)) => {
                let offer = self.describe("sendrecv", &[codec.parse()?])?;
                self.change(offer).await
            }
            Some(("packets", length)) => {
                let length: u8 = length.parse()?;
                let mut offer = self.describe("sendrecv", &CODECS)?;
                offer.extend(format!("a=ptime:{length}\r\n").bytes());
                self.change(offer).await
            }
            None if order == "hold" => self.change(self.describe("sendonly", &CODECS)?).await,
            None if order == "resume" => self.change(self.describe("sendrecv", &CODECS)?).await,
            None if order == "speak" => {
                self.call().speaks = true;
                say("speaking");
                Ok(())
            }
            None if order == "heard" => {
                let mut call = self.call();
                say(format_args!("heard {} {}", call.heard, call.strays));
                (call.heard, call.strays) = (0, 0);
                Ok(())
            }
            _ => Err(format!("what is {order:?}?").into()),
        }
    }

    fn dialog(&self) -> Result<InviteDialog> {
        self.call().dialog.clone().ok_or("there is no call".into())
    }

    async fn dial(&self, number: &str) -> Result<()> {
        let invite = InviteOption {
            caller: uri(&format!("sip:{}@{}", self.user, self.server))?,
            callee: uri(&format!("sip:{number}@{}", self.server))?,
            contact: self.contact.clone(),
            credential: Some(self.credential.clone()),
            content_type: Some(DESCRIPTION.into()),
            offer: Some(self.describe("sendrecv", &CODECS)?),
            ..InviteOption::default()
        };
        let changes = self.changes.clone();
        let (dialog, reply) = self.dialogs.do_invite(invite, changes).await?;
        match reply {
            Some(reply) if reply.status_code == StatusCode::OK => {
                self.begin(dialog, &reply.body)?;
                say("talking");
            }
            Some(reply) => say(format_args!("refused {}", reply.status_code.code())),
            None => say("refused 0"),
        }
        Ok(())
    }

    /// Offers something new during the call.
    async fn change(&self, offer: Vec<u8>) -> Result<()> {
        let headers = Some(vec![content_type()]);
        let reply = self.dialog()?.reinvite(headers, Some(offer)).await?;
        let code = reply.as_ref().map_or(0, |reply| reply.status_code.code());
        let mut named = String::new();
        if let Some(reply) = reply.filter(|_| code == 200) {
            let theirs = read(&reply.body)?;
            self.agrees(&theirs)?;
            named = list(&theirs.codecs);
        }
        say(format_args!("changed {code}{named}"));
        Ok(())
    }

    fn begin(&self, dialog: InviteDialog, theirs: &[u8]) -> Result<()> {
        let theirs = read(theirs)?;
        *self.call() = Call {
            dialog: Some(dialog),
            ..Call::default()
        };
        self.agrees(&theirs)
    }

    /// From now on, the sound goes by what the other side has said last.
    fn agrees(&self, theirs: &Theirs) -> Result<()> {
        let codec = theirs.best()?;
        let mut call = self.call();
        (call.other, call.codec) = (Some(theirs.from), codec);
        Ok(())
    }

    async fn answer_requests(self: Arc<Self>, mut requests: TransactionReceiver) {
        while let Some(request) = requests.recv().await {
            let phone = self.clone();
            // Handling an INVITE takes until its ACK is here.
            tokio::spawn(async move {
                if let Err(why) = phone.answer_request(request).await {
                    say(format_args!("trouble with a request: {why}"));
                }
            });
        }
    }

    async fn answer_request(&self, mut request: Transaction) -> Result<()> {
        if let Some(Dialog::Invite(mut dialog)) = self.dialogs.match_dialog(&request) {
            return Ok(dialog.handle(&mut request).await?);
        }
        let code = match request.original.method {
            Method::Invite => {
                let (changes, contact) = (self.changes.clone(), self.contact.clone());
                let dialogs = &self.dialogs;
                let mut dialog =
                    dialogs.get_or_create_server_invite(&request, changes, None, Some(contact))?;
                return Ok(dialog.handle(&mut request).await?);
            }
            Method::Ack => return Ok(()),
            Method::Options => StatusCode::OK,
            _ => StatusCode::CallTransactionDoesNotExist,
        };
        Ok(request.reply(code).await?)
    }

    async fn follow(self: Arc<Self>, mut changes: DialogStateReceiver) {
        while let Some(change) = changes.recv().await {
            if let Err(why) = self.happened(change).await {
                say(format_args!("trouble with a call: {why}"));
            }
        }
    }

    async fn happened(&self, change: DialogState) -> Result<()> {
        match change {
            DialogState::Calling(id) => {
                let Some(Dialog::Invite(dialog)) = self.dialogs.get_dialog(&id) else {
                    return Ok(());
                };
                if dialog.role() == TransactionRole::Server {
                    let offer = dialog.initial_request().body;
                    let codec = read(&offer)?.best()?;
                    self.begin(dialog.clone(), &offer)?;
                    dialog.ringing(None, None)?;
                    let answer = self.describe("sendrecv", &[codec])?;
                    dialog.accept(Some(vec![content_type()]), Some(answer))?;
                    say("talking");
                }
            }
            DialogState::Updated(_, request, handle) => {
                let theirs = read(&request.body)?;
                self.agrees(&theirs)?;
                let way = match theirs.way {
                    "sendonly" => "recvonly",
                    "recvonly" => "sendonly",
                    way => way,
                };
                let answer = self.describe(way, &[theirs.best()?])?;
                let headers = Some(vec![content_type()]);
                let sent = handle.respond(StatusCode::OK, headers, Some(answer));
                sent.await.map_err(|_| "nobody sends our answer")?;
                let named = list(&theirs.codecs);
                say(format_args!("other side {}{named}", theirs.way));
            }
            DialogState::Terminated(id, _) => {
                self.dialogs.remove_dialog(&id);
                self.call().other = None;
                say("ended");
            }
            _ => {}
        }
        Ok(())
    }

    fn describe(&self, way: &str, codecs: &[u8]) -> Result<Vec<u8>> {
        let ours = self.sound.local_addr()?;
        let (ip, port) = (ours.ip(), ours.port());
        let version = self.version.fetch_add(1, Relaxed);
        let codecs = list(codecs);
        let text = format!(
            "v=0\r\no=- 1 {version} IN IP4 {ip}\r\ns=-\r\nc=IN IP4 {ip}\r\nt=0 0\r\n\
             m=audio {port} RTP/AVP{codecs}\r\na={way}\r\n"
        );
        Ok(text.into_bytes())
    }

    async fn send_back(self: Arc<Self>) {
        let mut packet = [0; 2048];
        // An error is about a packet that came back from someone who is not there any more.
        loop {
            let Ok((length, from)) = self.sound.recv_from(&mut packet).await else {
                continue;
            };
            let goes_back = {
                let mut call = self.call();
                let is_theirs = call.other == Some(from);
                call.heard += u32::from(is_theirs);
                call.strays += u32::from(!is_theirs);
                is_theirs && !call.speaks
            };
            if goes_back && let Some(packet) = packet.get(..length) {
                let _ = self.sound.send_to(packet, from).await;
            }
        }
    }

    async fn speak(self: Arc<Self>) {
        let (mut every, mut number) = (interval(Duration::from_millis(20)), 0_u16);
        loop {
            every.tick().await;
            number = number.wrapping_add(1);
            let to = {
                let call = self.call();
                let other = call.other.filter(|_| call.speaks);
                other.map(|other| (other, call.codec))
            };
            if let Some((other, codec)) = to {
                let _ = self.sound.send_to(&silence(codec, number), other).await;
            }
        }
    }
}

/// One packet of RTP.
fn silence(codec: u8, number: u16) -> Vec<u8> {
    let [high, low] = number.to_be_bytes();
    let mut packet = vec![0x80, codec, high, low];
    packet.extend((u32::from(number) * 160).to_be_bytes());
    packet.extend([0, 0, 0, 1]);
    packet.extend([if codec == 0 { 0xff } else { 0xd5 }; 160]);
    packet
}

fn list(codecs: &[u8]) -> String {
    codecs.iter().map(|codec| format!(" {codec}")).collect()
}

fn content_type() -> Header {
    Header::ContentType(ContentType::new(DESCRIPTION))
}

/// What the other side says about its sound.
struct Theirs {
    from: SocketAddr,
    /// The one that it likes best comes first.
    codecs: Vec<u8>,
    way: &'static str,
}

impl Theirs {
    fn best(&self) -> Result<u8> {
        self.codecs.first().copied().ok_or("no codec".into())
    }
}

fn read(description: &[u8]) -> Result<Theirs> {
    let text = std::str::from_utf8(description)?;
    let find = |start| text.lines().find_map(|line| line.strip_prefix(start));
    let host = find("c=IN IP4 ").ok_or("no address for the sound")?;
    let media = find("m=audio ").ok_or("no sound")?;
    let mut parts = media.split(' ');
    let port = parts.next().ok_or("no port for the sound")?;
    let codecs: std::result::Result<Vec<u8>, _> = parts.skip(1).map(str::parse).collect();
    let ways = ["sendonly", "recvonly", "inactive"];
    let is_there = |way: &&str| text.contains(&format!("a={way}\r\n"));
    Ok(Theirs {
        from: SocketAddr::new(host.parse()?, port.parse()?),
        codecs: codecs?,
        way: ways.into_iter().find(is_there).unwrap_or("sendrecv"),
    })
}
