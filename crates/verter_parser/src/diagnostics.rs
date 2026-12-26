//! Compiler diagnostic types and error codes.
//!
//! Provides Vue-compatible error codes ([`CompilerErrorCode`]) and diagnostic
//! construction helpers. Error codes prefixed with `X_` are template validation
//! errors; others are standard HTML parse errors.

use crate::{common::Span, utils::vue::is_void_tag};
use verter_language::DiagnosticArg;

// =============================================================================
// Compiler Error Codes (Vue-compatible)
// =============================================================================

/// Error codes compatible with Vue's `@vue/compiler-core` error system.
///
/// Codes prefixed with `X_` are Vue-specific (template validation).
/// Other codes are standard HTML parse errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CompilerErrorCode {
    // -- HTML parse errors --
    /// Malformed empty comment: `<!-->` or `<!--->`.
    AbruptClosingOfEmptyComment,
    /// CDATA section (`<![CDATA[`) used in HTML content (only valid in SVG/MathML).
    CdataInHtmlContent,
    DuplicateAttribute,
    EndTagWithAttributes,
    EofBeforeTagName,
    /// Unclosed CDATA section — EOF reached before `]]>`.
    EofInCdata,
    /// Unclosed comment — EOF reached before `-->`.
    EofInComment,
    EofInTag,
    /// Comment closed with `--!>` instead of `-->`.
    IncorrectlyClosedComment,
    /// Invalid comment-like sequence: `<!` not followed by `--`.
    IncorrectlyOpenedComment,
    /// Invalid first character after `<` in a tag name (e.g. `<1div>`).
    InvalidFirstCharacterOfTagName,
    MissingAttributeValue,
    MissingEndTagName,
    MissingWhitespaceBetweenAttributes,
    /// Nested HTML comment (`<!-- <!-- -->`).
    NestedComment,
    /// Unexpected character (e.g. `"`, `'`, `<`) in attribute name.
    UnexpectedCharacterInAttributeName,
    /// Unexpected character (e.g. `"`, `'`, `<`, `=`, `` ` ``) in unquoted attribute value.
    UnexpectedCharacterInUnquotedAttributeValue,
    /// Equals sign before attribute name (e.g. `<div ="val">`).
    UnexpectedEqualsSignBeforeAttributeName,
    /// Processing instruction (`<?`) instead of a tag name.
    UnexpectedQuestionMarkInsteadOfTagName,

    // -- Vue template errors --
    /// Invalid end tag — close tag doesn't match any open element.
    XInvalidEndTag,
    /// Element is missing end tag — unclosed element at end of input.
    XMissingEndTag,
    /// Interpolation end sign was not found.
    XMissingInterpolationEnd,
    /// Legal directive name was expected.
    XMissingDirectiveName,
    /// End bracket for dynamic directive argument not found.
    XMissingDynamicDirectiveArgumentEnd,

    // -- Directive validation errors --
    /// v-if/v-else-if is missing expression.
    XVIfNoExpression,
    /// v-if/else branches must use unique keys.
    XVIfSameKey,
    /// v-else/v-else-if has no adjacent v-if or v-else-if.
    XVElseNoAdjacentIf,
    /// v-for is missing expression.
    XVForNoExpression,
    /// v-for has invalid expression.
    XVForMalformedExpression,
    /// v-bind is missing expression.
    XVBindNoExpression,
    /// v-on is missing expression.
    XVOnNoExpression,
    /// v-slot only works on components or `<template>` tags.
    XVSlotMisplaced,
    /// Duplicate slot names found.
    XVSlotDuplicateSlotNames,
    /// v-model is missing expression.
    XVModelNoExpression,
    /// v-model value must be valid JavaScript member expression.
    XVModelMalformedExpression,

    // -- Script errors --
    /// Duplicate `<script setup>` block.
    DuplicateScriptSetup,
    /// Duplicate `<script>` block.
    DuplicateScript,
    /// Duplicate top-level `<template>` block.
    DuplicateTemplate,
    /// An SFC has neither a template nor a script block.
    MissingSfcEntryBlock,
    /// Vue 3 does not support the Vue 2 `<template functional>` marker.
    TemplateFunctionalUnsupported,
    /// `<script setup>` and `<script>` declare different `lang`s. Vue rejects
    /// the SFC outright; Verter reports it rather than silently picking one
    /// block's language for the generated companions.
    ScriptLangMismatch,

    // -- Directive duplication --
    /// Duplicate built-in directive on the same element (v-if, v-for, v-slot, v-once).
    XDuplicateDirective,

    // -- Expression errors --
    /// Error parsing JavaScript expression.
    XInvalidExpression,
    /// Invalid TypeScript type argument passed to a Vue compiler macro
    /// (a RESOLVED type of the wrong shape — e.g. a non-object-like
    /// `defineProps` type or a `defineEmits` type with no call
    /// signatures). This is a genuine local misuse and is always fatal.
    XInvalidMacroType,
    /// A `defineProps` / `defineEmits` / `defineOptions` / `defineModel`
    /// runtime argument that references a locally declared (setup-scope)
    /// variable. The argument is hoisted outside `setup()`, so the
    /// reference would break at runtime — the official compiler rejects it.
    XInvalidMacroScopeReference,
    /// `const { … } = defineProps()` whose pattern, or a use of whose names,
    /// cannot stand for the props.
    XInvalidPropsDestructure,
    /// A macro that may appear once in `<script setup>` appears again.
    XDuplicateMacro,
    /// An IMPORTED macro type argument (`defineProps<T>()` where `T` is
    /// imported) that could not be RESOLVED. Distinct from
    /// [`Self::XInvalidMacroType`] (a resolved-but-wrong-shape type): the
    /// type reference itself is unresolved, so the compiler degrades it to
    /// a runtime `Unknown`. The render-only bundler lane treats ONLY this
    /// code as a soft (warning) diagnostic; every other macro-type
    /// diagnostic stays fatal.
    XUnresolvedImportedMacroType,
    /// A target requiring authoritative macro semantics was compiled without
    /// the corresponding runtime/TSC bundle, or the bundle omitted the syntax
    /// entry for a type-based macro.
    XMissingMacroSemanticBundle,
    /// The supplied macro semantic entry was partial, unresolved, unsupported,
    /// or carried a shape for a different macro role.
    XUnavailableMacroSemanticResult,

    // -- Style errors --
    /// Error parsing or processing CSS in a `<style>` block.
    XCssParseError,

    // -- Code generation --
    /// Code generation recorded source edits the transform refused (two
    /// replacements that overlap without one containing the other, or an
    /// edit the source does not admit). The affected output is omitted
    /// rather than emitted with a wrong map.
    XCodegenEditRefused,
}

