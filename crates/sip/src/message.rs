//! Reads and writes messages, as in RFC 3261.
//!
//! Strangers reach this code. It takes whatever RFC 3261 allows, and of the rest only what cannot
//! be misunderstood. A request that makes no sense still gets a reply when it says enough to
//! address one.

use std::{
    fmt::{self, Display, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
};

use types::{Dialled, Sdp, limits};

/// How many values `Via` and `Record-Route` can have. Each one is a machine on the way, and in an
/// office there is hardly ever one.
const MOST_ON_THE_WAY: usize = 10;

/// How many bytes the address in a `Contact` can have. We keep it, and it stands in every request
/// to that phone.
const LONGEST_CONTACT: usize = 512;

pub const WRONG_CONTACT: &str = "a mistake in its Contact";

/// Where someone listens who names no port.
pub const SIP_PORT: u16 = 5060;

/// How many seconds a phone should wait before it asks again for what we cannot do just now.
const RETRY_AFTER: u32 = 2;

/// How many bytes the value of a `Refer-To` can have. It names a number, and at most one call.
const LONGEST_REFER: usize = 1024;

/// All that we understand.
pub const ALLOW: &str = "INVITE, ACK, CANCEL, BYE, OPTIONS, REGISTER";

/// The same for phones. Only they can transfer a call.
pub const ALLOW_PHONES: &str = "INVITE, ACK, CANCEL, BYE, OPTIONS, REGISTER, REFER";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Method {
    Register,
    Invite,
    Ack,
    Cancel,
    Bye,
    Options,
    Refer,
    Notify,
    Other(Box<str>),
}

impl Method {
    /// Upper and lower case differ in a method.
    fn read(text: &str) -> Option<Self> {
        Some(match text {
            "REGISTER" => Self::Register,
            "INVITE" => Self::Invite,
            "ACK" => Self::Ack,
            "CANCEL" => Self::Cancel,
            "BYE" => Self::Bye,
            "OPTIONS" => Self::Options,
            "REFER" => Self::Refer,
            "NOTIFY" => Self::Notify,
            other if is_token(other) => Self::Other(other.into()),
            _ => return None,
        })
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Register => "REGISTER",
            Self::Invite => "INVITE",
            Self::Ack => "ACK",
            Self::Cancel => "CANCEL",
            Self::Bye => "BYE",
            Self::Options => "OPTIONS",
            Self::Refer => "REFER",
            Self::Notify => "NOTIFY",
            Self::Other(name) => name,
        }
    }
}

/// The headers that mean something to us. All others are dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Name {
    Authorization,
    CSeq,
    CallId,
    Contact,
    ContentLength,
    ContentType,
    Expires,
    From,
    MinExpires,
    /// `P-Asserted-Identity`, from RFC 3325.
    PAssertedIdentity,
    Privacy,
    ProxyAuthenticate,
    RecordRoute,
    /// Whether whoever sends a `REFER` wants to hear what becomes of it.
    ReferSub,
    ReferTo,
    RemotePartyId,
    Require,
    RetryAfter,
    Timestamp,
    To,
    UserAgent,
    Via,
    WwwAuthenticate,
}

