//! Command arguments are sanitized before they leave the process lookup.

use std::fmt::Write as _;
use std::net::Ipv6Addr;
use std::path::Path;

use http_inspector_exchange::http_semantics::{REDACTED_VALUE, is_sensitive_header};

#[derive(Clone, Copy)]
enum Value {
    Secret,
    Header { expanded: bool },
    Authority { curl: bool },
    Variable,
}

impl Value {
    fn redact(self, argument: &str) -> String {
        match self {
            Self::Secret => REDACTED_VALUE.to_owned(),
            Self::Header { expanded } => redact_header(argument, expanded),
            Self::Authority { curl } => redact_authority(argument, curl),
            Self::Variable => redact_variable(argument),
        }
    }
}

struct OptionValue<'a> {
    name: &'a str,
    inline: Option<(&'static str, &'a str)>,
    value: Value,
}

pub(super) fn command(bytes: &[u8], executable: Option<&Path>) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let mut arguments = bytes
        .strip_suffix(&[0])
        .unwrap_or(bytes)
        .split(|&byte| byte == 0)
        .map(String::from_utf8_lossy);
    let program = arguments.next()?;
    let curl = [executable, Some(Path::new(program.as_ref()))]
        .into_iter()
        .flatten()
        .any(|path| path.file_name().is_some_and(|name| name == "curl"));

    let mut result = String::new();
    append_argument(&mut result, &redact_urls(&program));
    let mut next = None::<Value>;
    for argument in arguments {
        result.push(' ');
        if let Some(value) = next.take() {
            append_argument(&mut result, &value.redact(&argument));
            continue;
        }
        let redacted = option_value(&argument, curl).map_or_else(
            || {
                if curl && !argument.starts_with('-') {
                    redact_authority(&argument, true)
                } else {
                    redact_urls(&argument)
                }
            },
            |option| {
                if let Some((separator, value)) = option.inline {
                    format!("{}{separator}{}", option.name, option.value.redact(value))
                } else {
                    next = Some(option.value);
                    option.name.to_owned()
                }
            },
        );
        append_argument(&mut result, &redacted);
    }
    Some(result)
}

fn option_value(argument: &str, curl: bool) -> Option<OptionValue<'_>> {
    if curl && argument.starts_with('-') && !argument.starts_with("--") {
        return curl_short_option(argument);
    }
    let (name, inline) = argument
        .split_once('=')
        .map_or((argument, None), |(name, value)| (name, Some(("=", value))));
    let expansion = if curl {
        name.strip_prefix("--expand-")
    } else {
        None
    };
    let value = match expansion
        .or_else(|| name.strip_prefix("--"))
        .and_then(|name| long_option_value(name, curl, expansion.is_some()))
    {
        Some(value) => value,
        None if (inline.is_some() || name.starts_with('-')) && sensitive_name(name) => {
            Value::Secret
        }
        None if !curl && argument.starts_with("-p") && argument.len() > 2 => {
            return Some(OptionValue {
                name: "-p",
                inline: Some(("", argument.get(2..)?)),
                value: Value::Secret,
            });
        }
        None => return None,
    };
    Some(OptionValue {
        name,
        inline,
        value,
    })
}

fn long_option_value(name: &str, curl: bool, expanded: bool) -> Option<Value> {
    let authority = Value::Authority { curl };
    let common: [(&[&str], Value); 3] = [
        (&["header", "proxy-header"], Value::Header { expanded }),
        (
            &[
                "user",
                "proxy-user",
                "oauth2-bearer",
                "cookie",
                "cert",
                "proxy-cert",
                "pass",
                "proxy-pass",
                "ftp-account",
            ],
            Value::Secret,
        ),
        (&["proxy", "preproxy", "proxy1.0"], authority),
    ];
    let curl_only: [(&[&str], Value); 3] = [
        (
            &[
                "doh-url",
                "referer",
                "socks4",
                "socks4a",
                "socks5",
                "socks5-hostname",
                "url",
            ],
            authority,
        ),
        (
            &[
                "tlsuser",
                "tlspassword",
                "proxy-tlsuser",
                "proxy-tlspassword",
            ],
            Value::Secret,
        ),
        (&["variable"], Value::Variable),
    ];
    let options = common
        .into_iter()
        .chain(curl_only.into_iter().filter(|_| curl))
        .flat_map(|(names, value)| names.iter().map(move |&name| (name, value)));
    if let Some((_, value)) = options.clone().find(|&(option, _)| option == name) {
        return Some(value);
    }
    // Curl accepts unique prefixes. An exact non-secret option still wins
    // when its name is a prefix, as with --head and --header.
    if !curl || name.is_empty() || name == "head" {
        return None;
    }
    let mut prefixes = options.filter(|&(option, _)| option.starts_with(name));
    let (_, value) = prefixes.next()?;
    prefixes.next().is_none().then_some(value)
}

