//! Tsconfig discovery and parsing for project configuration.
//!
//! All filesystem access goes through `&dyn WorkspaceRead` — these
//! helpers are read-only consumers.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::traits::WorkspaceRead;
use crate::ProjectMembership;
use verter_session_query::resolution::{
    join_paths, normalize_canonical_id, parent_dir, IdeProjectCompilerOptions,
    RawSemanticCompilerOptions,
};

/// Maximum depth for tsconfig `extends` chain resolution.
const MAX_TSCONFIG_EXTENDS_DEPTH: u8 = 8;

// ═══════════════════════════════════════════════════════════════════════════
// Types
// ═══════════════════════════════════════════════════════════════════════════

#[derive(Debug, Clone)]
pub struct TsConfigEntry {
    pub path: String,
    pub root: String,
}

#[derive(Debug, Clone)]
pub struct ParsedTsConfig {
    pub compiler_options: IdeProjectCompilerOptions,
    pub membership: ProjectMembership,
    pub references: Vec<String>,
}

// ═══════════════════════════════════════════════════════════════════════════
// JSON Comment Stripping
// ═══════════════════════════════════════════════════════════════════════════

pub fn strip_json_comments(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            result.push_str(&input[start..i]);
        } else if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            if i + 1 < len {
                i += 2;
            }
        } else {
            let start = i;
            i += 1;
            while i < len
                && bytes[i] != b'"'
                && !(i + 1 < len
                    && bytes[i] == b'/'
                    && (bytes[i + 1] == b'/' || bytes[i + 1] == b'*'))
            {
                i += 1;
            }
            result.push_str(&input[start..i]);
        }
    }

    strip_trailing_commas(&result)
}

fn strip_trailing_commas(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            result.push_str(&input[start..i]);
        } else if bytes[i] == b',' {
            let mut j = i + 1;
            while j < len
                && (bytes[j] == b' ' || bytes[j] == b'\n' || bytes[j] == b'\r' || bytes[j] == b'\t')
            {
                j += 1;
            }
            if j < len && (bytes[j] == b'}' || bytes[j] == b']') {
                i += 1;
            } else {
                result.push(bytes[i] as char);
                i += 1;
            }
        } else {
            result.push(bytes[i] as char);
            i += 1;
        }
    }

    result
}

// ═══════════════════════════════════════════════════════════════════════════
// Tsconfig Discovery — disk-walking, prunes node_modules / dot-dirs at descent
// ═══════════════════════════════════════════════════════════════════════════

/// Discover all `tsconfig.json` (and `tsconfig.*.json`) files under a
/// workspace root, plus the JavaScript project config `jsconfig.json` — the
/// configured-project authority for JS-only trees that tsserver/tsgo honor
/// natively. A `jsconfig.json` sitting next to a `tsconfig.json` in the same
/// directory is suppressed (TypeScript precedence: the tsconfig owns the
/// directory).
///
/// This is the one function in `verter_workspace::config` that still
/// touches disk directly; all sibling helpers take a
/// [`WorkspaceAccess`] and read through it.
///
/// Uses [`walkdir::WalkDir`] with [`follow_links(false)`][walkdir-follow]
/// and a `filter_entry` that prunes descent into:
///
///   * `node_modules` — package-manager output, never authored project
///     code. PNPM-managed `node_modules` is a symlink farm where each
///     `.pnpm/<pkg>/node_modules/<pkg>` directory contains nested
///     `node_modules` symlinks pointing back into `.pnpm/`. Recursive
///     globbing into that graph fans out exponentially and never
///     terminates in practice — it was the dominant source of
///     `ProjectGraph::from_workspace_roots` hangs against real Vue/Nuxt
///     projects.
///   * Directories whose name starts with `.` — `.git`, `.nuxt`,
///     `.pnpm`, `.output`, etc. They are never user source. Tsconfigs
///     inside them (e.g. `.nuxt/tsconfig.json`) are still reachable
///     through `extends` resolution in [`resolve_tsconfig_extends`],
///     which uses [`WorkspaceAccess::read_file`] directly.
///
/// [walkdir-follow]: https://docs.rs/walkdir/latest/walkdir/struct.WalkDir.html#method.follow_links
pub fn discover_tsconfigs(root: &Path) -> Vec<TsConfigEntry> {
    let mut entries = Vec::new();
    let mut seen = rustc_hash::FxHashSet::<String>::default();

    let walker = walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            // Always include the root itself.
            if entry.depth() == 0 {
                return true;
            }
            // The filter fires on every entry (file or directory), but
            // it's only load-bearing for directories — pruning a file
            // just hides one entry, while pruning a directory skips
            // its entire subtree.
            if !entry.file_type().is_dir() {
                return true;
            }
            let Some(name) = entry.file_name().to_str() else {
                return true;
            };
            if name == "node_modules" {
                return false;
            }
            if name.starts_with('.') {
                return false;
            }
            true
        });

    for entry in walker {
        let entry = match entry {
            Ok(e) => e,
            Err(err) => {
                tracing::warn!("walkdir: {}", err);
                continue;
            }
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str() else {
            continue;
        };
        let matches = name == "tsconfig.json"
            || (name.starts_with("tsconfig.") && name.ends_with(".json"))
            || name == "jsconfig.json";
        if !matches {
            continue;
        }
        let path = entry.path();
        let path_str = path.to_string_lossy().replace('\\', "/");
        if !seen.insert(path_str.clone()) {
            continue;
        }
        if let Some(dir) = path.parent() {
            entries.push(TsConfigEntry {
                path: path_str,
                root: dir.to_string_lossy().replace('\\', "/"),
            });
        }
    }

    // TypeScript precedence: a `jsconfig.json` sitting next to a
    // `tsconfig.json` is ignored (the tsconfig owns the directory). Discovering
    // both would make every file in that directory multiply-owned (Ambiguous)
    // and fail every carrier feature closed, so the jsconfig is suppressed.
    // Only the exact default `tsconfig.json` name suppresses — a suffixed
    // `tsconfig.<name>.json` and a `jsconfig.json` are distinct configured
    // projects under tsserver/tsgo as well.
    let dirs_with_default_tsconfig: rustc_hash::FxHashSet<String> = entries
        .iter()
        .filter(|e| e.path.rsplit('/').next() == Some("tsconfig.json"))
        .map(|e| e.root.clone())
        .collect();
    entries.retain(|e| {
        e.path.rsplit('/').next() != Some("jsconfig.json")
            || !dirs_with_default_tsconfig.contains(e.root.as_str())
    });

    entries
}

