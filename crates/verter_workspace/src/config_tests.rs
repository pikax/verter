use super::*;

/// Files that exist nowhere on disk, and what was read of them.
struct Reader {
    files: std::collections::BTreeMap<&'static str, &'static str>,
    reads: std::sync::Mutex<Vec<String>>,
}
impl WorkspaceRead for Reader {
    fn read_file(&self, path: &str) -> Option<std::sync::Arc<str>> {
        self.reads.lock().unwrap().push(path.to_string());
        self.files.get(path).map(|text| std::sync::Arc::from(*text))
    }
    fn file_exists(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }
    fn is_dir(&self, _: &str) -> bool {
        false
    }
    fn realpath(&self, path: &str) -> Option<String> {
        self.file_exists(path).then(|| {
            if path == "/ws/link.json" {
                "/ws/base.json".into()
            } else {
                path.into()
            }
        })
    }
    fn reverse_deps_for(&self, _: &str) -> Vec<String> {
        Vec::new()
    }
    fn forward_deps_for(&self, _: &str) -> Vec<String> {
        Vec::new()
    }
    fn dependency_snapshot(&self, _: &str) -> Option<crate::DependencySnapshotView> {
        None
    }
}

#[test]
fn config_dependencies_capture_existing_reads_and_realpath_reference_targets() {
    use std::sync::Mutex;

    let ws = Reader {
        files: std::collections::BTreeMap::from([
            (
                "/ws/tsconfig.json",
                r#"{"extends":["./link.json","./other.json","./broken.json","pkg-config"],"references":[{"path":"./ref.json"},{"path":"../shared/./missing.json"},{"path":"./new"}]}"#,
            ),
            (
                "/ws/link.json",
                r#"{"include":["app/**/*.vue"],"compilerOptions":{"strict":true}}"#,
            ),
            (
                "/ws/other.json",
                r#"{"extends":"./leaf.json","compilerOptions":{"noEmit":true}}"#,
            ),
            ("/ws/leaf.json", r#"{"exclude":["app/skip/**"]}"#),
            ("/ws/broken.json", "{broken"),
            ("/ws/ref.json", r#"{"files":[]}"#),
            (
                "/ws/node_modules/pkg-config/package.json",
                r#"{"tsconfig":"./strict.json"}"#,
            ),
            (
                "/ws/node_modules/pkg-config/strict.json",
                r#"{"compilerOptions":{"strict":true}}"#,
            ),
        ]),
        reads: Mutex::default(),
    };
    let plain = parse_tsconfig_json(&ws, "/ws/tsconfig.json").unwrap();
    let plain_reads = std::mem::take(&mut *ws.reads.lock().unwrap());
    let (parsed, dependencies) = parse_tsconfig_json_with_dependencies(&ws, "/ws/tsconfig.json");
    let parsed = parsed.unwrap();
    assert_eq!(parsed.compiler_options, plain.compiler_options);
    assert_eq!(parsed.membership, plain.membership);
    assert_eq!(parsed.references, plain.references);
    assert_eq!(
        *ws.reads.lock().unwrap(),
        plain_reads,
        "dependency capture must not add config reads"
    );
    assert_eq!(
        dependencies.realpaths,
        [
            "/ws/tsconfig.json",
            "/ws/base.json",
            "/ws/other.json",
            "/ws/leaf.json",
            "/ws/broken.json",
            "/ws/ref.json",
            "/ws/node_modules/pkg-config/package.json",
            "/ws/node_modules/pkg-config/strict.json"
        ]
        .into_iter()
        .map(String::from)
        .collect()
    );
    assert_eq!(
        dependencies.missing_probes,
        [
            "/shared/missing.json",
            "/ws/new",
            "/ws/new.json",
            "/ws/new/tsconfig.json"
        ]
        .into_iter()
        .map(String::from)
        .collect()
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// strip_json_comments
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn strip_single_line_comments() {
    let input = r#"{
  // This is a comment
  "baseUrl": "."
}"#;
    let result = strip_json_comments(input);
    assert!(
        result.contains(r#""baseUrl": ".""#),
        "should preserve properties"
    );
    assert!(!result.contains("//"), "should remove single-line comments");
}

#[test]
fn strip_multi_line_comments() {
    let input = r#"{
  /* multi
     line
     comment */
  "baseUrl": "."
}"#;
    let result = strip_json_comments(input);
    assert!(
        result.contains(r#""baseUrl": ".""#),
        "should preserve properties"
    );
    assert!(
        !result.contains("/*"),
        "should remove multi-line comment start"
    );
    assert!(
        !result.contains("*/"),
        "should remove multi-line comment end"
    );
}

#[test]
fn strip_inline_comment() {
    let input = r#"{ "baseUrl": "." /* inline */ }"#;
    let result = strip_json_comments(input);
    assert!(result.contains(r#""baseUrl": ".""#));
    assert!(!result.contains("inline"), "should remove inline comment");
}

#[test]
fn preserve_strings_with_slashes() {
    let input = r#"{ "url": "http://example.com" }"#;
    let result = strip_json_comments(input);
    assert!(
        result.contains("http://example.com"),
        "should preserve // inside strings"
    );
}

#[test]
fn strip_trailing_comma_before_brace() {
    let input = r#"{ "a": 1, }"#;
    let result = strip_json_comments(input);
    let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert_eq!(
        parsed["a"], 1,
        "should be valid JSON after stripping trailing comma"
    );
}

#[test]
fn strip_trailing_comma_before_bracket() {
    let input = r#"[1, 2, 3, ]"#;
    let result = strip_json_comments(input);
    let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert!(parsed.is_array());
    assert_eq!(parsed.as_array().unwrap().len(), 3);
}

#[test]
fn full_tsconfig_with_comments_and_trailing_commas() {
    let input = r#"{
  // TypeScript config
  "compilerOptions": {
    "baseUrl": ".",
    "paths": {
      "@/*": ["./src/*"], // Source alias
    },
  },
  "include": ["src/**/*"],
  /* Exclude tests */
  "exclude": ["node_modules",],
}"#;
    let result = strip_json_comments(input);
    let parsed: Result<serde_json::Value, _> = serde_json::from_str(&result);
    assert!(
        parsed.is_ok(),
        "should produce valid JSON: {:?}",
        parsed.err()
    );
    let json = parsed.unwrap();
    assert_eq!(
        json["compilerOptions"]["baseUrl"].as_str(),
        Some("."),
        "should preserve baseUrl"
    );
    // Negative: no comments in output (but note @/* is a valid path pattern)
    assert!(!result.contains("// "), "no single-line comments in output");
    assert!(
        !result.contains("/* "),
        "no multi-line comment starts in output"
    );
    assert!(
        !result.contains("Exclude tests"),
        "multi-line comment content should be removed"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// discover_tsconfigs
// ═══════════════════════════════════════════════════════════════════════════

// Note: tempfile::TempDir on Windows creates dirs like `.tmpXXX` which
// start with a dot. The discover function filters dot-directories, so we
// must create a non-dot subdirectory as the workspace root for tests.

#[test]
fn discover_finds_root_tsconfig() {
    let tmp = tempfile::TempDir::new().unwrap();
    let workspace = tmp.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("tsconfig.json"), "{}").unwrap();

    let entries = discover_tsconfigs(&workspace);
    assert_eq!(entries.len(), 1, "should find root tsconfig.json");
    assert!(entries[0].path.ends_with("tsconfig.json"));
    // Negative: should not find non-existent configs
    assert!(
        !entries.iter().any(|e| e.path.contains("tsconfig.app.json")),
        "should not find configs that don't exist"
    );
}

#[test]
fn discover_finds_variant_tsconfigs() {
    let tmp = tempfile::TempDir::new().unwrap();
    let workspace = tmp.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("tsconfig.json"), "{}").unwrap();
    std::fs::write(workspace.join("tsconfig.app.json"), "{}").unwrap();
    std::fs::write(workspace.join("tsconfig.node.json"), "{}").unwrap();

    let entries = discover_tsconfigs(&workspace);
    assert_eq!(entries.len(), 3, "should find root + variant configs");
}

#[test]
fn discover_skips_node_modules() {
    let tmp = tempfile::TempDir::new().unwrap();
    let workspace = tmp.path().join("workspace");
    let nm = workspace.join("node_modules").join("some-pkg");
    std::fs::create_dir_all(&nm).unwrap();
    std::fs::write(nm.join("tsconfig.json"), "{}").unwrap();
    std::fs::write(workspace.join("tsconfig.json"), "{}").unwrap();

    let entries = discover_tsconfigs(&workspace);
    assert_eq!(entries.len(), 1, "should skip node_modules tsconfig");
    assert!(
        !entries.iter().any(|e| e.path.contains("node_modules")),
        "no node_modules paths in results"
    );
}

#[test]
fn discover_nested_packages() {
    let tmp = tempfile::TempDir::new().unwrap();
    let workspace = tmp.path().join("workspace");
    let pkg = workspace.join("packages").join("ui");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(workspace.join("tsconfig.json"), "{}").unwrap();
    std::fs::write(pkg.join("tsconfig.json"), "{}").unwrap();

    let entries = discover_tsconfigs(&workspace);
    assert_eq!(entries.len(), 2, "should find root + nested configs");
}

#[test]
fn discover_empty_dir() {
    let tmp = tempfile::TempDir::new().unwrap();
    let workspace = tmp.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let entries = discover_tsconfigs(&workspace);
    assert!(
        entries.is_empty(),
        "should return empty for dir without tsconfigs"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// parse_tsconfig_json / load_compiler_options
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn parse_base_url() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.json"),
        r#"{ "compilerOptions": { "baseUrl": "." } }"#,
    )
    .unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let opts = load_compiler_options(&ws, &tsconfig_path);
    assert!(opts.base_url.is_some(), "should extract baseUrl");
    let base = opts.base_url.unwrap();
    // baseUrl should be resolved to absolute path
    assert!(!base.is_empty());
    // Negative: no paths should be extracted
    assert!(opts.paths.is_empty(), "no paths in this config");
}

#[test]
fn parse_paths() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.json"),
        r#"{ "compilerOptions": { "baseUrl": ".", "paths": { "@/*": ["./src/*"] } } }"#,
    )
    .unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let opts = load_compiler_options(&ws, &tsconfig_path);
    assert_eq!(opts.paths.len(), 1, "should extract one path mapping");
    assert_eq!(opts.paths[0].0, "@/*");
    assert_eq!(opts.paths[0].1.len(), 1);
    assert!(
        opts.paths[0].1[0].contains("src"),
        "path target should contain src"
    );
}

#[test]
fn parse_extends_inherits_options() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.base.json"),
        r#"{ "compilerOptions": { "baseUrl": ".", "paths": { "@/*": ["./src/*"] } } }"#,
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.json"),
        r#"{ "extends": "./tsconfig.base.json" }"#,
    )
    .unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let opts = load_compiler_options(&ws, &tsconfig_path);
    assert!(
        opts.base_url.is_some(),
        "should inherit baseUrl from extends"
    );
    assert_eq!(opts.paths.len(), 1, "should inherit paths from extends");
}

#[test]
fn type_packages_are_inherited_until_a_configuration_names_its_own() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    let configurations: [(&str, &str, &[&str]); 7] = [
        (
            "silent",
            r#"{ "compilerOptions": { "strict": true } }"#,
            &[],
        ),
        (
            "base",
            r#"{ "compilerOptions": { /* used */ "types": ["node", "vite/client"] } }"#,
            &["node", "vite/client"],
        ),
        (
            "other",
            r#"{ "compilerOptions": { "types": ["vitest"] } }"#,
            &["vitest"],
        ),
        (
            "inherits",
            r#"{ "extends": "./base.json", "compilerOptions": { "strict": true } }"#,
            &["node", "vite/client"],
        ),
        (
            "last-base-wins",
            r#"{ "extends": ["./base.json", "./other.json"] }"#,
            &["vitest"],
        ),
        (
            "a-silent-base-does-not-count",
            r#"{ "extends": ["./base.json", "./silent.json"] }"#,
            &["node", "vite/client"],
        ),
        (
            "names-none",
            r#"{ "extends": "./base.json", "compilerOptions": { "types": [] } }"#,
            &[],
        ),
    ];
    let path = |name: &str| tmp.path().join(format!("{name}.json"));
    for (name, text, _) in configurations {
        std::fs::write(path(name), text).unwrap();
    }
    for (name, _, expected) in configurations {
        let config = path(name).to_string_lossy().replace('\\', "/");
        assert_eq!(load_type_packages(&ws, &config), expected, "{name}");
    }
}

