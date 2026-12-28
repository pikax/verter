//! A component as the module and the styles a build puts in its place.

use std::fmt;
use std::sync::Arc;

use verter_compiler::compile_request::svelte::{
    SvelteFragmentsRequest, SvelteNamespaceRequest, SvelteRunesRequest,
};
use verter_compiler::compile_request::{
    CompileProduct, CompileRequest, CompileRequestError, FrameworkCompileRequest,
    RuntimeHmrStrategy, RuntimeProductRequest, RuntimeStyleProcessing, SvelteCompileRequest,
    VueBackendRequest, VueCompileRequest,
};
use verter_session::{
    BlockContentRefusal, CompileDependencyGap, CompileRequestFailure, CompiledProduct,
    CompiledVirtualNode, DiagnosticsSnapshot, HostError, VirtualNodeKind,
};
use verter_session_query::analysis::style::BlockContentAvailability;

use crate::analyze::{diagnostic, in_order};
use crate::blocks::{blocks, opening_tag};
use crate::input::{AnalyzeError, ComponentInput, FileAccess, RequestedFile};
use crate::location::Location;
use crate::model::{BlockKind, ByteRange, Diagnostic, Severity};
use crate::output_map::OutputMap;
use crate::session::{internal, Session};

/// Compile one component.
///
/// The result is what Verter's own build integrations get for the same bytes,
/// path and options: the same code runs. Everything beyond the component's own
/// bytes is read through `files`, and no code of the project runs, so a block
/// that a preprocessor has to translate first (a `pug` template) is an error.
///
/// ```
/// use verter_embed::{compile, ByteRange, CompileOptions, ComponentInput, NoFiles};
///
/// let source = "<script setup>\nconst msg = 'hi'\n</script>\n<template>{{ msg }}</template>\n";
/// let mut options = CompileOptions::default();
/// options.source_map = true;
/// let compiled = compile(&ComponentInput::new("Hello.vue", source), NoFiles, &options)?;
///
/// let start = compiled.script.code.find("msg = 'hi'").expect("the declaration");
/// let place = compiled.script.locate(ByteRange::new(start, start + 3));
/// let written = place.as_ref().and_then(|place| place.original());
/// assert_eq!(written.map(|name| name.range.slice(source)), Some("msg"));
/// # Ok::<(), verter_embed::CompileError>(())
/// ```
///
/// # Errors
///
/// When the component cannot be read at all, when `options` contradict each
/// other, and when it does not compile; see [`CompileError`].
pub fn compile(
    input: &ComponentInput<'_>,
    files: impl FileAccess + 'static,
    options: &CompileOptions,
) -> Result<CompiledComponent, CompileError> {
    let session = Session::open(input, Arc::new(files)).map_err(CompileError::Input)?;
    let request = options
        .request(&session)
        .map_err(|refused| CompileError::Options {
            message: refused.to_string(),
        })?;
    let response = session
        .host
        .compile_request(&session.paths.file, request)
        .map_err(|failure| failed(&session, failure))?;

    let nodes = response.products.into_iter().find_map(|product| {
        let CompiledProduct::Runtime { nodes, .. } = product else {
            return None;
        };
        Some(nodes)
    });
    let mut script = None;
    let mut scope_id = None;
    let mut styles = Vec::new();
    let mut custom_blocks = Vec::new();
    for node in nodes.into_iter().flatten() {
        match node.node {
            VirtualNodeKind::Main => {
                scope_id.clone_from(&node.meta.scope_id);
                script = Some(text(&session, node)?);
            }
            VirtualNodeKind::Style { index } => {
                let specifier = node.specifier.clone();
                let mut text = text(&session, node)?;
                if options.source_map && text.map.is_none() {
                    text.map = unchanged(&session, index, specifier.as_deref(), &text.code);
                }
                styles.push(CompiledStyle {
                    index,
                    specifier,
                    text,
                });
            }
            VirtualNodeKind::Custom { index } => custom_blocks.push(CompiledBlock {
                index,
                name: node.meta.block_type.clone().unwrap_or_default(),
                specifier: node.specifier.clone(),
                content: node.code.to_string(),
                language: node.lang,
            }),
            // Both are part of the main module.
            VirtualNodeKind::Script | VirtualNodeKind::Template => {}
        }
    }
    let script = script.ok_or_else(|| defect("no module was produced"))?;

    Ok(CompiledComponent {
        script,
        scope_id,
        styles,
        custom_blocks,
        diagnostics: diagnostics(&session, &response.diagnostics),
        requested_files: session.requested_files(),
    })
}

