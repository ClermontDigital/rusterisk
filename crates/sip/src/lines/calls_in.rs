//! A call that comes in on a line: whether it is taken, which of our numbers it is for, and who
//! calls. The table is in `docs/ARCHITECTURE.md`, see "How a line talks to its provider".

use std::{sync::Arc, time::Duration};

use link::{Site, Trunk};
use tracing::warn;
use types::{
    Caller, Cause, Dialled, FullNumber, Lane, LegId, Maker, RecordId, Shown, SignalEvent,
    limits::CALL_BACKS_LET_THROUGH,
};

use crate::{
    LetThrough, NewCalls, Out, Path, Sip,
    gate::For,
    leg::{Context, Leg, Party, Whom, code_for},
    lines,
    message::{Address, Content, Request, Uri, WRONG_CONTACT},
    provider::{callers, is_hidden},
    reply_to_stranger,
    transaction::Key,
};

impl Sip {
    /// Somebody calls one of our numbers on a line. Whichever number that is, it is an ordinary
    /// call.
    ///
    /// Until its `ACK` comes, nobody has proved that it is from the provider, because anybody can
    /// write the address of somebody else on a packet. So nothing is kept of one that is refused
    /// here, and the exchange does not hear of it.
    pub(crate) fn call_in(&mut self, now: Duration, path: Path, request: &Request, out: &mut Out) {
        if let Some(id) = self.legs.by_invite(&Key::new(request, path)) {
            self.step(now, id, out, |leg, cx| leg.came_again(path, cx));
            return;
        }
        let site = Arc::clone(&self.site);
        let line = self.gate.line_at(path);
        let line = line.and_then(|id| site.trunks.iter().find(|line| line.id == id));
        let (Some(line), Some(address)) = (line, self.connections.whence(path)) else {
            return;
        };
        // If something breaks from here on, nothing is left of the call.
        let mut instead = Out::default();
        let no = code_for(Cause::Broken, Whom::Provider);
        self.reply(no, path, request, &mut instead);
        self.begin_with(None, instead, out);
        if self.legs.is_here_already(line.id, request) {
            self.reply(482, path, request, out);
            return;
        }
        if let Some(draft) = self.wants_too_much(request) {
            reply_to_stranger(path, &request.echo, draft, out);
            return;
        }
        let Some(contact) = request.any_contact() else {
            self.unreadable(now, path, WRONG_CONTACT);
            self.reply(400, path, request, out);
            return;
        };
        if request.content == Content::Other(None) {
            self.reply(415, path, request, out);
            return;
        }
        let CalledNumber { ours, unknown } = called(request, line, &site);
        if !self.is_let_in(&ours) || !self.has_room(Lane::Ordinary, None) {
            if let Some(unsaid) = self.no_place.add(now) {
                warn!(unsaid, line = %line.id, "a call on a phone line gets no place");
            }
            let no = code_for(Cause::Full, Whom::Provider);
            self.reply(no, path, request, out);
            return;
        }
        let shown = calling(request, line, &site);
        // Of several parts, only the offer matters.
        let plain = request.plain();
        let id = LegId {
            maker: Maker::Signalling,
            lane: Lane::Ordinary,
            n: self.next(),
        };
        let record = RecordId::generate(&mut *self.random);
        let from = Caller::Trunk(line.id);
        let party = Party {
            id,
            record,
            tag: self.new_tag(),
            peer: from.clone(),
            path,
            reach: lines::reach(line),
        };
        let mut leg = Leg::received(now, party, &plain, contact);
        leg.signer = self.upkeep.signer(line.id);
        let cx = &mut Context {
            now,
            us: self.settings.us(leg.reach, path),
            random: &mut *self.random,
            out,
        };
        leg.trying(cx);
        cx.out.events.push(SignalEvent::Called {
            leg: id,
            record,
            from,
            address,
            is_at_home: false,
            dialled: Dialled::from(&ours),
            unknown,
            shown: Some(shown),
            sdp: plain.content.sdp(),
        });
        self.gate.keep(For::Leg(id), line.id);
        self.legs.put(now, leg);
        if self.new_calls != NewCalls::All {
            self.let_through.calls.push(id);
        }
    }

    /// Whether a call for this number of ours is taken now.
    fn is_let_in(&mut self, number: &FullNumber) -> bool {
        match self.new_calls {
            NewCalls::All => true,
            NewCalls::CallsBack => {
                let LetThrough { numbers, calls } = &mut self.let_through;
                calls.retain(|leg| self.legs.is_open(*leg));
                numbers.contains(number) && calls.len() < CALL_BACKS_LET_THROUGH
            }
            NewCalls::OnlyForHelp => false,
        }
    }
}

/// The number of ours that somebody outside has called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalledNumber {
    pub ours: FullNumber,
    /// What the provider has named, if that is no number of the site. Then `ours` is the main number
    /// of the line.
    pub unknown: Option<Dialled>,
}

/// An emergency number is never one of ours, because no `FullNumber` is that short.
pub fn called(request: &Request, line: &Trunk, site: &Site) -> CalledNumber {
    let area_code = area_code(line, site);
    let ours = |number: &Dialled| {
        let number = FullNumber::from_line(number, area_code)?;
        let is_ours = site.numbers.iter().any(|it| it.number == number);
        is_ours.then_some(number)
    };
    let sign_in = line.sign_in.as_ref().map(|sign_in| &*sign_in.user);
    let own_names = [sign_in, line.from_user.as_deref()];
    // Some providers call the name that signs in, which can look like a number, and say in `To` what
    // somebody has dialled.
    let is_own_name = |number: &Dialled| {
        let mut names = own_names.iter().flatten();
        names.any(|name| Dialled::parse(name).as_ref() == Some(number))
    };
    let first = number(&request.uri).filter(|number| !is_own_name(number));
    let to = Address::read(&request.echo.to).and_then(|to| number(&Uri::read(to.uri)?));
    let named = [first, to];
    let known = named.iter().flatten().find_map(ours);
    match known {
        Some(ours) => CalledNumber {
            ours,
            unknown: None,
        },
        None => CalledNumber {
            ours: line.main_number.clone(),
            unknown: named.into_iter().flatten().next(),
        },
    }
}

/// Who calls, as a phone may show it. A number that the caller hides goes no further than this, and
/// a name that somebody has sent is never shown: anybody can write "Police" there.
pub fn calling(request: &Request, line: &Trunk, site: &Site) -> Shown {
    let area_code = area_code(line, site);
    let read = |uri: Uri| FullNumber::from_line(&number(&uri)?, area_code);
    let number = match is_hidden(request) {
        true => None,
        false => callers(request).into_iter().find_map(read),
    };
    Shown {
        number: number.map(|number| number.as_str().into()),
        name: None,
    }
}

fn number(uri: &Uri) -> Option<Dialled> {
    Dialled::parse(uri.user.as_deref()?)
}

/// What a provider can leave out in front of a number nearby.
fn area_code<'a>(line: &Trunk, site: &'a Site) -> &'a str {
    let mut offices = site.offices.iter();
    let office = offices.find(|office| office.id == line.office);
    office.map_or("", |office| &office.area_code)
}

#[cfg(test)]
mod tests;