/// A configuration that many others extend is read and parsed once, whether or
/// not it sets the option, and what its own depth leaves out on a long way to it
/// is found on a short one.
#[test]
fn a_lookup_reads_each_configuration_once() {
    use std::sync::Mutex;

    let mut files = std::collections::BTreeMap::new();
    // 11,111 ways lead from the first of these to the others.
    for at in 0..5 {
        let next = vec![format!("\"./wide{}.json\"", at + 1); 10].join(",");
        let text = format!(r#"{{ "extends": [{next}] }}"#);
        files.insert(&*format!("/ws/wide{at}.json").leak(), &*text.leak());
    }
    files.insert("/ws/wide5.json", "{}");
    // The last base is looked at first, and leads to `low` at the last depth.
    files.insert(
        "/ws/deep0.json",
        r#"{ "extends": ["./low.json", "./deep1.json"] }"#,
    );
    for at in 1..MAX_TSCONFIG_EXTENDS_DEPTH {
        let next = match at + 1 {
            MAX_TSCONFIG_EXTENDS_DEPTH => "low".to_owned(),
            next => format!("deep{next}"),
        };
        let text = format!(r#"{{ "extends": "./{next}.json" }}"#);
        files.insert(&*format!("/ws/deep{at}.json").leak(), &*text.leak());
    }
    files.insert("/ws/low.json", r#"{ "extends": "./base.json" }"#);
    files.insert(
        "/ws/base.json",
        r#"{ "compilerOptions": { "types": ["node"] } }"#,
    );
    let ws = Reader {
        files,
        reads: Mutex::default(),
    };
    let expected: [(&str, &[&str], usize); 2] = [("wide0", &[], 6), ("deep0", &["node"], 10)];
    for (name, packages, configurations) in expected {
        let found = load_type_packages(&ws, &format!("/ws/{name}.json"));
        assert_eq!(found, packages, "{name}");
        let mut reads = std::mem::take(&mut *ws.reads.lock().unwrap());
        reads.sort();
        let all = reads.len();
        reads.dedup();
        assert_eq!(
            (all, reads.len()),
            (configurations, configurations),
            "{name}"
        );
    }
}

#[test]
fn only_the_oldest_module_resolutions_prefer_declarations_to_aliased_code() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    let configurations = [
        (
            "node",
            r#"{ "compilerOptions": { "moduleResolution": "Node" } }"#,
            true,
        ),
        ("inherits", r#"{ "extends": "./node.json" }"#, true),
        (
            "names-its-own",
            r#"{ "extends": "./node.json", "compilerOptions": { "moduleResolution": "bundler" } }"#,
            false,
        ),
        ("names-none", "{}", false),
        (
            "follows-its-module",
            r#"{ "compilerOptions": { "module": "AMD" } }"#,
            true,
        ),
        (
            "inherits-its-module",
            r#"{ "extends": "./follows-its-module.json" }"#,
            true,
        ),
        (
            "has-a-newer-module",
            r#"{ "compilerOptions": { "module": "commonjs" } }"#,
            false,
        ),
        (
            "names-both",
            r#"{ "compilerOptions": { "module": "amd", "moduleResolution": "bundler" } }"#,
            false,
        ),
    ];
    let path = |name: &str| tmp.path().join(format!("{name}.json"));
    for (name, text, _) in configurations {
        std::fs::write(path(name), text).unwrap();
    }
    for (name, _, expected) in configurations {
        let config = path(name).to_string_lossy().replace('\\', "/");
        let found = prefers_declarations_to_aliased_code(&ws, &config);
        assert_eq!(found, expected, "{name}");
    }
}

#[test]
fn parse_allow_importing_ts_extensions_inherits_and_explicit_false_overrides() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.base.json"),
        r#"{ "compilerOptions": { "allowImportingTsExtensions": true } }"#,
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.inherit.json"),
        r#"{ "extends": "./tsconfig.base.json" }"#,
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.override.json"),
        r#"{
            "extends": "./tsconfig.base.json",
            "compilerOptions": { "allowImportingTsExtensions": false }
        }"#,
    )
    .unwrap();

    let inherit_path = tmp
        .path()
        .join("tsconfig.inherit.json")
        .to_string_lossy()
        .replace('\\', "/");
    let override_path = tmp
        .path()
        .join("tsconfig.override.json")
        .to_string_lossy()
        .replace('\\', "/");

    assert!(
        load_compiler_options(&ws, &inherit_path).allow_importing_ts_extensions,
        "the effective option should inherit through extends"
    );
    assert!(
        !load_compiler_options(&ws, &override_path).allow_importing_ts_extensions,
        "an explicit false must override inherited true"
    );
}

