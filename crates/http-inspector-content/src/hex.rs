//! Hexadecimal dumps of raw body bytes.

use std::fmt::Write as _;

/// Raw bytes a hexadecimal view shows by default.
pub const HEX_VIEW_BYTES: usize = 8 * 1024;

/// Number of raw bytes formatted on each hexadecimal dump line.
pub const HEX_BYTES_PER_LINE: usize = 16;

/// Formats `bytes` as offset, hexadecimal and ASCII columns, 16 bytes per line.
#[must_use]
pub fn dump(bytes: &[u8]) -> String {
    let mut text = String::new();
    for (line, chunk) in bytes.chunks(HEX_BYTES_PER_LINE).enumerate() {
        write_line(&mut text, line * HEX_BYTES_PER_LINE, chunk);
        text.push('\n');
    }
    text
}

/// Formats one 16-byte line starting at `offset` as offset, hexadecimal, and
/// ASCII columns, without a trailing newline.
///
/// If `chunk` has more than 16 bytes, only the first 16 bytes are formatted.
#[must_use]
pub fn dump_line(offset: usize, chunk: &[u8]) -> String {
    let mut line = String::with_capacity(77);
    let shown = chunk.get(..HEX_BYTES_PER_LINE).unwrap_or(chunk);
    write_line(&mut line, offset, shown);
    line
}

fn write_line(text: &mut String, offset: usize, chunk: &[u8]) {
    let _ = write!(text, "{offset:08x} ");
    for column in 0..HEX_BYTES_PER_LINE {
        match chunk.get(column) {
            Some(byte) => {
                let _ = write!(text, " {byte:02x}");
            }
            None => text.push_str("   "),
        }
    }
    text.push_str("  |");
    text.extend(chunk.iter().map(|&byte| {
        if byte.is_ascii_graphic() || byte == b' ' {
            char::from(byte)
        } else {
            '.'
        }
    }));
    text.push('|');
}

#[cfg(test)]
mod tests {
    use super::{HEX_BYTES_PER_LINE, dump, dump_line};

    #[test]
    fn formats_hex_with_offsets_and_ascii() {
        assert_eq!(
            dump(b"\x89PNG\r\n\x1a\n0123456789"),
            "00000000  89 50 4e 47 0d 0a 1a 0a 30 31 32 33 34 35 36 37  |.PNG....01234567|\n\
             00000010  38 39                                            |89|\n"
        );
    }

    #[test]
    fn dump_line_matches_dump_line_by_line() {
        let bytes: Vec<u8> = (0..=255).cycle().take(50).collect();
        let mut joined = String::new();
        for (line, chunk) in bytes.chunks(HEX_BYTES_PER_LINE).enumerate() {
            joined.push_str(&dump_line(line * HEX_BYTES_PER_LINE, chunk));
            joined.push('\n');
        }
        assert_eq!(joined, dump(&bytes));
        assert_eq!(
            dump_line(0, &bytes),
            dump_line(0, bytes.get(..HEX_BYTES_PER_LINE).unwrap_or_default())
        );
    }
}