/// The machine-stable diagnostic-code STRING for
/// [`CompilerErrorCode::XMissingMacroSemanticBundle`].
pub const X_MISSING_MACRO_SEMANTIC_BUNDLE: &str = "XMissingMacroSemanticBundle";

/// The machine-stable diagnostic-code STRING for
/// [`CompilerErrorCode::XUnavailableMacroSemanticResult`].
///
/// Diagnostic codes leave the compiler as the `{:?}` spelling of the variant
/// (`verter_compiler::compile::helpers`), so this constant is that spelling and
/// nothing else; `x_unavailable_macro_semantic_result_matches_the_variant_spelling`
/// pins the two together, so a variant rename cannot silently orphan a
/// downstream classifier.
///
/// Downstream crates that CLASSIFY this code name this constant rather than a
/// copied literal — the same shared-constant discipline
/// `verter_session::types::HOST_MISSING_EXTERNAL_SOURCE` and
/// `HOST_MISSING_MACRO_TYPE_DEP` follow for the codes `verter_session` itself
/// produces.
pub const X_UNAVAILABLE_MACRO_SEMANTIC_RESULT: &str = "XUnavailableMacroSemanticResult";

impl CompilerErrorCode {
    /// The machine-stable diagnostic-code string — exactly the `{:?}` (Debug)
    /// spelling of the variant, as a genuine `&'static str` rather than a
    /// per-call formatted `String`. Downstream consumers that need an owned
    /// or borrowed code string already rely on this "leaves the compiler as
    /// the `{:?}` spelling" contract (see [`X_MISSING_MACRO_SEMANTIC_BUNDLE`]
    /// / [`X_UNAVAILABLE_MACRO_SEMANTIC_RESULT`]); this method is the same
    /// contract for every variant, without an allocation.
    pub fn code_str(&self) -> &'static str {
        match self {
            Self::AbruptClosingOfEmptyComment => "AbruptClosingOfEmptyComment",
            Self::CdataInHtmlContent => "CdataInHtmlContent",
            Self::DuplicateAttribute => "DuplicateAttribute",
            Self::EndTagWithAttributes => "EndTagWithAttributes",
            Self::EofBeforeTagName => "EofBeforeTagName",
            Self::EofInCdata => "EofInCdata",
            Self::EofInComment => "EofInComment",
            Self::EofInTag => "EofInTag",
            Self::IncorrectlyClosedComment => "IncorrectlyClosedComment",
            Self::IncorrectlyOpenedComment => "IncorrectlyOpenedComment",
            Self::InvalidFirstCharacterOfTagName => "InvalidFirstCharacterOfTagName",
            Self::MissingAttributeValue => "MissingAttributeValue",
            Self::MissingEndTagName => "MissingEndTagName",
            Self::MissingWhitespaceBetweenAttributes => "MissingWhitespaceBetweenAttributes",
            Self::NestedComment => "NestedComment",
            Self::UnexpectedCharacterInAttributeName => "UnexpectedCharacterInAttributeName",
            Self::UnexpectedCharacterInUnquotedAttributeValue => {
                "UnexpectedCharacterInUnquotedAttributeValue"
            }
            Self::UnexpectedEqualsSignBeforeAttributeName => {
                "UnexpectedEqualsSignBeforeAttributeName"
            }
            Self::UnexpectedQuestionMarkInsteadOfTagName => {
                "UnexpectedQuestionMarkInsteadOfTagName"
            }
            Self::XInvalidEndTag => "XInvalidEndTag",
            Self::XMissingEndTag => "XMissingEndTag",
            Self::XMissingInterpolationEnd => "XMissingInterpolationEnd",
            Self::XMissingDirectiveName => "XMissingDirectiveName",
            Self::XMissingDynamicDirectiveArgumentEnd => "XMissingDynamicDirectiveArgumentEnd",
            Self::XVIfNoExpression => "XVIfNoExpression",
            Self::XVIfSameKey => "XVIfSameKey",
            Self::XVElseNoAdjacentIf => "XVElseNoAdjacentIf",
            Self::XVForNoExpression => "XVForNoExpression",
            Self::XVForMalformedExpression => "XVForMalformedExpression",
            Self::XVBindNoExpression => "XVBindNoExpression",
            Self::XVOnNoExpression => "XVOnNoExpression",
            Self::XVSlotMisplaced => "XVSlotMisplaced",
            Self::XVSlotDuplicateSlotNames => "XVSlotDuplicateSlotNames",
            Self::XVModelNoExpression => "XVModelNoExpression",
            Self::XVModelMalformedExpression => "XVModelMalformedExpression",
            Self::DuplicateScriptSetup => "DuplicateScriptSetup",
            Self::DuplicateScript => "DuplicateScript",
            Self::ScriptLangMismatch => "ScriptLangMismatch",
            Self::XDuplicateDirective => "XDuplicateDirective",
            Self::XInvalidExpression => "XInvalidExpression",
            Self::XInvalidMacroType => "XInvalidMacroType",
            Self::XInvalidMacroScopeReference => "XInvalidMacroScopeReference",
            Self::XInvalidPropsDestructure => "XInvalidPropsDestructure",
            Self::XDuplicateMacro => "XDuplicateMacro",
            Self::XUnresolvedImportedMacroType => "XUnresolvedImportedMacroType",
            Self::XMissingMacroSemanticBundle => X_MISSING_MACRO_SEMANTIC_BUNDLE,
            Self::XUnavailableMacroSemanticResult => X_UNAVAILABLE_MACRO_SEMANTIC_RESULT,
            Self::DuplicateTemplate => "DuplicateTemplate",
            Self::MissingSfcEntryBlock => "MissingSfcEntryBlock",
            Self::TemplateFunctionalUnsupported => "TemplateFunctionalUnsupported",
            Self::XCssParseError => "XCssParseError",
            Self::XCodegenEditRefused => "XCodegenEditRefused",
        }
    }

    /// The default human-readable message for this error code (Vue-compatible).
    pub fn message(&self) -> &'static str {
        match self {
            Self::AbruptClosingOfEmptyComment => "Abrupt closing of empty comment.",
            Self::CdataInHtmlContent => "CDATA section is not allowed in HTML content.",
            Self::DuplicateAttribute => "Duplicate attribute.",
            Self::EndTagWithAttributes => "End tag cannot have attributes.",
            Self::EofBeforeTagName => "Unexpected EOF in tag.",
            Self::EofInCdata => "Unexpected EOF in CDATA section.",
            Self::EofInComment => "Unexpected EOF in comment.",
            Self::EofInTag => "Unexpected EOF in tag.",
            Self::IncorrectlyClosedComment => "Incorrectly closed comment.",
            Self::IncorrectlyOpenedComment => "Incorrectly opened comment.",
            Self::InvalidFirstCharacterOfTagName => "Invalid first character of tag name.",
            Self::MissingAttributeValue => "Attribute value was expected.",
            Self::MissingEndTagName => "End tag name was expected.",
            Self::MissingWhitespaceBetweenAttributes => "Whitespace was expected.",
            Self::NestedComment => "Unexpected nested comment.",
            Self::UnexpectedCharacterInAttributeName => "Unexpected character in attribute name.",
            Self::UnexpectedCharacterInUnquotedAttributeValue => {
                "Unexpected character in unquoted attribute value."
            }
            Self::UnexpectedEqualsSignBeforeAttributeName => {
                "Unexpected equals sign before attribute name."
            }
            Self::UnexpectedQuestionMarkInsteadOfTagName => {
                "Unexpected question mark instead of tag name."
            }
            Self::XInvalidEndTag => "Invalid end tag.",
            Self::XMissingEndTag => "Element is missing end tag.",
            Self::XMissingInterpolationEnd => "Interpolation end sign was not found.",
            Self::XMissingDirectiveName => "Legal directive name was expected.",
            Self::XMissingDynamicDirectiveArgumentEnd => {
                "End bracket for dynamic directive argument not found; spaces disallowed."
            }
            Self::XVIfNoExpression => "v-if/v-else-if is missing expression.",
            Self::XVIfSameKey => "v-if/else branches must use unique keys.",
            Self::XVElseNoAdjacentIf => "v-else/v-else-if has no adjacent v-if or v-else-if.",
            Self::XVForNoExpression => "v-for is missing expression.",
            Self::XVForMalformedExpression => "v-for has invalid expression.",
            Self::XVBindNoExpression => "v-bind is missing expression.",
            Self::XVOnNoExpression => "v-on is missing expression.",
            Self::XVSlotMisplaced => "v-slot only works on components or <template> tags.",
            Self::XVSlotDuplicateSlotNames => "Duplicate slot names found.",
            Self::XVModelNoExpression => "v-model is missing expression.",
            Self::XVModelMalformedExpression => {
                "v-model value must be valid JavaScript member expression."
            }
            Self::DuplicateScriptSetup => {
                "Duplicate <script setup> block — only one <script setup> is allowed per SFC."
            }
            Self::DuplicateScript => {
                "Duplicate <script> block — only one plain <script> is allowed per SFC."
            }
            Self::ScriptLangMismatch => {
                "<script> and <script setup> must have the same language type."
            }
            Self::XDuplicateDirective => "Duplicate built-in directive on the same element.",
            Self::XInvalidExpression => "Error parsing JavaScript expression.",
            Self::XInvalidMacroType => "Invalid macro type argument.",
            Self::XInvalidPropsDestructure => "Invalid use of destructured props.",
            Self::XDuplicateMacro => "Duplicate macro call.",
            Self::XInvalidMacroScopeReference => {
                "Macro argument cannot reference locally declared variables."
            }
            Self::XUnresolvedImportedMacroType => {
                "Imported macro type argument could not be resolved."
            }
            Self::XMissingMacroSemanticBundle => "Required macro semantic bundle is missing.",
            Self::XUnavailableMacroSemanticResult => {
                "Macro semantic result is unavailable for code generation."
            }
            Self::DuplicateTemplate => {
                "Single file component can contain only one <template> element."
            }
            Self::MissingSfcEntryBlock => {
                "At least one <template> or <script> is required in a single file component."
            }
            Self::TemplateFunctionalUnsupported => {
                "The <template functional> marker is not supported in Vue 3."
            }
            Self::XCssParseError => "Error parsing or processing CSS.",
            Self::XCodegenEditRefused => "Code generation recorded edits the transform refused.",
        }
    }

    /// True for an error Vue's compiler refuses that still leaves the parsed
    /// template's structure trustworthy: a compile keeps refusing the file,
    /// while a type checker reports it as a warning and checks the template
    /// through it. A key repeated within one `v-if` chain is the one such
    /// error: the chain itself is well formed.
    #[must_use]
    pub fn leaves_template_checkable(self) -> bool {
        // Exhaustive: a new code cannot compile until it chooses whether a
        // checker may check through it.
        match self {
            Self::XVIfSameKey => true,
            Self::AbruptClosingOfEmptyComment
            | Self::CdataInHtmlContent
            | Self::DuplicateAttribute
            | Self::EndTagWithAttributes
            | Self::EofBeforeTagName
            | Self::EofInCdata
            | Self::EofInComment
            | Self::EofInTag
            | Self::IncorrectlyClosedComment
            | Self::IncorrectlyOpenedComment
            | Self::InvalidFirstCharacterOfTagName
            | Self::MissingAttributeValue
            | Self::MissingEndTagName
            | Self::MissingWhitespaceBetweenAttributes
            | Self::NestedComment
            | Self::UnexpectedCharacterInAttributeName
            | Self::UnexpectedCharacterInUnquotedAttributeValue
            | Self::UnexpectedEqualsSignBeforeAttributeName
            | Self::UnexpectedQuestionMarkInsteadOfTagName
            | Self::XInvalidEndTag
            | Self::XMissingEndTag
            | Self::XMissingInterpolationEnd
            | Self::XMissingDirectiveName
            | Self::XMissingDynamicDirectiveArgumentEnd
            | Self::XVIfNoExpression
            | Self::XVElseNoAdjacentIf
            | Self::XVForNoExpression
            | Self::XVForMalformedExpression
            | Self::XVBindNoExpression
            | Self::XVOnNoExpression
            | Self::XVSlotMisplaced
            | Self::XVSlotDuplicateSlotNames
            | Self::XVModelNoExpression
            | Self::XVModelMalformedExpression
            | Self::DuplicateTemplate
            | Self::MissingSfcEntryBlock
            | Self::TemplateFunctionalUnsupported
            | Self::DuplicateScriptSetup
            | Self::DuplicateScript
            | Self::ScriptLangMismatch
            | Self::XDuplicateDirective
            | Self::XInvalidExpression
            | Self::XInvalidMacroType
            | Self::XInvalidMacroScopeReference
            | Self::XInvalidPropsDestructure
            | Self::XDuplicateMacro
            | Self::XUnresolvedImportedMacroType
            | Self::XMissingMacroSemanticBundle
            | Self::XUnavailableMacroSemanticResult
            | Self::XCssParseError
            | Self::XCodegenEditRefused => false,
        }
    }
}