/// How to compile a component.
///
/// These are the options Verter's compiler takes for a build. The default is a
/// client module for development, without a source map.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CompileOptions {
    /// Whether the output is for production. In Vue the template then is part
    /// of the setup function, unless [`VueOptions::inline`] says otherwise.
    pub production: bool,
    pub target: CompileFor,
    /// Whether [`CompiledText::source_map`] and [`CompiledText::locate`] are
    /// wanted.
    pub source_map: bool,
    /// Whether to remove the types of a TypeScript component. Otherwise its
    /// module is TypeScript.
    pub force_js: bool,
    /// What the scope id of the styles is made of, in place of one derived
    /// from the path.
    pub component_id: Option<String>,
    /// The key of the component in the manifest of a server build, in place of
    /// its path.
    pub ssr_module_id: Option<String>,
    pub hot_updates: HotUpdates,
    pub styles: StyleOutput,
    /// Whether the component is compiled as a custom element.
    pub custom_element: bool,
    /// Options for a Vue component. Others ignore them.
    pub vue: VueOptions,
    /// Options for a Svelte component. Others ignore them.
    pub svelte: SvelteOptions,
}

/// Where the compiled module runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CompileFor {
    #[default]
    Client,
    /// It renders to a string on a server.
    Server,
}

/// The development server the module takes updates from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HotUpdates {
    #[default]
    None,
    Vite,
    Webpack,
}

/// How far styles are processed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StyleOutput {
    /// Up to the CSS the module needs. A scoped style, or one with
    /// `v-bind`, must be written in CSS for that.
    #[default]
    Finished,
    /// As the author wrote them, for a bundler that runs a preprocessor
    /// first. It has to add the scope id and the names of CSS modules, and
    /// the imports of the styles: the module has none of them. Svelte does
    /// not offer it.
    Authored,
}

/// Options only Vue components have.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct VueOptions {
    pub backend: VueBackend,
    /// Whether the template is part of the setup function. By default it is in
    /// production. A server module has no such choice.
    pub inline: Option<bool>,
    /// Whether comments of the template are kept. By default they are in
    /// development.
    pub comments: Option<bool>,
    /// The module Vue's functions are imported from, in place of `vue`.
    pub runtime_module: Option<String>,
}

/// What renders a Vue template.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum VueBackend {
    /// What the component's `vapor` attribute says.
    #[default]
    Written,
    VirtualDom,
    Vapor,
}

/// Options only Svelte components have. `None` leaves the choice to the
/// component or, where it says nothing, to Svelte's own default.
///
/// Verter's compiler does not have all of Svelte yet. A server module, the
/// checks for development and a namespace other than HTML do not compile, and
/// the error names what is missing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SvelteOptions {
    /// Whether the module has Svelte's checks for development.
    pub dev: bool,
    pub runes: Option<bool>,
    pub namespace: Option<SvelteNamespace>,
    pub fragments: Option<SvelteFragments>,
    pub preserve_comments: Option<bool>,
    pub preserve_whitespace: Option<bool>,
    pub disclose_version: Option<bool>,
}

/// The namespace of a Svelte component's elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SvelteNamespace {
    Html,
    Svg,
    MathMl,
}

/// How a Svelte module makes its elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SvelteFragments {
    /// From HTML text, through a `<template>` element.
    Html,
    /// One by one, where a policy of the page forbids the first.
    Tree,
}

