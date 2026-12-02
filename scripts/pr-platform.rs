//! Decide whether a pull request needs the native macOS quality job.
//!
//! Usage: `pr-platform <base> <head>` prints `true` or `false`.

use std::env;
use std::io;
use std::path::Path;
use std::process::{Command, ExitCode};

const PLATFORM_PATHS: &[&[u8]] = &[
    b"tests/macos_integration.rs",
    b"scripts/package.sh",
    b"scripts/smoke-package.rs",
    b"rust-toolchain.toml",
    b".cargo/config",
    b".cargo/config.toml",
];
const PLATFORM_FILENAMES: &[&[u8]] = &[b"Cargo.toml", b"Cargo.lock", b"build.rs"];
const PLATFORM_PREFIXES: &[&[u8]] = &[b".github/workflows/", b"packaging/"];

/// Matches the bytes Python's `\s` treats as whitespace.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Returns the end of a raw string literal starting at `start`, if any.
fn raw_string_end(source: &[u8], start: usize) -> Option<usize> {
    let rest = &source[start..];
    let prefix = if rest.starts_with(b"br") || rest.starts_with(b"cr") {
        2
    } else if rest.starts_with(b"r") {
        1
    } else {
        return None;
    };
    let mut index = start + prefix;
    let hashes = source[index..].iter().take_while(|&&b| b == b'#').count();
    index += hashes;
    if source.get(index) != Some(&b'"') {
        return None;
    }
    index += 1;
    while index < source.len() {
        if source[index] == b'"'
            && source[index + 1..].iter().take(hashes).all(|&b| b == b'#')
            && source.len() > index + hashes
        {
            return Some(index + 1 + hashes);
        }
        index += 1;
    }
    None
}

/// Returns the end of a quoted literal (`"..."` or a one-character `'.'`) starting at `start`.
fn quoted_end(source: &[u8], start: usize, quote: u8) -> Option<usize> {
    let mut index = start + 1;
    let mut characters = 0;
    while index < source.len() {
        let byte = source[index];
        if byte == quote {
            return (quote == b'"' || characters == 1).then_some(index + 1);
        }
        if quote == b'\'' && (characters == 1 || matches!(byte, b'\r' | b'\n')) {
            return None;
        }
        index += if byte == b'\\' { 2 } else { 1 };
        characters += 1;
    }
    None
}

/// Splits Rust source into identifiers and single punctuation bytes, skipping comments and
/// literals. An unterminated block comment ends the scan.
fn rust_tokens(source: &[u8]) -> Vec<&[u8]> {
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < source.len() {
        if is_space(source[index]) {
            index += 1;
            continue;
        }
        let rest = &source[index..];
        if rest.starts_with(b"//") {
            index += rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
        } else if let Some(end) = raw_string_end(source, index) {
            index = end;
        } else if let Some(end) = (rest[0] == b'"' || rest[0] == b'\'')
            .then(|| quoted_end(source, index, rest[0]))
            .flatten()
        {
            index = end;
        } else if rest.starts_with(b"/*") {
            let mut depth = 1;
            index += 2;
            loop {
                let rest = &source[index..];
                if rest.len() < 2 {
                    return tokens;
                }
                if rest.starts_with(b"/*") {
                    depth += 1;
                    index += 2;
                } else if rest.starts_with(b"*/") {
                    depth -= 1;
                    index += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    index += 1;
                }
            }
        } else if is_ident_start(rest[0]) {
            let length = rest.iter().take_while(|&&b| is_ident_continue(b)).count();
            tokens.push(&rest[..length]);
            index += length;
        } else {
            tokens.push(&rest[..1]);
            index += 1;
        }
    }
    tokens
}

/// Reports whether a `cfg`, `cfg_attr` or `cfg!` predicate names `unix`, `windows` or `target_*`.
fn has_platform_cfg(source: &[u8]) -> bool {
    let tokens = rust_tokens(source);
    for (index, &token) in tokens.iter().enumerate() {
        if token != b"cfg" && token != b"cfg_attr" {
            continue;
        }
        let mut opening = index + 1;
        if tokens.get(opening) == Some(&&b"!"[..]) {
            opening += 1;
        }
        if tokens.get(opening) != Some(&&b"("[..]) {
            continue;
        }
        let mut depth = 1;
        for &condition in &tokens[opening + 1..] {
            if condition == b"(" {
                depth += 1;
            } else if condition == b")" {
                depth -= 1;
            }
            if depth == 0 || (depth == 1 && condition == b",") {
                break;
            }
            if condition == b"unix" || condition == b"windows" || condition.starts_with(b"target_")
            {
                return true;
            }
        }
    }
    false
}