#[test]
fn parse_extends_override() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.base.json"),
        r#"{ "compilerOptions": { "baseUrl": ".", "paths": { "@/*": ["./lib/*"] } } }"#,
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.json"),
        r#"{ "extends": "./tsconfig.base.json", "compilerOptions": { "paths": { "@/*": ["./src/*"] } } }"#,
    )
    .unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let opts = load_compiler_options(&ws, &tsconfig_path);
    let expected = normalize_canonical_id(&normalize_path_buf(&tmp.path().join("src/*")));
    assert_eq!(opts.paths, vec![("@/*".to_string(), vec![expected])]);
}

#[test]
fn parse_nonexistent_file() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let opts = load_compiler_options(&ws, "/nonexistent/tsconfig.json");
    assert!(opts.base_url.is_none());
    assert!(opts.paths.is_empty());
}

// ═══════════════════════════════════════════════════════════════════════════
// load_project_membership
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn membership_match_all_when_no_filters() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.json"),
        r#"{ "compilerOptions": {} }"#,
    )
    .unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let membership = load_project_membership(&ws, &tsconfig_path);
    assert!(
        matches!(membership, ProjectMembership::MatchAll),
        "should be MatchAll when no files/include/exclude"
    );
}

#[test]
fn membership_with_include() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.json"),
        r#"{ "include": ["src/**/*"] }"#,
    )
    .unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let membership = load_project_membership(&ws, &tsconfig_path);
    match membership {
        ProjectMembership::IncludeExclude { include, .. } => {
            assert!(!include.is_empty(), "should have include patterns");
            assert!(
                include[0].contains("src"),
                "include pattern should contain src"
            );
        }
        ProjectMembership::MatchAll => panic!("should be IncludeExclude, not MatchAll"),
    }
}

#[test]
fn membership_with_exclude() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.json"),
        r#"{ "exclude": ["node_modules"] }"#,
    )
    .unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let membership = load_project_membership(&ws, &tsconfig_path);
    match membership {
        ProjectMembership::IncludeExclude { exclude, .. } => {
            assert!(!exclude.is_empty(), "should have exclude patterns");
        }
        ProjectMembership::MatchAll => panic!("should be IncludeExclude"),
    }
}

#[test]
fn exclude_only_carries_the_default_include() {
    // A tsconfig with ONLY `exclude` (no `files`, no `include`) must keep
    // TypeScript's implicit default `**/*` include MINUS the excludes. The
    // producer (`load_project_membership_inner`) models the default include
    // EXPLICITLY: when neither `files` nor `include` is present, the produced
    // membership carries the default `{dir}/**/*` include glob.
    //
    // DISCRIMINATING: an exclude-only config used to produce
    // `IncludeExclude { include: [], .. }` (empty include) ⇒ it owned NOTHING;
    // this asserts a NON-EMPTY default include is synthesized.
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.json"),
        r#"{ "exclude": ["dist"] }"#,
    )
    .unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let membership = load_project_membership(&ws, &tsconfig_path);
    match membership {
        ProjectMembership::IncludeExclude {
            files,
            include,
            exclude,
        } => {
            assert!(
                files.is_empty(),
                "an exclude-only config declares no `files`"
            );
            assert!(
                !include.is_empty(),
                "an exclude-only config must carry the implicit default `**/*` include \
                 (was empty before the fix ⇒ owned nothing)"
            );
            assert!(
                include.iter().any(|g| g.ends_with("/**/*")),
                "the synthesized default include must be the `**/*` glob, got {include:?}"
            );
            assert!(!exclude.is_empty(), "the explicit exclude is preserved");
        }
        ProjectMembership::MatchAll => panic!("should be IncludeExclude (has an exclude key)"),
    }
}

/// A package leaf that only adds `compilerOptions.paths` and `extends` an
/// exclude-only monorepo base must synthesize its default include under the
/// **package** directory — not inherit a monorepo-wide `**/*` baked at the
/// base's frame. TypeScript's implicit default include is a property of the
/// FINAL config file's directory, never of an `extends` ancestor's; the old
/// mid-chain synthesis made every paths-only package leaf claim the whole
/// repo and win `@/*` path resolution with the wrong (repo-root) package
/// root.
#[test]
fn package_leaf_extending_exclude_only_base_gets_package_local_default_include() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path();
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{ "exclude": ["dist", "node_modules"] }"#,
    )
    .unwrap();
    let pkg = root.join("packages/icons");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(
        pkg.join("tsconfig.json"),
        r#"{
          "extends": "../../tsconfig.json",
          "compilerOptions": {
            "paths": { "@/*": ["./src/*"] }
          }
        }"#,
    )
    .unwrap();

    let leaf = pkg
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    // Compare against the package root in the workspace's own canonical form
    // (drive-case + separators), the same coordinate system the synthesized
    // include entries carry, so `starts_with` holds on every platform — a raw
    // `tmp.path()` keeps the OS drive-letter casing (`C:`) while resolver output
    // is lowercase-drive (`c:`), which byte-differs only on Windows.
    let pkg_root = verter_span::path::canonicalize_path(&pkg.to_string_lossy()).replace('\\', "/");
    let membership = load_project_membership(&ws, &leaf);
    match membership {
        ProjectMembership::IncludeExclude {
            include, exclude, ..
        } => {
            assert!(
                !include.is_empty(),
                "paths-only leaf must still get a default include"
            );
            // Every include path is under the package directory (not monorepo root).
            for g in &include {
                assert!(
                    g.starts_with(&pkg_root),
                    "include entry {g} must be under package root {pkg_root}, \
                     not the extends ancestor's directory"
                );
            }
            // The base's excludes still subtract (declared at the base frame,
            // resolved against the base's directory).
            assert!(
                !exclude.is_empty(),
                "the inherited exclude entries are preserved"
            );
        }
        ProjectMembership::MatchAll => {
            panic!("paths-only leaf inheriting exclude should be IncludeExclude, not MatchAll")
        }
    }
}

/// Deliberate-decision pin: a chain that declares NO membership key anywhere
/// (`files`/`include`/`exclude` all absent — here a paths-only leaf extending
/// a compilerOptions-only base) stays `MatchAll`. The leaf default-include
/// synthesis is keyed on membership INTENT (an exclude declared somewhere in
/// the chain), so moving it to the leaf frame must not flip the key-less
/// chain out of `MatchAll` (downstream, `membership_to_spec` already scopes
/// `MatchAll` to the project root with the TS default excludes).
#[test]
fn key_less_extends_chain_stays_match_all() {
    let membership = membership_from_extends(
        r#"{ "compilerOptions": { "strict": true } }"#,
        r#"{ "extends": "./base.json", "compilerOptions": { "paths": { "@/*": ["./src/*"] } } }"#,
    );
    assert!(
        matches!(membership, ProjectMembership::MatchAll),
        "a chain with no files/include/exclude anywhere must stay MatchAll, got {membership:?}"
    );
}

/// Deliberate-decision pin: a missing/unreadable tsconfig keeps the blanket
/// `MatchAll` fallback (nothing declared anywhere — same contract as before
/// the leaf-scoped default-include move; `membership_to_spec` scopes it to
/// the project root downstream).
#[test]
fn missing_config_membership_stays_match_all() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let membership = load_project_membership(&ws, "/nonexistent/tsconfig.json");
    assert!(
        matches!(membership, ProjectMembership::MatchAll),
        "a missing config must stay MatchAll, got {membership:?}"
    );
}