/// A compiled component.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CompiledComponent {
    /// The module: the script with the template's render function, exporting
    /// the component. A Vue module imports its styles and custom blocks by
    /// their specifiers, but no style with [`StyleOutput::Authored`]; a Svelte
    /// module imports neither.
    pub script: CompiledText,
    /// The attribute scoped styles are bound to, where the component has any.
    pub scope_id: Option<String>,
    /// The styles, in the order written.
    pub styles: Vec<CompiledStyle>,
    /// The custom blocks, in the order written.
    pub custom_blocks: Vec<CompiledBlock>,
    /// What the compiler reports about a component that compiles, in source
    /// order.
    pub diagnostics: Vec<Diagnostic>,
    /// Every path asked for, in path order.
    pub requested_files: Vec<RequestedFile>,
}

/// Generated text, with the way back to what was written.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CompiledText {
    pub code: String,
    /// `js`, `ts`, `css`, or the language a style is left in.
    pub language: Option<String>,
    /// The source map as JSON, where [`CompileOptions::source_map`] asks for
    /// it. Its columns count UTF-16 units, as the format has it. A style that
    /// is left as written has none, but [`locate`](Self::locate) answers.
    pub source_map: Option<String>,
    map: Option<OutputMap>,
}

impl CompiledText {
    /// Where the text at `range` of [`code`](Self::code) was written.
    ///
    /// The answer is exact where the text is a copy of one whole name that no
    /// other type may have as well (see [`OriginalLocation::exact`](crate::OriginalLocation::exact)).
    /// Otherwise it is the place the text stands for, empty and not exact, or
    /// a generated one where it stands for nothing written. The document of
    /// that is the specifier of a style, and the component's path for the
    /// module.
    ///
    /// `None` where no source map was asked for, and for a range that is not
    /// one of the code.
    pub fn locate(&self, range: ByteRange) -> Option<Location> {
        self.map.as_ref()?.locate(&self.code, range)
    }
}

/// A compiled `<style>` block.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CompiledStyle {
    /// Its position among the component's styles.
    pub index: usize,
    /// What the module imports it by; `None` for Svelte. With
    /// [`StyleOutput::Authored`] it is the name to import the style by, as the
    /// module leaves that to the bundler.
    pub specifier: Option<String>,
    pub text: CompiledText,
}

/// A custom block, which the compiler leaves as it is. One with a `lang` does
/// not compile, as a preprocessor of the build would have to translate it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CompiledBlock {
    /// Its position among the component's custom blocks.
    pub index: usize,
    /// The tag name.
    pub name: String,
    /// What the module imports it by; `None` where it does not.
    pub specifier: Option<String>,
    pub content: String,
    pub language: Option<String>,
}

/// Why a component was not compiled.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CompileError {
    /// The component could not be read at all.
    Input(AnalyzeError),
    /// The options contradict each other, or ask for what the component's
    /// language does not offer.
    Options { message: String },
    /// The component does not compile.
    Failed(CompileFailure),
}

/// What kept a component from compiling.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CompileFailure {
    /// The problems, in source order, each at the range that has it.
    pub diagnostics: Vec<Diagnostic>,
    /// What the component's types need and `files` did not have.
    pub missing: Vec<MissingInput>,
    /// Every path asked for, in path order.
    pub requested_files: Vec<RequestedFile>,
}

/// Something a compilation needs and could not get.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MissingInput {
    /// The import `specifier` of the file `importer` leads to no file.
    Import { importer: String, specifier: String },
    /// The file at `path` could not be read.
    File { path: String },
    /// The type `name` imported from `specifier` was not found in full.
    Type { specifier: String, name: String },
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Input(error) => error.fmt(f),
            Self::Options { message } => write!(f, "the options cannot be used: {message}"),
            Self::Failed(failure) => {
                f.write_str("the component does not compile")?;
                let mut problems = failure.diagnostics.iter();
                match problems.find(|problem| problem.severity == Severity::Error) {
                    Some(problem) => write!(f, ": {}", problem.message),
                    None => Ok(()),
                }
            }
        }
    }
}

