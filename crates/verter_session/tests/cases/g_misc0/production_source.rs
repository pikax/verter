//! Source checks sharing the production Rust file inventory. Nextest runs each
//! test in a separate process, so the walk and the read belong to one test.
//! Keep only the current file and its lazily stripped text in memory.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};

use super::{
    framework_carrier_confinement, no_legacy_walker, plain_script_dialect_from_file_language,
    single_language_classifier,
};

pub(super) struct Source<'a> {
    pub rel: &'a str,
    pub raw: &'a str,
    processed: OnceCell<String>,
}

impl<'a> Source<'a> {
    pub fn new(rel: &'a str, raw: &'a str) -> Self {
        Self {
            rel,
            raw,
            processed: OnceCell::new(),
        }
    }

    // Preprocessing blanks comments and inline tests without joining tokens.
    // Rules can reject a file missing a required substring before paying for it.
    pub fn processed(&self) -> &str {
        self.processed.get_or_init(|| preprocess(self.raw))
    }
}

#[test]
fn language_carrier_and_retired_symbol_guards() {
    let root = workspace_root();
    let files = collect_production_sources(&root);
    assert!(
        files
            .iter()
            .any(|path| path.ends_with("crates/verter_type_engine/src/component_meta_caches.rs")),
        "retired carrier scan missed component_meta_caches.rs ({} source files)",
        files.len()
    );

    let mut language = single_language_classifier::Checks::default();
    let mut dialect = plain_script_dialect_from_file_language::Checks::default();
    let mut violations = Vec::new();
    for path in files {
        let rel = path
            .strip_prefix(&root)
            .expect("workspace source")
            .to_string_lossy()
            .replace('\\', "/");
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("scan integrity: cannot read {rel}: {e}"));
        let src = Source::new(&rel, &text);
        // The retired-symbol policies have distinct basename exemptions and
        // both apply even when a file carries the scanner marker.
        no_legacy_walker::check_retired_symbols(&path, &src, &mut violations);
        let scanner = text
            .lines()
            .take(5)
            .any(|line| line.contains("LEGACY_GATE_SELF"));
        language.check(&src, scanner, &mut violations);
        dialect.check(&src, scanner, &mut violations);
        if !scanner {
            framework_carrier_confinement::check(&src, &mut violations);
        }
    }
    language.finish(&mut violations);
    dialect.finish(&mut violations);
    assert!(
        violations.is_empty(),
        "production source violations:\n{}",
        violations.join("\n")
    );
}

pub(super) fn workspace_root() -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    loop {
        if p.join("CLAUDE.md").exists() && p.join("crates").exists() {
            return p;
        }
        if !p.pop() {
            panic!(
                "unable to locate workspace root from {}",
                env!("CARGO_MANIFEST_DIR")
            );
        }
    }
}

/// True for files whose contents are test-only (siblings named
/// `*_tests.rs` or `tests.rs`, or anything inside a `tests/` segment
/// of the path).
pub(super) fn is_test_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if name == "tests.rs" || name.ends_with("_tests.rs") {
        return true;
    }
    path.components()
        .any(|c| c.as_os_str().to_str() == Some("tests"))
}

// Resolve links like the language guards, but propagate metadata errors for
// every discovered entry, including a link whose target is unavailable.
fn entry_type(entry: &std::fs::DirEntry) -> std::fs::FileType {
    let ty = entry
        .file_type()
        .unwrap_or_else(|e| panic!("cannot classify {}: {e}", entry.path().display()));
    if ty.is_symlink() {
        return std::fs::metadata(entry.path())
            .unwrap_or_else(|e| panic!("cannot resolve {}: {e}", entry.path().display()))
            .file_type();
    }
    ty
}