#[test]
fn explicit_empty_files_does_not_synthesize_default_include() {
    // An EXPLICIT `"files": []` (solution-style, owns
    // nothing but its references) must stay DISTINCT from "no files key at all".
    // `has_files` is true here, so NO default include is synthesized — the
    // include stays empty (owns nothing but references).
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(tmp.path().join("tsconfig.json"), r#"{ "files": [] }"#).unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let membership = load_project_membership(&ws, &tsconfig_path);
    match membership {
        ProjectMembership::IncludeExclude { files, include, .. } => {
            assert!(files.is_empty(), "explicit `files: []` is empty");
            assert!(
                include.is_empty(),
                "an explicit `files: []` must NOT synthesize a default include \
                 (it owns nothing but its references), got {include:?}"
            );
        }
        ProjectMembership::MatchAll => {
            panic!("an explicit `files` key must produce IncludeExclude, not MatchAll")
        }
    }
}

/// Write `base.json` + `tsconfig.json` (which `extends` it) into a temp dir and
/// return the produced membership for the child. Mirrors the single-file temp
/// pattern above but exercises the `extends` inheritance path.
fn membership_from_extends(base_body: &str, child_body: &str) -> ProjectMembership {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(tmp.path().join("base.json"), base_body).unwrap();
    std::fs::write(tmp.path().join("tsconfig.json"), child_body).unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    load_project_membership(&ws, &tsconfig_path)
}

#[test]
fn inherited_explicit_empty_files_does_not_synthesize_default_include() {
    // An `extends` base that declares an EXPLICIT `"files": []` (solution-style,
    // owns nothing but its references) must keep that distinction across
    // inheritance: the child (which adds only `exclude`) must NOT synthesize a
    // default `**/*` include and must own NOTHING but references.
    //
    // DISCRIMINATING: the inner recursion inherits only the files/include/exclude
    // VECTORS, not whether an ancestor DECLARED `files`/`include`. A base with no
    // membership keys inherits as `MatchAll` ⇒ `(empty, empty, empty)`, which is
    // byte-indistinguishable from a base that declared `files: []`. So before the
    // fix this WRONGLY synthesized `{dir}/**/*` and owned `src/Foo.vue`.
    let membership = membership_from_extends(
        r#"{ "files": [] }"#,
        r#"{ "extends": "./base.json", "exclude": ["dist"] }"#,
    );
    match membership {
        ProjectMembership::IncludeExclude {
            files,
            include,
            exclude,
        } => {
            assert!(files.is_empty(), "inherited explicit `files: []` is empty");
            assert!(
                include.is_empty(),
                "an inherited explicit `files: []` must NOT synthesize a default include \
                 (it owns nothing but its references), got {include:?}"
            );
            assert!(
                !exclude.is_empty(),
                "the child's explicit exclude is preserved"
            );
        }
        ProjectMembership::MatchAll => {
            panic!("an inherited explicit `files` key must produce IncludeExclude, not MatchAll")
        }
    }
}

#[test]
fn inherited_explicit_empty_include_does_not_synthesize_default_include() {
    // Sibling of the above for an inherited EXPLICIT `"include": []`. Same root
    // cause, same fix: inherited declared-but-empty `include` must suppress the
    // default-include synthesis.
    let membership = membership_from_extends(
        r#"{ "include": [] }"#,
        r#"{ "extends": "./base.json", "exclude": ["dist"] }"#,
    );
    match membership {
        ProjectMembership::IncludeExclude {
            files,
            include,
            exclude,
        } => {
            assert!(files.is_empty(), "no files key anywhere in the chain");
            assert!(
                include.is_empty(),
                "an inherited explicit `include: []` must NOT synthesize a default include \
                 (it owns nothing but its references), got {include:?}"
            );
            assert!(
                !exclude.is_empty(),
                "the child's explicit exclude is preserved"
            );
        }
        ProjectMembership::MatchAll => {
            panic!("an inherited explicit `include` key must produce IncludeExclude, not MatchAll")
        }
    }
}

#[test]
fn inherited_real_include_still_owns_default_via_inheritance() {
    // Regression guard for the fix: an `extends` base that declares a REAL
    // (non-empty) `include` must still propagate that include to the child — the
    // child does NOT synthesize a default include (the inherited include is the
    // effective set), and the inherited include is what owns files.
    let membership = membership_from_extends(
        r#"{ "include": ["src"] }"#,
        r#"{ "extends": "./base.json", "exclude": ["dist"] }"#,
    );
    match membership {
        ProjectMembership::IncludeExclude {
            files,
            include,
            exclude,
        } => {
            assert!(files.is_empty(), "no files key anywhere in the chain");
            assert_eq!(
                include.len(),
                1,
                "the inherited REAL `include` (`src`) is preserved, not replaced by a \
                 synthesized default, got {include:?}"
            );
            assert!(
                include[0].ends_with("/src/**/*"),
                "the inherited include points at the base's `src` (the real declared \
                 include, NOT the bare-`**/*` synthesized default), got {include:?}"
            );
            assert!(
                !exclude.is_empty(),
                "the child's explicit exclude is preserved"
            );
        }
        ProjectMembership::MatchAll => {
            panic!("should be IncludeExclude (has an inherited include)")
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// load_project_references
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn references_from_solution_style() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    let app_dir = tmp.path().join("app");
    std::fs::create_dir_all(&app_dir).unwrap();
    std::fs::write(app_dir.join("tsconfig.json"), "{}").unwrap();

    std::fs::write(
        tmp.path().join("tsconfig.json"),
        r#"{ "references": [{ "path": "./app" }] }"#,
    )
    .unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let refs = load_project_references(&ws, &tsconfig_path);
    assert_eq!(refs.len(), 1, "should find 1 reference");
    assert!(
        refs[0].contains("app") && refs[0].ends_with("tsconfig.json"),
        "reference should point to app/tsconfig.json, got: {}",
        refs[0]
    );
}

#[test]
fn references_empty_when_none() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.json"),
        r#"{ "compilerOptions": {} }"#,
    )
    .unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let refs = load_project_references(&ws, &tsconfig_path);
    assert!(refs.is_empty(), "should be empty when no references");
}

// ═══════════════════════════════════════════════════════════════════════════
// normalize_path_buf
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn normalize_path_collapses_dots() {
    let result = normalize_path_buf(Path::new("/project/./src/../lib"));
    assert_eq!(result.replace('\\', "/"), "/project/lib");
}

// ═══════════════════════════════════════════════════════════════════════════
// resolve_tsconfig_extends
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn resolve_relative_extends() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(tmp.path().join("tsconfig.base.json"), "{}").unwrap();

    let tsconfig_dir = tmp.path().to_string_lossy().replace('\\', "/");
    let resolved = resolve_tsconfig_extends(&ws, &tsconfig_dir, "./tsconfig.base.json");
    assert!(resolved.is_some(), "should resolve relative extends");
}

#[test]
fn resolve_extends_adds_json_extension() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    // with_extension("json") replaces the last extension, so
    // `./base` becomes `./base.json` (which is what we want to find)
    std::fs::write(tmp.path().join("base.json"), "{}").unwrap();

    let tsconfig_dir = tmp.path().to_string_lossy().replace('\\', "/");
    let resolved = resolve_tsconfig_extends(&ws, &tsconfig_dir, "./base");
    assert!(resolved.is_some(), "should try .json extension");
    assert!(
        resolved.unwrap().ends_with("base.json"),
        "should resolve to base.json"
    );
}

#[test]
fn resolve_extends_nonexistent() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    let tsconfig_dir = tmp.path().to_string_lossy().replace('\\', "/");
    let resolved = resolve_tsconfig_extends(&ws, &tsconfig_dir, "./nonexistent");
    assert!(
        resolved.is_none(),
        "should return None for nonexistent extends"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// raw_paths_json inheritance
// ═══════════════════════════════════════════════════════════════════════════

/// Child inherits baseUrl from base, overrides paths → must use base's baseUrl.
#[test]
fn raw_paths_json_inherits_base_url_when_child_overrides_paths() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();

    // Base: defines baseUrl
    std::fs::write(
        tmp.path().join("tsconfig.base.json"),
        r#"{ "compilerOptions": { "baseUrl": ".", "paths": { "@old/*": ["old/*"] } } }"#,
    )
    .unwrap();

    // Child: extends base, overrides paths but NOT baseUrl
    std::fs::write(
        tmp.path().join("tsconfig.json"),
        r#"{ "extends": "./tsconfig.base.json", "compilerOptions": { "paths": { "@/*": ["src/*"] } } }"#,
    )
    .unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let result = raw_paths_json(&ws, &tsconfig_path);
    let (base_url, paths) = result.expect("should find paths");

    // baseUrl should come from the base config (resolved to its directory)
    let expected_base =
        verter_session_query::resolution::normalize_canonical_id(&tmp.path().to_string_lossy());
    assert_eq!(
        base_url, expected_base,
        "baseUrl should be inherited from base config, not default to child dir"
    );

    // paths should be the child's override
    let paths_obj = paths.as_object().expect("paths should be an object");
    assert!(
        paths_obj.contains_key("@/*"),
        "should have child's @/* path"
    );
    assert!(
        !paths_obj.contains_key("@old/*"),
        "should NOT have base's @old/* path (child overrides entirely)"
    );
}