impl std::error::Error for CompileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Input(error) => Some(error),
            _ => None,
        }
    }
}

impl CompileOptions {
    fn request(&self, session: &Session) -> Result<CompileRequest, CompileRequestError> {
        let path = session.path().to_owned();
        let server = self.target == CompileFor::Server;
        let product = RuntimeProductRequest {
            inline: self.vue.inline.filter(|_| !session.svelte),
            runtime_source_map: self.source_map,
            style_processing: match self.styles {
                StyleOutput::Finished => RuntimeStyleProcessing::Complete,
                StyleOutput::Authored => RuntimeStyleProcessing::AuthoredOnly,
            },
            ..RuntimeProductRequest::default()
        };
        let product = if server {
            CompileProduct::RuntimeServer(product)
        } else {
            CompileProduct::RuntimeClient(product)
        };
        let framework = if session.svelte {
            FrameworkCompileRequest::Svelte(self.svelte.request(self.custom_element))
        } else {
            FrameworkCompileRequest::Vue(self.vue.request(server, self.custom_element))
        };
        let request = CompileRequest::new(
            vec![product],
            framework,
            None,
            Some(path.clone()),
            self.component_id.clone(),
            self.production,
            self.force_js,
        )?;
        let hot_updates = match self.hot_updates {
            HotUpdates::None => RuntimeHmrStrategy::None,
            HotUpdates::Vite => RuntimeHmrStrategy::Vite,
            HotUpdates::Webpack => RuntimeHmrStrategy::Webpack,
        };
        let ssr_module_id = self.ssr_module_id.clone().or_else(|| Some(path.clone()));
        Ok(request
            .with_host_assembly_axes(ssr_module_id, hot_updates, true)
            .with_module_id(path))
    }
}

impl VueOptions {
    fn request(&self, ssr: bool, custom_element: bool) -> VueCompileRequest {
        VueCompileRequest {
            backend: match self.backend {
                VueBackend::Written => VueBackendRequest::Inferred,
                VueBackend::VirtualDom => VueBackendRequest::Vdom,
                VueBackend::Vapor => VueBackendRequest::Vapor,
            },
            ssr,
            comments: self.comments,
            runtime_module_name: self.runtime_module.clone(),
            script_custom_element: Some(custom_element),
            ..VueCompileRequest::default()
        }
    }
}

impl SvelteOptions {
    fn request(&self, custom_element: bool) -> SvelteCompileRequest {
        SvelteCompileRequest {
            dev: Some(self.dev),
            custom_element: Some(custom_element),
            runes: self.runes.map(|runes| match runes {
                true => SvelteRunesRequest::True,
                false => SvelteRunesRequest::False,
            }),
            namespace: self.namespace.map(|namespace| match namespace {
                SvelteNamespace::Html => SvelteNamespaceRequest::Html,
                SvelteNamespace::Svg => SvelteNamespaceRequest::Svg,
                SvelteNamespace::MathMl => SvelteNamespaceRequest::MathMl,
            }),
            fragments: self.fragments.map(|fragments| match fragments {
                SvelteFragments::Html => SvelteFragmentsRequest::Html,
                SvelteFragments::Tree => SvelteFragmentsRequest::Tree,
            }),
            preserve_comments: self.preserve_comments,
            preserve_whitespace: self.preserve_whitespace,
            disclose_version: self.disclose_version,
            ..SvelteCompileRequest::default()
        }
    }
}

fn text(session: &Session, node: CompiledVirtualNode) -> Result<CompiledText, CompileError> {
    let code = node.code.to_string();
    let source_map = node.source_map.map(|map| map.to_string());
    let document = node.specifier.as_deref().unwrap_or(session.path());
    let map = source_map
        .as_deref()
        .map(|json| OutputMap::read(session, document, &code, json))
        .transpose()
        .map_err(defect)?;
    Ok(CompiledText {
        code,
        language: node.lang,
        source_map,
        map,
    })
}