/// Directories the bounded spawn precondition [`has_configured_ts_project_anywhere`]
/// prunes at descent. Because a spawn precondition must err toward SPAWNING — a
/// false refusal reintroduces the "OWNED refuses to spawn" bug, while a
/// spawned-but-unused OWNED process is only a minor cost, and the per-query
/// `BoundProject` gate is the real authority — the set is deliberately NARROW and
/// prunes ONLY names that CANNOT be an authored package a carrier would bind to:
///
///   * `node_modules` — package-manager output (huge, and its dependency tsconfigs are
///     never the workspace's authored projects); its PNPM symlink farm also never
///     terminates in practice.
///   * `.git` — VCS metadata, never contains a tsconfig.
///   * framework-GENERATED dot-dirs (`.next` / `.nuxt` / `.output` / `.svelte-kit` /
///     `.turbo` / `.cache`) — dot-prefixed generated names no user authors a source
///     package as.
///
/// It NEVER prunes an AMBIGUOUS authored-source name: no BARE (non-dot) directory like
/// `build` / `out` / `dist` / `target` / `coverage` (all legitimate package names —
/// e.g. `packages/build/tsconfig.json`), and no non-generated dot config dir like
/// `.storybook` / `.config` (which legitimately carries a `tsconfig.json`). This is NOT
/// the generic build-output-exclusion set used elsewhere — it exists solely to keep the
/// spawn precondition bounded without false-refusing a real authored project.
const PRUNED_SCAN_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    ".next",
    ".nuxt",
    ".output",
    ".svelte-kit",
    ".turbo",
    ".cache",
];

/// Whether AT LEAST ONE configured TypeScript project (`tsconfig.json`,
/// `tsconfig.<suffix>.json`, or the JavaScript project config `jsconfig.json`)
/// exists ANYWHERE under `root`, short-circuiting on the first match.
///
/// This is the bounded owned-tsgo SPAWN PRECONDITION: owned tsgo is project-bound,
/// so it must not start a config-less inferred project — but a mainstream monorepo
/// keeps its configs at `packages/*/tsconfig.json` with NO root `tsconfig.json`, and
/// a root-only gate wrongly rejects it (yielding no external-TS at all). The
/// per-project OWNED binding is resolved per query by the shared
/// [`WorkspaceProjectResolver`](crate::snapshot_builder); this precondition only
/// answers the coarse "is there any configured project to bind against?" question so
/// startup fails closed (no spawn) for a workspace that genuinely has none.
///
/// Bounded like [`discover_tsconfigs`]: it uses [`walkdir::WalkDir`] with
/// [`follow_links(false)`][walkdir-follow] and a `filter_entry` that prunes descent
/// into [`PRUNED_SCAN_DIRS`] — `node_modules` (a package-manager artifact whose
/// symlink farm never terminates in practice), `.git`, and the framework-GENERATED
/// dot-dirs (`.next` / `.nuxt` / `.output` / `.svelte-kit` / `.turbo` / `.cache`) — so
/// a tsconfig that lives ONLY inside a generated / vendored subtree is not counted (it
/// is not an authored configured project). The prune is deliberately NARROW: because a
/// false refusal reintroduces the "OWNED refuses to spawn" bug, it NEVER prunes an
/// ambiguous authored-source name — not a BARE `build` / `out` / `dist` / `target` /
/// `coverage` package dir (e.g. `packages/build/tsconfig.json`), and not an AUTHORED
/// dot config dir like `.storybook`. Short-circuits on the first authored match, so it
/// is cheaper than the full [`discover_tsconfigs`] collection. Cross-platform (`Path`).
///
/// [walkdir-follow]: https://docs.rs/walkdir/latest/walkdir/struct.WalkDir.html#method.follow_links
pub fn has_configured_ts_project_anywhere(root: &Path) -> bool {
    let walker = walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            // Always descend into the root itself.
            if entry.depth() == 0 {
                return true;
            }
            // The filter fires on files and directories; it is only load-bearing for
            // directories (pruning a directory skips its entire subtree).
            if !entry.file_type().is_dir() {
                return true;
            }
            let Some(name) = entry.file_name().to_str() else {
                return true;
            };
            // Prune node_modules + .git + framework-GENERATED dot-dirs only (NOT every
            // dot-dir, and NO bare authored-source name like `build`/`out`/`dist`): a
            // tsconfig ONLY inside one of these is generated / vendored, not an authored
            // configured project. An AUTHORED dir like `packages/build` or `.storybook`
            // is still scanned (the narrowed-prune fix — err toward spawning).
            !PRUNED_SCAN_DIRS.contains(&name)
        });

    for entry in walker.flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str() else {
            continue;
        };
        if name == "tsconfig.json"
            || (name.starts_with("tsconfig.") && name.ends_with(".json"))
            || name == "jsconfig.json"
        {
            // Short-circuit: one authored configured project is enough.
            return true;
        }
    }
    false
}

// ═══════════════════════════════════════════════════════════════════════════
// Tsconfig Parsing — all workspace-backed
// ═══════════════════════════════════════════════════════════════════════════

/// Parse a tsconfig.json. All file reads go through `ws`.
pub fn parse_tsconfig_json(ws: &dyn WorkspaceRead, tsconfig_path: &str) -> Option<ParsedTsConfig> {
    parse_tsconfig_with_reads(ws, tsconfig_path, &mut None)
}

/// Config resolution inputs retained for watching, without conflating missing
/// lexical targets with the realpath identities of existing configs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TsConfigDependencies {
    /// Realpath identities of configs and package manifests read, and resolved
    /// reference targets.
    pub realpaths: BTreeSet<String>,
    /// Normalized reference paths probed but not found. They have no realpath;
    /// creation at one of these paths requires retrying the referencing config.
    pub missing_probes: BTreeSet<String>,
}

/// Parse with the existing extends-aware loaders, also returning the config
/// resolution inputs observed during this load.
/// Dependencies survive a parse failure so a later config edit can retry it.
/// No additional config traversal or reload is performed to collect them.
pub fn parse_tsconfig_json_with_dependencies(
    ws: &dyn WorkspaceRead,
    tsconfig_path: &str,
) -> (Option<ParsedTsConfig>, TsConfigDependencies) {
    let mut dependencies = Some(TsConfigDependencies::default());
    let parsed = parse_tsconfig_with_reads(ws, tsconfig_path, &mut dependencies);
    (parsed, dependencies.unwrap_or_default())
}

