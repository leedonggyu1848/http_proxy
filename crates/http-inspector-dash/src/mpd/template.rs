//! `SegmentTemplate` identifier substitution (ISO/IEC 23009-1, 5.3.9.4.4).

use std::fmt::Write as _;

use super::error::{DashLimit, DashParseError, DashUnsupported, MAX_URL_BYTES};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Identifier {
    Dollar,
    RepresentationId,
    Number,
    Bandwidth,
    Time,
}

/// Which per-segment identifiers a template uses.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct TemplateUse {
    pub(super) number: bool,
    pub(super) time: bool,
}

/// Values substituted into a template.
#[derive(Clone, Copy, Debug)]
pub(super) struct TemplateValues<'a> {
    pub(super) representation_id: &'a str,
    pub(super) bandwidth: u64,
    pub(super) number: u64,
    pub(super) time: u64,
}

/// One literal run or identifier, with its optional zero-padded width.
type Piece<'a> = (&'a str, Option<(Identifier, usize)>);

fn pieces(template: &str) -> Result<Vec<Piece<'_>>, DashParseError> {
    let unsupported = DashParseError::Unsupported(DashUnsupported::UnsupportedTemplate);
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find('$') {
        let (literal, after) = rest.split_at(start);
        let after = after.get(1..).unwrap_or_default();
        let end = after.find('$').ok_or(unsupported)?;
        let (tag, tail) = after.split_at(end);
        out.push((literal, Some(parse_tag(tag).ok_or(unsupported)?)));
        rest = tail.get(1..).unwrap_or_default();
    }
    out.push((rest, None));
    Ok(out)
}

fn parse_tag(tag: &str) -> Option<(Identifier, usize)> {
    let (name, format) = tag
        .split_once('%')
        .map_or((tag, None), |(n, f)| (n, Some(f)));
    let identifier = match name {
        "" => Identifier::Dollar,
        "RepresentationID" => Identifier::RepresentationId,
        "Number" => Identifier::Number,
        "Bandwidth" => Identifier::Bandwidth,
        "Time" => Identifier::Time,
        _ => return None,
    };
    let Some(format) = format else {
        return Some((identifier, 0));
    };
    if matches!(
        identifier,
        Identifier::Dollar | Identifier::RepresentationId
    ) {
        return None;
    }
    let digits = format.strip_prefix('0')?.strip_suffix('d')?;
    if digits.len() != 1 {
        return None;
    }
    let width = digits
        .parse::<usize>()
        .ok()
        .filter(|w| (1..=9).contains(w))?;
    Some((identifier, width))
}

/// Find one numeric identifier. Several slots could require ambiguous splitting.
pub(super) fn numeric_slot(template: &str) -> Result<(bool, usize), DashParseError> {
    let mut slot = None;
    for (_, piece) in pieces(template)? {
        if let Some((tag @ (Identifier::Number | Identifier::Time), width)) = piece
            && slot
                .replace((tag == Identifier::Time, width.max(1)))
                .is_some()
        {
            return Err(DashUnsupported::UnsupportedTemplate.into());
        }
    }
    slot.ok_or_else(|| DashUnsupported::UnsupportedTemplate.into())
}

/// Validates `template` and reports which per-segment identifiers it uses.
pub(super) fn inspect(template: &str) -> Result<TemplateUse, DashParseError> {
    let mut used = TemplateUse::default();
    for (_, identifier) in pieces(template)? {
        match identifier {
            Some((Identifier::Number, _)) => used.number = true,
            Some((Identifier::Time, _)) => used.time = true,
            _ => {}
        }
    }
    Ok(used)
}

/// Expands `template` with `values`, failing once the result exceeds the URL limit.
pub(super) fn expand(template: &str, values: TemplateValues<'_>) -> Result<String, DashParseError> {
    let mut out = String::new();
    for (literal, identifier) in pieces(template)? {
        out.push_str(literal);
        if let Some((identifier, width)) = identifier {
            let written = match identifier {
                Identifier::Dollar => {
                    out.push('$');
                    Ok(())
                }
                Identifier::RepresentationId => {
                    out.push_str(values.representation_id);
                    Ok(())
                }
                Identifier::Number => write!(out, "{:0width$}", values.number),
                Identifier::Bandwidth => write!(out, "{:0width$}", values.bandwidth),
                Identifier::Time => write!(out, "{:0width$}", values.time),
            };
            written.map_err(|_| DashParseError::Malformed("SegmentTemplate"))?;
        }
        if out.len() > MAX_URL_BYTES {
            return Err(DashLimit::UrlBytes.into());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALUES: TemplateValues<'static> = TemplateValues {
        representation_id: "v1",
        bandwidth: 800_000,
        number: 7,
        time: 123_456,
    };

    #[test]
    fn substitutes_every_identifier_and_width() {
        assert_eq!(
            expand(
                "$RepresentationID$/$Bandwidth$/$Number%05d$-$Time$-$$.m4s",
                VALUES
            ),
            Ok("v1/800000/00007-123456-$.m4s".to_owned())
        );
        assert_eq!(expand("$Number%01d$", VALUES), Ok("7".to_owned()));
        assert_eq!(expand("$Time%09d$", VALUES), Ok("000123456".to_owned()));
        assert_eq!(
            inspect("a$Number$b"),
            Ok(TemplateUse {
                number: true,
                time: false
            })
        );
        assert_eq!(
            inspect("$Time$"),
            Ok(TemplateUse {
                number: false,
                time: true
            })
        );
    }

    #[test]
    fn rejects_unknown_or_malformed_identifiers() {
        for template in [
            "$SubNumber$",
            "$number$",
            "$Number",
            "$Number%5d$",
            "$Number%00d$",
            "$Number%010d$",
            "$Number%05x$",
            "$RepresentationID%05d$",
            "$%05d$",
            "a$b",
        ] {
            assert_eq!(
                inspect(template),
                Err(DashParseError::Unsupported(
                    DashUnsupported::UnsupportedTemplate
                )),
                "{template}"
            );
        }
    }

    #[test]
    fn stops_at_url_limit() {
        let id = "x".repeat(MAX_URL_BYTES);
        let values = TemplateValues {
            representation_id: &id,
            ..VALUES
        };
        assert_eq!(
            expand("$RepresentationID$", values).map(|url| url.len()),
            Ok(MAX_URL_BYTES)
        );
        assert_eq!(
            expand("/$RepresentationID$", values),
            Err(DashParseError::LimitExceeded(DashLimit::UrlBytes))
        );
    }
}
