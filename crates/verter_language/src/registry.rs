//! The pure static classification registry.

use std::sync::OnceLock;

use crate::ids::{FrameworkAdapterId, LanguageId, ProjectCapabilityId};
use crate::language::{FileLanguage, ScriptSourceType};

/// The Svelte rune-module language id (the [`FileLanguage::adapter_script_language`]
/// id for a `.svelte.ts` / `.svelte.js` standalone rune module).
pub const SVELTE_RUNE_MODULE_LANGUAGE_ID: &str = "svelte_rune_module";

/// A project-gated candidate classification.
///
/// The row's extension names a language only in projects with the
/// gating capability derived ON (e.g. `.html` is a framework template
/// only in projects with the owning framework's capability). Pure
/// static classification cannot read project state, so it surfaces the
/// candidate as [`StaticClassification::Gated`]; the host-level
/// classifier resolves it against the project capability snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatedCandidate {
    /// Capability bit that must be derived ON for the candidate to apply.
    pub capability: ProjectCapabilityId,
    /// Classification when the capability is ON.
    pub candidate: FileLanguage,
    /// Classification when the capability is OFF (and the pure static
    /// resolution for consumers below the host seam).
    pub fallback: FileLanguage,
}

/// How a registry row classifies its extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowClassification {
    /// The extension always classifies as this language.
    Static(FileLanguage),
    /// The extension is a project-gated candidate.
    Gated(GatedCandidate),
}

/// Why an extra carrier extension cannot join a registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CarrierExtensionError {
    /// The extension is empty or starts with a dot.
    Malformed(String),
    /// A row already classifies the extension.
    AlreadyRegistered(String),
    /// The language the extension names is not a framework carrier.
    NotACarrier(String),
}

impl std::fmt::Display for CarrierExtensionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(extension) => write!(
                f,
                "carrier extension '{extension}' must be a non-empty extension without its dot"
            ),
            Self::AlreadyRegistered(extension) => {
                write!(f, "the extension '{extension}' already has a language")
            }
            Self::NotACarrier(extension) => write!(
                f,
                "the extension '{extension}' must name a framework carrier language"
            ),
        }
    }
}

impl std::error::Error for CarrierExtensionError {}

/// One extension row in the registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageRow {
    /// Extension WITHOUT the leading dot. Multi-segment extensions
    /// (`"d.ts"`) are supported and match before their shorter
    /// suffixes (`"ts"`).
    pub extension: String,
    /// The row's classification.
    pub classification: RowClassification,
}

impl LanguageRow {
    /// A static extension row.
    pub fn fixed(extension: &str, language: FileLanguage) -> Self {
        Self {
            extension: extension.to_string(),
            classification: RowClassification::Static(language),
        }
    }

    /// A project-gated candidate row.
    pub fn gated(extension: &str, candidate: GatedCandidate) -> Self {
        Self {
            extension: extension.to_string(),
            classification: RowClassification::Gated(candidate),
        }
    }

    /// A framework CARRIER row.
    ///
    /// # Panics
    ///
    /// Panics when `language` is not a framework carrier — carrier rows
    /// are static built-in registration data, so a non-carrier language
    /// here is a programming error, not an input condition.
    pub(crate) fn carrier(extension: &str, language: FileLanguage) -> Self {
        assert!(
            language.is_framework_carrier() && language.adapter_id().is_some(),
            "LanguageRow::carrier requires a framework CARRIER language"
        );
        Self::fixed(extension, language)
    }
}

/// Result of pure static classification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StaticClassification {
    /// A static extension row matched.
    Resolved(FileLanguage),
    /// A gated-candidate row matched; final resolution is host-gated.
    Gated(GatedCandidate),
    /// No registered row matched. Routing falls through to the
    /// plain-script catch-all ([`FileLanguage::script_ts`]).
    Unknown,
}

impl StaticClassification {
    /// The pure static resolution: resolved rows yield their language,
    /// gated candidates yield their ungated FALLBACK (consumers below
    /// the host seam never see project-gated candidates), unknown
    /// extensions fall through to the plain-script catch-all.
    pub fn static_resolution(self) -> FileLanguage {
        match self {
            Self::Resolved(language) => language,
            Self::Gated(candidate) => candidate.fallback,
            Self::Unknown => FileLanguage::script_ts(),
        }
    }
}