impl Name {
    fn read(text: &str) -> Option<Self> {
        Some(match &*text.to_ascii_lowercase() {
            "authorization" => Self::Authorization,
            "cseq" => Self::CSeq,
            "call-id" | "i" => Self::CallId,
            "contact" | "m" => Self::Contact,
            "content-length" | "l" => Self::ContentLength,
            "content-type" | "c" => Self::ContentType,
            "expires" => Self::Expires,
            "from" | "f" => Self::From,
            "min-expires" => Self::MinExpires,
            "p-asserted-identity" => Self::PAssertedIdentity,
            "privacy" => Self::Privacy,
            "proxy-authenticate" => Self::ProxyAuthenticate,
            "record-route" => Self::RecordRoute,
            "refer-sub" => Self::ReferSub,
            "refer-to" | "r" => Self::ReferTo,
            "remote-party-id" => Self::RemotePartyId,
            "require" => Self::Require,
            "retry-after" => Self::RetryAfter,
            "timestamp" => Self::Timestamp,
            "to" | "t" => Self::To,
            "user-agent" => Self::UserAgent,
            "via" | "v" => Self::Via,
            "www-authenticate" => Self::WwwAuthenticate,
            _ => return None,
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Headers(Vec<(Name, Box<str>)>);

/// Only the names. `Authorization` must not get into a log, and nor must who calls whom.
impl fmt::Debug for Headers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = self.0.iter().map(|(name, _)| name);
        f.debug_list().entries(names).finish()
    }
}

impl Headers {
    /// A line that begins with a space goes on with the one before it.
    fn read<'a>(lines: impl Iterator<Item = &'a str>) -> Option<Self> {
        let mut headers: Vec<(Option<Name>, String)> = Vec::new();
        for line in lines {
            if line.starts_with(is_space) {
                let (_, value) = headers.last_mut()?;
                value.push(' ');
                value.push_str(line.trim_matches(is_space));
            } else {
                let (name, value) = read_header(line)?;
                headers.push((Name::read(name), value.to_owned()));
            }
        }
        let known = headers.into_iter().filter_map(|(name, value)| {
            // A value that began on its second line has a space in front.
            Some((name?, value.trim_matches(is_space).into()))
        });
        Some(Self(known.collect()))
    }

    /// Each line as it is.
    pub fn all(&self, name: Name) -> impl Iterator<Item = &str> {
        let headers = self.0.iter();
        headers.filter_map(move |(known, value)| (*known == name).then_some(&**value))
    }

    /// The value of a header that can be there once.
    fn one(&self, name: Name) -> Result<Option<&str>, Bad> {
        let mut all = self.all(name);
        match (all.next(), all.next()) {
            (value, None) => Ok(value),
            _ => Err(Bad),
        }
    }

    fn needed(&self, name: Name) -> Result<&str, Bad> {
        self.one(name)?.ok_or(Bad)
    }

    /// The values of a header that can have several, in one line or in many.
    pub fn list(&self, name: Name) -> Result<Vec<&str>, Bad> {
        let mut values = Vec::new();
        for line in self.all(name) {
            values.extend(split(line, ',').ok_or(Bad)?);
        }
        if values.iter().any(|value| value.is_empty()) {
            return Err(Bad);
        }
        Ok(values)
    }

    /// `None` if there is none that makes sense.
    pub fn expires(&self) -> Option<u32> {
        seconds(self.all(Name::Expires).next()?)
    }

    fn content(&self, body: &[u8]) -> Content {
        if body.is_empty() {
            return Content::Nothing;
        }
        let kind = self.one(Name::ContentType).ok().flatten();
        let kind = kind.unwrap_or_default();
        let body = String::from_utf8_lossy(body);
        let sdp = Sdp::new(&*body).filter(|_| is_sdp(kind));
        match sdp {
            Some(sdp) => Content::Sdp(sdp),
            None => Content::Other(sdp_among_parts(kind, &body)),
        }
    }
}

/// The name and the value in a line that is a header.
fn read_header(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.split_once(':')?;
    let name = name.trim_end_matches(is_space);
    is_token(name).then(|| (name, value.trim_matches(is_space)))
}

/// Whether this value of `Content-Type` means a description of sound.
fn is_sdp(kind: &str) -> bool {
    let kind = kind.split(';').next().unwrap_or_default();
    let kind = kind.trim_matches(is_space);
    kind.eq_ignore_ascii_case("application/sdp")
}

/// The SDP in a body that has several parts (RFC 2046, 5.1). Some phones add to a call for help
/// where they are, as in RFC 6442.
fn sdp_among_parts(kind: &str, body: &str) -> Option<Sdp> {
    let parts = split(kind, ';')?;
    let (kind, params) = parts.split_first()?;
    let (kind, _) = kind.split_once('/')?;
    let params = read_params(params)?;
    let boundary = param(&params, "boundary")?.trim_matches('"');
    if !kind.eq_ignore_ascii_case("multipart") || boundary.is_empty() {
        return None;
    }
    // The first boundary can stand at the very beginning.
    let body = format!("\r\n{body}");
    let between = format!("\r\n--{boundary}");
    let mut parts = body.split(&between).skip(1);
    parts.find_map(|part| {
        let (head, sdp) = part.split_once("\r\n\r\n")?;
        // The rest of the line with the boundary is no header.
        let headers = Headers::read(head.split("\r\n").skip(1))?;
        if !headers.all(Name::ContentType).any(is_sdp) {
            return None;
        }
        let end = if sdp.ends_with("\r\n") { "" } else { "\r\n" };
        Sdp::new(format!("{sdp}{end}"))
    })
}

/// A part of a message that breaks a rule. A request with one gets 400.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bad;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Nothing,
    Sdp(Sdp),
    /// What nobody has to be able to read. If there is SDP among it, this is it.
    Other(Option<Sdp>),
}

impl Content {
    pub fn sdp(&self) -> Option<Sdp> {
        match self {
            Self::Sdp(sdp) => Some(sdp.clone()),
            Self::Nothing | Self::Other(_) => None,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    pub uri: Uri,
    pub branch: Box<str>,
    pub sent_by: Box<str>,
    pub from: Box<str>,
    pub from_tag: Option<Box<str>>,
    pub to_tag: Option<Box<str>>,
    pub call_id: Box<str>,
    pub cseq: u32,
    pub headers: Headers,
    pub record_route: Vec<Box<str>>,
    pub content: Content,
    pub echo: Echo,
}

/// As for `Headers`.
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut text = f.debug_struct("Request");
        text.field("method", &self.method);
        text.field("headers", &self.headers).finish_non_exhaustive()
    }
}

impl Request {
    /// Where the phone wants the later requests of the call to be addressed to. The error says why
    /// that cannot be done.
    pub fn contact(&self) -> Result<&str, &'static str> {
        let [contact] = *self.headers.list(Name::Contact).unwrap_or_default() else {
            return Err(WRONG_CONTACT);
        };
        read_contact(contact)
    }

    /// The first `Contact` that can be used, whatever the others are.
    pub fn any_contact(&self) -> Option<&str> {
        let lines = self.headers.all(Name::Contact);
        let mut contacts = lines.filter_map(|line| split(line, ',')).flatten();
        contacts.find_map(|contact| read_contact(contact).ok())
    }

    /// What a `REFER` asks for.
    pub fn refer(&self) -> Result<Refer, Bad> {
        let value = self.headers.needed(Name::ReferTo)?;
        if value.len() > LONGEST_REFER {
            return Err(Bad);
        }
        // Without brackets, some phones write all the same what belongs in between.
        let address = match value.contains('<') {
            true => Address::read(value).ok_or(Bad)?.uri,
            false => value,
        };
        let (address, headers) = address.split_once('?').unwrap_or((address, ""));
        let uri = Uri::read(address).filter(|uri| uri.scheme != Scheme::Other);
        let user = uri.ok_or(Bad)?.user;
        let wants_no_news = |value: &str| {
            let value = value.split(';').next().unwrap_or_default();
            value.trim_matches(is_space).eq_ignore_ascii_case("false")
        };
        Ok(Refer {
            to: user.as_deref().and_then(Dialled::parse),
            replaces: Replaces::among(headers)?,
            wants_news: !self.headers.all(Name::ReferSub).any(wants_no_news),
        })
    }

    /// The same without what is of no use for a call. Of a body with several parts, only the SDP is
    /// left.
    pub fn plain(&self) -> Self {
        let content = match &self.content {
            Content::Other(sdp) => sdp.clone().map_or(Content::Nothing, Content::Sdp),
            content => content.clone(),
        };
        Self {
            content,
            ..self.clone()
        }
    }
}

