//! The two kinds of ITU-T G.711, and how a phone that has one of them hears the other.

use crate::sdp::Codec;

/// For each byte of one kind the one of the other that sounds like it.
type Table = [u8; 256];

static FROM_A_LAW: Table = table(Codec::Pcma);
static FROM_U_LAW: Table = table(Codec::Pcmu);

/// Turns sound of one codec into that of another.
#[derive(Debug, Clone, Copy)]
pub struct Converter(Option<&'static Table>);

impl Converter {
    /// `None` if there is no way from one to the other.
    pub fn new(from: Codec, to: Codec) -> Option<Self> {
        match (from, to) {
            (Codec::Pcma, Codec::Pcmu) => Some(Self(Some(&FROM_A_LAW))),
            (Codec::Pcmu, Codec::Pcma) => Some(Self(Some(&FROM_U_LAW))),
            _ => (from == to).then_some(Self(None)),
        }
    }

    pub fn convert(self, sound: &mut [u8]) {
        let Some(table) = self.0 else { return };
        for byte in sound {
            if let Some(other) = table.get(usize::from(*byte)) {
                *byte = *other;
            }
        }
    }
}

const fn table(from: Codec) -> Table {
    let mut table = [0; 256];
    let mut rest: &mut [u8] = &mut table;
    let mut byte = 0_u8;
    while let Some((first, others)) = rest.split_first_mut() {
        *first = match from {
            Codec::Pcma => from_a_law(byte),
            Codec::Pcmu => from_u_law(byte),
            Codec::Digits => byte,
        };
        byte = byte.wrapping_add(1);
        rest = others;
    }
    table
}

/// Table 4 of G.711. Both tables count the steps from the quietest one, A-law from 1 and µ-law
/// from 0. The first bit is the sign in both.
const fn from_a_law(byte: u8) -> u8 {
    let from = ((byte ^ 0x55) & 0x7f) + 1;
    let to = match from {
        0..=8 => 2 * from - 1,
        9..=25 => from + 7,
        26..=33 => (from + 39) / 2,
        34..=44 => from + 3,
        45..=49 => (from + 51) / 2,
        50..=63 => from + 1,
        64..=79 => from,
        80.. => from - 1,
    };
    byte & 0x80 | to ^ 0x7f
}

/// Table 3 of G.711.
const fn from_u_law(byte: u8) -> u8 {
    let from = (byte ^ 0x7f) & 0x7f;
    let to = match from {
        0..=15 => from / 2 + 1,
        16..=32 => from - 7,
        33..=36 => 2 * from - 39,
        37..=47 => from - 3,
        48 => 46,
        49..=63 => from - 1,
        64..=79 => from,
        80.. => from + 1,
    };
    byte & 0x80 | (to - 1) ^ 0x55
}

#[cfg(test)]
mod tests;