fn git(repository: &Path, arguments: &[&str]) -> io::Result<Vec<u8>> {
    let output = Command::new("git")
        .args(arguments)
        .current_dir(repository)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "git {} failed: {}",
            arguments.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

fn is_platform_path(path: &[u8]) -> bool {
    let filename = path.rsplit(|&b| b == b'/').next().unwrap_or(path);
    PLATFORM_PATHS.contains(&path)
        || PLATFORM_FILENAMES.contains(&filename)
        || PLATFORM_PREFIXES.iter().any(|prefix| path.starts_with(prefix))
}

fn requires_macos(repository: &Path, base: &str, head: &str) -> io::Result<bool> {
    let changes = git(
        repository,
        &["diff", "--raw", "--no-abbrev", "--no-renames", "-z", base, head, "--"],
    )?;
    let mut fields = changes.split(|&b| b == 0);
    while let (Some(metadata), Some(path)) = (fields.next(), fields.next()) {
        if metadata.is_empty() {
            break;
        }
        if is_platform_path(path) {
            return Ok(true);
        }
        if !path.ends_with(b".rs") {
            continue;
        }
        // Raw diff records include both object IDs, including for deleted files.
        let metadata = String::from_utf8_lossy(&metadata[1..]).into_owned();
        let parts: Vec<&str> = metadata.split_whitespace().collect();
        let [old_mode, new_mode, old_blob, new_blob, ..] = parts[..] else {
            return Err(io::Error::other(format!("unexpected diff record: {metadata}")));
        };
        for (mode, blob) in [(old_mode, old_blob), (new_mode, new_blob)] {
            if mode.starts_with("100")
                && has_platform_cfg(&git(repository, &["cat-file", "blob", blob])?)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let [base, head] = &arguments[..] else {
        eprintln!("usage: pr-platform <base> <head>");
        return ExitCode::from(2);
    };
    match requires_macos(Path::new("."), base, head) {
        Ok(required) => {
            println!("{required}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("pr-platform: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    struct Repository {
        root: PathBuf,
        start: String,
    }

    impl Repository {
        fn new() -> Self {
            let root = env::temp_dir().join(format!(
                "pr-platform-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            let mut repository = Self {
                root,
                start: String::new(),
            };
            repository.git(&["init", "-q", "-b", "main"]);
            repository.git(&["config", "user.name", "Script tests"]);
            repository.git(&["config", "user.email", "tests@example.com"]);
            repository.start = repository.commit();
            repository
        }

        fn git(&self, arguments: &[&str]) -> String {
            let output = git(&self.root, arguments).unwrap();
            String::from_utf8(output).unwrap().trim().to_owned()
        }

        fn write(&self, path: &str, contents: &str) {
            let file = self.root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, contents).unwrap();
        }

        fn commit(&self) -> String {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-qm", "fixture", "--allow-empty"]);
            self.git(&["rev-parse", "HEAD"])
        }

        fn head(&self) -> String {
            self.git(&["rev-parse", "HEAD"])
        }

        fn classify(&self, base: &str, head: &str) -> bool {
            requires_macos(&self.root, base, head).unwrap()
        }
    }

    impl Drop for Repository {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn docs_and_nonplatform_rust_skip_macos() {
        let repository = Repository::new();
        repository.write("README.md", "#[cfg(target_os = \"macos\")]\n");
        repository.write(
            "crates/core/src/lib.rs",
            r##"
            // #[cfg(unix)]
            /* Example /* nested */ #[cfg(unix)] */
            #[cfg(feature = "windows")]
            #[cfg_attr(test, doc = r#"#[cfg(target_os = "macos")]"#)]
            fn compile() { let unix = true; }
        "##,
        );
        let head = repository.commit();
        assert!(!repository.classify(&repository.start, &head));
    }

    #[test]
    fn editing_other_lines_in_platform_file_runs_macos() {
        let repository = Repository::new();
        repository.write("src/platform.rs", "#[cfg(target_os = \"macos\")]\nfn mac() {}\n");
        let base = repository.commit();
        repository.write("src/platform.rs", "#[cfg(target_os = \"macos\")]\nfn other() {}\n");
        let head = repository.commit();
        assert!(repository.classify(&base, &head));
    }

    #[test]
    fn adding_or_removing_cfg_runs_macos() {
        let repository = Repository::new();
        let path = "src/platform.rs";
        repository.write(path, "fn platform() {}\n");
        let plain = repository.commit();
        repository.write(path, "#[cfg(not(target_os = \"linux\"))]\nfn platform() {}\n");
        let platform = repository.commit();
        assert!(repository.classify(&plain, &platform));
        repository.write(path, "fn platform() {}\n");
        let removed = repository.commit();
        assert!(repository.classify(&platform, &removed));
    }

    #[test]
    fn nested_multiline_cfg_and_macro_run_macos() {
        let repository = Repository::new();
        let cases = [
            "#[cfg(any(all(test, debug_assertions),\n target_family = \"unix\"))]\n",
            "#[cfg_attr(unix, allow(dead_code))]\n",
            "#[cfg_attr(test, cfg(target_arch = \"aarch64\"))]\n",
            "fn platform() { cfg!(windows); }\n",
        ];
        for (index, source) in cases.iter().enumerate() {
            let base = repository.head();
            repository.write(&format!("src/case_{index}.rs"), source);
            let head = repository.commit();
            assert!(repository.classify(&base, &head), "{source}");
        }
    }

    #[test]
    fn deleting_cfg_file_with_unusual_name_runs_macos() {
        let repository = Repository::new();
        let path = "src/플랫폼\nfile name.rs";
        repository.write(path, "#[cfg(unix)]\nfn platform() {}\n");
        let base = repository.commit();
        fs::remove_file(repository.root.join(path)).unwrap();
        let head = repository.commit();
        assert!(repository.classify(&base, &head));
    }

    #[test]
    fn renaming_a_platform_path_runs_macos() {
        let repository = Repository::new();
        repository.write("packaging/config", "package config");
        let base = repository.commit();
        fs::rename(
            repository.root.join("packaging/config"),
            repository.root.join("config"),
        )
        .unwrap();
        let head = repository.commit();
        assert!(repository.classify(&base, &head));
    }

    #[test]
    fn platform_paths_run_macos_without_cfg() {
        let repository = Repository::new();
        for path in [
            "tests/macos_integration.rs",
            ".github/workflows/other.yml",
            "crates/example/Cargo.toml",
            "Cargo.lock",
            "crates/example/build.rs",
            "packaging/linux/desktop",
            "scripts/package.sh",
            "scripts/smoke-package.rs",
            "rust-toolchain.toml",
            ".cargo/config",
            ".cargo/config.toml",
        ] {
            let base = repository.head();
            repository.write(path, "contents");
            let head = repository.commit();
            assert!(repository.classify(&base, &head), "{path}");
        }
    }

    #[test]
    fn merge_diff_ignores_changes_already_in_base() {
        let repository = Repository::new();
        repository.git(&["switch", "-qc", "pr"]);
        repository.write("README.md", "PR documentation\n");
        repository.commit();
        repository.git(&["switch", "-q", "main"]);
        repository.write("src/platform.rs", "#[cfg(unix)]\nfn platform() {}\n");
        repository.commit();
        repository.git(&["merge", "-q", "--no-ff", "pr"]);
        assert!(!repository.classify("HEAD^1", "HEAD"));
    }

    #[test]
    fn unavailable_base_fails_classification() {
        let repository = Repository::new();
        assert!(requires_macos(&repository.root, "missing-base", "HEAD").is_err());
    }

    #[test]
    fn literals_and_lifetimes_do_not_hide_cfg() {
        let source = b"fn f<'a>(x: &'a str) -> char { let _ = \"//\"; '\\'' }\n#[cfg(unix)]\nfn g() {}\n";
        assert!(has_platform_cfg(source));
        assert!(!has_platform_cfg(b"/* unterminated #[cfg(unix)]"));
    }
}