/// The extension table mapping file paths to [`FileLanguage`] rows.
///
/// PURE by construction: rows are static data; classification reads
/// only the path. Project-gated rows resolve at the host level.
#[derive(Debug, Clone)]
pub struct LanguageRegistry {
    /// Rows with precomputed `.ext` suffixes, ordered longest-suffix
    /// first so `"d.ts"` wins over `"ts"`.
    rows: Vec<(String, LanguageRow)>,
}

impl LanguageRegistry {
    /// Build a registry from rows. Row order is irrelevant; matching is
    /// longest-suffix-first.
    pub fn new(rows: Vec<LanguageRow>) -> Self {
        let mut rows: Vec<(String, LanguageRow)> = rows
            .into_iter()
            .map(|row| (format!(".{}", row.extension), row))
            .collect();
        rows.sort_by(|(a, _), (b, _)| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        Self { rows }
    }

    /// The built-in rows: the TS/JS script family plus the `.vue` and
    /// `.svelte` framework carriers.
    pub fn built_in() -> Self {
        let vue_row = LanguageRow::carrier("vue", FileLanguage::vue());
        let svelte_row = LanguageRow::carrier("svelte", FileLanguage::svelte());
        // Svelte 5 standalone rune modules. These are NOT carriers — they are
        // adapter-module SCRIPTS (`FileLanguage::adapter_module`), matched
        // BEFORE the plain `.ts` / `.js` rows by the longest-suffix-first sort
        // (`.svelte.ts` (8) beats `.ts` (3)), so a `.svelte.ts` path resolves
        // to the rune-module row rather than falling through to a plain script.
        let svelte_rune_lang = || LanguageId::new(SVELTE_RUNE_MODULE_LANGUAGE_ID);
        Self::new(vec![
            vue_row,
            svelte_row,
            LanguageRow::fixed(
                "svelte.ts",
                FileLanguage::adapter_module(
                    ScriptSourceType::Ts,
                    FrameworkAdapterId::svelte(),
                    svelte_rune_lang(),
                ),
            ),
            LanguageRow::fixed(
                "svelte.js",
                FileLanguage::adapter_module(
                    ScriptSourceType::js(),
                    FrameworkAdapterId::svelte(),
                    svelte_rune_lang(),
                ),
            ),
            LanguageRow::fixed("d.ts", FileLanguage::script(ScriptSourceType::Dts)),
            LanguageRow::fixed("d.mts", FileLanguage::script(ScriptSourceType::Dts)),
            LanguageRow::fixed("d.cts", FileLanguage::script(ScriptSourceType::Dts)),
            LanguageRow::fixed("ts", FileLanguage::script(ScriptSourceType::Ts)),
            LanguageRow::fixed("mts", FileLanguage::script(ScriptSourceType::Ts)),
            LanguageRow::fixed("cts", FileLanguage::script(ScriptSourceType::Ts)),
            LanguageRow::fixed("tsx", FileLanguage::script(ScriptSourceType::Tsx)),
            LanguageRow::fixed("js", FileLanguage::script(ScriptSourceType::js())),
            LanguageRow::fixed("mjs", FileLanguage::script(ScriptSourceType::mjs())),
            LanguageRow::fixed("cjs", FileLanguage::script(ScriptSourceType::cjs())),
            LanguageRow::fixed("jsx", FileLanguage::script(ScriptSourceType::jsx())),
        ])
    }

    /// This registry with one extra carrier row per `(extension, language)`
    /// pair: the extensions a host classifies as framework carriers beyond
    /// the built-in ones, such as `md` read as a Vue carrier. Extensions are
    /// given without the leading dot.
    ///
    /// # Errors
    ///
    /// [`CarrierExtensionError`] for an empty extension, an extension a row
    /// already owns, or a language that is not a framework carrier.
    pub fn with_carrier_extensions<'a>(
        &self,
        extensions: impl IntoIterator<Item = (&'a str, FileLanguage)>,
    ) -> Result<Self, CarrierExtensionError> {
        let mut rows: Vec<LanguageRow> = self.rows.iter().map(|(_, row)| row.clone()).collect();
        for (extension, language) in extensions {
            if extension.is_empty() || extension.starts_with('.') {
                return Err(CarrierExtensionError::Malformed(extension.to_string()));
            }
            if rows.iter().any(|row| row.extension == extension) {
                return Err(CarrierExtensionError::AlreadyRegistered(
                    extension.to_string(),
                ));
            }
            if !language.is_framework_carrier() {
                return Err(CarrierExtensionError::NotACarrier(extension.to_string()));
            }
            rows.push(LanguageRow::carrier(extension, language));
        }
        Ok(Self::new(rows))
    }

    /// The process-wide built-in registry.
    pub fn global() -> &'static LanguageRegistry {
        static GLOBAL: OnceLock<LanguageRegistry> = OnceLock::new();
        GLOBAL.get_or_init(LanguageRegistry::built_in)
    }

