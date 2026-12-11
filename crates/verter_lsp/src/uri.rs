use tower_lsp_server::ls_types::Uri;

// Re-export shared URI helpers from verter_type_runtime.
pub(crate) use verter_type_runtime::uri::{
    file_uri_to_path, path_to_file_uri_string, percent_decode,
};

/// Convert a path to a tower_lsp_server `Uri`.
///
/// This LSP-specific function wraps the shared `path_to_file_uri_string()`
/// and parses into the tower_lsp_server `Uri` type.
pub(crate) fn path_to_file_uri(path: &str) -> Option<Uri> {
    path_to_file_uri_string(path).parse().ok()
}