fn parse_tsconfig_with_reads(
    ws: &dyn WorkspaceRead,
    tsconfig_path: &str,
    dependencies: &mut Option<TsConfigDependencies>,
) -> Option<ParsedTsConfig> {
    let compiler_options =
        load_compiler_options_inner(ws, tsconfig_path, 0, dependencies)?.effective();
    let membership = load_project_membership_with_reads(ws, tsconfig_path, dependencies);
    let references: Vec<String> =
        load_project_reference_targets_with_reads(ws, tsconfig_path, dependencies)
            .into_iter()
            .filter_map(|target| target.resolved)
            .collect();
    if let Some(dependencies) = dependencies {
        dependencies.realpaths.extend(references.iter().cloned());
    }
    Some(ParsedTsConfig {
        compiler_options,
        membership,
        references,
    })
}

/// Load compiler options from a tsconfig.json, following `extends`.
///
/// The type-semantic options (`strict` family, `exactOptionalPropertyTypes`,
/// `noUncheckedIndexedAccess`, `noLib`, `lib`, `target`) are gathered as
/// DECLARED spellings across the whole chain first (leaf over ancestors,
/// last-wins per key) and canonicalised into the effective
/// [`SemanticCompilerOptions`] exactly once here — so an umbrella `strict`
/// inherited from a base and a member spelled explicitly on the leaf go
/// through one rule set, and two configs with the same effective values are
/// equal however they spelled them.
pub fn load_compiler_options(
    ws: &dyn WorkspaceRead,
    tsconfig_path: &str,
) -> IdeProjectCompilerOptions {
    load_compiler_options_inner(ws, tsconfig_path, 0, &mut None)
        .unwrap_or_default()
        .effective()
}

/// The `extends`-recursion carrier: the resolution-facing options merged so
/// far plus the raw (spelling-level, `Option`-per-key) semantic layer that
/// [`load_compiler_options`] canonicalises after the whole chain is read.
///
/// Declared flags keep array-`extends` overlay last-wins-per-key: a later
/// base that never mentioned `allowJs` must not reset an earlier `true`
/// to the `IdeProjectCompilerOptions` default.
#[derive(Default)]
struct LoadedCompilerOptions {
    options: IdeProjectCompilerOptions,
    semantic: RawSemanticCompilerOptions,
    paths_declared: bool,
    allow_js_declared: bool,
    check_js_declared: bool,
    allow_importing_ts_extensions_declared: bool,
    disable_solution_searching_declared: bool,
    no_emit_declared: bool,
    composite_declared: bool,
}

impl LoadedCompilerOptions {
    fn effective(mut self) -> IdeProjectCompilerOptions {
        self.options.semantic = self.semantic.effective();
        self.options
    }
}

fn overlay_loaded_compiler_options(
    mut earlier: LoadedCompilerOptions,
    later: LoadedCompilerOptions,
) -> LoadedCompilerOptions {
    earlier.semantic.layer(later.semantic);
    if later.no_emit_declared {
        earlier.options.emit.no_emit = later.options.emit.no_emit;
        earlier.no_emit_declared = true;
    }
    if later.composite_declared {
        earlier.options.emit.composite = later.options.emit.composite;
        earlier.composite_declared = true;
    }
    if later.options.emit.out_dir.is_some() {
        earlier.options.emit.out_dir = later.options.emit.out_dir;
    }
    if later.options.base_url.is_some() {
        earlier.options.base_url = later.options.base_url;
    }
    if later.paths_declared {
        earlier.options.paths = later.options.paths;
        earlier.paths_declared = true;
    }
    if later.allow_js_declared {
        earlier.options.allow_js = later.options.allow_js;
        earlier.allow_js_declared = true;
    }
    if later.check_js_declared {
        earlier.options.check_js = later.options.check_js;
        earlier.check_js_declared = true;
    }
    if later.allow_importing_ts_extensions_declared {
        earlier.options.allow_importing_ts_extensions = later.options.allow_importing_ts_extensions;
        earlier.allow_importing_ts_extensions_declared = true;
    }
    if later.disable_solution_searching_declared {
        earlier.options.disable_solution_searching = later.options.disable_solution_searching;
        earlier.disable_solution_searching_declared = true;
    }
    earlier
}

fn load_compiler_options_inner(
    ws: &dyn WorkspaceRead,
    tsconfig_path: &str,
    depth: u8,
    dependencies: &mut Option<TsConfigDependencies>,
) -> Option<LoadedCompilerOptions> {
    if depth > MAX_TSCONFIG_EXTENDS_DEPTH {
        return None;
    }

    let tsconfig_dir = parent_dir(tsconfig_path);
    let content = ws.read_file(tsconfig_path)?;
    record_config_read(ws, tsconfig_path, dependencies);
    let cleaned = strip_json_comments(&content);
    let json: serde_json::Value = serde_json::from_str(&cleaned).ok()?;
    if !json.is_object() {
        return None;
    }

    let inherited = load_inherited_compiler_options(ws, &tsconfig_dir, &json, depth, dependencies);

    let LoadedCompilerOptions {
        options: mut compiler_options,
        semantic: mut raw_semantic,
        mut paths_declared,
        mut allow_js_declared,
        mut check_js_declared,
        mut allow_importing_ts_extensions_declared,
        mut disable_solution_searching_declared,
        mut no_emit_declared,
        mut composite_declared,
    } = inherited;
    let Some(raw_compiler_options) = json.get("compilerOptions") else {
        return Some(LoadedCompilerOptions {
            options: compiler_options,
            semantic: raw_semantic,
            paths_declared,
            allow_js_declared,
            check_js_declared,
            allow_importing_ts_extensions_declared,
            disable_solution_searching_declared,
            no_emit_declared,
            composite_declared,
        });
    };

    // Type-semantic options: this config's DECLARED keys layer over the
    // inherited raw layer; canonicalisation waits for the chain end.
    raw_semantic.layer(read_raw_semantic_options(raw_compiler_options));

    if let Some(no_emit) = raw_compiler_options
        .get("noEmit")
        .and_then(serde_json::Value::as_bool)
    {
        compiler_options.emit.no_emit = no_emit;
        no_emit_declared = true;
    }
    if let Some(composite) = raw_compiler_options
        .get("composite")
        .and_then(serde_json::Value::as_bool)
    {
        compiler_options.emit.composite = composite;
        composite_declared = true;
    }
    if let Some(out_dir) = raw_compiler_options
        .get("outDir")
        .and_then(serde_json::Value::as_str)
    {
        compiler_options.emit.out_dir = Some(resolve_path_value(&tsconfig_dir, out_dir));
    }

    if let Some(base_url) = raw_compiler_options
        .get("baseUrl")
        .and_then(|value| value.as_str())
    {
        compiler_options.base_url = Some(resolve_path_value(&tsconfig_dir, base_url));
    }

    // `allowJs` / `checkJs` decide whether the JS family joins the project's
    // supported-extension set. An explicit `false` overrides an inherited
    // `true` (TS last-wins through the `extends` chain).
    if let Some(allow_js) = raw_compiler_options
        .get("allowJs")
        .and_then(serde_json::Value::as_bool)
    {
        compiler_options.allow_js = allow_js;
        allow_js_declared = true;
    }
    if let Some(check_js) = raw_compiler_options
        .get("checkJs")
        .and_then(serde_json::Value::as_bool)
    {
        compiler_options.check_js = check_js;
        check_js_declared = true;
    }

    if let Some(allow_importing_ts_extensions) = raw_compiler_options
        .get("allowImportingTsExtensions")
        .and_then(serde_json::Value::as_bool)
    {
        compiler_options.allow_importing_ts_extensions = allow_importing_ts_extensions;
        allow_importing_ts_extensions_declared = true;
    }

    // `disableSolutionSearching` stops default-project selection from climbing a
    // solution to its ancestor solution. An explicit `false` overrides an
    // inherited `true` (TS last-wins through the `extends` chain).
    if let Some(disable_solution_searching) = raw_compiler_options
        .get("disableSolutionSearching")
        .and_then(serde_json::Value::as_bool)
    {
        compiler_options.disable_solution_searching = disable_solution_searching;
        disable_solution_searching_declared = true;
    }

    if let Some(paths) = raw_compiler_options
        .get("paths")
        .and_then(|value| value.as_object())
    {
        let base_url = compiler_options
            .base_url
            .clone()
            .unwrap_or(tsconfig_dir.clone());
        compiler_options.paths = paths
            .iter()
            .map(|(pattern, targets)| {
                let targets = targets
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|value| value.as_str())
                    .map(|value| resolve_path_target(&base_url, value))
                    .collect::<Vec<_>>();
                (pattern.clone(), targets)
            })
            .collect();
        paths_declared = true;
    }

    Some(LoadedCompilerOptions {
        options: compiler_options,
        semantic: raw_semantic,
        paths_declared,
        allow_js_declared,
        check_js_declared,
        allow_importing_ts_extensions_declared,
        disable_solution_searching_declared,
        no_emit_declared,
        composite_declared,
    })
}