impl std::fmt::Display for CompilerErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message())
    }
}

// =============================================================================
// Diagnostics
// =============================================================================

/// Severity level for a diagnostic message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiagnosticSeverity {
    /// Informational message — does not indicate a problem.
    Info,
    /// Warning — potential issue that doesn't prevent compilation.
    Warning,
    /// Error — compilation problem. May be recoverable (pipeline continues)
    /// or critical (plugin returns `SyntaxResult::Stop`).
    Error,
}

/// A diagnostic message emitted by a plugin during compilation.
#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub severity: DiagnosticSeverity,
    /// Vue-compatible error code.
    pub code: CompilerErrorCode,
    /// Which plugin emitted this diagnostic.
    pub plugin: &'static str,
    /// Human-readable message.
    pub message: String,
    /// Canonically comparable semantic values used to render the message.
    pub arguments: Vec<DiagnosticArg>,
    /// Authored source span for the diagnostic.
    pub span: Span,
}

impl Diagnostic {
    /// Create an error diagnostic with a Vue-compatible error code.
    pub fn error(plugin: &'static str, code: CompilerErrorCode, span: Span) -> Self {
        Self {
            severity: DiagnosticSeverity::Error,
            code,
            plugin,
            message: code.message().to_string(),
            arguments: Vec::new(),
            span,
        }
    }