/// Child overrides baseUrl but inherits paths → must use child's baseUrl.
#[test]
fn raw_paths_json_child_base_url_overrides_inherited_paths() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    let sub = tmp.path().join("packages/app");
    std::fs::create_dir_all(&sub).unwrap();

    // Base at root: defines paths
    std::fs::write(
        tmp.path().join("tsconfig.base.json"),
        r#"{ "compilerOptions": { "baseUrl": ".", "paths": { "@/*": ["src/*"] } } }"#,
    )
    .unwrap();

    // Child in packages/app: overrides baseUrl, inherits paths
    std::fs::write(
        sub.join("tsconfig.json"),
        r#"{ "extends": "../../tsconfig.base.json", "compilerOptions": { "baseUrl": "." } }"#,
    )
    .unwrap();

    let tsconfig_path = sub
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let result = raw_paths_json(&ws, &tsconfig_path);
    let (base_url, paths) = result.expect("should find paths");

    // baseUrl should be the child's override (packages/app/)
    let expected_base =
        verter_session_query::resolution::normalize_canonical_id(&sub.to_string_lossy());
    assert_eq!(
        base_url, expected_base,
        "baseUrl should be child's override, not base's"
    );

    // paths should be inherited from base
    let paths_obj = paths.as_object().expect("paths should be an object");
    assert!(
        paths_obj.contains_key("@/*"),
        "should have inherited @/* path from base"
    );
}

/// Ordered array `extends`: a later base that does not declare `paths`
/// must keep the earlier base's mappings. Mutation: `raw_paths_json_inner`
/// returns an empty object for a config without `paths`, and last-wins
/// assignment replaces the inherited map.
#[test]
fn raw_paths_json_array_extends_preserves_undeclared_paths() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();

    std::fs::write(
        tmp.path().join("with-paths.json"),
        r#"{ "compilerOptions": { "baseUrl": ".", "paths": { "@lib/*": ["lib/*"] } } }"#,
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("no-paths.json"),
        r#"{ "compilerOptions": { "strict": true } }"#,
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.json"),
        r#"{ "extends": ["./with-paths.json", "./no-paths.json"] }"#,
    )
    .unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let (base_url, paths) = raw_paths_json(&ws, &tsconfig_path).expect("should find paths");
    let expected_base =
        verter_session_query::resolution::normalize_canonical_id(&tmp.path().to_string_lossy());
    assert_eq!(
        base_url, expected_base,
        "undeclared later base must keep the earlier baseUrl"
    );
    let paths_obj = paths.as_object().expect("paths should be an object");
    assert!(
        paths_obj.contains_key("@lib/*"),
        "undeclared later base must keep inherited paths, got {paths:?}"
    );
}

/// Later array base that DOES declare `paths` last-wins the map (TypeScript
/// replaces, it does not merge path entries).
#[test]
fn raw_paths_json_array_extends_later_declared_paths_replace() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();

    std::fs::write(
        tmp.path().join("first.json"),
        r#"{ "compilerOptions": { "paths": { "@old/*": ["old/*"] } } }"#,
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("second.json"),
        r#"{ "compilerOptions": { "paths": { "@new/*": ["new/*"] } } }"#,
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("tsconfig.json"),
        r#"{ "extends": ["./first.json", "./second.json"] }"#,
    )
    .unwrap();

    let tsconfig_path = tmp
        .path()
        .join("tsconfig.json")
        .to_string_lossy()
        .replace('\\', "/");
    let (_, paths) = raw_paths_json(&ws, &tsconfig_path).expect("should find paths");
    let paths_obj = paths.as_object().expect("paths should be an object");
    assert!(
        paths_obj.contains_key("@new/*"),
        "later declared paths must win"
    );
    assert!(
        !paths_obj.contains_key("@old/*"),
        "later declared paths replace earlier mappings entirely"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// discover_tsconfigs — descent pruning
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn discover_tsconfigs_skips_node_modules_and_dot_dirs() {
    // Anchors the prune-at-descent contract that replaced the glob walk.
    //
    // Pre-fix the function used `glob::glob("**/tsconfig.json")` which
    // descended into every directory before post-filtering. Against any
    // real PNPM-managed `node_modules` (where each `.pnpm/<pkg>/node_modules`
    // contains symlinks back into `.pnpm/`) the walk fanned out
    // exponentially and never terminated.
    //
    // Post-fix the function uses `walkdir::WalkDir` with
    // `follow_links(false)` and a `filter_entry` that prunes descent
    // into `node_modules` and any directory whose name starts with
    // `.`. This test pins those two prunes by placing one tsconfig.json
    // inside each forbidden directory and asserting they are absent
    // from the discovered set, while the user-source tsconfigs are
    // present.
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();

    let touch = |rel: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{}").unwrap();
    };

    // User-source: must be discovered.
    touch("tsconfig.json");
    touch("src/tsconfig.app.json");
    touch("packages/lib/tsconfig.json");

    // Forbidden subtrees: must be skipped.
    touch("node_modules/foo/tsconfig.json");
    touch("node_modules/.pnpm/bar/node_modules/bar/tsconfig.json");
    touch(".nuxt/tsconfig.json");
    touch(".git/tsconfig.json");
    touch(".pnpm-store/tsconfig.json");

    // Nested user-source one level inside a non-forbidden dir.
    touch("apps/web/tsconfig.build.json");

    let entries = super::discover_tsconfigs(root);
    let mut paths: Vec<String> = entries.into_iter().map(|e| e.path).collect();
    paths.sort();

    let normalized_root = root.to_string_lossy().replace('\\', "/");
    let expected = vec![
        format!("{normalized_root}/apps/web/tsconfig.build.json"),
        format!("{normalized_root}/packages/lib/tsconfig.json"),
        format!("{normalized_root}/src/tsconfig.app.json"),
        format!("{normalized_root}/tsconfig.json"),
    ];
    let mut expected = expected;
    expected.sort();

    assert_eq!(
        paths, expected,
        "discover_tsconfigs must skip node_modules + dot-dirs at descent",
    );
}

#[test]
fn discover_tsconfigs_matches_tsconfig_and_jsconfig_named_files() {
    // Pin the filename predicate: `tsconfig.json`, `tsconfig.<suffix>.json`,
    // and the JavaScript project config `jsconfig.json` are matched; anything
    // else is not. `jsconfig.json` is the configured-project authority for
    // JS-only trees (tsserver/tsgo honor it natively); a carrier under a
    // jsconfig-only directory must resolve a configured owner (D7).
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let touch = |rel: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{}").unwrap();
    };
    touch("tsconfig.json");
    touch("tsconfig.app.json");
    touch("tsconfig.node.test.json");
    touch("js-only/jsconfig.json");
    // Negative: similar names that must NOT match.
    touch("jsconfig.app.json"); // no suffixed jsconfig variants exist
    touch("tsconfig.txt");
    touch("a-tsconfig.json"); // filename does not start with `tsconfig.`
    touch("tsconfigjson"); // missing dot before extension
    touch("subdir/tsconfig.json");

    let entries = super::discover_tsconfigs(root);
    let mut paths: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
    paths.sort();
    let file_name = |path: &str| {
        std::path::Path::new(path)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    assert!(
        paths.iter().any(|p| file_name(p) == "jsconfig.json"),
        "jsconfig.json must be discovered as a configured project: {paths:?}",
    );
    assert!(
        !paths.iter().any(|p| file_name(p) == "jsconfig.app.json"),
        "suffixed jsconfig variants must NOT match: {paths:?}",
    );
    let mut names: Vec<String> = paths.iter().map(|p| file_name(p)).collect();
    names.sort();
    names.dedup();
    let expected: Vec<String> = vec![
        "jsconfig.json".into(),
        "tsconfig.app.json".into(),
        "tsconfig.json".into(),
        "tsconfig.node.test.json".into(),
    ];
    assert_eq!(
        names, expected,
        "must match tsconfig[.suffix].json and jsconfig.json files"
    );
    assert_eq!(
        entries
            .iter()
            .filter(|e| e.path.contains("tsconfig.json"))
            .count(),
        2, // root/tsconfig.json + subdir/tsconfig.json
        "should find both root and nested user-source tsconfig.json",
    );
}

