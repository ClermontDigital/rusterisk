//! A call that comes in on a line: which of our numbers it is for, and who calls. The table is in
//! `docs/ARCHITECTURE.md`, see "How a line talks to its provider".

use link::{Site, Trunk};
use types::{Dialled, FullNumber, Shown};

use crate::{
    message::{Address, Request, Uri},
    provider::{callers, is_hidden},
};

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
