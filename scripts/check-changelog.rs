//! Check the section structure of `CHANGELOG.md`.
//!
//! Usage: `check-changelog [path]` (default `CHANGELOG.md`). Prints one line per
//! problem and exits with failure when any is found. Within each `## ` version,
//! every list item must sit under a `### ` section, each section must be one of
//! the Keep a Changelog names in `docs/development.md`, and none may repeat.

use std::env;
use std::fs;
use std::process::ExitCode;

const SECTIONS: &[&str] = &["추가", "변경", "사용 중단", "제거", "수정", "보안"];

fn problems(changelog: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let mut in_version = false;
    let mut sections: Vec<&str> = Vec::new();
    for (index, line) in changelog.lines().enumerate() {
        let number = index + 1;
        if line.starts_with("## ") {
            in_version = true;
            sections.clear();
        } else if let Some(section) = line.strip_prefix("### ") {
            let section = section.trim();
            if !SECTIONS.contains(&section) {
                problems.push(format!("{number}: unknown section `### {section}`"));
            }
            if sections.contains(&section) {
                problems.push(format!("{number}: repeated section `### {section}`"));
            }
            sections.push(section);
        } else if in_version && line.starts_with("- ") && sections.is_empty() {
            problems.push(format!("{number}: list item outside a `### ` section"));
        }
    }
    problems
}

fn main() -> ExitCode {
    let path = env::args()
        .nth(1)
        .unwrap_or_else(|| "CHANGELOG.md".to_owned());
    let changelog = match fs::read_to_string(&path) {
        Ok(changelog) => changelog,
        Err(error) => {
            eprintln!("check-changelog: {path}: {error}");
            return ExitCode::FAILURE;
        }
    };
    let problems = problems(&changelog);
    for problem in &problems {
        println!("{path}:{problem}");
    }
    if problems.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_items_inside_sections() {
        let changelog = "# 변경 기록\n\n- intro list is ignored\n\n## [Unreleased]\n\n### 추가\n\n- a\n\n### 수정\n\n- b\n\n## [0.1.0]\n\n### 추가\n\n- c\n";
        assert!(problems(changelog).is_empty());
    }

    #[test]
    fn reports_item_before_first_section() {
        let changelog = "## [Unreleased]\n\n- stray\n\n### 추가\n\n- a\n";
        assert_eq!(
            problems(changelog),
            ["3: list item outside a `### ` section"]
        );
    }

    #[test]
    fn reports_unknown_and_repeated_sections() {
        let changelog = "## [Unreleased]\n### 추가\n- a\n### Added\n- b\n### 추가\n- c\n";
        assert_eq!(
            problems(changelog),
            [
                "4: unknown section `### Added`",
                "6: repeated section `### 추가`"
            ]
        );
    }

    #[test]
    fn sections_reset_per_version() {
        let changelog = "## [Unreleased]\n### 추가\n- a\n## [0.1.0]\n- stray\n### 추가\n- b\n";
        assert_eq!(
            problems(changelog),
            ["5: list item outside a `### ` section"]
        );
    }
}