/// The way back from a style the compiler left as it is, for which it makes no
/// source map.
fn unchanged(
    session: &Session,
    index: usize,
    specifier: Option<&str>,
    code: &str,
) -> Option<OutputMap> {
    let blocks = blocks(session).into_iter();
    let mut styles = blocks.filter(|parsed| parsed.block.kind == BlockKind::Style);
    let written = styles.nth(index).filter(|parsed| !parsed.external)?;
    let content = written.block.content_range;
    let document = specifier.unwrap_or(session.path());
    (content.slice(&session.source) == code).then(|| OutputMap::copy(session, document, content))
}

fn defect(reason: impl ToString) -> CompileError {
    CompileError::Input(internal(reason))
}

fn diagnostics(session: &Session, found: &DiagnosticsSnapshot) -> Vec<Diagnostic> {
    let found = found.diagnostics.iter().map(|reported| Diagnostic {
        message: session.paths.respelled(&reported.message),
        ..diagnostic(reported)
    });
    in_order(found.collect())
}

fn failed(session: &Session, failure: CompileRequestFailure) -> CompileError {
    let mut missing = Vec::new();
    let problems = match &failure {
        CompileRequestFailure::Host(HostError::CompileError(failure)) => {
            diagnostics(session, &failure.diagnostics)
        }
        CompileRequestFailure::Host(HostError::BlockContentRefused(
            BlockContentRefusal::Unavailable {
                block_token,
                availability,
            },
        )) => match opening_tag(session, block_token) {
            Some(range) => vec![unavailable(availability, range)],
            None => return defect("a block without content is not one of the component's"),
        },
        CompileRequestFailure::Host(error) => return defect(error),
        CompileRequestFailure::RuntimeSurfaceRefused {
            diagnostic_code,
            diagnostics: found,
            ..
        } => {
            let mut problems = diagnostics(session, found);
            // The reason it was refused is reported as a warning.
            for problem in &mut problems {
                if problem.code == *diagnostic_code {
                    problem.severity = Severity::Error;
                }
            }
            problems
        }
        CompileRequestFailure::DependenciesIncomplete {
            gaps,
            diagnostics: found,
            ..
        } => {
            missing = gaps.iter().map(|gap| missing_input(session, gap)).collect();
            diagnostics(session, found)
        }
        CompileRequestFailure::Refused {
            diagnostics: found, ..
        }
        | CompileRequestFailure::UnsupportedProduct {
            diagnostics: found, ..
        }
        | CompileRequestFailure::ProductNotProduced {
            diagnostics: found, ..
        } => diagnostics(session, found),
        CompileRequestFailure::FrameworkMismatch { requested, .. } => {
            return defect(format!("the component was compiled as a {requested} one"));
        }
    };
    CompileError::Failed(CompileFailure {
        diagnostics: in_order(problems),
        missing,
        requested_files: session.requested_files(),
    })
}

fn unavailable(availability: &BlockContentAvailability, range: ByteRange) -> Diagnostic {
    let (code, message) = match availability {
        BlockContentAvailability::ProcessedContentRequired => (
            "BlockNeedsPreprocessor",
            "this block is in a language that a preprocessor has to translate first",
        ),
        _ => (
            "BlockContentUnavailable",
            "the content of this block could not be read",
        ),
    };
    Diagnostic {
        severity: Severity::Error,
        code: code.to_owned(),
        message: message.to_owned(),
        range,
    }
}

fn missing_input(session: &Session, gap: &CompileDependencyGap) -> MissingInput {
    let path = |canonical_id: &str| {
        let external = session.paths.external(canonical_id);
        external.unwrap_or(canonical_id).to_owned()
    };
    match gap {
        CompileDependencyGap::Route {
            importer,
            specifier,
            ..
        } => MissingInput::Import {
            importer: path(importer),
            specifier: specifier.clone(),
        },
        CompileDependencyGap::File { canonical } => MissingInput::File {
            path: path(canonical),
        },
        CompileDependencyGap::Lookup {
            import_source,
            type_name,
        } => MissingInput::Type {
            specifier: import_source.clone(),
            name: type_name.clone(),
        },
    }
}
