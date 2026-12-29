//! The allocator that counts does what an allocator has to do, for pieces of every kind.
//!
//! It is asked directly here and is not the one of this program, so nothing has a mark.

use std::alloc::{GlobalAlloc, Layout};

use office_leaks::{Counts, Held, held};

/// Each byte says where it is, so that a piece that has moved can be told from another one.
fn write(piece: *mut u8, size: usize) {
    for n in 0..size {
        // SAFETY: the piece has `size` bytes.
        unsafe { piece.add(n).write(n.to_le_bytes()[0]) };
    }
}

fn is_written(piece: *mut u8, size: usize) -> bool {
    // SAFETY: the piece has `size` bytes, and all of them have been written.
    (0..size).all(|n| unsafe { piece.add(n).read() } == n.to_le_bytes()[0])
}

#[test]
fn every_piece_is_where_it_may_be_and_keeps_what_is_in_it() {
    for align in [1, 2, 4, 8, 16, 32, 64, 4096] {
        for size in [1, 7, 16, 100, 5000] {
            let layout = Layout::from_size_align(size, align).expect("a layout");
            let (larger, smaller) = (3 * size + 1, size.div_ceil(2));
            // SAFETY: no size is 0, each piece is given back once with the layout that it has by
            // then, and nothing reads more of a piece than was written.
            unsafe {
                let piece = Counts.alloc(layout);
                assert!(!piece.is_null());
                assert!(
                    piece.addr().is_multiple_of(align),
                    "{size} bytes at {align}"
                );
                write(piece, size);

                let piece = Counts.realloc(piece, layout, larger);
                assert!(!piece.is_null());
                assert!(
                    piece.addr().is_multiple_of(align),
                    "{larger} bytes at {align}"
                );
                assert!(
                    is_written(piece, size),
                    "{size} bytes at {align}, made larger"
                );
                write(piece, larger);

                let layout = Layout::from_size_align(larger, align).expect("a layout");
                let piece = Counts.realloc(piece, layout, smaller);
                assert!(!piece.is_null());
                assert!(
                    piece.addr().is_multiple_of(align),
                    "{smaller} bytes at {align}"
                );
                assert!(
                    is_written(piece, smaller),
                    "{larger} bytes at {align}, made smaller"
                );

                let layout = Layout::from_size_align(smaller, align).expect("a layout");
                Counts.dealloc(piece, layout);

                let layout = Layout::from_size_align(size, align).expect("a layout");
                let piece = Counts.alloc_zeroed(layout);
                assert!(!piece.is_null());
                assert!((0..size).all(|n| piece.add(n).read() == 0));
                Counts.dealloc(piece, layout);
            }
        }
    }
    // None of them had a mark.
    assert_eq!(held(), [Held::default(); 3]);
}

/// With the room for the mark it would be more than any allocator can give.
#[test]
fn a_piece_that_is_too_large_is_refused() {
    let most = isize::MAX.unsigned_abs();
    let too_large = Layout::from_size_align(most - 15, 16).expect("a layout");
    let small = Layout::from_size_align(100, 1).expect("a layout");
    // SAFETY: no size is 0, and the one piece that there is keeps its layout until it is given
    // back.
    unsafe {
        assert!(Counts.alloc(too_large).is_null());
        let piece = Counts.alloc(small);
        assert!(!piece.is_null());
        write(piece, 100);
        assert!(Counts.realloc(piece, small, most - 8).is_null());
        assert!(is_written(piece, 100));
        Counts.dealloc(piece, small);
    }
}