    /// Pure static classification of a path against the extension
    /// table. The ONE static classification entry point: consumers
    /// below the host seam call this directly (or through
    /// [`StaticClassification::static_resolution`]); the host-level
    /// classifier composes it with the project capability snapshot.
    pub fn classify_static(&self, path: &str) -> StaticClassification {
        for (suffix, row) in &self.rows {
            if path.ends_with(suffix.as_str()) {
                return match &row.classification {
                    RowClassification::Static(language) => {
                        StaticClassification::Resolved(language.clone())
                    }
                    RowClassification::Gated(candidate) => {
                        StaticClassification::Gated(candidate.clone())
                    }
                };
            }
        }
        StaticClassification::Unknown
    }

    /// Extensions (without the leading dot) whose static row is a
    /// framework CARRIER language, in longest-suffix-first row order.
    /// Watcher globs and carrier-file scans build from this list.
    pub fn carrier_extensions(&self) -> Vec<&str> {
        self.rows
            .iter()
            .filter_map(|(_, row)| match &row.classification {
                RowClassification::Static(language) if language.is_framework_carrier() => {
                    Some(row.extension.as_str())
                }
                _ => None,
            })
            .collect()
    }

    /// The `(extension, FileLanguage)` pair of every framework-CARRIER static
    /// row, in the same order as [`Self::carrier_extensions`].
    pub fn carrier_rows(&self) -> Vec<(&str, FileLanguage)> {
        self.rows
            .iter()
            .filter_map(|(_, row)| match &row.classification {
                RowClassification::Static(language) if language.is_framework_carrier() => {
                    Some((row.extension.as_str(), language.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// The ending (`".vue"`) of the files of the carrier `language`, or
    /// `None` when no static row has it. The longest one, if it has several.
    pub fn carrier_suffix(&self, language: &FileLanguage) -> Option<&str> {
        self.rows
            .iter()
            .find_map(|(suffix, row)| match &row.classification {
                RowClassification::Static(own) if own.is_framework_carrier() && own == language => {
                    Some(suffix.as_str())
                }
                _ => None,
            })
    }

    /// Resolve an EDITOR `language_id` (the client's `TextDocumentItem`
    /// `languageId` — `"vue"`, `"svelte"`, …) to its framework CARRIER
    /// [`FileLanguage`] row, or `None` when no registered carrier owns that
    /// editor id.
    ///
    /// This is the carrier-GENERIC editor-ingress classifier: an in-memory
    /// carrier document may not carry a `.vue` / `.svelte` path, so the
    /// editor's `languageId` is authoritative for the carrier row. It scans
    /// the registered carrier rows by their `carrier_language_id` rather than
    /// hardcoding any single framework's editor id — a new carrier adapter
    /// participates the moment its row is registered, with no per-framework
    /// `language_id == "vue"` branch at the ingress.
    pub fn carrier_for_editor_language_id(&self, language_id: &str) -> Option<FileLanguage> {
        self.rows
            .iter()
            .find_map(|(_, row)| match &row.classification {
                RowClassification::Static(language) => language
                    .carrier_language_id()
                    .filter(|carrier_id| carrier_id.as_str() == language_id)
                    .map(|_| language.clone()),
                RowClassification::Gated(_) => None,
            })
    }

    /// The ADAPTER-MODULE extensions (without the leading dot) the given
    /// adapter owns, in longest-suffix-first row order. An adapter module is a
    /// standalone non-component script (a Svelte `.svelte.ts` / `.svelte.js`
    /// rune module), distinct from the adapter's CARRIER extension. The client
    /// framework manifest builds its adapter-module extension list from this so
    /// the watcher globs and ts-plugin classification cover rune modules.
    pub fn adapter_module_extensions(&self, adapter_id: &FrameworkAdapterId) -> Vec<&str> {
        self.rows
            .iter()
            .filter_map(|(_, row)| match &row.classification {
                RowClassification::Static(language) => language
                    .adapter_script_language()
                    .filter(|(owner, _)| *owner == adapter_id)
                    .map(|_| row.extension.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Every ADAPTER-MODULE extension (without the leading dot) across ALL
    /// adapters, in longest-suffix-first row order (e.g. `["svelte.ts",
    /// "svelte.js"]`). An adapter module is a standalone non-component script
    /// (a Svelte `.svelte.ts` / `.svelte.js` rune module), distinct from any
    /// adapter's CARRIER extension. The watcher's adapter-module glob builds
    /// from this so rune-module coverage is descriptor-derived, not hand-listed.
    pub fn all_adapter_module_extensions(&self) -> Vec<&str> {
        self.rows
            .iter()
            .filter_map(|(_, row)| match &row.classification {
                RowClassification::Static(language) => language
                    .adapter_script_language()
                    .map(|_| row.extension.as_str()),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::FrameworkAdapterId;

    #[test]
    fn classify_table_matches_built_in_rows() {
        let registry = LanguageRegistry::built_in();
        let resolved = |path: &str| match registry.classify_static(path) {
            StaticClassification::Resolved(language) => language,
            other => panic!("expected a resolved row for {path}, got {other:?}"),
        };

        assert_eq!(resolved("/src/App.vue"), FileLanguage::vue());
        assert_eq!(resolved("/src/Box.svelte"), FileLanguage::svelte());
        assert_eq!(
            resolved("/src/a.ts"),
            FileLanguage::script(ScriptSourceType::Ts)
        );
        assert_eq!(
            resolved("/src/a.mts"),
            FileLanguage::script(ScriptSourceType::Ts)
        );
        assert_eq!(
            resolved("/src/a.cts"),
            FileLanguage::script(ScriptSourceType::Ts)
        );
        assert_eq!(
            resolved("/src/a.tsx"),
            FileLanguage::script(ScriptSourceType::Tsx)
        );
        assert_eq!(
            resolved("/src/a.js"),
            FileLanguage::script(ScriptSourceType::js())
        );
        assert_eq!(
            resolved("/src/a.mjs"),
            FileLanguage::script(ScriptSourceType::mjs())
        );
        assert_eq!(
            resolved("/src/a.cjs"),
            FileLanguage::script(ScriptSourceType::cjs())
        );
        assert_eq!(
            resolved("/src/a.jsx"),
            FileLanguage::script(ScriptSourceType::jsx())
        );
        assert_eq!(
            resolved("/src/a.d.ts"),
            FileLanguage::script(ScriptSourceType::Dts)
        );
        assert_eq!(
            resolved("/src/a.d.mts"),
            FileLanguage::script(ScriptSourceType::Dts)
        );
        assert_eq!(
            resolved("/src/a.d.cts"),
            FileLanguage::script(ScriptSourceType::Dts)
        );
    }

    #[test]
    fn carrier_for_editor_language_id_maps_every_registered_carrier() {
        let registry = LanguageRegistry::built_in();
        // The editor `languageId` of EACH registered carrier maps to that
        // carrier's framework row — carrier-generic, not a Vue-only branch.
        assert_eq!(
            registry.carrier_for_editor_language_id("vue"),
            Some(FileLanguage::vue())
        );
        assert_eq!(
            registry.carrier_for_editor_language_id("svelte"),
            Some(FileLanguage::svelte())
        );
        // A non-carrier editor id (plain script / unknown) maps to nothing —
        // the caller falls back to path classification.
        assert_eq!(registry.carrier_for_editor_language_id("typescript"), None);
        assert_eq!(registry.carrier_for_editor_language_id("javascript"), None);
        assert_eq!(registry.carrier_for_editor_language_id(""), None);
        // The Svelte rune-MODULE language id is NOT a carrier (it is an
        // adapter-module script), so it must NOT resolve to a carrier row.
        assert_eq!(
            registry.carrier_for_editor_language_id(SVELTE_RUNE_MODULE_LANGUAGE_ID),
            None
        );
    }

    #[test]
    fn svelte_is_a_known_carrier_row_not_an_unknown_extension() {
        // `.svelte` classifies through a registry row, and the carrier
        // implementation registers behind it. Classification is
        // KNOWN, never unknown-extension fallthrough.
        let registry = LanguageRegistry::built_in();
        match registry.classify_static("/src/Box.svelte") {
            StaticClassification::Resolved(FileLanguage::Framework {
                adapter_id,
                language_id,
            }) => {
                assert_eq!(adapter_id, FrameworkAdapterId::svelte());
                assert_eq!(language_id.as_str(), "svelte");
            }
            other => panic!("expected the svelte framework row, got {other:?}"),
        }
    }

    #[test]
    fn svelte_rune_modules_classify_as_non_component_adapter_modules() {
        // `.svelte.ts` / `.svelte.js` are first-class NON-COMPONENT rune-module
        // carriers — adapter-module SCRIPTS, matched BEFORE the plain `.ts` /
        // `.js` rows. They are NOT plain scripts and NOT component carriers.
        let registry = LanguageRegistry::built_in();
        let svelte = FrameworkAdapterId::svelte();
        let rune_lang = LanguageId::new(SVELTE_RUNE_MODULE_LANGUAGE_ID);

        // `.svelte.ts` → adapter-module Script(Ts) owned by the svelte adapter.
        let ts = registry
            .classify_static("/src/store.svelte.ts")
            .static_resolution();
        assert_eq!(
            ts,
            FileLanguage::adapter_module(ScriptSourceType::Ts, svelte.clone(), rune_lang.clone()),
            "`.svelte.ts` resolves to the svelte rune-module row"
        );
        // It is NOT plain, and NOT a carrier.
        assert_ne!(
            ts,
            FileLanguage::script(ScriptSourceType::Ts),
            "a `.svelte.ts` rune module is NOT a plain script"
        );
        assert!(
            !ts.is_framework_carrier(),
            "a `.svelte.ts` rune module is NOT a framework carrier"
        );
        assert_eq!(
            ts.carrier_language_id(),
            None,
            "a rune module has no carrier language id (it never dispatches through carrier parse)"
        );
        assert_eq!(
            ts.adapter_id(),
            None,
            "adapter_id() must NOT answer for a rune module (that routes through carrier dispatch)"
        );
        assert_eq!(
            ts.adapter_script_language(),
            Some((&svelte, &rune_lang)),
            "the owning adapter is exposed ONLY via adapter_script_language()"
        );

        // `.svelte.js` → adapter-module Script(Js) owned by the svelte adapter.
        let js = registry
            .classify_static("/src/store.svelte.js")
            .static_resolution();
        assert_eq!(
            js,
            FileLanguage::adapter_module(ScriptSourceType::js(), svelte.clone(), rune_lang.clone()),
            "`.svelte.js` resolves to the svelte rune-module row (Js dialect)"
        );
        assert!(!js.is_framework_carrier());
        assert_eq!(js.adapter_script_language(), Some((&svelte, &rune_lang)));

        // NEGATIVE: a plain `.ts` / `.js` stays a PLAIN script (no rune flavor).
        assert_eq!(
            registry.classify_static("/src/util.ts").static_resolution(),
            FileLanguage::script(ScriptSourceType::Ts),
            "a plain `.ts` stays a plain script"
        );
        assert_eq!(
            registry
                .classify_static("/src/util.ts")
                .static_resolution()
                .adapter_script_language(),
            None,
            "a plain `.ts` is NOT an adapter module"
        );
        assert_eq!(
            registry.classify_static("/src/util.js").static_resolution(),
            FileLanguage::script(ScriptSourceType::js()),
        );

        // NEGATIVE: the bare `.svelte` component still classifies as the
        // component CARRIER (proves the discrimination is real).
        let component = registry
            .classify_static("/src/Box.svelte")
            .static_resolution();
        assert!(
            component.is_framework_carrier(),
            "a bare `.svelte` component IS a component carrier"
        );
        assert!(component.is_svelte());
        assert_eq!(
            component.adapter_script_language(),
            None,
            "a component carrier is not an adapter module"
        );
    }

    #[test]
    fn carrier_extensions_never_include_svelte_ts_or_svelte_js() {
        // The rune-module rows are NOT carriers, so they must NEVER appear in
        // the carrier-extension set (the watcher-glob / path_is_carrier source).
        let registry = LanguageRegistry::built_in();
        let extensions = registry.carrier_extensions();
        assert!(
            !extensions.contains(&"svelte.ts"),
            "carrier_extensions must NOT include svelte.ts, got {extensions:?}"
        );
        assert!(
            !extensions.contains(&"svelte.js"),
            "carrier_extensions must NOT include svelte.js, got {extensions:?}"
        );
    }

    #[test]
    fn unknown_extension_falls_through_to_plain_script_routing() {
        let registry = LanguageRegistry::built_in();
        assert_eq!(
            registry.classify_static("/src/style.css"),
            StaticClassification::Unknown
        );
        assert_eq!(
            registry.classify_static("/src/README"),
            StaticClassification::Unknown
        );
        assert_eq!(
            registry
                .classify_static("/src/style.css")
                .static_resolution(),
            FileLanguage::script_ts()
        );
    }

    #[test]
    fn carrier_extensions_lists_vue_and_svelte() {
        let registry = LanguageRegistry::built_in();
        let mut extensions = registry.carrier_extensions();
        extensions.sort_unstable();
        assert_eq!(extensions, vec!["svelte", "vue"]);
    }

    #[test]
    fn adapter_module_extensions_scoped_to_owning_adapter() {
        let registry = LanguageRegistry::built_in();
        // The Svelte adapter owns the two rune-module rows; row order is
        // longest-suffix-first deterministic.
        let svelte = registry.adapter_module_extensions(&FrameworkAdapterId::svelte());
        assert_eq!(svelte, vec!["svelte.js", "svelte.ts"]);
        // Vue has NO adapter-module rows — it is a carrier-only adapter.
        assert!(
            registry
                .adapter_module_extensions(&FrameworkAdapterId::vue())
                .is_empty(),
            "Vue owns no adapter-module rows"
        );
        // The carrier extension is NEVER in the adapter-module set.
        assert!(!svelte.contains(&"svelte"));
    }

    #[test]
    fn a_carrier_suffix_names_files_of_that_carrier_only() {
        let registry = LanguageRegistry::built_in();
        assert_eq!(registry.carrier_suffix(&FileLanguage::vue()), Some(".vue"));
        // Not the longer `.svelte.ts`, which is a module and no component.
        let svelte = registry.carrier_suffix(&FileLanguage::svelte());
        assert_eq!(svelte, Some(".svelte"));
        assert_eq!(registry.carrier_suffix(&FileLanguage::script_ts()), None);
    }

    #[test]
    fn multi_segment_extensions_win_over_suffixes() {
        // `.d.ts` must not classify as a plain `.ts` script.
        let registry = LanguageRegistry::built_in();
        assert_eq!(
            registry.classify_static("/types.d.ts").static_resolution(),
            FileLanguage::script(ScriptSourceType::Dts)
        );
    }

    #[test]
    fn gated_rows_surface_candidates_and_resolve_to_fallback_statically() {
        let candidate = GatedCandidate {
            capability: ProjectCapabilityId::new("fixture-capability"),
            candidate: FileLanguage::FrameworkTemplate {
                adapter_id: FrameworkAdapterId::new("fixture-framework"),
                owner_hint: None,
            },
            fallback: FileLanguage::script_ts(),
        };
        let registry = LanguageRegistry::new(vec![
            LanguageRow::fixed("vue", FileLanguage::vue()),
            LanguageRow::gated("html", candidate.clone()),
        ]);

        match registry.classify_static("/src/page.html") {
            StaticClassification::Gated(found) => assert_eq!(found, candidate),
            other => panic!("expected the gated candidate, got {other:?}"),
        }
        // Pure consumers (below the host seam) resolve gated rows to the
        // ungated fallback — never to the candidate.
        assert_eq!(
            registry
                .classify_static("/src/page.html")
                .static_resolution(),
            FileLanguage::script_ts()
        );
        // A gated row is NOT a carrier row.
        assert_eq!(registry.carrier_extensions(), vec!["vue"]);
    }
}