    /// Create an error with a custom message (overrides the default code message).
    pub fn error_with_message(
        plugin: &'static str,
        code: CompilerErrorCode,
        message: impl Into<String>,
        span: Span,
    ) -> Self {
        Self {
            severity: DiagnosticSeverity::Error,
            code,
            plugin,
            message: message.into(),
            arguments: Vec::new(),
            span,
        }
    }

    /// True for an error that leaves the parsed template untrustworthy to
    /// check: every error except one whose code
    /// [leaves the template checkable](CompilerErrorCode::leaves_template_checkable).
    #[must_use]
    pub fn breaks_template_structure(&self) -> bool {
        self.severity == DiagnosticSeverity::Error && !self.code.leaves_template_checkable()
    }

    /// Create a warning diagnostic with a Vue-compatible error code.
    pub fn warning(plugin: &'static str, code: CompilerErrorCode, span: Span) -> Self {
        Self {
            severity: DiagnosticSeverity::Warning,
            code,
            plugin,
            message: code.message().to_string(),
            arguments: Vec::new(),
            span,
        }
    }

    /// Create an informational diagnostic.
    pub fn info(plugin: &'static str, code: CompilerErrorCode, span: Span) -> Self {
        Self {
            severity: DiagnosticSeverity::Info,
            code,
            plugin,
            message: code.message().to_string(),
            arguments: Vec::new(),
            span,
        }
    }

    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }

    /// Attach one semantic rendering argument without coupling order to display text.
    pub fn with_argument(mut self, argument: DiagnosticArg) -> Self {
        self.arguments.push(argument);
        self
    }
}