/// What a phone wants that gives its call to somebody else (RFC 3515).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refer {
    /// `None`: the address is not a number.
    pub to: Option<Dialled>,
    /// Its other call, whose place the first one is to take (RFC 3891).
    pub replaces: Option<Replaces>,
    /// Whether it wants to hear what becomes of that (RFC 4488).
    pub wants_news: bool,
}

/// Names a call. The tag of whoever is asked should come first, but some phones mix the two up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replaces {
    pub call_id: Box<str>,
    pub to_tag: Box<str>,
    pub from_tag: Box<str>,
}

impl Replaces {
    /// Among the headers in an address, which have percent signs in them. All others are for a new
    /// call that the phone would make by itself.
    fn among(headers: &str) -> Result<Option<Self>, Bad> {
        let mut values = headers.split('&').filter_map(|header| {
            let (name, value) = header.split_once('=')?;
            name.eq_ignore_ascii_case("Replaces").then_some(value)
        });
        match (values.next(), values.next()) {
            (None, _) => Ok(None),
            (Some(value), None) => Self::read(value).map(Some).ok_or(Bad),
            (Some(_), Some(_)) => Err(Bad),
        }
    }

    fn read(value: &str) -> Option<Self> {
        let value = without_percent(value)?;
        let parts = split(&value, ';')?;
        let (call_id, params) = parts.split_first()?;
        let params = read_params(params)?;
        let tag = |name| param(&params, name).filter(|tag| is_plain(tag));
        let is_whole = !call_id.is_empty() && call_id.bytes().all(|b| b.is_ascii_graphic());
        is_whole.then_some(Self {
            call_id: (*call_id).into(),
            to_tag: tag("to-tag")?.into(),
            from_tag: tag("from-tag")?.into(),
        })
    }
}

/// `None` if a percent sign has no two digits behind it, or if that is not text.
fn without_percent(text: &str) -> Option<String> {
    let digit = |byte: Option<u8>| char::from(byte?).to_digit(16);
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(match byte {
            b'%' => u8::try_from(digit(rest.next())? << 4 | digit(rest.next())?).ok()?,
            byte => byte,
        });
    }
    String::from_utf8(bytes).ok()
}

fn read_contact(value: &str) -> Result<&str, &'static str> {
    let address = Address::read(value).ok_or(WRONG_CONTACT)?;
    read_place(address.uri).map(|_| address.uri)
}

/// The address in a `Contact`, if requests can be sent to it. The error says why not.
pub fn read_place(text: &str) -> Result<Uri, &'static str> {
    if text.len() > LONGEST_CONTACT {
        return Err("the address in its Contact is longer than 512 bytes");
    }
    let uri = Uri::read(text).filter(|uri| uri.is_sip() && !uri.has_headers);
    uri.ok_or(WRONG_CONTACT)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub code: u16,
    pub branch: Box<str>,
    pub to_tag: Option<Box<str>>,
    pub call_id: Box<str>,
    pub cseq: u32,
    pub method: Method,
    /// Where later requests of the call are addressed to.
    pub contact: Option<Box<str>>,
    pub record_route: Vec<Box<str>>,
    pub content: Content,
    pub headers: Headers,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    Request(Box<Request>),
    Response(Box<Response>),
    /// A request that gets this reply and nothing else. `why` is for the log.
    Refused {
        code: u16,
        echo: Echo,
        why: &'static str,
    },
}

/// Something that cannot even be answered. The text is ours, so it is safe in a log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable(pub &'static str);

/// Whether somebody calls emergency services with this. It is for messages that cannot be read, so
/// it looks only at the first line, and that one can have mistakes.
pub fn seems_for_help(bytes: &[u8]) -> bool {
    let mut lines = bytes.split(|byte| matches!(byte, b'\r' | b'\n'));
    let start = lines.find(|line| !line.is_empty()).unwrap_or_default();
    let start = String::from_utf8_lossy(start);
    let mut words = start.split_ascii_whitespace();
    let (Some("INVITE"), Some(address)) = (words.next(), words.next()) else {
        return false;
    };
    if let Some(uri) = Uri::read(address) {
        return uri.is_for_help();
    }
    // Also without `sip:` in front.
    let address = address.trim_start_matches('<');
    let behind_colon = address.split_once(':').map(|(_, rest)| rest);
    let texts = [Some(address), behind_colon];
    texts.into_iter().flatten().any(|text| {
        let user = text.split(['@', ':', ';', '?', '>']).next();
        is_number_for_help(user.unwrap_or_default())
    })
}

