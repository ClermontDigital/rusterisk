//! Where each phone is, as in section 10 of RFC 3261. A phone has one place, and a new one replaces
//! it.

use std::{
    collections::{BTreeMap, BTreeSet},
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use link::PhoneStatus;
use types::{
    ContactId, ContactState, DeviceId, DigestSum, Now, PhoneModel, Random, Registration,
    SignalEvent, Timestamp, Where, limits,
};

use crate::{
    Out, Path,
    asking::{Asking, News, Outside, Said, device_of_tag},
    dialog::tag_of_branch,
    known::Known,
    message::{
        Address, Bad, Name, Request, Response, Uri, WRONG_CONTACT, device, read_place, seconds,
    },
    transaction::GIVE_UP,
};

/// What RFC 3261 assumes when a phone does not say how long it stays.
const USUAL_SECONDS: u32 = 3600;
/// How long a phone may stay by its own time, even if it asked for more.
const LONGEST: Duration = Duration::from_secs(60 * 60);
/// A phone that signs in again earlier than this does it for another reason than its time.
const SOON: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub struct Contact {
    pub id: ContactId,
    /// Exactly as the phone sent it, because some phones need it back like that.
    pub uri: Box<str>,
    pub path: Path,
    /// From where that is.
    pub whence: Where,
    /// When the time is over that we gave it.
    until: Duration,
    /// The same for the time that it asked for. Some phones keep to that one, whatever they hear.
    /// It is not later than `until` once that would only help another device at this address.
    wanted_until: Duration,
    since: Duration,
    /// When it came to this place.
    here_since: Duration,
    /// What it says of itself, for people.
    model: Option<PhoneModel>,
    /// Empty after a restart of ours, until the phone signs in again.
    pub call_id: Box<str>,
    cseq: u32,
    /// `None` for a connection, which says by itself when it is over.
    asking: Option<Asking>,
}

/// Where a phone signs in: how it is reached, and from where that is.
pub type At = (Path, Where);

impl Contact {
    /// Whether it does not even reply to a question any more.
    pub fn is_silent(&self) -> bool {
        self.asking.as_ref().is_some_and(Asking::is_silent)
    }

    /// When it is signed out. The phone counts from our reply, and its next request can get lost.
    /// So it has a little longer than it was told. One that replies to questions is there, and
    /// stays for the time that it wanted.
    ///
    /// `None` for whoever has a connection. The timers of a page that nobody looks at are slow, so
    /// it stays for as long as the connection does.
    fn ends(&self) -> Option<Duration> {
        if let Path::App { .. } = self.path {
            return None;
        }
        let replies = self.asking.as_ref().is_some_and(Asking::replies);
        let until = if replies {
            self.wanted_until
        } else {
            self.until
        };
        Some(until.saturating_add(GIVE_UP))
    }

    fn next_due(&self) -> Option<Duration> {
        let asking = self.asking.as_ref().map(Asking::next_due);
        asking.into_iter().chain(self.ends()).min()
    }

    /// Whether a phone that signs in again now keeps to the time that we gave it. Some come back
    /// only at the very end of it, and so a moment later. If such a phone does not come back one
    /// day, it is gone, whoever replies at its address.
    fn is_in_time(&self, now: Duration, call_id: &str) -> bool {
        let is_soon = now < self.since.saturating_add(SOON);
        let is_late = now >= self.until.saturating_add(GIVE_UP);
        *self.call_id == *call_id && !is_soon && !is_late
    }

    /// For how many more seconds a phone hears that it may stay.
    pub fn seconds_left(&self, now: Duration) -> u64 {
        self.until.saturating_sub(now).as_secs().max(1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Nothing,
    /// It is here, still or for the first time. `was_at`: where the same phone was until now, and
    /// its calls go with it. `anew`: at the same address, it has begun to count its registrations
    /// from the start. Phones do that when they are switched on.
    Here {
        was_at: Option<Path>,
        anew: bool,
    },
    Gone,
}

enum Wish {
    Ask,
    Stay { uri: Box<str>, seconds: u32 },
    Leave(Vec<Uri>),
    LeaveAll,
}

#[derive(Debug, Default)]
pub struct Registrar {
    contacts: BTreeMap<DeviceId, Contact>,
    /// Where they are.
    known: Known,
    /// Only of devices that the site has.
    said: BTreeMap<DeviceId, Said>,
    made: u64,
    /// When something has to be done about the first of them.
    next: Option<Duration>,
}

impl Registrar {
    pub fn find(&self, device: &DeviceId) -> Option<&Contact> {
        self.contacts.get(device)
    }

    /// Whether a phone is signed in at this address.
    pub fn knows(&self, address: IpAddr) -> bool {
        self.known.has(address)
    }

    /// The addresses at which no phone is signed in any more since this was last asked.
    pub fn gone(&mut self) -> BTreeSet<IpAddr> {
        self.known.gone()
    }

    /// The device has no other place then.
    fn put(&mut self, device: DeviceId, contact: Contact) {
        self.known.comes(contact.path);
        if let Some(old) = self.contacts.insert(device, contact) {
            self.known.goes(old.path);
        }
    }

    fn take(&mut self, device: &DeviceId) -> Option<Contact> {
        let contact = self.contacts.remove(device)?;
        self.known.goes(contact.path);
        Some(contact)
    }

    /// The error is the code of the reply, and why. `device` has signed the request.
    pub fn register(
        &mut self,
        now: Duration,
        device: &DeviceId,
        (path, whence): At,
        request: &Request,
        random: &mut dyn Random,
    ) -> Result<Change, (u16, &'static str)> {
        let to = Address::read(&request.echo.to).and_then(|to| Uri::read(to.uri));
        let to = to.filter(Uri::is_sip);
        let to = to.ok_or((400u16, "a mistake in its To"))?;
        if to.user.as_deref() != Some(device.as_str()) {
            return Err((403, "its To has another name"));
        }
        let wish = wish(request).map_err(|why| (400u16, why))?;
        let old = self.contacts.get(device);
        let same_phone = old.filter(|old| old.call_id == request.call_id);
        let was_at = same_phone.map(|old| old.path);
        let known = old.filter(|old| old.path.sender() == path.sender());
        let known = known.filter(|old| !old.call_id.is_empty());
        let anew = known.is_some_and(|old| old.call_id != request.call_id);
        // An older request that was overtaken by a newer one must not undo it. Later on, a lower
        // number means that the phone was switched off and has begun to count again.
        if old.is_some_and(|old| {
            let is_older = old.call_id == request.call_id && request.cseq < old.cseq;
            is_older && now < old.since.saturating_add(GIVE_UP)
        }) {
            return Err((500, "a newer request was faster"));
        }
        let change = match wish {
            Wish::Ask => Change::Nothing,
            Wish::Stay { uri, seconds } => {
                let old_place = old.filter(|old| old.path == path);
                let old_place = old_place.map(|old| (old.id, old.here_since));
                let (id, here_since) = old_place.unwrap_or_else(|| {
                    self.made = self.made.saturating_add(1);
                    (ContactId(self.made), now)
                });
                let model = request.headers.all(Name::UserAgent).next();
                let (least, most) = limits::REGISTRATION_TIME.into_inner();
                let wanted = Duration::from_secs(seconds.into());
                let until = now.saturating_add(wanted.clamp(least, most));
                let wanted_until = match old {
                    Some(old) if old.is_in_time(now, &request.call_id) => until,
                    _ => now.saturating_add(wanted.min(LONGEST)).max(until),
                };
                // Whoever has been asked before keeps its turn. At another address it may be
                // another phone, which may not reply to questions.
                let old = self.take(device);
                let old = old.filter(|old| old.path.sender() == path.sender());
                let asking = match path {
                    Path::App { .. } => None,
                    Path::Udp { .. } => {
                        let new = || Asking::later(device, now, random);
                        Some(old.and_then(|old| old.asking).unwrap_or_else(new))
                    }
                };
                let contact = Contact {
                    id,
                    uri,
                    path,
                    whence,
                    until,
                    wanted_until,
                    since: now,
                    here_since,
                    model: model.and_then(PhoneModel::of),
                    call_id: request.call_id.clone(),
                    cseq: request.cseq,
                    asking,
                };
                self.put(device.clone(), contact);
                Change::Here { was_at, anew }
            }
            // A phone that has moved can still take back where it was before.
            Wish::Leave(places) => {
                let old = old.and_then(|old| Uri::read(&old.uri));
                let is_named = old.is_some_and(|old| places.iter().any(|p| p.is_same_place(&old)));
                if is_named {
                    self.remove(device)
                } else {
                    Change::Nothing
                }
            }
            Wish::LeaveAll => self.remove(device),
        };
        self.look_ahead();
        Ok(change)
    }

    /// Not what came through a connection. That one does not survive a restart.
    pub fn to_keep(
        &self,
        now: Duration,
        signed_with: impl Fn(&DeviceId) -> Option<DigestSum>,
    ) -> Vec<Registration> {
        let to_keep = |(device, contact): (&DeviceId, &Contact)| {
            // Its time can be over, and it is still here.
            let left = contact.wanted_until.saturating_sub(now).as_secs().max(1);
            Some(Registration {
                device: device.clone(),
                contact: contact.uri.clone(),
                address: contact.path.remote()?,
                seconds_left: u32::try_from(left).ok()?,
                signed_with: signed_with(device),
            })
        };
        self.contacts.iter().filter_map(to_keep).collect()
    }

    /// For people, so that they see which phone is where.
    pub fn phones(&self, now: Now) -> Vec<PhoneStatus> {
        let phone = |(device, contact): (&DeviceId, &Contact)| {
            // Counted back from now, because after a power cut the clock can be set right later.
            let ago = now.since_start.saturating_sub(contact.here_since);
            let since = now.wall.checked_sub(ago).unwrap_or(now.wall);
            PhoneStatus {
                device: device.clone(),
                address: contact.whence,
                // The registrar knows only where it is now.
                also_at: None,
                since: Timestamp::from_second(since.as_second()).unwrap_or(since),
                model: contact.model.clone(),
                replies: contact.asking.as_ref().and_then(Asking::still_replies),
            }
        };
        self.contacts.iter().map(phone).collect()
    }

    /// `None` if it makes no sense, or if we know something newer.
    pub fn restore(
        &mut self,
        now: Duration,
        kept: Registration,
        random: &mut dyn Random,
    ) -> Option<ContactId> {
        read_place(&kept.contact).ok()?;
        let is_good = kept.address.port() != 0 && kept.seconds_left != 0;
        if !is_good || self.contacts.contains_key(&kept.device) {
            return None;
        }
        self.made = self.made.saturating_add(1);
        let id = ContactId(self.made);
        let (_, most) = limits::REGISTRATION_TIME.into_inner();
        let left = Duration::from_secs(kept.seconds_left.into());
        let contact = Contact {
            id,
            uri: kept.contact,
            path: Path::Udp {
                socket: 0,
                remote: kept.address,
            },
            whence: Where::Direct(kept.address.ip().to_canonical()),
            until: now.saturating_add(left.min(most)),
            wanted_until: now.saturating_add(left.min(LONGEST)),
            since: now,
            here_since: now,
            model: None,
            call_id: Box::default(),
            cseq: 0,
            asking: Some(Asking::new(&kept.device, now, random)),
        };
        self.put(kept.device, contact);
        self.look_ahead();
        Some(id)
    }

    fn remove(&mut self, device: &DeviceId) -> Change {
        match self.take(device) {
            Some(_) => Change::Gone,
            None => Change::Nothing,
        }
    }

    /// Its connection has ended.
    pub fn is_cut_off(&mut self, device: &DeviceId) {
        self.remove(device);
        self.look_ahead();
    }

    /// Signs these out and gives those that were here, and where.
    pub fn sign_out(&mut self, devices: &[DeviceId]) -> Vec<(DeviceId, Path)> {
        self.said.retain(|device, _| !devices.contains(device));
        self.keep_only(|device, _| !devices.contains(device))
    }

    fn keep_only(
        &mut self,
        is_kept: impl Fn(&DeviceId, &Contact) -> bool,
    ) -> Vec<(DeviceId, Path)> {
        let mut gone = Vec::new();
        self.contacts.retain(|device, contact| {
            let is_kept = is_kept(device, contact);
            if !is_kept {
                gone.push((device.clone(), contact.path));
            }
            is_kept
        });
        for (_, path) in &gone {
            self.known.goes(*path);
        }
        self.look_ahead();
        gone
    }

    /// Those that did not come back in time.
    pub fn expire(&mut self, now: Duration) -> Vec<(DeviceId, Path)> {
        if self.next.is_none_or(|next| next > now) {
            return Vec::new();
        }
        self.keep_only(|_, contact| contact.ends().is_none_or(|ends| ends > now))
    }

    /// Asks those whose turn it is. Gives those that should have replied by now, and where.
    pub fn ask(
        &mut self,
        now: Duration,
        office: SocketAddr,
        out: &mut Out,
    ) -> Vec<(DeviceId, Path)> {
        let mut late = Vec::new();
        if self.next.is_none_or(|next| next > now) {
            return late;
        }
        for (device, contact) in &mut self.contacts {
            let (uri, path) = (&contact.uri, contact.path);
            let asking = contact.asking.as_mut();
            let Some(asking) = asking.filter(|asking| asking.next_due() <= now) else {
                continue;
            };
            let news = asking.due(now, uri, path, office, out);
            match news {
                News::Nothing => {}
                News::Late => late.push((device.clone(), path)),
                News::Mute => {
                    let said = self.said.entry(device.clone()).or_default();
                    said.mute(device, path);
                }
                News::Gone => {
                    let said = self.said.entry(device.clone()).or_default();
                    said.gone(now, device, path);
                    // Whoever replies there after this may be another device.
                    contact.wanted_until = contact.until;
                    let (contact, state) = (contact.id, ContactState::Failed);
                    out.events.push(SignalEvent::Contact { contact, state });
                }
            }
        }
        self.look_ahead();
        late
    }

    /// Asks this phone now, if it is signed in at the address of this path.
    pub fn ask_now(
        &mut self,
        now: Duration,
        device: &DeviceId,
        path: Path,
        office: SocketAddr,
        out: &mut Out,
    ) {
        let contact = self.contacts.get_mut(device);
        let contact = contact.filter(|it| it.path.sender() == path.sender());
        if let Some(contact) = contact
            && let Some(asking) = &mut contact.asking
        {
            asking.at_once(now, &contact.uri, contact.path, office, out);
            self.look_ahead();
        }
    }

    /// What this phone has said since then, if it is at the address of this path. If the device is
    /// signed in at another one, that says nothing about this phone. One that has lost its power is
    /// signed out after a while. Then it still counts that it was silent before.
    pub fn outside(&self, device: &DeviceId, path: Path, since: Duration) -> Outside {
        let contact = self.contacts.get(device);
        let contact = contact.filter(|it| it.path.sender() == path.sender());
        if let Some(contact) = contact {
            let asking = contact.asking.as_ref();
            return asking.map_or(Outside::Unknown, |asking| asking.outside(since));
        }
        let said = self.said.get(device);
        match said.is_some_and(|said| said.is_silent_at(path)) {
            true => Outside::Silent,
            false => Outside::Unknown,
        }
    }

    /// Whether this is the reply of a phone that we have asked.
    pub fn replied(
        &mut self,
        now: Duration,
        path: Path,
        response: &Response,
        out: &mut Out,
    ) -> bool {
        let device = tag_of_branch(&response.branch).and_then(device_of_tag);
        let contact = device.as_ref().and_then(|device| self.contacts.get(device));
        let asking = contact.and_then(|contact| contact.asking.as_ref());
        if !asking.is_some_and(|asking| asking.is_reply(response)) {
            return false;
        }
        let replied = |asking: &mut Asking| asking.replied(now);
        device.is_some_and(|device| self.is_there(&device, path, replied, out))
    }

    /// The phone has signed something, or has answered a call. If it is signed out by now, or is at
    /// another address, what is known of its silence is over as well.
    pub fn heard(&mut self, now: Duration, device: &DeviceId, path: Path, out: &mut Out) {
        if let Some(said) = self.said.get_mut(device) {
            said.back(device, path);
        }
        self.is_there(device, path, |asking| asking.heard(now), out);
    }

    /// Only if that came from the place that we know. Gives whether it did.
    fn is_there(
        &mut self,
        device: &DeviceId,
        path: Path,
        how: impl FnOnce(&mut Asking) -> bool,
        out: &mut Out,
    ) -> bool {
        let contact = self.contacts.get_mut(device);
        let Some(contact) = contact.filter(|it| it.path.sender() == path.sender()) else {
            return false;
        };
        if contact.asking.as_mut().is_some_and(how) {
            if let Some(said) = self.said.get_mut(device) {
                said.back(device, contact.path);
            }
            let (contact, state) = (contact.id, ContactState::Alive);
            out.events.push(SignalEvent::Contact { contact, state });
        }
        self.look_ahead();
        true
    }

    fn look_ahead(&mut self) {
        self.next = self.contacts.values().filter_map(Contact::next_due).min();
    }

    pub fn next_due(&self) -> Option<Duration> {
        self.next
    }
}

/// Whom a `REGISTER` is about. Nobody has proved it yet.
pub fn named(request: &Request) -> Option<DeviceId> {
    device(&request.echo.to)
}

/// The error says what is wrong.
fn wish(request: &Request) -> Result<Wish, &'static str> {
    let contacts = request.headers.list(Name::Contact);
    let contacts = contacts.map_err(|Bad| WRONG_CONTACT)?;
    let for_all = request.headers.expires();
    if contacts.contains(&"*") {
        let is_right = contacts.len() == 1 && for_all == Some(0);
        return is_right.then_some(Wish::LeaveAll).ok_or(WRONG_CONTACT);
    }
    let mut leaving = Vec::new();
    let mut staying = None;
    for contact in contacts {
        let address = Address::read(contact).ok_or(WRONG_CONTACT)?;
        let uri = read_place(address.uri)?;
        let its_own = address.param("expires").and_then(seconds);
        match its_own.or(for_all).unwrap_or(USUAL_SECONDS) {
            0 => leaving.push(uri),
            seconds if staying.is_none() => {
                let uri = address.uri.into();
                staying = Some(Wish::Stay { uri, seconds });
            }
            _ => {}
        }
    }
    Ok(match staying {
        Some(stay) => stay,
        None if leaving.is_empty() => Wish::Ask,
        None => Wish::Leave(leaving),
    })
}