/// Walk a `crates/*/src/` tree and collect every `.rs` file that is
/// production source (excluding test files).
///
/// A directory we are asked to walk MUST be readable — a `read_dir`
/// failure is a hard error, never a silent `return` that would drop a
/// whole subtree from the scan and let the gate pass vacuously. Each
/// `DirEntry` is unwrapped with a panic carrying the directory, and the
/// dir-vs-file classification uses `entry.file_type()` (panic-on-error),
/// never `path.is_dir()`/`path.is_file()` — those collapse a metadata
/// error to `false` and would silently drop a file or whole subtree from
/// the scan (the per-entry fail-open class this hard-failing traversal
/// closes).
fn collect_production_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| {
        panic!(
            "scan integrity: failed to read directory `{}`: {e}",
            dir.display()
        )
    });
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| {
            panic!(
                "scan integrity: failed to read a directory entry under `{}`: {e}",
                dir.display()
            )
        });
        let path = entry.path();
        let file_type = entry_type(&entry);
        if file_type.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == "target" || name == "node_modules" || name == ".git" {
                continue;
            }
            collect_production_rs(&path, out);
        } else if file_type.is_file()
            && path.extension().and_then(|e| e.to_str()) == Some("rs")
            && !is_test_file(&path)
        {
            out.push(path);
        }
    }
}

/// Replace `//` line comments and `/* ... */` block comments with
/// equivalent whitespace, preserving newlines so line numbers stay
/// stable. Skips comment-like sequences inside regular and raw
/// string literals.
fn strip_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let n = bytes.len();
    let mut i = 0usize;
    while i < n {
        let c = bytes[i];
        // Raw string: r"..."  /  r#"..."#  /  r##"..."##  ...
        if c == b'r' {
            let mut j = i + 1;
            let mut hashes = 0usize;
            while j < n && bytes[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < n && bytes[j] == b'"' {
                out.extend_from_slice(&bytes[i..=j]);
                let close: Vec<u8> = std::iter::once(b'"')
                    .chain(std::iter::repeat_n(b'#', hashes))
                    .collect();
                let mut k = j + 1;
                while k + close.len() <= n {
                    if &bytes[k..k + close.len()] == close.as_slice() {
                        out.extend_from_slice(&bytes[(j + 1)..(k + close.len())]);
                        i = k + close.len();
                        break;
                    }
                    k += 1;
                }
                if k + close.len() > n {
                    out.extend_from_slice(&bytes[(j + 1)..n]);
                    i = n;
                }
                continue;
            }
            // Not a raw string — fall through to normal handling.
        }
        // Regular string literal "..." with \" escape handling
        if c == b'"' {
            out.push(b'"');
            let mut k = i + 1;
            while k < n {
                if bytes[k] == b'\\' && k + 1 < n {
                    out.push(bytes[k]);
                    out.push(bytes[k + 1]);
                    k += 2;
                    continue;
                }
                if bytes[k] == b'"' {
                    out.push(b'"');
                    k += 1;
                    break;
                }
                out.push(bytes[k]);
                k += 1;
            }
            i = k;
            continue;
        }
        // Line comment //
        if c == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            let mut k = i;
            while k < n && bytes[k] != b'\n' {
                out.push(b' ');
                k += 1;
            }
            i = k;
            continue;
        }
        // Block comment /* ... */ with nesting support.
        if c == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            let mut depth = 1u32;
            out.push(b' ');
            out.push(b' ');
            let mut k = i + 2;
            while k < n && depth > 0 {
                if k + 1 < n && bytes[k] == b'/' && bytes[k + 1] == b'*' {
                    depth += 1;
                    out.push(b' ');
                    out.push(b' ');
                    k += 2;
                    continue;
                }
                if k + 1 < n && bytes[k] == b'*' && bytes[k + 1] == b'/' {
                    depth -= 1;
                    out.push(b' ');
                    out.push(b' ');
                    k += 2;
                    continue;
                }
                if bytes[k] == b'\n' {
                    out.push(b'\n');
                } else {
                    out.push(b' ');
                }
                k += 1;
            }
            i = k;
            continue;
        }
        out.push(c);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Replace the body of every `#[cfg(test)] mod NAME { ... }` block
