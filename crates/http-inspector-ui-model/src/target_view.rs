//! How a request target is split and shortened in the request list.

use std::borrow::Cow;

const ELLIPSIS: char = '…';

use http_inspector_app::analysis::filter::TargetParts;

/// The host every target shares, or `None` when they differ or are empty.
pub fn shared_host<'a>(mut targets: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let host = TargetParts::of(targets.next()?).host;
    (!host.is_empty() && targets.all(|target| TargetParts::of(target).host == host)).then_some(host)
}

/// Whether the whole `host` fits after `primary` and a gap of `gap_chars`
/// within `max_chars`. A cut host such as `127.0.0.1:1…` reads like another
/// port, so the list shows the host whole or not at all.
#[must_use]
pub fn host_fits(max_chars: usize, primary: &str, gap_chars: usize, host: &str) -> bool {
    primary.chars().count() + gap_chars + host.chars().count() <= max_chars
}

/// Shortens `path` to at most `max_chars` characters by eliding its middle,
/// so that the start of the path and its last segment stay readable, as in
/// `/api/v1/…/users.json`.
///
/// A last segment too long to keep, such as a long query, falls back to
/// cutting the end.
#[must_use]
pub fn middle_ellipsis(path: &str, max_chars: usize) -> Cow<'_, str> {
    shorten(path, max_chars, PathKind::Request)
}

/// Shortens a filesystem `path` to at most `max_chars` characters by eliding
/// its middle while keeping the final path component.
///
/// Trailing `/` and `\` separators stay attached to the final directory name,
/// as in `/Users/alice/…/http-inspector-bodies-<time>/`.
#[must_use]
pub fn middle_ellipsis_path(path: &str, max_chars: usize) -> Cow<'_, str> {
    shorten(path, max_chars, PathKind::File)
}

#[derive(Clone, Copy)]
enum PathKind {
    Request,
    File,
}

impl PathKind {
    const fn separator(self, c: char) -> bool {
        c == '/' || (matches!(self, Self::File) && c == '\\')
    }

    fn last_segment(self, path: &str) -> Option<&str> {
        // Slashes in a query and trailing folder separators belong to the tail.
        let search = match self {
            Self::Request => path.split_once('?').map_or(path, |(base, _)| base),
            Self::File => path.trim_end_matches(['/', '\\']),
        };
        let start = search.rfind(|c| self.separator(c))?;
        (start > 0).then(|| path.split_at(start).1)
    }
}

fn shorten(path: &str, max_chars: usize, kind: PathKind) -> Cow<'_, str> {
    let length = path.chars().count();
    if length <= max_chars {
        return Cow::Borrowed(path);
    }
    let Some(budget) = max_chars.checked_sub(1) else {
        return Cow::Owned(String::new());
    };
    // Requests keep at least a few leading characters. File paths favor the name.
    let min_head = match kind {
        PathKind::Request => budget.min(3),
        PathKind::File => 0,
    };
    if let Some(tail) = kind.last_segment(path)
        && let Some(head_chars) = budget.checked_sub(tail.chars().count())
        && head_chars >= min_head
    {
        let (head, _) = split_chars(path, head_chars);
        let head = head
            .rfind(|c| kind.separator(c))
            .filter(|&sep| sep > 0)
            .map_or(head, |sep| head.split_at(sep + 1).0);
        return Cow::Owned(format!("{head}{ELLIPSIS}{tail}"));
    }

    Cow::Owned(match kind {
        PathKind::Request => format!("{}{ELLIPSIS}", split_chars(path, budget).0),
        PathKind::File => format!("{ELLIPSIS}{}", split_chars(path, length - budget).1),
    })
}