/// Sort one Vue parse's diagnostics by the source-local portion of the
/// cross-frontend normative key. The parse identity is constant within this
/// vector and is applied when diagnostics from different sources are merged.
pub fn sort_diagnostics(diagnostics: &mut [Diagnostic]) {
    diagnostics.sort_by(|left, right| {
        left.span
            .start
            .cmp(&right.span.start)
            .then_with(|| left.span.end.cmp(&right.span.end))
            .then_with(|| severity_rank(left.severity).cmp(&severity_rank(right.severity)))
            .then_with(|| left.code.cmp(&right.code))
            .then_with(|| left.arguments.cmp(&right.arguments))
    });
}

const fn severity_rank(severity: DiagnosticSeverity) -> u8 {
    match severity {
        DiagnosticSeverity::Error => 0,
        DiagnosticSeverity::Warning => 1,
        DiagnosticSeverity::Info => 2,
    }
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let severity = match self.severity {
            DiagnosticSeverity::Info => "info",
            DiagnosticSeverity::Warning => "warning",
            DiagnosticSeverity::Error => "error",
        };
        write!(f, "[{}] {}: {}", self.plugin, severity, self.message)
    }
}

// =============================================================================
// Plugin Options and Context
// =============================================================================

/// Predicate for checking whether a tag is a custom element.
pub type IsCustomElementFn = Box<dyn Fn(&[u8]) -> bool>;