/// How to answer a request that cannot be read. It takes what there is: a line that is no header is
/// left out, and so is everything beyond the limits for a message. `None` if the rest does not say
/// who has sent what.
pub fn whom_to_tell(bytes: &[u8], source: Option<SocketAddr>) -> Option<Echo> {
    let start = bytes
        .iter()
        .position(|byte| !matches!(byte, b'\r' | b'\n'))?;
    let message = bytes.get(start..)?;
    let message = message.get(..limits::SIP_BYTES_UDP).unwrap_or(message);
    let text = String::from_utf8_lossy(message).replace(char::REPLACEMENT_CHARACTER, "?");
    // What comes after the last end of a line may be only a part of one.
    let (lines, _) = text.rsplit_once('\n')?;
    let lines = lines.split('\n').map(|line| line.trim_end_matches('\r'));
    let head = lines.skip(1).take_while(|line| !line.is_empty());
    let mut headers = 0;
    let mut is_taken = false;
    let taken = head.filter(|line| {
        // One that begins with a space belongs to the one before it, whatever became of that.
        if !line.starts_with(is_space) {
            headers += 1;
            is_taken = headers <= limits::SIP_HEADERS && read_header(line).is_some();
        }
        is_taken
    });
    let (_, echo) = Echo::read(&Headers::read(taken)?, source, bytes.len())?;
    Some(echo)
}

/// `source` is where the message really came from. The reply names it.
pub fn parse(bytes: &[u8], source: Option<SocketAddr>) -> Result<Parsed, Unreadable> {
    const END: &[u8] = b"\r\n\r\n";
    let end = bytes.windows(END.len()).position(|part| part == END);
    let (head, body) = end
        .and_then(|end| Some((bytes.get(..end)?, bytes.get(end + END.len()..)?)))
        .ok_or(Unreadable("its headers do not end"))?;
    // Some phones write names in an older character set. That must not stop a call. A question mark
    // is one byte, so nothing gets longer than it was.
    let head = String::from_utf8_lossy(head).replace(char::REPLACEMENT_CHARACTER, "?");
    let mut lines = head.split("\r\n");
    if lines.clone().any(|line| line.contains(['\r', '\n'])) {
        return Err(Unreadable("a line of it ends in an unusual way"));
    }
    let start = lines.next().unwrap_or_default();
    let headers = Headers::read(lines).ok_or(Unreadable("a line of it is not a header"))?;

    if let Some(rest) = start.strip_prefix("SIP/2.0 ") {
        let response = read_response(rest, headers, body);
        let response = response.map_err(|Bad| Unreadable("it is a response with a mistake"))?;
        return Ok(Parsed::Response(Box::new(response)));
    }
    let method = start.split(' ').next().and_then(Method::read);
    let method = method.ok_or(Unreadable("it does not begin like a message"))?;
    let is_ack = method == Method::Ack;
    let (via, echo) =
        Echo::read(&headers, source, bytes.len()).ok_or(Unreadable("nobody can answer it"))?;
    match read_request(start, method, via, headers, &echo, body) {
        Ok(request) => Ok(Parsed::Request(Box::new(request))),
        // Nobody may answer an ACK.
        Err(_) if is_ack => Err(Unreadable("it is an ACK with a mistake")),
        Err((code, why)) => Ok(Parsed::Refused { code, echo, why }),
    }
}

/// The error is the code of the reply, and why.
fn read_request(
    start: &str,
    method: Method,
    via: Via,
    headers: Headers,
    echo: &Echo,
    body: &[u8],
) -> Result<Request, (u16, &'static str)> {
    let parts: Vec<&str> = start.splitn(4, ' ').collect();
    let [_, uri, version] = *parts else {
        return Err((400, "a mistake in its first line"));
    };
    if version != "SIP/2.0" {
        return Err(match version.starts_with("SIP/") {
            true => (505, "it is not SIP/2.0"),
            false => (400, "a mistake in its first line"),
        });
    }
    let uri = Uri::read(uri).ok_or((400u16, "a mistake in the address in its first line"))?;
    if uri.scheme == Scheme::Other {
        return Err((416, "it is for an address of an unknown kind"));
    }
    // Headers in an address are for someone who makes a new request from it. In a call for help
    // they do not matter.
    if uri.has_headers && !uri.is_for_help() {
        return Err((400, "the address in its first line has headers"));
    }
    let wrong = |why: &'static str| move |Bad| (400u16, why);
    let from = headers.needed(Name::From);
    let from = from.map_err(wrong("a mistake in its From"))?;
    let (cseq, cseq_method) = cseq(&headers).map_err(wrong("a mistake in its CSeq"))?;
    if cseq_method != method {
        return Err((400, "its CSeq has another method"));
    }
    let to_tag = headers.needed(Name::To).and_then(tag);
    let body = cut(&headers, body).map_err(wrong("a mistake in its Content-Length"))?;
    Ok(Request {
        uri,
        branch: via.branch,
        sent_by: via.sent_by,
        from: without_end(from).into(),
        from_tag: tag(from).map_err(wrong("a mistake in its From"))?,
        to_tag: to_tag.map_err(wrong("a mistake in its To"))?,
        call_id: call_id(&headers).map_err(wrong("a mistake in its Call-ID"))?,
        cseq,
        record_route: record_route(&headers).map_err(wrong("a mistake in its Record-Route"))?,
        content: headers.content(body),
        method,
        headers,
        echo: echo.clone(),
    })
}

fn read_response(rest: &str, headers: Headers, body: &[u8]) -> Result<Response, Bad> {
    let code = rest.split(' ').next().unwrap_or_default();
    let is_code = code.len() == 3 && code.bytes().all(|b| b.is_ascii_digit());
    let code = code.parse().ok().filter(|code| (100..700).contains(code));
    // With two of them, the response is for someone behind us, and nobody is.
    let [via] = *headers.list(Name::Via)? else {
        return Err(Bad);
    };
    let (cseq, method) = cseq(&headers)?;
    // It is used only if it makes sense, because the call exists all the same.
    let contacts = headers.list(Name::Contact).unwrap_or_default();
    let contact = contacts.first();
    let contact = contact.and_then(|contact| read_contact(contact).ok());
    Ok(Response {
        code: code.filter(|_| is_code).ok_or(Bad)?,
        branch: Via::read(via).ok_or(Bad)?.branch,
        to_tag: tag(headers.needed(Name::To)?)?,
        call_id: call_id(&headers)?,
        cseq,
        method,
        contact: contact.map(Into::into),
        record_route: record_route(&headers)?,
        content: headers.content(cut(&headers, body)?),
        headers,
    })
}

