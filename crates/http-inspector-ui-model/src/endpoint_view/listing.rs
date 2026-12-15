//! A lightweight projection of the map's endpoint rows. No exchange values enter this index.

use super::EndpointRow;
use http_inspector_app::analysis::url_map::SortDirection;
use std::cmp::Ordering;

/// Column used to compare endpoints.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq, Hash)]
pub enum EndpointOrder {
    Method,
    Path,
    #[default]
    Requests,
    Errors,
    ErrorRate,
    Average,
}

/// Filter state is independent of tree expansion, and applies to the whole endpoint list.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EndpointFilter {
    pub query: String,
    pub errors_only: bool,
    pub order: EndpointOrder,
    pub direction: SortDirection,
}

impl Default for EndpointFilter {
    fn default() -> Self {
        Self {
            query: String::new(),
            errors_only: false,
            order: EndpointOrder::Requests,
            direction: SortDirection::Desc,
        }
    }
}

impl EndpointFilter {
    /// Put the largest numbers or the first names at the top on the first click.
    pub fn sort_by(&mut self, order: EndpointOrder) {
        self.direction = if self.order == order {
            self.direction.toggled()
        } else if matches!(order, EndpointOrder::Method | EndpointOrder::Path) {
            SortDirection::Asc
        } else {
            SortDirection::Desc
        };
        self.order = order;
    }

    /// Return source indices in display order. The row data stays in the cache.
    #[must_use]
    pub fn indices(&self, rows: &[EndpointRow]) -> Vec<usize> {
        let query = self.query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        let mut indices: Vec<_> = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| !self.errors_only || row.errors > 0)
            .filter(|(_, row)| {
                if terms.is_empty() {
                    return true;
                }
                let url = row.key.display_url().to_lowercase();
                let method = row.method.to_ascii_lowercase();
                terms
                    .iter()
                    .all(|term| url.contains(term) || method.contains(term))
            })
            .map(|(index, _)| index)
            .collect();
        indices.sort_by(|&a, &b| match (rows.get(a), rows.get(b)) {
            (Some(a), Some(b)) => self.compare(a, b),
            _ => Ordering::Equal,
        });
        indices
    }

    fn compare(&self, a: &EndpointRow, b: &EndpointRow) -> Ordering {
        let primary = match self.order {
            EndpointOrder::Method => a.method.cmp(&b.method),
            EndpointOrder::Path => a
                .key
                .path
                .cmp(&b.key.path)
                .then_with(|| a.key.origin.cmp(&b.key.origin)),
            EndpointOrder::Requests => a.requests.cmp(&b.requests),
            EndpointOrder::Errors => a.errors.cmp(&b.errors),
            EndpointOrder::ErrorRate => {
                return self
                    .direction
                    .compare_error_rates((a.errors, a.requests), (b.errors, b.requests));
            }
            EndpointOrder::Average => return self.direction.compare_optional(a.average, b.average),
        };
        self.direction.apply(primary)
    }
}

/// Keep non-zero error rates and incomplete failures distinct from 0% and 100%.
#[must_use]
pub fn error_rate(errors: u64, requests: u64) -> String {
    if requests == 0 {
        return "—".to_owned();
    }
    let tenths = (u128::from(errors) * 1_000 + u128::from(requests / 2)) / u128::from(requests);
    match tenths {
        0 if errors > 0 => "<0.1%".to_owned(),
        1_000 if errors < requests => ">99.9%".to_owned(),
        value if value.is_multiple_of(10) => format!("{}%", value / 10),
        value => format!("{}.{}%", value / 10, value % 10),
    }
}