pub struct SyntaxPluginOptions {
    // if the tag does not need a closing tag
    pub is_void_tag: fn(&[u8]) -> bool,
    // if the tag is a custom element
    pub is_custom_element: IsCustomElementFn,
}

impl std::fmt::Debug for SyntaxPluginOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyntaxPluginOptions")
            .field("is_void_tag", &"fn(&[u8]) -> bool")
            .field("is_custom_element", &"Box<dyn Fn(&[u8]) -> bool>")
            .finish()
    }
}

impl std::default::Default for SyntaxPluginOptions {
    fn default() -> Self {
        Self {
            is_void_tag,
            is_custom_element: Box::new(|_tag_name: &[u8]| false),
        }
    }
}

pub struct SyntaxPluginContext<'a> {
    pub input: &'a str,
    pub bytes: &'a [u8],
    pub options: &'a SyntaxPluginOptions,
    pub diagnostics: Vec<Diagnostic>,
}

impl<'a> SyntaxPluginContext<'a> {
    /// Report an error with a source span.
    pub fn error_at(&mut self, plugin: &'static str, code: CompilerErrorCode, span: Span) {
        self.diagnostics.push(Diagnostic::error(plugin, code, span));
    }

    /// Report an error with a custom message and source span.
    pub fn error_at_with_message(
        &mut self,
        plugin: &'static str,
        code: CompilerErrorCode,
        message: impl Into<String>,
        span: Span,
    ) {
        self.diagnostics
            .push(Diagnostic::error_with_message(plugin, code, message, span));
    }

    /// Report a warning with a source span.
    pub fn warn_at(&mut self, plugin: &'static str, code: CompilerErrorCode, span: Span) {
        self.diagnostics
            .push(Diagnostic::warning(plugin, code, span));
    }