/// The way that later requests of the call have to take.
fn record_route(headers: &Headers) -> Result<Vec<Box<str>>, Bad> {
    let routes = headers.list(Name::RecordRoute)?;
    if routes.len() > MOST_ON_THE_WAY {
        return Err(Bad);
    }
    Ok(routes.into_iter().map(Into::into).collect())
}

/// A packet can have more in it than the message. Less means that something is missing.
fn cut<'a>(headers: &Headers, body: &'a [u8]) -> Result<&'a [u8], Bad> {
    match headers.one(Name::ContentLength)? {
        None => Ok(body),
        Some(length) => {
            let is_number = length.bytes().all(|b| b.is_ascii_digit());
            let length = length.parse().ok().filter(|_: &usize| is_number);
            body.get(..length.ok_or(Bad)?).ok_or(Bad)
        }
    }
}

fn cseq(headers: &Headers) -> Result<(u32, Method), Bad> {
    let value = headers.needed(Name::CSeq)?;
    let (number, method) = value.split_once(is_space).ok_or(Bad)?;
    let is_number = number.bytes().all(|b| b.is_ascii_digit());
    let number = number.parse().ok();
    let number = number.filter(|number| is_number && *number <= u32::MAX / 2);
    let method = Method::read(method.trim_matches(is_space));
    Ok((number.ok_or(Bad)?, method.ok_or(Bad)?))
}

fn call_id(headers: &Headers) -> Result<Box<str>, Bad> {
    let id = headers.needed(Name::CallId)?;
    let is_whole = !id.is_empty() && !id.contains(is_space);
    is_whole.then(|| id.into()).ok_or(Bad)
}

fn tag(value: &str) -> Result<Option<Box<str>>, Bad> {
    let address = Address::read(value).ok_or(Bad)?;
    match address.param("tag") {
        None => Ok(None),
        Some(tag) if is_plain(tag) => Ok(Some(tag.into())),
        Some(_) => Err(Bad),
    }
}

/// Digits only. A number that is too large is the longest time there is.
pub fn seconds(text: &str) -> Option<u32> {
    let is_number = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    is_number.then(|| text.parse().unwrap_or(u32::MAX))
}

/// What every reply repeats from its request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Echo {
    /// To which port of the sender the replies go. `None`: the one that the request came from.
    pub port: Option<u16>,
    /// `Via`, `From`, `Call-ID`, `CSeq` and `Timestamp`, ready to be sent.
    head: Box<str>,
    /// `Record-Route`, only for replies that begin a call.
    routes: Box<str>,
    pub to: Box<str>,
    has_tag: bool,
    /// How long the request was.
    length: usize,
}

impl Echo {
    /// Takes the first of each header, also when there are too many of them, except for `Via`: a
    /// reply without all of its values would not find its way.
    fn read(headers: &Headers, source: Option<SocketAddr>, length: usize) -> Option<(Via, Self)> {
        let vias = headers.list(Name::Via).ok()?;
        if vias.len() > MOST_ON_THE_WAY {
            return None;
        }
        let (first, others) = vias.split_first()?;
        let via = Via::read(first)?;
        let mut head = Lines::default();
        head.add("Via", via.with_source(source));
        for other in others {
            head.add("Via", other);
        }
        for (name, text) in [
            (Name::From, "From"),
            (Name::CallId, "Call-ID"),
            (Name::CSeq, "CSeq"),
        ] {
            head.add(text, headers.all(name).next()?);
        }
        if let Some(timestamp) = headers.all(Name::Timestamp).next() {
            head.add("Timestamp", timestamp);
        }
        let mut routes = Lines::default();
        for route in headers.all(Name::RecordRoute) {
            routes.add("Record-Route", route);
        }
        let to: Box<str> = without_end(headers.all(Name::To).next()?).into();
        let echo = Self {
            port: via.port_for_replies(source),
            head: head.0.into(),
            routes: routes.0.into(),
            has_tag: tag(&to).is_ok_and(|tag| tag.is_some()),
            to,
            length,
        };
        Some((via, echo))
    }

    /// The same whenever the same request comes from the same place.
    pub fn head(&self) -> &str {
        &self.head
    }

    /// Whether someone who has not signed in may get this reply. Anyone can write the address of
    /// someone else on a request, so a reply must not be much longer than what it answers. Phones
    /// say so much about themselves that this stops none of them.
    pub fn is_worth(&self, reply: &[u8]) -> bool {
        reply.len() <= self.length.saturating_mul(2)
    }

    pub fn bytes(&self) -> usize {
        self.head.len() + self.routes.len() + self.to.len()
    }

    /// `tag` is ours. It is left out when the request had one already.
    pub fn reply(&self, code: u16, tag: &str) -> Draft {
        let mut lines = Lines(format!("SIP/2.0 {code} {}\r\n", reason(code)));
        lines.0.push_str(&self.head);
        if self.has_tag || code == 100 {
            lines.add("To", &self.to);
        } else {
            lines.add("To", format_args!("{};tag={tag}", self.to));
        }
        if (101..300).contains(&code) {
            lines.0.push_str(&self.routes);
        }
        match code {
            415 => lines.add("Accept", "application/sdp"),
            500 => lines.add("Retry-After", RETRY_AFTER),
            _ => {}
        }
        Draft(lines)
    }
}

