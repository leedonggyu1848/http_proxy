//! ISO BMFF validation for individual segments and self-contained MP4 tracks.

use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom};

/// Skip payloads by seeking, including large media data boxes. Open-ended
/// boxes would swallow the next segment when files are concatenated.
fn check_boxes(
    file: &mut File,
    mut pos: u64,
    end: u64,
    mut accept: impl FnMut(&[u8; 4]) -> bool,
) -> io::Result<bool> {
    while pos < end {
        if end - pos < 8 {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(pos))?;
        let mut size = [0; 4];
        let mut kind = [0; 4];
        file.read_exact(&mut size)?;
        file.read_exact(&mut kind)?;
        let (length, minimum) = match u32::from_be_bytes(size) {
            1 if end - pos >= 16 => {
                let mut extended = [0; 8];
                file.read_exact(&mut extended)?;
                (u64::from_be_bytes(extended), 16)
            }
            0 | 1 => return Ok(false),
            n => (u64::from(n), 8),
        };
        if length < minimum || length > end - pos || !accept(&kind) {
            return Ok(false);
        }
        pos += length;
    }
    file.seek(SeekFrom::Start(end))?;
    Ok(true)
}

/// Checks the top-level ISO BMFF boxes of `file` in `start..end`.
///
/// An initialization segment (`init`) needs `ftyp` then `moov`; a media segment
/// needs complete `moof`+`mdat` pairs. Payloads are skipped by seeking, so even
/// large `mdat` boxes need no extra buffering. Leaves the cursor at `end`.
///
/// # Errors
///
/// Returns read and seek errors from `file`.
pub fn valid_fmp4(file: &mut File, start: u64, end: u64, init: bool) -> io::Result<bool> {
    let mut header = false;
    let mut complete = false;
    let valid = check_boxes(file, start, end, |kind| {
        match kind {
            b"ftyp" if init => header = true,
            b"moov" if init && header => complete = true,
            b"moof" if !init && !header => header = true,
            b"mdat" if !init && header => {
                header = false;
                complete = true;
            }
            b"ftyp" | b"moov" | b"moof" | b"mdat" => return false,
            _ => {}
        }
        true
    })?;
    Ok(valid && complete && (init || !header))
}

/// Checks top-level ISO BMFF boxes for one self-contained MP4 file (`Whole`).
///
/// Accepts both fragmented (`ftyp`, `moov`, then `moof`+`mdat` pairs) and
/// progressive (`ftyp`, `moov` and `mdat` in either order) single-file
/// representations, rejecting truncated boxes, open-ended boxes, init-only
/// files, and fragment-only files. Leaves the cursor at `end`.
pub fn valid_whole_fmp4(file: &mut File, start: u64, end: u64) -> io::Result<bool> {
    use BoxState::{
        AwaitingFragmentData, DataBeforeMovie, FileType, Fragmented, MovieBeforeData, Progressive,
        Start,
    };

    let mut state = Start;
    let valid = check_boxes(file, start, end, |kind| {
        state = match (state, kind) {
            (Start, b"ftyp") => FileType,
            (FileType, b"moov") => MovieBeforeData,
            (FileType | DataBeforeMovie, b"mdat") => DataBeforeMovie,
            (DataBeforeMovie, b"moov") | (MovieBeforeData | Progressive, b"mdat") => Progressive,
            (MovieBeforeData | Progressive | Fragmented, b"moof") => AwaitingFragmentData,
            (AwaitingFragmentData, b"mdat") => Fragmented,
            (_, b"ftyp" | b"moov" | b"moof" | b"mdat") => return false,
            _ => state,
        };
        true
    })?;
    Ok(valid && matches!(state, Progressive | Fragmented))
}

#[derive(Clone, Copy)]
enum BoxState {
    Start,
    FileType,
    DataBeforeMovie,
    MovieBeforeData,
    Progressive,
    AwaitingFragmentData,
    Fragmented,
}

#[cfg(test)]
mod tests {
    use std::io::{self, Seek as _, Write as _};

    use super::{valid_fmp4, valid_whole_fmp4};

    #[test]
    fn extended_boxes_must_fit_the_selected_range() -> io::Result<()> {
        let mut file = tempfile::tempfile()?;
        file.write_all(b"prefix")?;
        file.write_all(b"\0\0\0\x08ftyp\0\0\0\x08moov")?;
        let fragment = file.stream_position()?;
        file.write_all(b"\0\0\0\x08moof\0\0\0\x01mdat")?;
        file.write_all(&20_u64.to_be_bytes())?;
        file.write_all(b"data")?;
        let end = file.stream_position()?;
        file.write_all(b"suffix")?;
        assert!(valid_whole_fmp4(&mut file, 6, end)?);
        assert_eq!(file.stream_position()?, end);
        assert!(valid_fmp4(&mut file, fragment, end, false)?);
        assert_eq!(file.stream_position()?, end);
        for cut in [end - 1, end - 5, end - 13] {
            assert!(!valid_whole_fmp4(&mut file, 6, cut)?);
            assert!(!valid_fmp4(&mut file, fragment, cut, false)?);
        }
        Ok(())
    }
}
