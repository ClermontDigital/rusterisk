//! Random text from the operating system's generator.

/// `N` random bytes as `2 * N` hex characters.
pub fn hex<const N: usize>() -> String {
    to_hex(&bytes::<N>())
}

pub fn alphanumeric(len: usize) -> String {
    from_alphabet(
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
        len,
    )
}

/// Every character is equally likely, whatever the size of the alphabet.
pub fn from_alphabet(alphabet: &[u8], len: usize) -> String {
    // Bytes from the last, incomplete round of the alphabet would favour its first characters.
    let limit = 256 - 256 % alphabet.len();
    let mut text = String::with_capacity(len);
    while text.len() < len {
        for byte in bytes::<64>() {
            let byte = usize::from(byte);
            if byte < limit && text.len() < len {
                text.push(char::from(alphabet[byte % alphabet.len()]));
            }
        }
    }
    text
}

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn bytes<const N: usize>() -> [u8; N] {
    let mut buffer = [0; N];
    // Without a source of randomness there is no safe way to continue.
    getrandom::fill(&mut buffer).expect("the operating system has no random generator");
    buffer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_text() {
        assert_eq!(to_hex(&[0, 15, 255]), "000fff");
        assert_eq!(hex::<8>().len(), 16);
        assert_ne!(hex::<8>(), hex::<8>());
    }

    #[test]
    fn alphabet_is_fully_used_and_nothing_else() {
        let text = from_alphabet(b"abc", 3000);
        assert_eq!(text.len(), 3000);
        for letter in ['a', 'b', 'c'] {
            let count = text.chars().filter(|c| *c == letter).count();
            assert!((700..1300).contains(&count), "{letter}: {count}");
        }
        assert!(text.chars().all(|c| "abc".contains(c)));
    }
}
