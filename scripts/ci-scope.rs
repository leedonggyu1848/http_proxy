//! Decide whether a pull request needs the heavy CI jobs.
//!
//! Usage: `ci-scope <base> <head>` prints `true` (CI needed) or `false`.
//! CI is skipped only when every changed path is on the allow list below.
//! An empty diff and any path outside the list require CI.

use std::env;
use std::io;
use std::path::Path;
use std::process::{Command, ExitCode};

/// Files that no build, test or package step reads, except the exceptions below.
const SKIPPABLE_PATHS: &[&[u8]] = &[b"AGENTS.md"];
const SKIPPABLE_PREFIXES: &[&[u8]] = &[b".agents/", b"docs/", b"graphify-out/"];
/// Inside the allow list but read by the build: `include_str!` in the CLI schema.
const REQUIRED_PATHS: &[&[u8]] = &[b"docs/cli.md"];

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

fn is_skippable(path: &[u8]) -> bool {
    !REQUIRED_PATHS.contains(&path)
        && (SKIPPABLE_PATHS.contains(&path)
            || SKIPPABLE_PREFIXES.iter().any(|prefix| path.starts_with(prefix)))
}

fn requires_ci(repository: &Path, base: &str, head: &str) -> io::Result<bool> {
    // --no-renames reports both the old and new path of a move.
    let changes = git(
        repository,
        &["diff", "--name-only", "--no-renames", "-z", base, head, "--"],
    )?;
    let paths: Vec<&[u8]> = changes
        .split(|&b| b == 0)
        .filter(|path| !path.is_empty())
        .collect();
    Ok(paths.is_empty() || !paths.iter().all(|path| is_skippable(path)))
}

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let [base, head] = &arguments[..] else {
        eprintln!("usage: ci-scope <base> <head>");
        return ExitCode::from(2);
    };
    match requires_ci(Path::new("."), base, head) {
        Ok(required) => {
            println!("{required}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("ci-scope: {error}");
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
    }

    impl Repository {
        fn new() -> Self {
            let root = env::temp_dir().join(format!(
                "ci-scope-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            let repository = Self { root };
            repository.git(&["init", "-q", "-b", "main"]);
            repository.git(&["config", "user.name", "Script tests"]);
            repository.git(&["config", "user.email", "tests@example.com"]);
            repository.commit();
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

        /// Commits `files` on top of the current head and classifies that change.
        fn needs_ci(&self, files: &[&str]) -> bool {
            let base = self.git(&["rev-parse", "HEAD"]);
            for file in files {
                self.write(file, "contents\n");
            }
            let head = self.commit();
            requires_ci(&self.root, &base, &head).unwrap()
        }
    }

    impl Drop for Repository {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn allow_listed_paths_skip_ci() {
        for path in [
            "docs/guide/a.md",
            "docs/screenshots/a.png",
            "AGENTS.md",
            ".agents/skills/x/SKILL.md",
            "graphify-out/graph.json",
        ] {
            assert!(!Repository::new().needs_ci(&[path]), "{path}");
        }
        assert!(!Repository::new().needs_ci(&["docs/a.md", "AGENTS.md", ".agents/b"]));
    }

    #[test]
    fn paths_outside_allow_list_require_ci() {
        for path in [
            "docs/cli.md",
            "README.md",
            "CHANGELOG.md",
            "LICENSE",
            "src/main.rs",
            "scripts/ci-scope.rs",
            ".github/workflows/ci.yml",
            "crates/core/README.md",
            "new-root-file.txt",
            "docs-extra/x.md",
            "AGENTS.md.bak",
            ".agentsx/a",
            "xdocs/a.md",
        ] {
            assert!(Repository::new().needs_ci(&[path]), "{path}");
        }
    }

    #[test]
    fn mixed_change_requires_ci() {
        assert!(Repository::new().needs_ci(&["docs/a.md", "src/lib.rs"]));
    }

    #[test]
    fn empty_diff_requires_ci() {
        assert!(Repository::new().needs_ci(&[]));
    }

    #[test]
    fn moving_cli_guide_requires_ci() {
        let repository = Repository::new();
        repository.write("docs/cli.md", "guide\n");
        let base = repository.commit();
        repository.git(&["mv", "docs/cli.md", "docs/other.md"]);
        let head = repository.commit();
        assert!(requires_ci(&repository.root, &base, &head).unwrap());
    }

    #[test]
    fn merge_diff_ignores_changes_already_in_base() {
        let repository = Repository::new();
        repository.git(&["switch", "-qc", "pr"]);
        repository.write("docs/a.md", "doc\n");
        repository.commit();
        repository.git(&["switch", "-q", "main"]);
        repository.write("src/lib.rs", "fn a() {}\n");
        repository.commit();
        repository.git(&["merge", "-q", "--no-ff", "pr"]);
        assert!(!requires_ci(&repository.root, "HEAD^1", "HEAD").unwrap());
    }

    #[test]
    fn unavailable_base_fails_classification() {
        let repository = Repository::new();
        assert!(requires_ci(&repository.root, "missing", "HEAD").is_err());
    }
}