/// Read the type-semantic keys ONE `compilerOptions` object declares, as
/// raw spellings (`None` per absent key). Booleans are taken only when the
/// JSON value is a boolean, `lib` only when it is an array (its string
/// entries), `target` only when it is a string — a malformed value reads as
/// undeclared, exactly like the other keys this loader consumes.
fn read_raw_semantic_options(
    raw_compiler_options: &serde_json::Value,
) -> RawSemanticCompilerOptions {
    let flag = |key: &str| {
        raw_compiler_options
            .get(key)
            .and_then(serde_json::Value::as_bool)
    };
    RawSemanticCompilerOptions {
        strict: flag("strict"),
        strict_null_checks: flag("strictNullChecks"),
        strict_function_types: flag("strictFunctionTypes"),
        strict_bind_call_apply: flag("strictBindCallApply"),
        strict_property_initialization: flag("strictPropertyInitialization"),
        no_implicit_any: flag("noImplicitAny"),
        no_implicit_this: flag("noImplicitThis"),
        use_unknown_in_catch_variables: flag("useUnknownInCatchVariables"),
        always_strict: flag("alwaysStrict"),
        exact_optional_property_types: flag("exactOptionalPropertyTypes"),
        no_unchecked_indexed_access: flag("noUncheckedIndexedAccess"),
        no_lib: flag("noLib"),
        lib: raw_compiler_options
            .get("lib")
            .and_then(serde_json::Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_string)
                    .collect()
            }),
        target: raw_compiler_options
            .get("target")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
    }
}

/// Load project membership (files/include/exclude) from a tsconfig.json.
///
/// TypeScript's implicit default include (`**/*` when the fully-merged chain
/// declares no `files` and no `include`) is a property of the directory of
/// THIS config file — never of an `extends` ancestor's directory — so it is
/// synthesized HERE, once, after the whole chain is merged. Synthesizing it
/// mid-chain baked `{BASE_dir}/**/*` into the inherited state, so a package
/// leaf that extends an exclude-only monorepo base (e.g. only for
/// `compilerOptions.paths`) claimed the whole repo and won `@/*` path
/// resolution with the wrong (repo-root) package root.
///
/// The synthesis is keyed on membership INTENT: it runs only when some
/// membership key was declared in the chain (in practice `exclude`, since a
/// declared `files`/`include` suppresses the default). An entirely key-less
/// chain — and a missing/unreadable config — stays [`ProjectMembership::MatchAll`]
/// (downstream, `membership_to_spec` scopes `MatchAll` to the project root
/// with the TS default excludes, so both paths stay leaf-dir-scoped).
pub fn load_project_membership(ws: &dyn WorkspaceRead, tsconfig_path: &str) -> ProjectMembership {
    load_project_membership_with_reads(ws, tsconfig_path, &mut None)
}

fn load_project_membership_with_reads(
    ws: &dyn WorkspaceRead,
    tsconfig_path: &str,
    dependencies: &mut Option<TsConfigDependencies>,
) -> ProjectMembership {
    let Some(mut resolved) = load_project_membership_inner(ws, tsconfig_path, 0, dependencies)
    else {
        return ProjectMembership::MatchAll;
    };
    if resolved.exclude_declared && !resolved.files_declared && !resolved.include_declared {
        let tsconfig_dir = parent_dir(tsconfig_path);
        resolved.include = vec![resolve_membership_path(&tsconfig_dir, "**/*", true)];
    }
    resolved.into_membership()
}

/// Internal membership carrier threaded through the `extends` recursion.
///
/// Unlike [`ProjectMembership`], this preserves whether `files`/`include`/
/// `exclude` were ever DECLARED anywhere in the chain — distinct from the
/// inherited vectors merely being empty. The leaf default-include synthesis
/// in [`load_project_membership`] keys off declared-ness, not emptiness: a
/// no-keys base inherits as `MatchAll` (all flags false), while a base
/// declaring `"files": []` / `"include": []` sets the corresponding flag true
/// so the leaf does NOT synthesize a default include for a solution-style
/// ancestor, and a declared `exclude` (even `[]`) marks the membership intent
/// that makes the leaf synthesize its own `{leaf_dir}/**/*` default.
struct ResolvedMembership {
    files: Vec<String>,
    include: Vec<String>,
    exclude: Vec<String>,
    /// `true` if a `files` key was present on this config or any ancestor.
    files_declared: bool,
    /// `true` if an `include` key was present on this config or any ancestor.
    include_declared: bool,
    /// `true` if an `exclude` key was present on this config or any ancestor.
    exclude_declared: bool,
}

