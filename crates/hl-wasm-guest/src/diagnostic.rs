use std::fmt::{self, Write};

pub(crate) const SLOT_BYTES: usize = 1028;

/// Formats into the slot itself. Short writes stop the formatter at the last
/// complete UTF-8 character. Publish the byte length after writing the text.
pub(crate) fn write_panic(slot: &mut [u8; SLOT_BYTES], message: fmt::Arguments<'_>) {
    let mut text = BoundedText {
        bytes: &mut slot[4..],
        used: 0,
    };
    let _ = text.write_fmt(message);
    let len = text.used as u32;
    slot[..4].copy_from_slice(&len.to_le_bytes());
}

struct BoundedText<'a> {
    bytes: &'a mut [u8],
    used: usize,
}

impl Write for BoundedText<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let len = text.floor_char_boundary((self.bytes.len() - self.used).min(text.len()));
        self.bytes[self.used..self.used + len].copy_from_slice(&text.as_bytes()[..len]);
        self.used += len;
        if len == text.len() {
            Ok(())
        } else {
            Err(fmt::Error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_length_last_and_truncates_on_a_character_boundary() {
        let prefix = "x".repeat(1023);
        let mut slot = [0; SLOT_BYTES];
        write_panic(&mut slot, format_args!("{prefix}λmore"));
        assert_eq!(slot[..4], 1023_u32.to_le_bytes());
        assert_eq!(&slot[4..1027], prefix.as_bytes());
        write_panic(&mut slot, format_args!("λ"));
        assert_eq!(slot[..6], [2, 0, 0, 0, 0xce, 0xbb]);
    }
}