/// with whitespace (newlines preserved). Inline test modules live
/// inside production source files but are test-only — guard scans
/// must NOT classify them as production violations.
pub(super) fn strip_inline_test_modules(src: &str) -> String {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut out = bytes.to_vec();
    let needle = b"#[cfg(test)]";
    let mut i = 0usize;
    while i + needle.len() <= n {
        if &bytes[i..i + needle.len()] == needle {
            let mut j = i + needle.len();
            let limit = (i + 200).min(n);
            while j < limit {
                if j + 4 <= n && &bytes[j..j + 4] == b"mod " {
                    break;
                }
                j += 1;
            }
            if j + 4 <= n && &bytes[j..j + 4] == b"mod " {
                let mut k = j + 4;
                while k < n && bytes[k] != b'{' && bytes[k] != b';' {
                    k += 1;
                }
                if k < n && bytes[k] == b'{' {
                    let mut depth = 1i32;
                    let mut m = k + 1;
                    while m < n && depth > 0 {
                        match bytes[m] {
                            b'{' => depth += 1,
                            b'}' => depth -= 1,
                            _ => {}
                        }
                        m += 1;
                    }
                    if m > k + 1 {
                        for slot in &mut out[(k + 1)..(m - 1)] {
                            if *slot != b'\n' {
                                *slot = b' ';
                            }
                        }
                    }
                    i = m;
                    continue;
                }
            }
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(in crate::cases) fn preprocess(src: &str) -> String {
    strip_inline_test_modules(&strip_comments(src))
}

/// Identifier-boundary matcher: a retired symbol matches ONLY when
/// its occurrence is bounded by characters that can NOT extend an
/// identifier (i.e., not [A-Za-z0-9_]). This prevents false
/// positives where the retired needle is a prefix of a kept
/// identifier (e.g. forbidding `CarrierVerdict` must NOT match
/// `CarrierVerdictDb` — which is also forbidden, but the
/// individual-needle test for `CarrierVerdictDb` covers that
/// specific case).
pub(in crate::cases) fn line_contains_identifier(line: &str, ident: &str) -> bool {
    let bytes = line.as_bytes();
    let needle = ident.as_bytes();
    let n = needle.len();
    if n == 0 || bytes.len() < n {
        return false;
    }
    let is_ident_char = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut i = 0usize;
    while let Some(offset) = line[i..].find(ident) {
        i += offset;
        let before_ok = i == 0 || !is_ident_char(bytes[i - 1]);
        let after_ok = i + n == bytes.len() || !is_ident_char(bytes[i + n]);
        if before_ok && after_ok {
            return true;
        }
        i += line[i..].chars().next().unwrap().len_utf8();
    }
    false
}

/// Hard-failing directory classification for a path we discovered by
/// name (a `crates/*` child, or its `src/` subdirectory). Returns
/// whether the path is a directory.
///
/// A genuinely-absent path (`ErrorKind::NotFound`) is a legitimate
/// non-directory answer (`false`) — a crate root without a `src/` is
/// simply skipped. ANY OTHER metadata IO error (permissions, a
/// `NotADirectory` traversal, a stale handle) is a hard panic carrying
/// the path: `Path::is_dir()` collapses every such error to `false` and
/// would silently drop a crate or whole `src/` subtree from the scan,
/// the exact fail-open class this guard must close. Mirrors the
/// per-entry hard-failing discipline of `collect_production_rs`.
pub(in crate::cases) fn classified_as_dir(path: &Path) -> bool {
    classified_as_dir_from(path, std::fs::metadata(path))
}

pub(in crate::cases) fn classified_as_dir_from(
    path: &Path,
    metadata: std::io::Result<std::fs::Metadata>,
) -> bool {
    match metadata {
        Ok(meta) => meta.is_dir(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => panic!(
            "scan integrity: failed to classify `{}`: {e}",
            path.display()
        ),
    }
}

/// Collect every production `.rs` file under `crates/*/src/`.
///
/// The `crates/` directory MUST be readable — a `read_dir` failure is a
/// hard error, as is a failed metadata lookup other than an absent src directory.
fn collect_production_sources(root: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = Vec::new();
    let crates_dir = root.join("crates");
    let crates = std::fs::read_dir(&crates_dir).unwrap_or_else(|e| {
        panic!(
            "scan integrity: failed to read crates directory `{}`: {e}",
            crates_dir.display()
        )
    });
    for entry in crates {
        // Unwrap each `DirEntry` with a panic carrying the directory — no
        // `.flatten()` that would silently drop a crate dir whose entry
        // errored.
        let entry = entry.unwrap_or_else(|e| {
            panic!(
                "scan integrity: failed to read a crates directory entry under `{}`: {e}",
                crates_dir.display()
            )
        });
        let crate_dir = entry.path();
        if !entry_type(&entry).is_dir() {
            continue;
        }
        let src = crate_dir.join("src");
        if !classified_as_dir(&src) {
            continue;
        }
        collect_production_rs(&src, &mut files);
    }
    files
}