impl ResolvedMembership {
    /// A no-keys / unresolved config: match everything, nothing declared.
    fn match_all() -> Self {
        Self {
            files: Vec::new(),
            include: Vec::new(),
            exclude: Vec::new(),
            files_declared: false,
            include_declared: false,
            exclude_declared: false,
        }
    }

    fn into_membership(self) -> ProjectMembership {
        // A `MatchAll` carrier is one whose chain declared NO membership key
        // anywhere (`files`/`include`/`exclude` all absent). Declared-ness is
        // the sole authority: the recursion only populates a vector under its
        // declared flag, and the leaf default-include synthesis (see
        // `load_project_membership`) only runs when `exclude` was declared —
        // so a genuinely key-less chain reaches here with empty vectors and
        // stays `MatchAll`, and every declared chain (even one whose vectors
        // are all empty, e.g. solution-style `"files": []`) is
        // `IncludeExclude`.
        if !self.files_declared && !self.include_declared && !self.exclude_declared {
            verter_debug_assert!(
                self.files.is_empty() && self.include.is_empty() && self.exclude.is_empty(),
                "membership vectors must only be populated under their declared flags"
            );
            return ProjectMembership::MatchAll;
        }
        ProjectMembership::IncludeExclude {
            files: self.files,
            include: self.include,
            exclude: self.exclude,
        }
    }
}

fn load_project_membership_inner(
    ws: &dyn WorkspaceRead,
    tsconfig_path: &str,
    depth: u8,
    dependencies: &mut Option<TsConfigDependencies>,
) -> Option<ResolvedMembership> {
    if depth > MAX_TSCONFIG_EXTENDS_DEPTH {
        return None;
    }

    let tsconfig_dir = parent_dir(tsconfig_path);
    let content = ws.read_file(tsconfig_path)?;
    record_config_read(ws, tsconfig_path, dependencies);
    let cleaned = strip_json_comments(&content);
    let json: serde_json::Value = serde_json::from_str(&cleaned).ok()?;

    let inherited = load_inherited_membership(ws, &tsconfig_dir, &json, depth, dependencies);

    let has_files = json.get("files").is_some();
    let has_include = json.get("include").is_some();
    let has_exclude = json.get("exclude").is_some();

    if !has_files && !has_include && !has_exclude {
        return Some(inherited);
    }

    let ResolvedMembership {
        mut files,
        mut include,
        mut exclude,
        mut files_declared,
        mut include_declared,
        mut exclude_declared,
    } = inherited;

    if has_files {
        files = json_string_array(&json, "files")
            .into_iter()
            .map(|value| resolve_membership_path(&tsconfig_dir, &value, false))
            .collect();
        files_declared = true;
    }

    if has_include {
        include = json_string_array(&json, "include")
            .into_iter()
            .map(|value| resolve_membership_path(&tsconfig_dir, &value, true))
            .collect();
        include_declared = true;
    }

    if has_exclude {
        exclude = json_string_array(&json, "exclude")
            .into_iter()
            .map(|value| resolve_membership_path(&tsconfig_dir, &value, true))
            .collect();
        exclude_declared = true;
    }

    // Do NOT synthesize the default include here. TypeScript's implicit
    // default include is relative to the FINAL config file's directory, so it
    // is applied once by `load_project_membership` after the whole `extends`
    // chain is merged. Synthesizing at this frame would bake `{BASE_dir}/**/*`
    // into the inherited state whenever an intermediate base declares only
    // `exclude`, making every paths-only package leaf claim the base's whole
    // tree. The absent-vs-explicit-empty distinction still threads through
    // inheritance: an explicit `"files": []` / `"include": []` — on this
    // config OR any ancestor — sets its declared flag so the leaf will NOT
    // synthesize a default include (solution-style configs own nothing but
    // their references; inheriting the empty VECTORS alone would be
    // indistinguishable from a no-keys `MatchAll` ancestor, which is exactly
    // why declared-ness is threaded separately).
    Some(ResolvedMembership {
        files,
        include,
        exclude,
        files_declared,
        include_declared,
        exclude_declared,
    })
}

/// Load project references from a tsconfig.json.
pub fn load_project_references(ws: &dyn WorkspaceRead, tsconfig_path: &str) -> Vec<String> {
    load_project_reference_targets(ws, tsconfig_path)
        .into_iter()
        .filter_map(|target| target.resolved)
        .collect()
}

/// One authored reference, retained even when its target cannot be resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectReferenceTarget {
    /// The path spelling used for diagnostics.
    pub authored: String,
    /// The target's canonical identity through the source workspace's realpath.
    pub resolved: Option<String>,
}

/// Load references in authored order, including missing targets.
pub fn load_project_reference_targets(
    ws: &dyn WorkspaceRead,
    tsconfig_path: &str,
) -> Vec<ProjectReferenceTarget> {
    load_project_reference_targets_with_reads(ws, tsconfig_path, &mut None)
}

fn load_project_reference_targets_with_reads(
    ws: &dyn WorkspaceRead,
    tsconfig_path: &str,
    dependencies: &mut Option<TsConfigDependencies>,
) -> Vec<ProjectReferenceTarget> {
    let tsconfig_dir = parent_dir(tsconfig_path);
    let Some(content) = ws.read_file(tsconfig_path) else {
        return Vec::new();
    };
    let cleaned = strip_json_comments(&content);
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&cleaned) else {
        return Vec::new();
    };

    json.get("references")
        .and_then(|value| value.as_array())
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("path").and_then(|value| value.as_str()))
        .map(|reference| ProjectReferenceTarget {
            authored: reference.to_string(),
            resolved: resolve_tsconfig_reference_with_reads(
                ws,
                &tsconfig_dir,
                reference,
                dependencies,
            )
            .and_then(|path| ws.realpath(&path))
            .map(|path| verter_span::path::canonicalize_path(&path)),
        })
        .collect()
}

/// Whether a tsconfig DECLARES file-ownership intent in its own JSON body.
///
/// Reads the raw tsconfig (not the `extends`-resolved membership) and checks
/// for any of `files`, `include`, `exclude`, or `references`. This is the
/// structural signal that a config is meant to own a concrete file set —
/// `compilerOptions`-only configs (the classic `tsconfig.base.json` shared
/// base) declare no such intent and are parse-only fragments for extenders.
///
/// `extends` is deliberately NOT a signal here: being reached through
/// `extends` contributes compilerOptions/membership inheritance but never
/// makes the base config a file owner (see [`is_project_config`]).
fn tsconfig_declares_ownership_intent(ws: &dyn WorkspaceRead, tsconfig_path: &str) -> bool {
    let Some(content) = ws.read_file(tsconfig_path) else {
        return false;
    };
    let cleaned = strip_json_comments(&content);
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&cleaned) else {
        return false;
    };
    json.get("files").is_some()
        || json.get("include").is_some()
        || json.get("exclude").is_some()
        || json.get("references").is_some()
}