#[test]
fn discover_tsconfigs_prefers_tsconfig_json_over_jsconfig_json_in_the_same_directory() {
    // TypeScript ignores a `jsconfig.json` sitting next to a `tsconfig.json`;
    // discovering both would make every file in the directory multiply-owned
    // (Ambiguous) and fail every carrier feature closed.
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    std::fs::write(root.join("tsconfig.json"), "{}").unwrap();
    std::fs::write(root.join("jsconfig.json"), "{}").unwrap();
    std::fs::create_dir_all(root.join("js-only")).unwrap();
    std::fs::write(root.join("js-only").join("jsconfig.json"), "{}").unwrap();

    let entries = super::discover_tsconfigs(root);
    let mut paths: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
    paths.sort();
    assert_eq!(
        paths.len(),
        2,
        "same-dir jsconfig must be suppressed, standalone jsconfig kept: {paths:?}"
    );
    assert!(paths
        .iter()
        .any(|p| p.ends_with("/tsconfig.json") || p.ends_with("\\tsconfig.json")));
    assert!(paths.iter().any(|p| p.contains("js-only")));
    assert!(
        !paths.iter().any(
            |p| (p.ends_with("/jsconfig.json") || p.ends_with("\\jsconfig.json"))
                && !p.contains("js-only")
        ),
        "the jsconfig next to a tsconfig.json must not be discovered: {paths:?}"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// has_configured_ts_project_anywhere — the bounded owned-tsgo spawn precondition
// ═══════════════════════════════════════════════════════════════════════════

/// A root-only owned-startup gate — a configured project exists ONLY IFF
/// `<root>/tsconfig.json` is a file. Replicated locally as the DISCRIMINATOR baseline:
/// the packages-only monorepo the bounded precondition must accept is EXACTLY the
/// layout a root-only gate rejects, so asserting both on the same fixture proves the
/// precondition is not root-only.
fn root_only_gate(root: &std::path::Path) -> bool {
    root.join("tsconfig.json").is_file()
}

/// DISCRIMINATING: a mainstream monorepo whose configs live only at
/// `packages/*/tsconfig.json` (NO root `tsconfig.json`) HAS a configured project,
/// so the bounded precondition accepts it — while the OLD root-only gate rejected
/// it (the bug this closes). The two assertions on the SAME fixture prove the new
/// behaviour is not root-only behaviour.
#[test]
fn has_configured_ts_project_anywhere_accepts_packages_only_monorepo() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let touch = |rel: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{}").unwrap();
    };
    // A packages-only monorepo: configs live under packages/*, NEVER at the root.
    touch("packages/app/tsconfig.json");
    touch("packages/lib/tsconfig.json");
    // A README at the root so the root dir is non-empty but carries no tsconfig.
    touch("README.md");

    // The OLD root-only gate REJECTS this layout (no `<root>/tsconfig.json`) — the
    // exact bug: a valid monorepo yields NO owned tsgo provider.
    assert!(
        !root_only_gate(root),
        "sanity: the root-only gate rejects a packages-only monorepo (the bug)"
    );
    // The bounded precondition ACCEPTS it — at least one configured project exists.
    assert!(
        super::has_configured_ts_project_anywhere(root),
        "a packages/*/tsconfig.json-only monorepo HAS a configured project, so the \
         owned-tsgo spawn precondition must accept it"
    );
}

/// A workspace with NO `tsconfig.json` anywhere has NO configured project — the
/// precondition returns false (owned tsgo fails closed by NOT spawning, never a
/// config-less inferred project).
#[test]
fn has_configured_ts_project_anywhere_rejects_workspace_with_no_tsconfig() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let touch = |rel: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "x").unwrap();
    };
    touch("src/index.ts");
    touch("packages/app/src/main.ts");
    touch("package.json");

    assert!(
        !super::has_configured_ts_project_anywhere(root),
        "a workspace with no tsconfig anywhere has no configured project"
    );
    // A root-only gate agrees here (no root tsconfig) — this case is not the discriminator.
    assert!(!root_only_gate(root));
}

/// A JS-only workspace configured by `jsconfig.json` (the JavaScript project
/// config tsserver/tsgo honor natively) HAS a configured project: owned tsgo
/// must spawn and bind its carriers (D7 — a jsconfig-only tree is not an
/// inferred project).
#[test]
fn has_configured_ts_project_anywhere_accepts_jsconfig_only_workspace() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let touch = |rel: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{}").unwrap();
    };
    touch("jsconfig.json");
    touch("src/main.js");

    assert!(
        super::has_configured_ts_project_anywhere(root),
        "a jsconfig.json-only workspace HAS a configured JS project"
    );
}

/// The precondition prunes `node_modules` + `.git` + framework-GENERATED dot-dirs
/// (like `.nuxt`) at descent: a workspace whose ONLY tsconfig lives inside
/// `node_modules` (a package-manager artifact) or a generated `.nuxt` build dir has NO
/// authored configured project, so it is rejected. The prune is NARROW — it does NOT
/// exclude a bare authored package name (see
/// `has_configured_ts_project_anywhere_accepts_bare_build_output_named_package_dirs`)
/// nor an authored dot config dir (see
/// `has_configured_ts_project_anywhere_accepts_authored_dot_dir_config`).
#[test]
fn has_configured_ts_project_anywhere_prunes_node_modules_git_and_generated_dot_dirs() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let touch = |rel: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{}").unwrap();
    };
    // The ONLY tsconfigs live in pruned subtrees — none is an authored project.
    touch("node_modules/some-dep/tsconfig.json");
    touch("node_modules/.pnpm/x/node_modules/x/tsconfig.json");
    touch(".git/tsconfig.json");
    touch(".nuxt/tsconfig.json");
    touch("src/main.ts");

    assert!(
        !super::has_configured_ts_project_anywhere(root),
        "a tsconfig only inside node_modules / .git / a generated dot-dir (.nuxt) is not \
         an authored configured project — the precondition prunes those subtrees and \
         rejects the workspace"
    );

    // But a real authored config UNDER a non-pruned dir (alongside the pruned ones)
    // IS found — proving the prune does not over-reject.
    touch("apps/web/tsconfig.json");
    assert!(
        super::has_configured_ts_project_anywhere(root),
        "an authored packages/apps tsconfig outside node_modules must be found"
    );
}

/// DISCRIMINATING: an AUTHORED config dir whose name starts with `.` but is NOT a
/// framework-GENERATED dir — e.g. `.storybook/tsconfig.json` — IS an authored
/// configured project, so the precondition accepts a workspace whose ONLY config lives
/// there. The OLD all-dot-dirs prune REJECTED it (rejecting a workspace whose only
/// configured project is under a dot-dir — the bug this closes), while a
/// `node_modules`-only tsconfig stays pruned. The two assertions on sibling fixtures
/// prove the prune is narrowed to node_modules + `.git` + generated dot-dirs, NOT
/// every dot-directory.
#[test]
fn has_configured_ts_project_anywhere_accepts_authored_dot_dir_config() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let touch = |rel: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{}").unwrap();
    };
    // The ONLY authored config lives under `.storybook` (an authored tooling dir, NOT a
    // framework-generated dot-dir).
    touch(".storybook/tsconfig.json");
    touch("src/main.ts");

    // A root-only gate rejects it (no `<root>/tsconfig.json`), and the OLD all-dot-dirs
    // prune ALSO rejected it — the bug: a `.storybook`-configured workspace yielded NO
    // owned tsgo provider even though it HAS a configured project.
    assert!(
        !root_only_gate(root),
        "sanity: the root-only gate rejects a `.storybook`-only workspace"
    );
    assert!(
        super::has_configured_ts_project_anywhere(root),
        "an authored `.storybook/tsconfig.json` is a configured project — the narrowed \
         prune (node_modules + .git + generated dot-dirs, NOT every dot-dir) must \
         accept it"
    );

    // The DISCRIMINATOR sibling: a workspace whose ONLY tsconfig lives in `node_modules`
    // is still pruned (a package-manager artifact, never an authored project).
    let tmp_nm = tempfile::tempdir().expect("tempdir");
    let root_nm = tmp_nm.path();
    std::fs::create_dir_all(root_nm.join("node_modules/dep")).unwrap();
    std::fs::write(root_nm.join("node_modules/dep/tsconfig.json"), "{}").unwrap();
    assert!(
        !super::has_configured_ts_project_anywhere(root_nm),
        "a `node_modules`-only tsconfig must still be pruned (never an authored project)"
    );
}

