//! Marks the work of the engine's own parts: `Sip`, `Exchange` and `Sound`.
//!
//! A test that counts memory can tell by it what each of the three has taken, and what the office,
//! its phones and its referee have taken, who keep everything that ever happened. See
//! `crates/office/leaks`. What the office makes and hands to a part has no mark.

use std::cell::Cell;

/// One of the three. Its number is its place in `Part::ALL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Sip,
    Exchange,
    Sound,
}

impl Part {
    pub const ALL: [Self; 3] = [Self::Sip, Self::Exchange, Self::Sound];
}

thread_local! {
    static AT_WORK: Cell<Option<Part>> = const { Cell::new(None) };
}

/// Whose work this thread is doing now, if it is that of one of the three.
pub fn at_work() -> Option<Part> {
    AT_WORK.try_with(Cell::get).ok().flatten()
}

pub(crate) fn work_of<T>(part: Part, work: impl FnOnce() -> T) -> T {
    let _back = Back(AT_WORK.replace(Some(part)));
    work()
}

/// Puts back whose work it was before, also when this work ends with a panic.
struct Back(Option<Part>);

impl Drop for Back {
    fn drop(&mut self) {
        let _ = AT_WORK.try_with(|it| it.set(self.0));
    }
}