/// A message that is being written.
#[derive(Debug, Clone)]
pub struct Draft(Lines);

impl Draft {
    /// `uri` has been read by `Uri::read`, or it is ours.
    pub fn request(method: &Method, uri: &str) -> Self {
        Self(Lines(format!("{} {uri} SIP/2.0\r\n", method.as_str())))
    }

    pub fn header(mut self, name: &str, value: impl Display) -> Self {
        self.0.add(name, value);
        self
    }

    pub fn finish(self, sdp: Option<&Sdp>) -> Vec<u8> {
        match sdp {
            Some(sdp) => self.finish_with("application/sdp", sdp.as_str()),
            None => self.end(""),
        }
    }

    pub fn finish_with(self, kind: &str, body: &str) -> Vec<u8> {
        self.header("Content-Type", kind).end(body)
    }

    fn end(self, body: &str) -> Vec<u8> {
        let mut lines = self.header("Content-Length", body.len()).0;
        lines.0.push_str("\r\n");
        lines.0.push_str(body);
        lines.0.into_bytes()
    }
}

/// One of our own requests, as it went out.
#[derive(Debug, Clone, Copy)]
pub struct Written<'a> {
    first: &'a str,
    /// The address in the first line, letter by letter.
    pub uri: &'a str,
    pub cseq: u32,
    headers: &'a str,
    body: &'a str,
}

impl<'a> Written<'a> {
    /// `None` only if a `Draft` has not written it.
    pub fn read(request: &'a [u8]) -> Option<Self> {
        let text = str::from_utf8(request).ok()?;
        let (head, body) = text.split_once("\r\n\r\n")?;
        let (first, headers) = head.split_once("\r\n")?;
        let mut numbers = headers.split("\r\n");
        let number = numbers.find_map(|line| line.strip_prefix("CSeq: "))?;
        let (cseq, _) = number.split_once(' ')?;
        Some(Self {
            first,
            uri: first.split(' ').nth(1)?,
            cseq: cseq.parse().ok()?,
            headers,
            body,
        })
    }

    /// The same as a new request (RFC 3261, 22.2): with this branch, this number and these headers,
    /// which take the place of those with the same names.
    pub fn again(&self, branch: &str, cseq: u32, more: &[(&str, &str)]) -> Vec<u8> {
        let mut lines = Lines(format!("{}\r\n", self.first));
        for line in self.headers.split("\r\n") {
            let (name, value) = line.split_once(": ").unwrap_or((line, ""));
            match name {
                // Our branch is the last word in it.
                "Via" => {
                    let (via, _) = value.rsplit_once(";branch=").unwrap_or((value, ""));
                    lines.add(name, format_args!("{via};branch={branch}"));
                }
                "CSeq" => {
                    let (_, method) = value.split_once(' ').unwrap_or_default();
                    lines.add(name, format_args!("{cseq} {method}"));
                    for (name, value) in more {
                        lines.add(name, value);
                    }
                }
                _ if more.iter().any(|(new, _)| *new == name) => {}
                _ => lines.add(name, value),
            }
        }
        lines.0.push_str("\r\n");
        lines.0.push_str(self.body);
        lines.0.into_bytes()
    }
}

#[derive(Debug, Clone, Default)]
struct Lines(String);

impl Lines {
    /// Whatever the value is, it stays one line. So nobody can add a header of their own.
    fn add(&mut self, name: &str, value: impl Display) {
        struct OneLine<'a>(&'a mut String);
        impl Write for OneLine<'_> {
            fn write_str(&mut self, text: &str) -> fmt::Result {
                let safe = |c| if matches!(c, '\r' | '\n') { ' ' } else { c };
                self.0.extend(text.chars().map(safe));
                Ok(())
            }
        }
        // Writing into a string cannot fail.
        let _ = write!(OneLine(&mut self.0), "{name}: {value}");
        self.0.push_str("\r\n");
    }
}

fn reason(code: u16) -> &'static str {
    match code {
        100 => "Trying",
        180 => "Ringing",
        183 => "Session Progress",
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        415 => "Unsupported Media Type",
        416 => "Unsupported URI Scheme",
        420 => "Bad Extension",
        480 => "Temporarily Unavailable",
        481 => "Call Does Not Exist",
        482 => "Loop Detected",
        486 => "Busy Here",
        487 => "Request Terminated",
        488 => "Not Acceptable Here",
        491 => "Request Pending",
        500 => "Server Internal Error",
        // Some phones show this one, also to somebody who has called for help.
        503 => "Not Connected",
        505 => "Version Not Supported",
        _ => "Unknown",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Sip,
    Sips,
    Tel,
    /// `urn:service:sos`, the address of emergency services (RFC 5031).
    Help,
    Other,
}

/// What people dial who want the same.
const HELP: &str = "000";

/// An address such as `sip:101@192.168.1.2:5060;transport=udp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uri {
    pub scheme: Scheme,
    /// As it was sent, with its percent signs and parameters. For `tel`, all of the number, and for
    /// `urn:service:sos` the one that people dial.
    pub user: Option<Box<str>>,
    /// Lower case. Empty for anything but `sip` and `sips`.
    pub host: Box<str>,
    pub port: Option<u16>,
    pub has_headers: bool,
}