/// Structural classification: is this discovered config eligible to OWN files?
///
/// A discovered tsconfig is a PROJECT config (eligible to own files) only if
/// ANY of:
///   * its basename is the TypeScript default project config name
///     `tsconfig.json` or the JavaScript default project config name
///     `jsconfig.json`; OR
///   * it declares `files`, `include`, `exclude`, or `references`
///     ([`tsconfig_declares_ownership_intent`]); OR
///   * it is the resolved target of a TypeScript `references[].path` from some
///     other config (`reference_targets`).
///
/// Otherwise it is a parse-only config fragment: an alternate
/// `tsconfig.*.json` with only `compilerOptions` (and possibly `extends`),
/// reachable through `extends` for inheritance but never an owning project.
///
/// This is a binary structural predicate — it never inspects the basename
/// for marketing-style suffixes (`.base.`, `.app.`, etc.). The single name
/// check is the exact TypeScript default project name.
pub fn is_project_config(
    ws: &dyn WorkspaceRead,
    tsconfig_path: &str,
    reference_targets: &rustc_hash::FxHashSet<String>,
) -> bool {
    let basename = tsconfig_path.rsplit('/').next().unwrap_or(tsconfig_path);
    if basename == "tsconfig.json" || basename == "jsconfig.json" {
        return true;
    }
    if reference_targets.contains(&normalize_canonical_id(tsconfig_path)) {
        return true;
    }
    tsconfig_declares_ownership_intent(ws, tsconfig_path)
}

// ═══════════════════════════════════════════════════════════════════════════
// Raw Paths Extraction (for tsserver configure_paths)
// ═══════════════════════════════════════════════════════════════════════════

/// Extract the effective `baseUrl` and raw `paths` JSON from a tsconfig.
/// A readable config with no paths still returns its directory (or explicit
/// baseUrl) plus an empty object so provider-owned resolution rows can be
/// layered onto an otherwise clean project.
pub fn raw_paths_json(
    ws: &dyn WorkspaceRead,
    tsconfig_path: &str,
) -> Option<(String, serde_json::Value)> {
    raw_paths_json_inner(ws, tsconfig_path, 0).map(|acc| (acc.base_url, acc.paths))
}

/// The packages `compilerOptions.types` names: those whose global declarations
/// are part of every program of the configuration. A configuration that does not
/// name any takes over what it extends, the last base winning.
pub fn load_type_packages(ws: &dyn WorkspaceRead, tsconfig_path: &str) -> Vec<String> {
    effective_option(ws, tsconfig_path, "types")
        .map(|(_, packages)| strings(&packages))
        .unwrap_or_default()
}

/// Whether a program of the configuration looks for declarations everywhere
/// before it takes code that `paths` or `baseUrl` name. Of the ways
/// `compilerOptions.moduleResolution` chooses from, the two oldest do. Where it
/// is not set, the oldest belongs to the values of `module` listed here, as in
/// TypeScript 6; earlier versions derive an older one from others too. Both are
/// inherited as [`load_type_packages`] is.
pub fn prefers_declarations_to_aliased_code(ws: &dyn WorkspaceRead, tsconfig_path: &str) -> bool {
    let option = |name| {
        let (_, value) = effective_option(ws, tsconfig_path, name)?;
        Some(value.as_str()?.to_ascii_lowercase())
    };
    match option("moduleResolution") {
        Some(mode) => matches!(mode.as_str(), "classic" | "node" | "node10"),
        None => matches!(
            option("module").as_deref(),
            Some("none" | "amd" | "system" | "umd")
        ),
    }
}

/// Whether a program of the configuration names a linked file by the link and
/// not by where it is stored. Inherited as [`load_type_packages`] is.
pub fn preserves_symlinks(ws: &dyn WorkspaceRead, tsconfig_path: &str) -> bool {
    effective_option(ws, tsconfig_path, "preserveSymlinks")
        .is_some_and(|(_, value)| value.as_bool() == Some(true))
}

/// The directories `compilerOptions.typeRoots` names, each relative to the
/// configuration that sets it, or `None` when no `typeRoots` is in effect.
/// Inherited as [`load_type_packages`] is.
pub fn load_type_roots(ws: &dyn WorkspaceRead, tsconfig_path: &str) -> Option<Vec<String>> {
    let (directory, roots) =
        effective_option(ws, tsconfig_path, "typeRoots").filter(|(_, roots)| !roots.is_null())?;
    let roots = strings(&roots);
    let resolved = roots
        .iter()
        .map(|root| resolve_path_value(&directory, root));
    Some(resolved.collect())
}

/// The value in effect for the compiler option `name`, with the directory of the
/// configuration that sets it. `None` when neither the configuration nor what it
/// extends sets the option.
fn effective_option(
    ws: &dyn WorkspaceRead,
    tsconfig_path: &str,
    name: &str,
) -> Option<(String, serde_json::Value)> {
    inherited_option(ws, tsconfig_path, name, 0, &mut HashMap::new())
}

/// [`effective_option`] at `depth` below the configuration that was asked for.
/// `seen` has each configuration that was looked at, with the smallest depth it
/// was found at. None of them led to the option, or it would not be looked for
/// any more, and only from a smaller depth can one lead further.
fn inherited_option(
    ws: &dyn WorkspaceRead,
    tsconfig_path: &str,
    name: &str,
    depth: u8,
    seen: &mut HashMap<String, (u8, Option<Rc<serde_json::Value>>)>,
) -> Option<(String, serde_json::Value)> {
    if depth > MAX_TSCONFIG_EXTENDS_DEPTH {
        return None;
    }
    let json = match seen.get_mut(tsconfig_path) {
        Some((before, _)) if *before <= depth => return None,
        Some((before, json)) => {
            *before = depth;
            json.clone()
        }
        None => {
            let content = ws.read_file(tsconfig_path);
            let json = content
                .and_then(|content| serde_json::from_str(&strip_json_comments(&content)).ok());
            let json = json.map(Rc::new);
            seen.insert(tsconfig_path.to_owned(), (depth, json.clone()));
            json
        }
    }?;
    let directory = parent_dir(tsconfig_path);
    let options = json.get("compilerOptions");
    if let Some(value) = options.and_then(|options| options.get(name)) {
        return Some((directory, value.clone()));
    }
    let bases = extends_specs(&json).into_iter().rev();
    bases
        .filter_map(|spec| resolve_tsconfig_extends(ws, &directory, spec))
        .find_map(|base| inherited_option(ws, &base, name, depth + 1, seen))
}

