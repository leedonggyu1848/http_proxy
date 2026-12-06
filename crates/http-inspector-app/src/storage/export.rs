//! HAR and URL map exports created from session values.

use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use http_inspector_analysis::url_map::UrlMap;
use http_inspector_exchange::Exchange;
use http_inspector_interop::har;
pub use http_inspector_interop::har::{HarOptions, write as write_har};
use http_inspector_interop::map_export::{
    export_graph_dot, export_graph_mermaid, export_tree_json, export_tree_text,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MapExportFormat {
    TreeText,
    TreeJson,
    GraphMermaid,
    GraphDot,
}

impl MapExportFormat {
    #[must_use]
    pub const fn file_prefix(self) -> &'static str {
        match self {
            Self::TreeText | Self::TreeJson => "http-inspector-url-map",
            Self::GraphMermaid | Self::GraphDot => "http-inspector-url-graph",
        }
    }

    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::TreeText => "txt",
            Self::TreeJson => "json",
            Self::GraphMermaid => "mmd",
            Self::GraphDot => "dot",
        }
    }
}

/// Serializes the URL map with the same format and fallback as the UI export.
#[must_use]
pub fn map_export_text(
    map: &UrlMap,
    fold_ids: bool,
    max_graph_domains: usize,
    format: MapExportFormat,
) -> String {
    match format {
        MapExportFormat::TreeText => export_tree_text(map, fold_ids),
        MapExportFormat::TreeJson => serde_json::to_string_pretty(&export_tree_json(map, fold_ids))
            .unwrap_or_else(|_| "{}".to_owned()),
        MapExportFormat::GraphMermaid => export_graph_mermaid(map, max_graph_domains),
        MapExportFormat::GraphDot => export_graph_dot(map, max_graph_domains),
    }
}

/// Builds a HAR document from a snapshot of the selected records.
#[must_use]
pub fn har_document(records: &[Exchange], options: &HarOptions) -> serde_json::Value {
    har::document(records, options, SystemTime::now())
}

/// Writes the selected records as HAR without changing its content options.
pub fn export_har(
    records: Vec<Exchange>,
    options: &HarOptions,
    path: &Path,
) -> io::Result<PathBuf> {
    let document = har_document(&records, options);
    drop(records);
    write_har(path, &document)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn har_export_writes_a_new_file_without_replacing_it() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("capture.har");
        assert_eq!(export_har(vec![], &HarOptions::default(), &path)?, path);
        let content = std::fs::read_to_string(&path)?;
        assert!(content.contains("\"entries\": []"));
        assert!(export_har(vec![], &HarOptions::default(), &path).is_err());
        assert_eq!(std::fs::read_to_string(&path)?, content);
        Ok(())
    }

    #[test]
    fn map_exports_keep_the_existing_formats() {
        let map = UrlMap::new();
        assert_eq!(
            map_export_text(&map, false, 100, MapExportFormat::TreeText),
            ""
        );
        let json = map_export_text(&map, false, 100, MapExportFormat::TreeJson);
        assert!(json.contains("\"format\": \"http-inspector-url-map\""));
        assert!(json.contains("\"nodes\": []"));
    }
}