impl Uri {
    pub fn read(text: &str) -> Option<Self> {
        let is_allowed = |b: u8| b.is_ascii_graphic() && !matches!(b, b'<' | b'>' | b'"');
        if !text.bytes().all(is_allowed) {
            return None;
        }
        let (scheme, rest) = text.split_once(':')?;
        let is_scheme = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.');
        if scheme.is_empty() || rest.is_empty() || !scheme.bytes().all(is_scheme) {
            return None;
        }
        let scheme = match &*scheme.to_ascii_lowercase() {
            "sip" => Scheme::Sip,
            "sips" => Scheme::Sips,
            "tel" => Scheme::Tel,
            "urn" if is_service_for_help(before_headers(rest)) => Scheme::Help,
            _ => Scheme::Other,
        };
        let user = match scheme {
            Scheme::Tel => Some(before_headers(rest)),
            Scheme::Help => Some(HELP),
            _ => None,
        };
        if !matches!(scheme, Scheme::Sip | Scheme::Sips) {
            return Some(Self {
                scheme,
                user: user.map(Into::into),
                host: "".into(),
                port: None,
                has_headers: rest.contains('?'),
            });
        }
        // An at sign can stand in one place only. Anywhere else it has to be written as %40.
        let (user, place) = match rest.split_once('@') {
            Some((user, place)) => (Some(user), place),
            None => (None, rest),
        };
        // What comes after a colon would be a password.
        let user = user.map(|user| user.split(':').next().unwrap_or_default());
        if place.contains('@') || user.is_some_and(str::is_empty) {
            return None;
        }
        let end = place.find([';', '?']).unwrap_or(place.len());
        let (place, rest) = place.split_at_checked(end)?;
        let (host, port) = host_and_port(place)?;
        Some(Self {
            scheme,
            user: user.map(Into::into),
            host: host.to_ascii_lowercase().into(),
            port,
            has_headers: rest.contains('?'),
        })
    }

    pub fn is_sip(&self) -> bool {
        matches!(self.scheme, Scheme::Sip | Scheme::Sips)
    }

    /// Whether this is an address of emergency services.
    pub fn is_for_help(&self) -> bool {
        self.user.as_deref().is_some_and(is_number_for_help)
    }

    /// Whether both lead to the same phone, whatever their parameters are.
    pub fn is_same_place(&self, other: &Self) -> bool {
        self.scheme == other.scheme
            && self.user == other.user
            && self.host == other.host
            && self.port.unwrap_or(SIP_PORT) == other.port.unwrap_or(SIP_PORT)
    }
}

/// In an address that is neither `sip` nor `sips`.
fn before_headers(address: &str) -> &str {
    address.split('?').next().unwrap_or_default()
}

fn is_number_for_help(user: &str) -> bool {
    Dialled::parse(user).is_some_and(|dialled| dialled.emergency().is_some())
}

/// Also for one kind of help, such as `service:sos.fire`.
fn is_service_for_help(service: &str) -> bool {
    let service = service.to_ascii_lowercase();
    service == "service:sos" || service.starts_with("service:sos.")
}

/// There can be spaces around the colon, as RFC 3261 allows in a `Via`.
fn host_and_port(text: &str) -> Option<(&str, Option<u16>)> {
    let end = match text.strip_prefix('[') {
        Some(rest) => {
            let (address, _) = rest.split_once(']')?;
            address.parse::<Ipv6Addr>().ok()?;
            address.len() + 2
        }
        None => text.find(':').unwrap_or(text.len()),
    };
    let (host, rest) = text.split_at_checked(end)?;
    let host = host.trim_end_matches(is_space);
    let is_name = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_');
    let is_name = !host.is_empty() && host.bytes().all(is_name);
    if !host.starts_with('[') && !is_name && host.parse::<Ipv4Addr>().is_err() {
        return None;
    }
    let rest = rest.trim_matches(is_space);
    if rest.is_empty() {
        return Some((host, None));
    }
    let port = rest.strip_prefix(':')?.trim_start_matches(is_space);
    let is_number = port.bytes().all(|b| b.is_ascii_digit());
    let port = port.parse().ok().filter(|port| *port != 0 && is_number)?;
    Some((host, Some(port)))
}

/// The value of `From`, `To` or `Contact`: an address, with or without a name and angle brackets,
/// and parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address<'a> {
    pub uri: &'a str,
    params: Vec<(&'a str, Option<&'a str>)>,
}

impl<'a> Address<'a> {
    pub fn read(text: &'a str) -> Option<Self> {
        let parts = split(text, ';')?;
        let (first, params) = parts.split_first()?;
        let uri = match first.strip_suffix('>') {
            Some(front) => front.rsplit_once('<')?.1,
            // Without brackets, nobody can tell what belongs to the address and what does not.
            None if first.contains(['?', ',']) => return None,
            None => first,
        };
        if uri.is_empty() || uri.contains(['<', '>', '"']) || uri.contains(is_space) {
            return None;
        }
        let params = read_params(params)?;
        Some(Self { uri, params })
    }

    pub fn param(&self, name: &str) -> Option<&'a str> {
        param(&self.params, name)
    }
}

/// Some phones write a semicolon with nothing behind it. That says nothing, so it is skipped.
fn read_params<'a>(parts: &[&'a str]) -> Option<Vec<(&'a str, Option<&'a str>)>> {
    let read = |part: &&'a str| {
        let (name, value) = match part.split_once('=') {
            Some((name, value)) => (name, Some(value.trim_start_matches(is_space))),
            None => (*part, None),
        };
        let name = name.trim_end_matches(is_space);
        is_token(name).then_some((name, value))
    };
    let parts = parts.iter().filter(|part| !part.is_empty());
    parts.map(read).collect()
}

/// An address without semicolons at its end, so that we can write a parameter behind it.
fn without_end(address: &str) -> &str {
    address.trim_end_matches([';', ' ', '\t'])
}

