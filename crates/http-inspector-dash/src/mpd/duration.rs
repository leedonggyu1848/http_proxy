//! `xs:duration` subset used by MPD timing attributes.

use super::error::{DashLimit, DashParseError, MAX_DURATION_NANOS};

const NANOS_PER_SECOND: u64 = 1_000_000_000;

/// Parses `P[nD][T[nH][nM][n[.f]S]]` into nanoseconds.
///
/// Years and months have no fixed length and are rejected, as are negative
/// values and durations longer than seven days.
pub(super) fn parse_duration(raw: &str, field: &'static str) -> Result<u64, DashParseError> {
    let malformed = DashParseError::Malformed(field);
    let rest = raw.trim().strip_prefix('P').ok_or(malformed)?;
    let (date, time) = rest.split_once('T').unwrap_or((rest, ""));
    if rest.is_empty() || rest.ends_with('T') {
        return Err(malformed);
    }
    let mut total: u64 = 0;
    let mut add = |value: u64, unit: u64| -> Result<(), DashParseError> {
        total = value
            .checked_mul(unit)
            .and_then(|nanos| total.checked_add(nanos))
            .filter(|&total| total <= MAX_DURATION_NANOS)
            .ok_or(DashParseError::LimitExceeded(DashLimit::Duration))?;
        Ok(())
    };
    if !date.is_empty() {
        let days = date.strip_suffix('D').ok_or(malformed)?;
        add(
            parse_integer(days).ok_or(malformed)?,
            86_400 * NANOS_PER_SECOND,
        )?;
    }
    let mut remaining = time;
    for (designator, unit) in [('H', 3_600), ('M', 60)] {
        if let Some((value, rest)) = remaining.split_once(designator) {
            add(
                parse_integer(value).ok_or(malformed)?,
                unit * NANOS_PER_SECOND,
            )?;
            remaining = rest;
        }
    }
    if !remaining.is_empty() {
        let seconds = remaining.strip_suffix('S').ok_or(malformed)?;
        add(parse_seconds(seconds).ok_or(malformed)?, 1)?;
    }
    Ok(total)
}

fn parse_integer(raw: &str) -> Option<u64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

/// Parses `n[.f]` seconds into nanoseconds, truncating below one nanosecond.
fn parse_seconds(raw: &str) -> Option<u64> {
    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
    if raw.contains('.') && fraction.is_empty() {
        return None;
    }
    let whole = parse_integer(whole)?;
    let mut nanos: u64 = 0;
    let mut scale = NANOS_PER_SECOND;
    for byte in fraction.bytes() {
        if !byte.is_ascii_digit() {
            return None;
        }
        scale /= 10;
        nanos += u64::from(byte - b'0') * scale;
    }
    whole.checked_mul(NANOS_PER_SECOND)?.checked_add(nanos)
}

/// Converts nanoseconds to whole milliseconds, rounding down.
pub(super) const fn nanos_to_millis(nanos: u64) -> u64 {
    nanos / 1_000_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_forms() {
        assert_eq!(parse_duration("PT3.0S", "d"), Ok(3 * NANOS_PER_SECOND));
        assert_eq!(parse_duration("PT0.5S", "d"), Ok(NANOS_PER_SECOND / 2));
        assert_eq!(
            parse_duration("PT1H2M3.25S", "d"),
            Ok(3_723 * NANOS_PER_SECOND + NANOS_PER_SECOND / 4)
        );
        assert_eq!(parse_duration("P1DT1S", "d"), Ok(86_401 * NANOS_PER_SECOND));
        assert_eq!(parse_duration("PT10M", "d"), Ok(600 * NANOS_PER_SECOND));
        assert_eq!(parse_duration("PT0.0000000019S", "d"), Ok(1));
    }

    #[test]
    fn rejects_unsupported_or_invalid_forms() {
        for raw in [
            "", "P", "PT", "P1Y", "P1M", "-PT1S", "PT1.S", "PT.5S", "PTS", "PT1H1H", "PT1X",
            "PT+1S",
        ] {
            assert_eq!(
                parse_duration(raw, "d"),
                Err(DashParseError::Malformed("d")),
                "{raw}"
            );
        }
    }

    #[test]
    fn caps_duration_at_seven_days() {
        assert_eq!(parse_duration("P7D", "d"), Ok(MAX_DURATION_NANOS));
        assert_eq!(
            parse_duration("P7DT0.000000001S", "d"),
            Err(DashParseError::LimitExceeded(DashLimit::Duration))
        );
        assert_eq!(
            parse_duration("PT99999999999999999999S", "d"),
            Err(DashParseError::Malformed("d"))
        );
        assert_eq!(
            parse_duration("PT999999999S", "d"),
            Err(DashParseError::LimitExceeded(DashLimit::Duration))
        );
    }
}