/// DISCRIMINATING: a workspace whose ONLY configured project lives in a BARE (non-dot)
/// authored package directory that happens to share a
/// name with a build-output dir — `packages/build/tsconfig.json`, and likewise `out` /
/// `dist` / `target` / `coverage` — IS a configured project, so the precondition MUST
/// accept it. A prune-by-basename blocklist that pruned those bare names false-negatived
/// this exact layout and reintroduced the "OWNED refuses to spawn" bug (a spawn
/// precondition must err toward SPAWNING; the per-query `BoundProject` gate is the real
/// authority). RED against the bare-name blocklist, GREEN after narrowing the prune to
/// `node_modules` + `.git` + generated dot-dirs only.
#[test]
fn has_configured_ts_project_anywhere_accepts_bare_build_output_named_package_dirs() {
    // Every one of these was in the pre-fix prune-by-basename blocklist, yet each is a
    // legitimate authored package name a carrier can bind to.
    for pkg in ["build", "out", "dist", "target", "coverage"] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        let cfg = root.join("packages").join(pkg).join("tsconfig.json");
        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        std::fs::write(&cfg, "{}").unwrap();
        // A README at the root so the tree is non-empty but carries no root tsconfig.
        std::fs::write(root.join("README.md"), "x").unwrap();

        // No root tsconfig ⇒ a root-only gate rejects it; the narrowed precondition accepts.
        assert!(
            !root_only_gate(root),
            "sanity: no root tsconfig for the `packages/{pkg}` fixture"
        );
        assert!(
            super::has_configured_ts_project_anywhere(root),
            "a bare authored `packages/{pkg}/tsconfig.json` IS a configured project — the \
             prune must NOT exclude an ambiguous authored-source name (it did before the \
             fix, false-refusing OWNED spawn)"
        );
    }
}

/// A classic single-root workspace (`<root>/tsconfig.json`) is still accepted —
/// the precondition is a SUPERSET of a root-only gate, never a regression.
#[test]
fn has_configured_ts_project_anywhere_still_accepts_root_tsconfig() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    std::fs::write(root.join("tsconfig.json"), "{}").unwrap();

    assert!(
        root_only_gate(root),
        "sanity: a root-only gate accepts a root tsconfig"
    );
    assert!(
        super::has_configured_ts_project_anywhere(root),
        "a classic single-root workspace is still accepted (a superset of a root-only gate)"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// load_compiler_options — effective type-semantic options through `extends`
// ═══════════════════════════════════════════════════════════════════════════

/// Write `files` (name → JSON) into a temp dir and load the compiler options
/// of `leaf` through the real filesystem workspace.
fn semantic_options_from_files(
    files: &[(&str, &str)],
    leaf: &str,
) -> verter_session_query::resolution::SemanticCompilerOptions {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    let tmp = tempfile::TempDir::new().unwrap();
    for (name, json) in files {
        let path = tmp.path().join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, json).unwrap();
    }
    let leaf_path = tmp.path().join(leaf).to_string_lossy().replace('\\', "/");
    load_compiler_options(&ws, &leaf_path).semantic
}

/// A config declaring no semantic option runs on TypeScript's defaults
/// (the whole `strict` family ON) — including a missing file.
#[test]
fn semantic_options_default_to_typescript_defaults_when_undeclared() {
    let ws = crate::filesystem::FilesystemWorkspace::new(
        crate::filesystem::FilesystemOptions::default(),
    );
    assert_eq!(
        load_compiler_options(&ws, "/nonexistent/tsconfig.json").semantic,
        verter_session_query::resolution::SemanticCompilerOptions::default()
    );
    assert_eq!(
        semantic_options_from_files(
            &[(
                "tsconfig.json",
                r#"{ "compilerOptions": { "baseUrl": "." } }"#
            )],
            "tsconfig.json",
        ),
        verter_session_query::resolution::SemanticCompilerOptions::default()
    );
}

/// The umbrella inherited through `extends` and a member declared on the
/// leaf resolve through ONE rule set: the leaf member overrides the
/// inherited umbrella for itself only, and an inherited umbrella vs. the
/// same values spelled out on a leaf are the SAME effective set.
#[test]
fn semantic_options_inherit_through_extends_with_leaf_members_winning() {
    let base = r#"{ "compilerOptions": { "strict": false, "target": "ES2020" } }"#;

    let inherited = semantic_options_from_files(
        &[
            ("tsconfig.base.json", base),
            ("tsconfig.json", r#"{ "extends": "./tsconfig.base.json" }"#),
        ],
        "tsconfig.json",
    );
    assert!(!inherited.strict_null_checks);
    assert!(!inherited.strict_function_types);
    assert!(!inherited.no_implicit_any);
    assert_eq!(
        inherited.target,
        verter_session_query::resolution::ScriptTarget::Es2020
    );

    let leaf_member = semantic_options_from_files(
        &[
            ("tsconfig.base.json", base),
            (
                "tsconfig.json",
                r#"{ "extends": "./tsconfig.base.json", "compilerOptions": { "strictNullChecks": true } }"#,
            ),
        ],
        "tsconfig.json",
    );
    assert!(
        leaf_member.strict_null_checks,
        "an explicit leaf member overrides the inherited umbrella"
    );
    assert!(
        !leaf_member.strict_function_types,
        "the other members still follow the inherited umbrella"
    );

    let spelled_out = semantic_options_from_files(
        &[(
            "tsconfig.json",
            r#"{ "compilerOptions": {
                "strictNullChecks": false, "strictFunctionTypes": false,
                "strictBindCallApply": false, "strictPropertyInitialization": false,
                "noImplicitAny": false, "noImplicitThis": false,
                "useUnknownInCatchVariables": false, "alwaysStrict": false,
                "target": "es2020"
            } }"#,
        )],
        "tsconfig.json",
    );
    assert_eq!(
        inherited, spelled_out,
        "inherited umbrella and spelled-out members are one effective set"
    );

    let leaf_umbrella_over_base_member = semantic_options_from_files(
        &[
            (
                "tsconfig.base.json",
                r#"{ "compilerOptions": { "strictNullChecks": true } }"#,
            ),
            (
                "tsconfig.json",
                r#"{ "extends": "./tsconfig.base.json", "compilerOptions": { "strict": false } }"#,
            ),
        ],
        "tsconfig.json",
    );
    assert!(
        leaf_umbrella_over_base_member.strict_null_checks,
        "an inherited explicit member is not undone by a nearer umbrella"
    );
}

/// `lib` / `noLib` / `target` / the two non-umbrella type options read
/// through the same layer: `lib` canonicalises to a sorted file-name set
/// and REPLACES an inherited array wholesale; the rest last-wins per key.
#[test]
fn semantic_lib_and_flag_options_parse_and_layer_per_key() {
    let options = semantic_options_from_files(
        &[
            (
                "tsconfig.base.json",
                r#"{ "compilerOptions": { "lib": ["esnext", "webworker"], "noLib": true, "exactOptionalPropertyTypes": true } }"#,
            ),
            (
                "tsconfig.json",
                r#"{ "extends": "./tsconfig.base.json", "compilerOptions": {
                    "lib": ["DOM", "ES6", "dom"], "noLib": false, "noUncheckedIndexedAccess": true
                } }"#,
            ),
        ],
        "tsconfig.json",
    );
    assert_eq!(
        options.lib.as_deref(),
        Some(&["lib.dom.d.ts".to_string(), "lib.es2015.d.ts".to_string()][..]),
        "the leaf `lib` array replaces the inherited one and canonicalises"
    );
    assert!(
        !options.no_lib,
        "an explicit leaf false overrides an inherited true"
    );
    assert!(
        options.exact_optional_property_types,
        "inherited when the leaf is silent"
    );
    assert!(options.no_unchecked_indexed_access);
    assert!(
        options.strict_null_checks,
        "undeclared strict family stays default ON"
    );
}

