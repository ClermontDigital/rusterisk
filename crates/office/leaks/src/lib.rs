//! Counts the memory that the engine's own parts hold, byte for byte.
//!
//! The parts are `Sip`, `Exchange` and `Sound`, as `crates/office` connects them. The test here
//! places calls through them and looks at what they hold afterwards. What the system says about
//! the memory of a program cannot tell a call that leaves ten bytes behind from an allocator that
//! spreads out. This can.
//!
//! Each piece of memory gets a mark in front of it, which says which of the three has taken it, if
//! one has. `office::meter` knows that. So a piece counts for that part until it is given back,
//! whoever does that, and whoever holds it by then. What the office makes and hands to a part has
//! no mark, and is not counted.
//!
//! All tests of one program count together, so only one of them can look at the numbers.
//!
//! An allocator needs unsafe code, which the workspace forbids. So this is a workspace of its own,
//! as the fuzz targets are, and nothing of it is in what we ship.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    ptr,
    sync::atomic::{AtomicIsize, Ordering::Relaxed},
};

use office::meter::{self, Part};

/// Of each part, in the order of `Part::ALL`.
static BYTES: [AtomicIsize; 3] = [const { AtomicIsize::new(0) }; 3];
static PIECES: [AtomicIsize; 3] = [const { AtomicIsize::new(0) }; 3];

/// The mark is a `usize` right in front of the piece. A piece that wants a coarser alignment gets
/// as much room in front as that alignment, so that it still begins where it may.
const MARK: usize = size_of::<usize>();
const ROOM: usize = 2 * MARK;
/// The mark of a piece that none of the three has taken. Theirs are their places in `Part::ALL`.
const NOBODY: usize = usize::MAX;

/// What one part holds now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Held {
    pub bytes: isize,
    pub pieces: isize,
}

/// Of each part, in the order of `Part::ALL`.
pub fn held() -> [Held; 3] {
    [0, 1, 2].map(|part| Held {
        bytes: BYTES.get(part).map_or(0, |it| it.load(Relaxed)),
        pieces: PIECES.get(part).map_or(0, |it| it.load(Relaxed)),
    })
}

fn mark_of(part: Option<Part>) -> usize {
    let place = |part| Part::ALL.iter().position(|it| *it == part);
    part.and_then(place).unwrap_or(NOBODY)
}

/// A piece with this mark has got so many bytes more or fewer, and is one piece more or fewer.
fn count(mark: usize, bytes: isize, pieces: isize) {
    if let (Some(all), Some(number)) = (BYTES.get(mark), PIECES.get(mark)) {
        all.fetch_add(bytes, Relaxed);
        number.fetch_add(pieces, Relaxed);
    }
}

/// The system's allocator, with a mark in front of each piece.
pub struct Counts;

/// The piece with its room in front, and how much room that is. `None` if it is too large for any
/// allocator.
fn with_room(layout: Layout, size: usize) -> Option<(Layout, usize)> {
    let room = layout.align().max(ROOM);
    let whole = Layout::from_size_align(size.checked_add(room)?, room).ok()?;
    Some((whole, room))
}

fn signed(size: usize) -> isize {
    isize::try_from(size).unwrap_or(isize::MAX)
}

// SAFETY: every piece comes from the system's allocator, which is asked for the piece and the room
// in front of it together, with an alignment that is at least the piece's own. The piece begins
// `room` bytes in, and `room` is a multiple of that alignment. `dealloc` and `realloc` get the same
// layout as `alloc` did, so they find the same `room`, and with it the place that the system gave.
unsafe impl GlobalAlloc for Counts {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some((whole, room)) = with_room(layout, layout.size()) else {
            return ptr::null_mut();
        };
        // SAFETY: `whole` is never empty, because `room` is not.
        let from_system = unsafe { System.alloc(whole) };
        if from_system.is_null() {
            return from_system;
        }
        let mark = mark_of(meter::at_work());
        count(mark, signed(layout.size()), 1);
        // SAFETY: `room` bytes are in front of the piece, which are at least two `usize`, and the
        // piece is aligned for one.
        unsafe {
            let piece = from_system.add(room);
            piece.sub(MARK).cast::<usize>().write(mark);
            piece
        }
    }

    unsafe fn dealloc(&self, piece: *mut u8, layout: Layout) {
        let Some((whole, room)) = with_room(layout, layout.size()) else {
            return;
        };
        // SAFETY: `alloc` has written the mark there, and has got the piece `room` bytes into
        // what the system gave it for `whole`.
        unsafe {
            let mark = piece.sub(MARK).cast::<usize>().read();
            count(mark, -signed(layout.size()), -1);
            System.dealloc(piece.sub(room), whole);
        }
    }

    unsafe fn realloc(&self, piece: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let Some((whole, room)) = with_room(layout, layout.size()) else {
            return ptr::null_mut();
        };
        let Some((new_whole, _)) = with_room(layout, new_size) else {
            return ptr::null_mut();
        };
        // SAFETY: as in `dealloc`. The system keeps what was in the piece and in front of it, so
        // the mark stays, and the piece counts for whoever took it first.
        unsafe {
            let mark = piece.sub(MARK).cast::<usize>().read();
            let from_system = System.realloc(piece.sub(room), whole, new_whole.size());
            if from_system.is_null() {
                return from_system;
            }
            count(mark, signed(new_size) - signed(layout.size()), 0);
            from_system.add(room)
        }
    }
}
