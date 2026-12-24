use std::sync::Arc;

use verter_compiler::RecoveredSyntaxDiagnostic;
use verter_session::HostSeverity;
use verter_session_query::analysis::template::{
    TemplateAnalysisSnapshot, TemplateDiagnosticSeverity,
};

use crate::blocks::{blocks, ParsedBlock};
use crate::input::{AnalyzeError, ComponentInput, FileAccess};
use crate::model::{
    Block, BlockKind, ByteRange, ComponentAnalysis, Diagnostic, Severity, TemplateStatus,
};
use crate::references::{references, Scope};
use crate::session::{byte_range, Session};
use crate::surface::surface;
use crate::usages::usages;

/// Analyse one component.
///
/// Everything beyond the component's own bytes is read through `files`. Code
/// that does not parse is described by the result's diagnostics, beside the
/// facts about the parts that did.
///
/// # Errors
///
/// When the input is not a component Verter can read at all; see
/// [`AnalyzeError`].
pub fn analyze(
    input: &ComponentInput<'_>,
    files: impl FileAccess + 'static,
) -> Result<ComponentAnalysis, AnalyzeError> {
    let session = Session::open(input, Arc::new(files))?;
    let facts = session.facts()?;
    let own_template = session.host.own_template_analysis(&session.paths.file);
    let template = own_template.as_ref();
    let script_errors = session.host.script_syntax_errors(&session.paths.file);

    let parsed = blocks(&session);
    let external = parsed.iter().any(|block| block.external);
    let blocks: Vec<Block> = parsed
        .into_iter()
        .map(|ParsedBlock { block, .. }| block)
        .collect();

    let mut surface = surface(&session, &facts, &blocks, template)?;
    // Whatever a file named by `src` declares is not part of the surface.
    surface.complete &= !external && script_errors.is_empty();
    let scope = Scope::new(&session, &facts, &blocks, &surface);

    Ok(ComponentAnalysis {
        path: session.path().to_owned(),
        diagnostics: diagnostics(&session, &script_errors, template),
        template_status: template_status(&blocks, template),
        references: template.map_or_else(Vec::new, |template| references(template, &scope)),
        usages: template.map_or_else(Vec::new, |template| {
            usages(&session, &facts, template, &scope)
        }),
        surface,
        blocks,
        // Last: every step above may ask for a file.
        requested_files: session.requested_files(),
    })
}

fn template_status(
    blocks: &[Block],
    template: Option<&TemplateAnalysisSnapshot>,
) -> TemplateStatus {
    let Some(block) = blocks
        .iter()
        .find(|block| block.kind == BlockKind::Template)
    else {
        return TemplateStatus::Absent;
    };
    match template {
        Some(_) if block.attribute("src").is_some() => TemplateStatus::Unavailable,
        Some(template) if template.has_expression_errors => TemplateStatus::Partial,
        Some(_) => TemplateStatus::Complete,
        None => TemplateStatus::Unavailable,
    }
}

fn diagnostics(
    session: &Session,
    script_errors: &[RecoveredSyntaxDiagnostic],
    template: Option<&TemplateAnalysisSnapshot>,
) -> Vec<Diagnostic> {
    let parsing = session
        .parse_diagnostics
        .iter()
        .map(|diagnostic| Diagnostic {
            severity: match diagnostic.severity {
                HostSeverity::Error => Severity::Error,
                HostSeverity::Warning => Severity::Warning,
                HostSeverity::Info => Severity::Info,
            },
            code: diagnostic.code.to_string(),
            message: diagnostic.message.to_string(),
            range: byte_range(diagnostic.span),
        });
    let scripts = script_errors.iter().map(|error| Diagnostic {
        severity: Severity::Error,
        code: "ScriptSyntax".to_owned(),
        message: error.message.clone(),
        range: ByteRange::new(error.start as usize, error.end as usize),
    });
    let expressions = template
        .into_iter()
        .flat_map(|template| &template.expression_diagnostics)
        .map(|diagnostic| Diagnostic {
            severity: match diagnostic.severity {
                TemplateDiagnosticSeverity::Error => Severity::Error,
                TemplateDiagnosticSeverity::Warning => Severity::Warning,
                TemplateDiagnosticSeverity::Info => Severity::Info,
            },
            code: diagnostic.code.to_string(),
            message: diagnostic.message.to_string(),
            range: byte_range(diagnostic.span),
        });
    let mut all: Vec<Diagnostic> = parsing.chain(scripts).chain(expressions).collect();
    all.sort_by(|a, b| {
        (a.range, a.severity, &a.code, &a.message).cmp(&(b.range, b.severity, &b.code, &b.message))
    });
    all.dedup();
    all
}