/// Ordered array `extends`: later bases override earlier declared keys,
/// then the leaf wins. Mutation: `as_str()` on `extends` skips the array
/// and both bases are ignored.
#[test]
fn semantic_options_layer_ordered_array_extends() {
    let options = semantic_options_from_files(
        &[
            (
                "first.json",
                r#"{ "compilerOptions": { "strict": false, "target": "ES2018" } }"#,
            ),
            (
                "second.json",
                r#"{ "compilerOptions": { "strictNullChecks": true, "target": "ES2020" } }"#,
            ),
            (
                "tsconfig.json",
                r#"{ "extends": ["./first.json", "./second.json"], "compilerOptions": { "noImplicitAny": false } }"#,
            ),
        ],
        "tsconfig.json",
    );
    assert!(
        options.strict_null_checks,
        "later array base overrides the earlier umbrella for this member"
    );
    assert!(
        !options.strict_function_types,
        "undeclared members on the later base keep the earlier umbrella"
    );
    assert!(
        !options.no_implicit_any,
        "the leaf declared key wins over both bases"
    );
    assert_eq!(
        options.target,
        verter_session_query::resolution::ScriptTarget::Es2020,
        "later array base last-wins per key"
    );
}

/// A bare package specifier whose `package.json` `tsconfig` field points
/// at a non-root config. Mutation: only `<package>/tsconfig.json` is
/// probed, so the leaf runs on TypeScript defaults instead of the package
/// base.
#[test]
fn semantic_options_resolve_package_tsconfig_field() {
    let options = semantic_options_from_files(
        &[
            (
                "node_modules/pkg-config/package.json",
                r#"{ "name": "pkg-config", "tsconfig": "./configs/strict.json" }"#,
            ),
            (
                "node_modules/pkg-config/configs/strict.json",
                r#"{ "compilerOptions": { "strict": false, "target": "ES2019" } }"#,
            ),
            (
                "node_modules/pkg-config/tsconfig.json",
                r#"{ "compilerOptions": { "strict": true, "target": "ESNext" } }"#,
            ),
            ("tsconfig.json", r#"{ "extends": "pkg-config" }"#),
        ],
        "tsconfig.json",
    );
    assert!(
        !options.strict_null_checks,
        "package.json tsconfig field must win over <package>/tsconfig.json"
    );
    assert_eq!(
        options.target,
        verter_session_query::resolution::ScriptTarget::Es2019
    );
}

/// `file_exists` is true for directories on some backends (recorder/frozen,
/// NativeFs). Returning the package directory as a tsconfig file skips
/// `package.json`'s `tsconfig` field. Mutation: `file_exists(candidate)`
/// alone returns the directory.
#[test]
fn resolve_tsconfig_extends_does_not_return_package_directory() {
    use std::collections::HashMap;
    use std::sync::Arc;

    struct DirExistsWorkspace {
        files: HashMap<String, String>,
    }

    impl crate::traits::WorkspaceRead for DirExistsWorkspace {
        fn read_file(&self, canonical_id: &str) -> Option<Arc<str>> {
            self.files.get(canonical_id).map(|s| Arc::from(s.as_str()))
        }
        fn file_exists(&self, canonical_id: &str) -> bool {
            self.files.contains_key(canonical_id) || self.is_dir(canonical_id)
        }
        fn is_dir(&self, path: &str) -> bool {
            let prefix = format!("{path}/");
            self.files.keys().any(|id| id.starts_with(&prefix))
        }
        fn realpath(&self, canonical_id: &str) -> Option<String> {
            self.file_exists(canonical_id)
                .then(|| canonical_id.to_string())
        }
        fn reverse_deps_for(&self, _id: &str) -> Vec<String> {
            Vec::new()
        }
        fn forward_deps_for(&self, _id: &str) -> Vec<String> {
            Vec::new()
        }
        fn dependency_snapshot(&self, _id: &str) -> Option<crate::DependencySnapshotView> {
            None
        }
    }

    let ws = DirExistsWorkspace {
        files: HashMap::from([
            (
                "/ws/node_modules/pkg-config/package.json".into(),
                r#"{ "name": "pkg-config", "tsconfig": "./configs/strict.json" }"#.into(),
            ),
            (
                "/ws/node_modules/pkg-config/configs/strict.json".into(),
                r#"{ "compilerOptions": { "strict": false, "target": "ES2019" } }"#.into(),
            ),
            (
                "/ws/node_modules/pkg-config/tsconfig.json".into(),
                r#"{ "compilerOptions": { "strict": true, "target": "ESNext" } }"#.into(),
            ),
        ]),
    };
    let resolved = resolve_tsconfig_extends(&ws, "/ws", "pkg-config");
    assert_eq!(
        resolved.as_deref(),
        Some("/ws/node_modules/pkg-config/configs/strict.json"),
        "package directory must not be returned as a tsconfig file, got {resolved:?}"
    );
}

#[cfg(not(target_arch = "wasm32"))]
mod project_options_tests {
    use super::*;
    use crate::memory::{MemoryOptions, MemoryWorkspace};
    use std::sync::Arc;

    fn workspace(files: &[(&str, &str)]) -> MemoryWorkspace {
        let ws = MemoryWorkspace::new(MemoryOptions {
            roots: vec!["/workspace".into()],
            default_resolve_extensions: None,
        });
        for (path, text) in files {
            ws.inject_file((*path).into(), Arc::from(*text));
        }
        ws
    }

    #[test]
    fn unreadable_or_malformed_configs_do_not_parse() {
        let ws = workspace(&[
            ("/workspace/bad.json", "{broken"),
            ("/workspace/null.json", "null"),
        ]);
        for path in [
            "/workspace/missing.json",
            "/workspace/bad.json",
            "/workspace/null.json",
        ] {
            assert!(parse_tsconfig_json(&ws, path).is_none());
        }
    }

    #[test]
    fn reference_targets_keep_authored_missing_paths_and_resolved_order() {
        let ws = workspace(&[
            (
                "/workspace/tsconfig.json",
                r#"{"references":[{"path":"./missing"},{"path":"./second.json"},{"path":"./first.json"}]}"#,
            ),
            ("/workspace/first.json", "{}"),
            ("/workspace/second.json", "{}"),
        ]);
        let targets = load_project_reference_targets(&ws, "/workspace/tsconfig.json");
        assert_eq!(
            targets
                .iter()
                .map(|t| (t.authored.as_str(), t.resolved.as_deref()))
                .collect::<Vec<_>>(),
            vec![
                ("./missing", None),
                ("./second.json", Some("/workspace/second.json")),
                ("./first.json", Some("/workspace/first.json")),
            ]
        );
        assert_eq!(
            load_project_references(&ws, "/workspace/tsconfig.json"),
            vec!["/workspace/second.json", "/workspace/first.json"]
        );
    }

    #[test]
    fn selected_targets_and_references_share_directory_and_file_normalization() {
        let ws = workspace(&[
            ("/workspace/app/tsconfig.json", "{}"),
            ("/workspace/options.json", "{}"),
        ]);
        for (target, expected) in [
            ("./app", Some("/workspace/app/tsconfig.json")),
            ("./app/tsconfig.json", Some("/workspace/app/tsconfig.json")),
            ("./options", Some("/workspace/options.json")),
            ("./missing", None),
        ] {
            assert_eq!(
                resolve_tsconfig_reference(&ws, "/workspace", target).as_deref(),
                expected
            );
        }
    }

    #[test]
    fn emit_options_layer_only_declared_keys_across_array_extends() {
        let ws = workspace(&[
            (
                "/workspace/base.json",
                r#"{"compilerOptions":{"noEmit":true,"composite":true,"outDir":"dist"}}"#,
            ),
            (
                "/workspace/empty.json",
                r#"{"compilerOptions":{"allowJs":true}}"#,
            ),
            (
                "/workspace/inherited.json",
                r#"{"extends":["./base.json","./empty.json"]}"#,
            ),
            (
                "/workspace/override.json",
                r#"{"extends":"./inherited.json","compilerOptions":{"noEmit":false,"composite":false,"outDir":"other"}}"#,
            ),
        ]);
        let inherited = load_compiler_options(&ws, "/workspace/inherited.json").emit;
        assert!(inherited.no_emit);
        assert!(inherited.composite);
        assert_eq!(inherited.out_dir.as_deref(), Some("/workspace/dist"));
        let overridden = load_compiler_options(&ws, "/workspace/override.json").emit;
        assert!(!overridden.no_emit);
        assert!(!overridden.composite);
        assert_eq!(overridden.out_dir.as_deref(), Some("/workspace/other"));
    }
}