    /// Check if any error-level diagnostics have been reported.
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error)
    }

    /// Get all diagnostics.
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.diagnostics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The anti-drift pin behind the two transient macro-semantic codes.
    ///
    /// Diagnostic codes cross the crate boundary as the `{:?}` spelling of the
    /// variant, and a downstream classifier
    /// (`verter_session::CompileFailure::blocked_on_unavailable_input`) matches
    /// on the constant. Renaming the variant without updating the constant
    /// would silently reclassify a transient macro-semantic failure as a
    /// permanent verdict on the source bytes — the exact defect the constant
    /// exists to prevent — so it fails here instead.
    #[test]
    fn macro_semantic_constants_match_the_variant_spellings() {
        assert_eq!(
            format!("{:?}", CompilerErrorCode::XMissingMacroSemanticBundle),
            X_MISSING_MACRO_SEMANTIC_BUNDLE,
            "the constant must be the code string this variant actually emits"
        );
        assert_eq!(
            format!("{:?}", CompilerErrorCode::XUnavailableMacroSemanticResult),
            X_UNAVAILABLE_MACRO_SEMANTIC_RESULT,
            "the constant must be the code string this variant actually emits"
        );
        assert_ne!(
            X_MISSING_MACRO_SEMANTIC_BUNDLE, X_UNAVAILABLE_MACRO_SEMANTIC_RESULT,
            "the sibling codes must remain distinguishable"
        );
    }

    /// `code_str()` must equal the `{:?}` (Debug) spelling for EVERY variant,
    /// not merely the two constants the sibling test above pins. The list
    /// below is hand-maintained (not compiler-enforced exhaustive); a new
    /// variant added without a matching `code_str()` arm falls through to
    /// nothing here — `code_str()`'s own match is exhaustive at compile
    /// time, so a missing arm there fails to build, but this list must
    /// still be updated by hand to keep covering it.
    #[test]
    fn code_str_matches_debug_spelling_for_every_variant() {
        use CompilerErrorCode::*;
        let all = [
            AbruptClosingOfEmptyComment,
            CdataInHtmlContent,
            DuplicateAttribute,
            EndTagWithAttributes,
            EofBeforeTagName,
            EofInCdata,
            EofInComment,
            EofInTag,
            IncorrectlyClosedComment,
            IncorrectlyOpenedComment,
            InvalidFirstCharacterOfTagName,
            MissingAttributeValue,
            MissingEndTagName,
            MissingWhitespaceBetweenAttributes,
            NestedComment,
            UnexpectedCharacterInAttributeName,
            UnexpectedCharacterInUnquotedAttributeValue,
            UnexpectedEqualsSignBeforeAttributeName,
            UnexpectedQuestionMarkInsteadOfTagName,
            XInvalidEndTag,
            XMissingEndTag,
            XMissingInterpolationEnd,
            XMissingDirectiveName,
            XMissingDynamicDirectiveArgumentEnd,
            XVIfNoExpression,
            XVIfSameKey,
            XVElseNoAdjacentIf,
            XVForNoExpression,
            XVForMalformedExpression,
            XVBindNoExpression,
            XVOnNoExpression,
            XVSlotMisplaced,
            XVSlotDuplicateSlotNames,
            XVModelNoExpression,
            XVModelMalformedExpression,
            DuplicateScriptSetup,
            DuplicateScript,
            ScriptLangMismatch,
            XDuplicateDirective,
            XInvalidExpression,
            XInvalidMacroType,
            XInvalidMacroScopeReference,
            XInvalidPropsDestructure,
            XDuplicateMacro,
            XUnresolvedImportedMacroType,
            XMissingMacroSemanticBundle,
            XUnavailableMacroSemanticResult,
            DuplicateTemplate,
            MissingSfcEntryBlock,
            TemplateFunctionalUnsupported,
            XCssParseError,
            XCodegenEditRefused,
        ];
        for code in all {
            assert_eq!(
                code.code_str(),
                format!("{code:?}"),
                "code_str() must be the exact Debug spelling for {code:?}"
            );
        }
    }

    #[test]
    fn test_diagnostic_error_creation() {
        let span = Span::new(2, 4);
        let d = Diagnostic::error("test-plugin", CompilerErrorCode::XInvalidEndTag, span);
        assert_eq!(d.severity, DiagnosticSeverity::Error);
        assert_eq!(d.plugin, "test-plugin");
        assert_eq!(d.message, "Invalid end tag.");
        assert_eq!(d.code, CompilerErrorCode::XInvalidEndTag);
        assert_eq!(d.span, span);
    }

    #[test]
    fn test_diagnostic_error_with_custom_message() {
        let d = Diagnostic::error_with_message(
            "test",
            CompilerErrorCode::XMissingEndTag,
            "Element <div> is missing end tag.",
            Span::new(1, 6),
        );
        assert_eq!(d.code, CompilerErrorCode::XMissingEndTag);
        assert_eq!(d.message, "Element <div> is missing end tag.");
    }

    #[test]
    fn test_diagnostic_warning_creation() {
        let d = Diagnostic::warning(
            "parser",
            CompilerErrorCode::DuplicateAttribute,
            Span::new(1, 4),
        );
        assert_eq!(d.severity, DiagnosticSeverity::Warning);
        assert_eq!(d.plugin, "parser");
        assert_eq!(d.message, "Duplicate attribute.");
    }

    #[test]
    fn test_diagnostic_display() {
        let d = Diagnostic::error(
            "script",
            CompilerErrorCode::XInvalidExpression,
            Span::new(1, 2),
        );
        assert_eq!(
            d.to_string(),
            "[script] error: Error parsing JavaScript expression."
        );

        let d = Diagnostic::warning(
            "template",
            CompilerErrorCode::DuplicateAttribute,
            Span::new(1, 2),
        );
        assert_eq!(d.to_string(), "[template] warning: Duplicate attribute.");
    }

    #[test]
    fn test_diagnostic_severity_ordering() {
        assert!(DiagnosticSeverity::Info < DiagnosticSeverity::Warning);
        assert!(DiagnosticSeverity::Warning < DiagnosticSeverity::Error);
    }

    #[test]
    fn test_error_code_messages() {
        assert_eq!(
            CompilerErrorCode::XMissingEndTag.message(),
            "Element is missing end tag."
        );
        assert_eq!(
            CompilerErrorCode::XInvalidEndTag.message(),
            "Invalid end tag."
        );
        assert_eq!(
            CompilerErrorCode::XVIfNoExpression.message(),
            "v-if/v-else-if is missing expression."
        );
    }

    #[test]
    fn test_context_anchored_error_helpers() {
        let opts = SyntaxPluginOptions::default();
        let input = "";
        let mut ctx = SyntaxPluginContext {
            input,
            bytes: input.as_bytes(),
            options: &opts,
            diagnostics: Vec::new(),
        };

        assert!(!ctx.has_errors());

        ctx.error_at(
            "plugin-a",
            CompilerErrorCode::XInvalidEndTag,
            Span::new(1, 2),
        );
        assert!(ctx.has_errors());
        assert_eq!(ctx.diagnostics.len(), 1);

        ctx.warn_at(
            "plugin-a",
            CompilerErrorCode::DuplicateAttribute,
            Span::new(2, 3),
        );
        assert_eq!(ctx.diagnostics.len(), 2);
    }

    #[test]
    fn test_context_error_at_with_span() {
        let opts = SyntaxPluginOptions::default();
        let input = "<div>bad</div>";
        let mut ctx = SyntaxPluginContext {
            input,
            bytes: input.as_bytes(),
            options: &opts,
            diagnostics: Vec::new(),
        };

        ctx.error_at(
            "parser",
            CompilerErrorCode::XInvalidEndTag,
            Span { start: 0, end: 5 },
        );
        assert_eq!(ctx.diagnostics.len(), 1);
        assert_eq!(ctx.diagnostics[0].span, Span { start: 0, end: 5 });
        assert_eq!(ctx.diagnostics[0].code, CompilerErrorCode::XInvalidEndTag);
    }

    #[test]
    fn test_context_take_diagnostics() {
        let opts = SyntaxPluginOptions::default();
        let input = "";
        let mut ctx = SyntaxPluginContext {
            input,
            bytes: input.as_bytes(),
            options: &opts,
            diagnostics: Vec::new(),
        };

        ctx.error_at("a", CompilerErrorCode::XInvalidEndTag, Span::new(1, 2));
        ctx.warn_at("b", CompilerErrorCode::DuplicateAttribute, Span::new(2, 3));

        let diags = ctx.take_diagnostics();
        assert_eq!(diags.len(), 2);
        assert!(ctx.diagnostics.is_empty(), "take_diagnostics should drain");
    }

    #[test]
    fn test_has_errors_ignores_warnings() {
        let opts = SyntaxPluginOptions::default();
        let input = "";
        let mut ctx = SyntaxPluginContext {
            input,
            bytes: input.as_bytes(),
            options: &opts,
            diagnostics: Vec::new(),
        };

        ctx.warn_at("a", CompilerErrorCode::DuplicateAttribute, Span::new(1, 2));
        assert!(!ctx.has_errors(), "warnings should not count as errors");

        ctx.error_at("c", CompilerErrorCode::XMissingEndTag, Span::new(2, 3));
        assert!(ctx.has_errors());
    }
}
