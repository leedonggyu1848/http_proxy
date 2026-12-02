//! Finds and validates an optional system CJK font for the UI.

use std::io;
use std::path::{Path, PathBuf};

use skrifa::MetadataProvider as _;
use skrifa::raw::{FileRef, FontRef, ReadError};
use skrifa::string::StringId;

/// System fonts tried in order to supplement Hanja and kana.
pub(super) const SYSTEM_CJK_CANDIDATES: [&str; 6] = [
    "/System/Library/Fonts/AppleSDGothicNeo.ttc",
    "/usr/share/fonts/truetype/nanum/NanumGothicCoding.ttf",
    "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
];

/// A system font file that parsed, with the face egui should use.
pub(super) struct SystemFont {
    pub(super) path: PathBuf,
    pub(super) data: Vec<u8>,
    pub(super) face_index: u32,
}

/// Returns the first candidate that can be read and parsed, logging the
/// candidates that exist but are unusable.
#[must_use]
#[expect(
    clippy::disallowed_methods,
    reason = "system font adapter reads local font files for egui"
)]
pub(super) fn load_system_cjk(candidates: &[&Path]) -> Option<SystemFont> {
    candidates.iter().find_map(|path| {
        let data = match std::fs::read(path) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "skipping unreadable system CJK font");
                return None;
            }
        };
        match select_face(&data) {
            Ok(face_index) => Some(SystemFont {
                path: path.to_path_buf(),
                data,
                face_index,
            }),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "skipping system CJK font that does not parse");
                None
            }
        }
    })
}

#[derive(Debug, thiserror::Error)]
enum FontRejection {
    #[error("not a TTF/OTF/TTC font: {0}")]
    Parse(#[from] ReadError),
    #[error("font has no character map")]
    NoCharmap,
    #[error("font collection has no usable face")]
    NoUsableFace,
}

/// Validates the file the same way epaint parses it and picks a face index:
/// `0` for a single font, the Korean face of a collection when its family
/// name says so, otherwise the first usable face.
fn select_face(data: &[u8]) -> Result<u32, FontRejection> {
    match FileRef::new(data)? {
        FileRef::Font(font) => ensure_usable(&font).map(|()| 0),
        FileRef::Collection(collection) => {
            let usable = (0..collection.len()).filter_map(|index| {
                let font = collection.get(index).ok()?;
                ensure_usable(&font).ok()?;
                Some((index, is_korean_face(&font)))
            });
            let mut first_usable = None;
            for (index, korean) in usable {
                if korean {
                    return Ok(index);
                }
                first_usable.get_or_insert(index);
            }
            first_usable.ok_or(FontRejection::NoUsableFace)
        }
    }
}

fn ensure_usable(font: &FontRef<'_>) -> Result<(), FontRejection> {
    if font.charmap().has_map() {
        Ok(())
    } else {
        Err(FontRejection::NoCharmap)
    }
}

fn is_korean_face(font: &FontRef<'_>) -> bool {
    font.localized_strings(StringId::FAMILY_NAME)
        .english_or_first()
        .is_some_and(|name| is_korean_family_name(&name.to_string()))
}

/// Matches collection face names such as `Noto Sans CJK KR`.
fn is_korean_family_name(name: &str) -> bool {
    name.split_whitespace()
        .any(|word| word == "KR" || word.eq_ignore_ascii_case("Korean"))
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    const EMBEDDED_KOREAN: &[u8] =
        include_bytes!("../../../../../assets/fonts/NotoSansKR-Regular-subset.otf");

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "write font fixtures into a temporary directory"
    )]
    fn loader_skips_missing_and_invalid_candidates_in_order() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let missing = directory.path().join("missing.otf");
        let corrupt = directory.path().join("corrupt.otf");
        std::fs::write(&corrupt, b"not a font")?;
        let first = directory.path().join("first.otf");
        std::fs::write(&first, EMBEDDED_KOREAN)?;
        let second = directory.path().join("second.otf");
        std::fs::write(&second, EMBEDDED_KOREAN)?;

        let found = load_system_cjk(&[
            missing.as_path(),
            corrupt.as_path(),
            first.as_path(),
            second.as_path(),
        ])
        .ok_or("first usable candidate")?;
        assert_eq!(found.path, first);
        assert_eq!(found.data, EMBEDDED_KOREAN);
        assert_eq!(found.face_index, 0);
        Ok(())
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "write font fixtures into a temporary directory"
    )]
    fn loader_returns_none_without_usable_candidates() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let empty = directory.path().join("empty.ttc");
        std::fs::write(&empty, b"")?;
        let missing = directory.path().join("missing.ttf");
        assert!(load_system_cjk(&[empty.as_path(), missing.as_path()]).is_none());
        Ok(())
    }

    #[test]
    fn korean_family_names_are_recognized() {
        assert!(is_korean_family_name("Noto Sans CJK KR"));
        assert!(is_korean_family_name("Noto Sans Mono CJK KR"));
        assert!(!is_korean_family_name("Noto Sans CJK JP"));
        assert!(!is_korean_family_name("KRONA One"));
    }
}