/// A parameter without a value has an empty one.
fn param<'a>(params: &[(&'a str, Option<&'a str>)], name: &str) -> Option<&'a str> {
    let mut params = params.iter();
    let (_, value) = params.find(|(known, _)| known.eq_ignore_ascii_case(name))?;
    Some(value.unwrap_or_default())
}

/// Who sent a request, and what its replies are recognised by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Via {
    transport: Box<str>,
    sent_by: Box<str>,
    /// `None` if the sender gives itself a name.
    pub address: Option<IpAddr>,
    port: Option<u16>,
    /// Empty for phones that follow the older RFC 2543.
    branch: Box<str>,
    params: Vec<(Box<str>, Option<Box<str>>)>,
}

impl Via {
    pub fn read(text: &str) -> Option<Self> {
        let parts = split(text, ';')?;
        let (first, params) = parts.split_first()?;
        let mut protocol = first.splitn(3, '/').map(|part| part.trim_matches(is_space));
        let is_sip = protocol.next()?.eq_ignore_ascii_case("SIP") && protocol.next()? == "2.0";
        let (transport, sent_by) = protocol.next()?.split_once(is_space)?;
        if !is_sip || !is_token(transport) {
            return None;
        }
        let (host, port) = host_and_port(sent_by.trim_matches(is_space))?;
        let its_port = port.map(|port| format!(":{port}")).unwrap_or_default();
        let params = read_params(params)?;
        let branch = param(&params, "branch").unwrap_or_default();
        if !branch.is_empty() && !is_plain(branch) {
            return None;
        }
        let owned = |(name, value): &(&str, Option<&str>)| ((*name).into(), value.map(Into::into));
        Some(Self {
            transport: transport.into(),
            sent_by: format!("{host}{its_port}").into(),
            address: host.trim_matches(['[', ']']).parse().ok(),
            port,
            branch: branch.into(),
            params: params.iter().map(owned).collect(),
        })
    }

    /// A parameter without a value has an empty one.
    pub fn param(&self, name: &str) -> Option<&str> {
        let mut params = self.params.iter();
        let (_, value) = params.find(|(known, _)| known.eq_ignore_ascii_case(name))?;
        Some(value.as_deref().unwrap_or_default())
    }

    /// Whether the sender wants replies at the port that it sends from, as in RFC 3581.
    fn asks_for_port(&self) -> bool {
        self.param("rport").is_some()
    }

    /// As in section 18.2.2 of RFC 3261. Some phones send from one port and listen on another.
    ///
    /// In one case we do not follow it. If the request came from another address than the sender
    /// believes to have, a router on the way has changed the address, and with it the port. At the
    /// port that the sender names, the router knows nobody, so the reply would be lost.
    fn port_for_replies(&self, source: Option<SocketAddr>) -> Option<u16> {
        let source = source.map(|source| source.ip().to_canonical());
        let believed = self.address.map(|address| address.to_canonical());
        let is_changed = source.zip(believed).is_some_and(|(a, b)| a != b);
        let goes_back = self.asks_for_port() || is_changed;
        (!goes_back).then(|| self.port.unwrap_or(SIP_PORT))
    }

    /// Says where the request really came from.
    fn with_source(&self, source: Option<SocketAddr>) -> String {
        let mut text = format!("SIP/2.0/{} {}", self.transport, self.sent_by);
        for (name, value) in &self.params {
            let is = |known: &str| name.eq_ignore_ascii_case(known);
            if !is("rport") && !is("received") {
                text.push(';');
                text.push_str(name);
                if let Some(value) = value {
                    text.push('=');
                    text.push_str(value);
                }
            }
        }
        if let Some(source) = source {
            text.push_str(&format!(";received={}", source.ip()));
            if self.asks_for_port() {
                text.push_str(&format!(";rport={}", source.port()));
            }
        }
        text
    }
}

/// Splits where the separator stands outside of quotes and angle brackets. `None` if one of those
/// does not end. The parts have no spaces around them.
pub fn split(text: &str, separator: char) -> Option<Vec<&str>> {
    enum Place {
        Outside,
        Quotes,
        Escaped,
        Brackets,
    }
    let mut parts = Vec::new();
    let mut start = 0;
    let mut place = Place::Outside;
    for (at, c) in text.char_indices() {
        place = match (place, c) {
            (Place::Outside, '"') | (Place::Escaped, _) => Place::Quotes,
            (Place::Quotes, '\\') => Place::Escaped,
            (Place::Quotes, '"') | (Place::Brackets, '>') => Place::Outside,
            (Place::Outside, '<') => Place::Brackets,
            (Place::Outside, c) if c == separator => {
                parts.push(text.get(start..at)?);
                start = at + c.len_utf8();
                Place::Outside
            }
            (place, _) => place,
        };
    }
    parts.push(text.get(start..)?);
    let parts = parts.into_iter().map(|part| part.trim_matches(is_space));
    matches!(place, Place::Outside).then(|| parts.collect())
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t')
}

fn is_token(text: &str) -> bool {
    let is_allowed = |b: u8| b.is_ascii_alphanumeric() || b"-.!%*_+`'~".contains(&b);
    !text.is_empty() && text.bytes().all(is_allowed)
}

/// Tags and branches have to be tokens, but some phones put more signs into them. These do no harm.
fn is_plain(text: &str) -> bool {
    let is_allowed = |b: u8| b.is_ascii_graphic() && !b",;<>\"\\".contains(&b);
    !text.is_empty() && text.bytes().all(is_allowed)
}

#[cfg(test)]
mod tests;
