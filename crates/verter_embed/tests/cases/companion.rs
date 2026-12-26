//! The companion module of a component: the assembled module the host serves
//! beside the component's type-checked document.

use std::path::{Path, PathBuf};

use verter_session::{
    CompileProfile, FileLanguage, HostConfig, HostError, UpsertRequest, VerterHost,
    VirtualNodeKind, VirtualQuery,
};

use super::support::assert_lines;

fn add(host: &VerterHost, id: &str, language: FileLanguage, source: &str) {
    let _ = host
        .upsert(UpsertRequest {
            canonical_id: Some(id.to_string()),
            input_id: id.to_string(),
            source: source.into(),
            file_language: language,
            aliases: Vec::new(),
        })
        .expect("the host accepts the file");
}

/// The text of the companion module, or why the host refuses it.
pub(super) fn companion(
    host: &VerterHost,
    id: &str,
    profile: &CompileProfile,
) -> Result<String, String> {
    host.get_virtual_file(VirtualQuery {
        raw_id: None,
        canonical_id: Some(id.to_string()),
        node_kind: Some(VirtualNodeKind::Main),
        compile_profile: profile.clone(),
    })
    .map(|module| module.code.to_string())
    .map_err(|error| match error {
        HostError::CompileError(failure) => {
            let codes: Vec<_> = failure
                .diagnostics
                .diagnostics
                .iter()
                .map(|diagnostic| diagnostic.code.as_str())
                .collect();
            format!("{id} {}", codes.join(" "))
        }
        error => format!("{id} {error}"),
    })
}

/// A host holding one component per script form, and their ids. Each binds
/// attributes named by a reserved word without a value.
pub(super) fn reserved_word_shorthands() -> (VerterHost, Vec<&'static str>) {
    let template = "<template><div><label :for :class>name</label></div></template>";
    let forms = [
        ("/SetupJs.vue", "<script setup>\nconst n = 1\n</script>"),
        (
            "/SetupTs.vue",
            "<script setup lang=\"ts\">\nconst n: number = 1\n</script>",
        ),
        (
            "/BothJs.vue",
            "<script>\nexport const m = 2\n</script>\n<script setup>\nconst n = 1\n</script>",
        ),
        (
            "/BothTs.vue",
            "<script lang=\"ts\">\nexport const m: number = 2\n</script>\n\
             <script setup lang=\"ts\">\nconst n: number = 1\n</script>",
        ),
    ];
    let host = VerterHost::new_standalone(HostConfig::default());
    for (id, script) in forms {
        add(
            &host,
            id,
            FileLanguage::vue(),
            &format!("{script}\n{template}\n"),
        );
    }
    (host, forms.map(|(id, _)| id).to_vec())
}

#[test]
fn a_shorthand_named_by_a_reserved_word_keeps_the_companion_module() {
    let base = CompileProfile::default();
    let profiles = [
        base.clone(),
        CompileProfile {
            is_production: true,
            ..base.clone()
        },
        CompileProfile {
            ssr: true,
            ..base.clone()
        },
        CompileProfile {
            force_vapor: true,
            ..base
        },
    ];
    let (host, ids) = reserved_word_shorthands();
    for id in ids {
        for profile in &profiles {
            let code = companion(&host, id, profile).expect("the companion module");
            for read in ["_ctx.for", "_ctx.class"] {
                assert!(code.contains(read), "{id} does not read {read}:\n{code}");
            }
        }
    }
}

/// Every component and TypeScript module below a directory.
pub(crate) fn sources(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).expect("the directory") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            sources(&path, found);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "vue" || extension == "ts")
        {
            found.push(path);
        }
    }
}

/// The app also holds components that are wrong on purpose, and one whose
/// styles need a preprocessor the host does not run. Those are refused, each
/// for that reason.
#[test]
fn every_component_of_the_examples_app_that_compiles_has_a_companion_module() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/src");
    let mut paths = Vec::new();
    sources(&root, &mut paths);
    paths.sort();

    let host = VerterHost::new_standalone(HostConfig::default());
    let mut components = Vec::new();
    for path in &paths {
        let relative = path.strip_prefix(&root).expect("below the root");
        let id = format!("/{}", relative.to_string_lossy().replace('\\', "/"));
        let source = std::fs::read_to_string(path).expect("UTF-8");
        if id.ends_with(".vue") {
            add(&host, &id, FileLanguage::vue(), &source);
            components.push(id);
        } else {
            add(&host, &id, FileLanguage::script_ts(), &source);
        }
    }
    assert!(components.len() > 100, "the app's components were found");

    let refused: Vec<_> = components
        .iter()
        .filter_map(|id| companion(&host, id, &CompileProfile::default()).err())
        .collect();
    assert_lines(
        &refused,
        "
/bindings/AttributeBindings.vue DuplicateScriptSetup
/blocks/MultipleBlocks.vue XCssParseError XCssParseError
/css/ScopedCss.vue DuplicateScriptSetup
/directives/CustomDirectives.vue XMissingDirectiveName
/emits/EmitsPatterns.vue XDuplicateMacro XDuplicateMacro XDuplicateMacro XDuplicateMacro
/options/DefineOptions.vue XInvalidMacroScopeReference
/props/CompWithDefaults.object.no-var.vue XDuplicateMacro
/props/DestructuringProps.vue XDuplicateMacro XDuplicateMacro XDuplicateMacro XDuplicateMacro
/props/PropsPatterns.vue XDuplicateMacro XDuplicateMacro XDuplicateMacro XDuplicateMacro XDuplicateMacro XDuplicateMacro
/v-for/VForPatterns.vue DuplicateScriptSetup
",
    );
}