/// Array-`extends` overlay for `raw_paths_json`: last-wins per declared key.
/// A later base that never mentioned `paths` must not replace inherited
/// mappings with the empty-object fallback a config-without-`paths` returns.
struct RawPathsOverlay {
    base_url: String,
    paths: serde_json::Value,
    base_url_declared: bool,
    paths_declared: bool,
}

fn overlay_raw_paths(mut earlier: RawPathsOverlay, later: RawPathsOverlay) -> RawPathsOverlay {
    if later.base_url_declared {
        earlier.base_url = later.base_url;
        earlier.base_url_declared = true;
    }
    if later.paths_declared {
        earlier.paths = later.paths;
        earlier.paths_declared = true;
    }
    earlier
}

fn raw_paths_json_inner(
    ws: &dyn WorkspaceRead,
    tsconfig_path: &str,
    depth: u8,
) -> Option<RawPathsOverlay> {
    if depth > 5 {
        return None;
    }

    let tsconfig_dir = parent_dir(tsconfig_path);
    let content = ws.read_file(tsconfig_path)?;
    let cleaned = strip_json_comments(&content);
    let json: serde_json::Value = serde_json::from_str(&cleaned).ok()?;

    let inherited = load_inherited_raw_paths(ws, &tsconfig_dir, &json, depth);

    let co = json.get("compilerOptions");
    let own_base_url = co
        .and_then(|c| c.get("baseUrl"))
        .and_then(|v| v.as_str())
        .map(|b| resolve_path_value(&tsconfig_dir, b));
    let own_paths = co.and_then(|c| c.get("paths")).cloned();

    match (own_paths, own_base_url, inherited) {
        (Some(paths), Some(base_url), _) => Some(RawPathsOverlay {
            base_url,
            paths,
            base_url_declared: true,
            paths_declared: true,
        }),
        (Some(paths), None, Some(inherited)) => Some(RawPathsOverlay {
            base_url: inherited.base_url,
            paths,
            base_url_declared: inherited.base_url_declared,
            paths_declared: true,
        }),
        (Some(paths), None, None) => Some(RawPathsOverlay {
            base_url: tsconfig_dir,
            paths,
            base_url_declared: false,
            paths_declared: true,
        }),
        (None, Some(base_url), Some(inherited)) => Some(RawPathsOverlay {
            base_url,
            paths: inherited.paths,
            base_url_declared: true,
            paths_declared: inherited.paths_declared,
        }),
        (None, _, Some(inherited)) => Some(inherited),
        (None, own_base_url, None) => {
            if let Some(refs) = json.get("references").and_then(|v| v.as_array()) {
                for ref_entry in refs {
                    if let Some(ref_path) = ref_entry.get("path").and_then(|v| v.as_str()) {
                        if let Some(ref_tsconfig) =
                            resolve_tsconfig_reference(ws, &tsconfig_dir, ref_path)
                        {
                            if let Some(result) = raw_paths_json_inner(ws, &ref_tsconfig, depth + 1)
                            {
                                return Some(result);
                            }
                        }
                    }
                }
            }
            Some(RawPathsOverlay {
                base_url_declared: own_base_url.is_some(),
                base_url: own_base_url.unwrap_or(tsconfig_dir),
                paths: serde_json::json!({}),
                paths_declared: false,
            })
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// Helpers
// ═══════════════════════════════════════════════════════════════════════════

/// String or array `extends` specs in declaration order. Later array
/// entries override earlier bases (TypeScript 5.0 last-wins).
fn extends_specs(json: &serde_json::Value) -> Vec<&str> {
    match json.get("extends") {
        Some(serde_json::Value::String(spec)) => vec![spec.as_str()],
        Some(serde_json::Value::Array(specs)) => {
            specs.iter().filter_map(serde_json::Value::as_str).collect()
        }
        _ => Vec::new(),
    }
}

fn load_inherited_compiler_options(
    ws: &dyn WorkspaceRead,
    tsconfig_dir: &str,
    json: &serde_json::Value,
    depth: u8,
    dependencies: &mut Option<TsConfigDependencies>,
) -> LoadedCompilerOptions {
    let mut acc = LoadedCompilerOptions::default();
    for spec in extends_specs(json) {
        if let Some(path) =
            resolve_tsconfig_extends_with_reads(ws, tsconfig_dir, spec, dependencies)
        {
            if let Some(base) = load_compiler_options_inner(ws, &path, depth + 1, dependencies) {
                acc = overlay_loaded_compiler_options(acc, base);
            }
        }
    }
    acc
}

fn overlay_membership(
    mut earlier: ResolvedMembership,
    later: ResolvedMembership,
) -> ResolvedMembership {
    if later.files_declared {
        earlier.files = later.files;
        earlier.files_declared = true;
    }
    if later.include_declared {
        earlier.include = later.include;
        earlier.include_declared = true;
    }
    if later.exclude_declared {
        earlier.exclude = later.exclude;
        earlier.exclude_declared = true;
    }
    earlier
}

fn load_inherited_membership(
    ws: &dyn WorkspaceRead,
    tsconfig_dir: &str,
    json: &serde_json::Value,
    depth: u8,
    dependencies: &mut Option<TsConfigDependencies>,
) -> ResolvedMembership {
    let mut acc = ResolvedMembership::match_all();
    for spec in extends_specs(json) {
        if let Some(path) =
            resolve_tsconfig_extends_with_reads(ws, tsconfig_dir, spec, dependencies)
        {
            if let Some(base) = load_project_membership_inner(ws, &path, depth + 1, dependencies) {
                acc = overlay_membership(acc, base);
            }
        }
    }
    acc
}

fn record_config_read(
    ws: &dyn WorkspaceRead,
    path: &str,
    dependencies: &mut Option<TsConfigDependencies>,
) {
    if let Some(dependencies) = dependencies {
        if let Some(realpath) = ws.realpath(path) {
            dependencies
                .realpaths
                .insert(verter_span::path::canonicalize_path(&realpath));
        }
    }
}

fn load_inherited_raw_paths(
    ws: &dyn WorkspaceRead,
    tsconfig_dir: &str,
    json: &serde_json::Value,
    depth: u8,
) -> Option<RawPathsOverlay> {
    let mut acc = None;
    for spec in extends_specs(json) {
        if let Some(path) = resolve_tsconfig_extends(ws, tsconfig_dir, spec) {
            if let Some(base) = raw_paths_json_inner(ws, &path, depth + 1) {
                acc = Some(match acc {
                    Some(earlier) => overlay_raw_paths(earlier, base),
                    None => base,
                });
            }
        }
    }
    acc
}

/// Resolve one `extends` specifier from tsconfig.json.
///
/// Relative specs resolve against `tsconfig_dir`. Bare package specs walk
/// `node_modules` looking for the file, its `.json` form, the package's
/// `package.json` `"tsconfig"` field, then `<package>/tsconfig.json`.
pub fn resolve_tsconfig_extends(
    ws: &dyn WorkspaceRead,
    tsconfig_dir: &str,
    extends: &str,
) -> Option<String> {
    resolve_tsconfig_extends_with_reads(ws, tsconfig_dir, extends, &mut None)
}

fn resolve_tsconfig_extends_with_reads(
    ws: &dyn WorkspaceRead,
    tsconfig_dir: &str,
    extends: &str,
    dependencies: &mut Option<TsConfigDependencies>,
) -> Option<String> {
    if extends.starts_with('.') {
        let resolved = join_paths(tsconfig_dir, extends);
        if ws.file_exists(&resolved) {
            return Some(resolved);
        }
        let with_json = format!("{resolved}.json");
        if ws.file_exists(&with_json) {
            return Some(with_json);
        }
    } else {
        let mut dir = tsconfig_dir.to_string();
        loop {
            let nm = join_paths(&dir, "node_modules");
            let candidate = join_paths(&nm, extends);
            if ws.file_exists(&candidate) && !ws.is_dir(&candidate) {
                return Some(candidate);
            }
            let with_json = format!("{candidate}.json");
            if ws.file_exists(&with_json) {
                return Some(with_json);
            }
            if let Some(from_pkg) = resolve_package_tsconfig_field(ws, &candidate, dependencies) {
                return Some(from_pkg);
            }
            let as_dir = join_paths(&candidate, "tsconfig.json");
            if ws.file_exists(&as_dir) {
                return Some(as_dir);
            }
            let next = parent_dir(&dir);
            if next == dir || next.is_empty() {
                break;
            }
            dir = next;
        }
    }
    None
}

/// TypeScript package-specifier lookup: `package.json`'s `tsconfig` field
/// names a config that is not necessarily `<package>/tsconfig.json`.
fn resolve_package_tsconfig_field(
    ws: &dyn WorkspaceRead,
    package_dir: &str,
    dependencies: &mut Option<TsConfigDependencies>,
) -> Option<String> {
    let manifest = join_paths(package_dir, "package.json");
    let content = ws.read_file(&manifest)?;
    record_config_read(ws, &manifest, dependencies);
    let cleaned = strip_json_comments(&content);
    let json: serde_json::Value = serde_json::from_str(&cleaned).ok()?;
    let tsconfig = json.get("tsconfig")?.as_str()?;
    let resolved = join_paths(package_dir, tsconfig);
    if ws.file_exists(&resolved) && !ws.is_dir(&resolved) {
        return Some(resolved);
    }
    let with_json = format!("{resolved}.json");
    if ws.file_exists(&with_json) {
        return Some(with_json);
    }
    None
}

/// Normalize a selected project or reference target relative to `tsconfig_dir`.
/// Accepts a config file, a directory containing `tsconfig.json`, or the
/// existing extensionless JSON form. The returned path is lexical; callers
/// that need a project identity resolve it through [`WorkspaceRead::realpath`].
pub fn resolve_tsconfig_reference(
    ws: &dyn WorkspaceRead,
    tsconfig_dir: &str,
    ref_path: &str,
) -> Option<String> {
    resolve_tsconfig_reference_with_reads(ws, tsconfig_dir, ref_path, &mut None)
}

fn resolve_tsconfig_reference_with_reads(
    ws: &dyn WorkspaceRead,
    tsconfig_dir: &str,
    ref_path: &str,
    dependencies: &mut Option<TsConfigDependencies>,
) -> Option<String> {
    let resolved = join_paths(tsconfig_dir, ref_path);

    if ws.file_exists(&resolved) && !ws.is_dir(&resolved) {
        return Some(resolved);
    }

    // A reference to a directory names its `tsconfig.json`. A workspace that
    // answers only for files cannot say what is a directory, so a path not
    // spelled like a file is taken for one.
    if !resolved.ends_with(".json") || ws.is_dir(&resolved) {
        let tsconfig = join_paths(&resolved, "tsconfig.json");
        if ws.file_exists(&tsconfig) {
            return Some(tsconfig);
        }
        if let Some(dependencies) = dependencies {
            dependencies.missing_probes.insert(tsconfig);
        }
    }

    if !resolved.contains('.') || resolved.ends_with('/') {
        let with_json = format!("{resolved}.json");
        if ws.file_exists(&with_json) {
            return Some(with_json);
        }
        if let Some(dependencies) = dependencies {
            dependencies.missing_probes.insert(with_json);
        }
    }

    if let Some(dependencies) = dependencies {
        dependencies.missing_probes.insert(resolved);
    }

    None
}

fn json_string_array(json: &serde_json::Value, key: &str) -> Vec<String> {
    json.get(key).map(strings).unwrap_or_default()
}

/// The strings of the list `value`.
fn strings(value: &serde_json::Value) -> Vec<String> {
    let values = value.as_array().into_iter().flatten();
    values
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect()
}

pub(crate) fn resolve_membership_path(
    tsconfig_dir: &str,
    value: &str,
    allow_directory_glob: bool,
) -> String {
    let normalized = if verter_session_query::resolution::is_absolute_specifier(value) {
        normalize_canonical_id(value)
    } else {
        join_paths(tsconfig_dir, value)
    };

    if !allow_directory_glob {
        return normalized;
    }

    if normalized.contains('*') || normalized.contains('?') || normalized.contains('[') {
        return normalized;
    }

    if let Some(last_segment) = normalized.rsplit('/').next() {
        if last_segment.contains('.') {
            return normalized;
        }
    }

    format!("{normalized}/**/*")
}

fn resolve_path_value(tsconfig_dir: &str, value: &str) -> String {
    if verter_session_query::resolution::is_absolute_specifier(value) {
        normalize_canonical_id(value)
    } else {
        join_paths(tsconfig_dir, value)
    }
}

fn resolve_path_target(base_url: &str, value: &str) -> String {
    if verter_session_query::resolution::is_absolute_specifier(value) {
        normalize_canonical_id(value)
    } else {
        join_paths(base_url, value)
    }
}

/// Normalize a path buffer by collapsing `.` and `..` segments.
pub fn normalize_path_buf(path: &Path) -> String {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