fn split_chars(path: &str, count: usize) -> (&str, &str) {
    let end = path
        .char_indices()
        .nth(count)
        .map_or(path.len(), |(i, _)| i);
    path.split_at(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_absolute_origin_and_authority_targets() {
        let absolute = TargetParts::of("http://127.0.0.1:8080/users.json?page=7");
        assert_eq!(absolute.host, "127.0.0.1:8080");
        assert_eq!(absolute.primary(), "/users.json?page=7");
        assert_eq!(absolute.secondary(), Some("127.0.0.1:8080"));

        let query_only = TargetParts::of("https://example.test?q=1");
        assert_eq!((query_only.host, query_only.path), ("example.test", "?q=1"));

        let authority = TargetParts::of("example.test:443");
        assert_eq!(authority.primary(), "example.test:443");
        assert_eq!(authority.secondary(), None);

        let origin = TargetParts::of("/health");
        assert_eq!((origin.host, origin.primary()), ("", "/health"));
        assert_eq!(TargetParts::of("*").primary(), "*");
    }

    #[test]
    fn finds_a_host_only_when_all_targets_share_it() {
        let same = ["http://a.test/x", "https://a.test/y?z", "a.test"];
        assert_eq!(shared_host(same.into_iter()), Some("a.test"));
        let mixed = ["http://a.test/x", "http://b.test/x"];
        assert_eq!(shared_host(mixed.into_iter()), None);
        assert_eq!(shared_host(["/origin-form"].into_iter()), None);
        assert_eq!(shared_host(std::iter::empty()), None);
    }

    #[test]
    fn shows_a_host_only_when_it_fits_whole() {
        let host = "127.0.0.1:18931";
        // 11 + 1 + 15 = 27 characters.
        assert!(host_fits(27, "/users.json", 1, host));
        assert!(!host_fits(26, "/users.json", 1, host));
        // A wider gap leaves less room for the host.
        assert!(!host_fits(27, "/users.json", 2, host));
        assert!(host_fits(4, "", 0, "a.b:"));
    }

    #[test]
    fn elides_the_middle_and_keeps_the_last_segment() {
        let path = "/api/v1/projects/42/members/users.json";
        assert_eq!(middle_ellipsis(path, 80), path);
        let short = middle_ellipsis(path, 22);
        assert_eq!(short, "/api/v1/…/users.json");
        assert!(short.chars().count() <= 22);
        assert_eq!(middle_ellipsis(path, 15), "/ap…/users.json");
        let nested_query = "/api/v1/projects/x?next=/a/b";
        assert_eq!(middle_ellipsis(nested_query, 20), "/api/…/x?next=/a/b");
    }

    #[test]
    fn cuts_the_end_when_the_last_segment_is_too_long() {
        let query = "/search?q=a-very-long-query-string";
        assert_eq!(middle_ellipsis(query, 12), "/search?q=a…");
        let long_tail = "/a/an-extremely-long-file-name.json";
        assert_eq!(middle_ellipsis(long_tail, 10), "/a/an-ext…");
        assert_eq!(middle_ellipsis("/abc", 1), "…");
        assert_eq!(middle_ellipsis("/abc", 0), "");
        assert_eq!(
            middle_ellipsis("/한글/경로/파일.json", 12),
            "/한글…/파일.json"
        );
    }

    #[test]
    fn middle_ellipsis_path_preserves_trailing_folder_on_unix_and_windows() {
        let unix = "/Users/alice/projects/http_proxy/deep/nested/dir/http-inspector-bodies-<time>/";
        assert_eq!(middle_ellipsis_path(unix, 100), unix);
        let short_unix = middle_ellipsis_path(unix, 45);
        assert_eq!(short_unix, "/Users/alice/…/http-inspector-bodies-<time>/");
        assert!(short_unix.chars().count() <= 45);

        let win = r"C:\Users\alice\deep\nested\dir\http-inspector-bodies-<time>\";
        let short_win = middle_ellipsis_path(win, 42);
        assert_eq!(short_win, r"C:\Users\…\http-inspector-bodies-<time>\");
        assert!(short_win.chars().count() <= 42);

        let tight = middle_ellipsis_path(unix, 31);
        assert_eq!(tight, "…/http-inspector-bodies-<time>/");
        assert!(tight.chars().count() <= 31);

        let tiny = middle_ellipsis_path(unix, 20);
        assert!(tiny.starts_with('…'));
        assert!(tiny.ends_with("bodies-<time>/"));
        assert!(tiny.chars().count() <= 20);
        assert_eq!(middle_ellipsis_path(unix, 1), "…");
        assert_eq!(middle_ellipsis_path(unix, 0), "");
    }
}
