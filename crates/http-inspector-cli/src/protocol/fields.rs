//! Typed, validated access to the fields of a request's `args` object.

use std::path::PathBuf;
use std::time::Duration;

use http_inspector_analysis::search::MatchOptions;
use serde_json::{Map, Value};

use super::names::{parse_kind, parse_scope, parse_side, parse_view};
use super::{BodyRequest, FilterSpec, Kind, MAX_WAIT, RecordRef, ReplayRequest, TreePath, invalid};
use crate::error::CliError;

/// Typed access to a request's `args` object.
pub(super) struct Args<'a>(pub(super) &'a Map<String, Value>);

impl Args<'_> {
    fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key).filter(|value| !value.is_null())
    }

    pub(super) fn flag(&self, key: &str) -> Result<bool, CliError> {
        self.get(key).map_or(Ok(false), |value| {
            value
                .as_bool()
                .ok_or_else(|| invalid(&format!("{key} must be true or false")))
        })
    }

    fn optional_u64(&self, key: &str) -> Result<Option<u64>, CliError> {
        self.get(key)
            .map(|value| {
                value
                    .as_u64()
                    .ok_or_else(|| invalid(&format!("{key} must be a non-negative integer")))
            })
            .transpose()
    }

    pub(super) fn optional_u16(&self, key: &str) -> Result<Option<u16>, CliError> {
        self.optional_u64(key)?
            .map(|value| u16::try_from(value).map_err(|_| invalid(&format!("{key} is too large"))))
            .transpose()
    }

    pub(super) fn optional_usize(&self, key: &str) -> Result<Option<usize>, CliError> {
        self.optional_u64(key)?
            .map(|value| {
                usize::try_from(value).map_err(|_| invalid(&format!("{key} is too large")))
            })
            .transpose()
    }

    pub(super) fn optional_id(&self, key: &str) -> Result<Option<RecordRef>, CliError> {
        Ok(self.optional_u64(key)?.map(RecordRef::new))
    }

    pub(super) fn id(&self, key: &str) -> Result<RecordRef, CliError> {
        self.optional_id(key)?
            .ok_or_else(|| invalid(&format!("{key} is required")))
    }

    pub(super) fn optional_str(&self, key: &str) -> Result<Option<&str>, CliError> {
        self.get(key)
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| invalid(&format!("{key} must be a string")))
            })
            .transpose()
    }

    pub(super) fn absolute_path(&self, key: &str) -> Result<PathBuf, CliError> {
        let path = PathBuf::from(
            self.optional_str(key)?
                .ok_or_else(|| invalid(&format!("{key} is required")))?,
        );
        if path.is_absolute() {
            Ok(path)
        } else {
            Err(invalid(&format!("{key} must be an absolute path")))
        }
    }

    pub(super) fn optional_absolute_path(&self, key: &str) -> Result<Option<PathBuf>, CliError> {
        if self.get(key).is_none() {
            return Ok(None);
        }
        self.absolute_path(key).map(Some)
    }

    pub(super) fn strings(&self, key: &str) -> Result<Vec<String>, CliError> {
        self.get(key).map_or(Ok(Vec::new()), |value| {
            value
                .as_array()
                .and_then(|items| {
                    items
                        .iter()
                        .map(|item| item.as_str().map(str::to_owned))
                        .collect::<Option<Vec<_>>>()
                })
                .ok_or_else(|| invalid(&format!("{key} must be a list of strings")))
        })
    }

    fn header_pairs(&self, key: &str) -> Result<Vec<(String, String)>, CliError> {
        let pair = |item: &Value| match item.as_array()?.as_slice() {
            [name, value] => Some((name.as_str()?.to_owned(), value.as_str()?.to_owned())),
            _ => None,
        };
        self.get(key).map_or(Ok(Vec::new()), |value| {
            value
                .as_array()
                .and_then(|items| items.iter().map(pair).collect::<Option<Vec<_>>>())
                .ok_or_else(|| invalid(&format!("{key} must be a list of [name, value] pairs")))
        })
    }

    pub(super) fn replay(&self) -> Result<ReplayRequest, CliError> {
        Ok(ReplayRequest {
            id: self.id("id")?,
            method: self.optional_str("method")?.map(str::to_owned),
            url: self.optional_str("url")?.map(str::to_owned),
            headers: self.header_pairs("headers")?,
            remove_headers: self.strings("remove_headers")?,
            body_file: self.optional_absolute_path("body_file")?,
            yes: self.flag("yes")?,
            dry_run: self.flag("dry_run")?,
            timeout: self.timeout()?,
        })
    }

    pub(super) fn timeout(&self) -> Result<Duration, CliError> {
        let millis = self
            .optional_u64("timeout_ms")?
            .ok_or_else(|| invalid("timeout_ms is required"))?;
        let timeout = Duration::from_millis(millis);
        if timeout > MAX_WAIT {
            return Err(invalid("the timeout must be at most one hour"));
        }
        Ok(timeout)
    }

    pub(super) fn filter(&self) -> Result<FilterSpec, CliError> {
        let empty = Map::new();
        let filter = Args(
            self.get("filter")
                .and_then(Value::as_object)
                .unwrap_or(&empty),
        );
        Ok(FilterSpec {
            text: filter.optional_str("text")?.unwrap_or_default().to_owned(),
            scope: parse_scope(filter.optional_str("scope")?.unwrap_or("all"))?,
            options: MatchOptions {
                case_sensitive: filter.flag("case_sensitive")?,
                regex: filter.flag("regex")?,
            },
            kind: Kind(parse_kind(filter.optional_str("kind")?.unwrap_or("all"))?),
        })
    }

    pub(super) fn body(&self) -> Result<BodyRequest, CliError> {
        let path = match (self.optional_str("json_path")?, self.optional_str("xpath")?) {
            (Some(_), Some(_)) => return Err(invalid("use either json_path or xpath")),
            (Some(path), None) => Some(TreePath::Json(path.to_owned())),
            (None, Some(path)) => Some(TreePath::Xml(path.to_owned())),
            (None, None) => None,
        };
        Ok(BodyRequest {
            id: self.id("id")?,
            side: parse_side(self.optional_str("side")?.unwrap_or("response"))?,
            view: self.optional_str("view")?.map(parse_view).transpose()?,
            max_bytes: self.optional_usize("max_bytes")?,
            path,
        })
    }
}