fn curl_short_option(argument: &str) -> Option<OptionValue<'_>> {
    for (index, option) in argument.char_indices().skip(1) {
        let value = match option {
            'u' | 'U' | 'b' | 'E' => Value::Secret,
            'H' => Value::Header { expanded: false },
            'e' | 'x' => Value::Authority { curl: true },
            // Only flag options can precede another short option in a group.
            '#' | ':' | '0' | '1' | '2' | '3' | '4' | '6' | 'a' | 'B' | 'f' | 'g' | 'G' | 'i'
            | 'I' | 'j' | 'J' | 'k' | 'l' | 'L' | 'M' | 'n' | 'N' | 'O' | 'p' | 'q' | 'R' | 's'
            | 'S' | 'v' | 'V' | 'Z' => continue,
            _ => return None,
        };
        let (name, rest) = argument.split_at(index + option.len_utf8());
        return Some(OptionValue {
            name,
            inline: (!rest.is_empty()).then_some(("", rest)),
            value,
        });
    }
    None
}

fn sensitive_name(name: &str) -> bool {
    if name == "-p" {
        return true;
    }
    let option = name.to_ascii_lowercase();
    ["token", "password", "passwd", "secret", "key"]
        .iter()
        .any(|word| {
            option.split(['-', '_', '.']).any(|part| part == *word) || option.ends_with(word)
        })
}

fn redact_header(argument: &str, expanded: bool) -> String {
    let sensitive = |line: &str| {
        let name = line.split(':').next().unwrap_or_default().trim();
        (expanded && name.contains("{{")) || is_sensitive_header(name) || sensitive_name(name)
    };
    let mut lines = argument.lines();
    if let Some(first) = lines.next()
        && sensitive(first)
    {
        return first
            .split_once(':')
            .filter(|(name, _)| !expanded || !name.contains("{{"))
            .map_or_else(
                || REDACTED_VALUE.to_owned(),
                |(name, _)| format!("{name}: {REDACTED_VALUE}"),
            );
    }
    // Header input can include multiple lines. If one of the later fields
    // contains credentials, mask the argument including any continuations.
    if lines.any(sensitive) {
        return REDACTED_VALUE.to_owned();
    }
    redact_urls(argument)
}

fn redact_authority(argument: &str, curl: bool) -> String {
    if curl && curl_url_may_expand_userinfo(argument) {
        return REDACTED_VALUE.to_owned();
    }
    if let Some(at) = userinfo_end(argument)
        && let Some(host) = argument.get(at..)
    {
        return format!("{REDACTED_VALUE}{host}");
    }
    redact_urls(argument)
}

fn curl_url_may_expand_userinfo(argument: &str) -> bool {
    // Variables can insert an @. Globs rearrange the literal text into
    // multiple authorities, so an existing @ cannot be treated as path data.
    argument.contains("{{")
        || (argument.contains('@')
            && (argument.contains('{')
                || argument.split('[').skip(1).any(|part| {
                    let Some((range, _)) = part.split_once(']') else {
                        return false;
                    };
                    let address = range.split_once('%').map_or(range, |(ip, _)| ip);
                    range.contains('-') && address.parse::<Ipv6Addr>().is_err()
                })))
}

fn redact_variable(argument: &str) -> String {
    if let Some((name, _)) = argument.split_once('=')
        && !name.contains('@')
    {
        return format!("{name}={REDACTED_VALUE}");
    }
    redact_urls(argument)
}

fn redact_urls(argument: &str) -> String {
    let mut result = String::new();
    let mut copied = 0;
    for (slash, _) in argument.match_indices('/') {
        if let Some(start) = slash_authority_start(argument, slash)
            && let Some(rest) = argument.get(start..)
            && let Some(at) = userinfo_end(rest)
            && let Some(prefix) = argument.get(copied..start)
        {
            result.push_str(prefix);
            result.push_str(REDACTED_VALUE);
            copied = start + at;
        }
    }
    result.push_str(argument.get(copied..).unwrap_or_default());
    result
}

fn slash_authority_start(argument: &str, slash: usize) -> Option<usize> {
    let (prefix, suffix) = argument.split_at_checked(slash)?;
    if let Some(scheme_and_boundary) = prefix.strip_suffix(':') {
        let boundary = scheme_and_boundary
            .trim_end_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        let scheme = scheme_and_boundary.get(boundary.len()..)?;
        if !url_boundary(boundary)
            || !scheme
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
            || scheme.eq_ignore_ascii_case("file")
        {
            return None;
        }
        // Curl permits one, two, or three slashes after the scheme.
        let authority = suffix.trim_start_matches('/');
        let slashes = suffix.len() - authority.len();
        return (1..=3).contains(&slashes).then_some(slash + slashes);
    }
    (url_boundary(prefix) && suffix.starts_with("//")).then_some(slash + 2)
}

fn url_boundary(prefix: &str) -> bool {
    prefix.chars().next_back().is_none_or(|previous| {
        matches!(previous, '=' | ',' | ';' | '|' | '(' | '[' | '"' | '\'')
            || previous.is_whitespace()
    })
}

fn userinfo_end(value: &str) -> Option<usize> {
    value
        .split(|c: char| matches!(c, '/' | '?' | '#') || c.is_ascii_whitespace())
        .next()?
        .rfind('@')
}

fn append_argument(result: &mut String, argument: &str) {
    if argument.is_empty()
        || argument.chars().any(|character| {
            character.is_whitespace() || matches!(character, '"' | '\\') || character.is_control()
        })
    {
        let _written = write!(result, "\"{}\"", argument.escape_debug());
    } else {
        result.push_str(argument);
    }
}

#[cfg(test)]
mod tests;
