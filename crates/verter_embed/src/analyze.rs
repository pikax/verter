use std::sync::Arc;

use verter_session::{HostDiagnostic, HostSeverity};

use crate::blocks::{blocks, ParsedBlock};
use crate::input::{AnalyzeError, ComponentInput, FileAccess};
use crate::model::{
    Block, BlockKind, ByteRange, ComponentAnalysis, Diagnostic, Severity, TemplateStatus,
};
use crate::references::{references, Scope};
use crate::session::{byte_range, Session};
use crate::surface::surface;
use crate::template::Template;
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
    let own_template = Template::read(&session);
    let template = own_template.as_ref();
    let script_errors = script_errors(&session);

    let parsed = blocks(&session);
    let external = parsed.iter().any(|block| block.external);
    let blocks: Vec<Block> = parsed
        .into_iter()
        .map(|ParsedBlock { block, .. }| block)
        .collect();

    let (mut surface, surface_problems) = surface(&session, &facts, &blocks, template)?;
    // Whatever a file named by `src` or a script that was not read declares is
    // not part of the surface.
    surface.complete &=
        !external && script_errors.is_empty() && !template.is_some_and(Template::is_cut_short);
    let scope = Scope::new(&session, &facts, &blocks, &surface);

    Ok(ComponentAnalysis {
        path: session.path().to_owned(),
        diagnostics: diagnostics(&session, script_errors, surface_problems, template),
        template_status: template_status(&blocks, template),
        references: template
            .map_or_else(Vec::new, |template| references(&session, template, &scope)),
        usages: template.map_or_else(Vec::new, |template| {
            usages(&session, &facts, template, &scope)
        }),
        surface,
        blocks,
        // Last: every step above may ask for a file.
        requested_files: session.requested_files(),
    })
}

fn template_status(blocks: &[Block], template: Option<&Template>) -> TemplateStatus {
    let Some(block) = blocks
        .iter()
        .find(|block| matches!(block.kind, BlockKind::Template | BlockKind::Markup))
    else {
        return TemplateStatus::Absent;
    };
    match template {
        Some(_) if block.attribute("src").is_some() => TemplateStatus::Unavailable,
        Some(template) if !template.is_complete() => TemplateStatus::Partial,
        Some(_) => TemplateStatus::Complete,
        None => TemplateStatus::Unavailable,
    }
}

fn diagnostics(
    session: &Session,
    script_errors: Vec<Diagnostic>,
    surface_problems: Vec<Diagnostic>,
    template: Option<&Template>,
) -> Vec<Diagnostic> {
    let parsing = session.parse_diagnostics.iter().map(diagnostic);
    let expressions = template
        .into_iter()
        .flat_map(|template| template.diagnostics(&session.source));
    let all = parsing.chain(script_errors).chain(surface_problems);
    in_order(all.chain(expressions).collect())
}

/// Where the component's scripts do not parse.
fn script_errors(session: &Session) -> Vec<Diagnostic> {
    let errors = session.host.script_syntax_errors(&session.paths.file);
    let errors = errors.into_iter().map(|error| Diagnostic {
        severity: Severity::Error,
        code: "ScriptSyntax".to_owned(),
        message: error.message,
        range: ByteRange::new(error.start as usize, error.end as usize),
    });
    errors.collect()
}

pub(crate) fn diagnostic(reported: &HostDiagnostic) -> Diagnostic {
    Diagnostic {
        severity: match reported.severity {
            HostSeverity::Error => Severity::Error,
            HostSeverity::Warning => Severity::Warning,
            HostSeverity::Info => Severity::Info,
        },
        code: reported.code.clone(),
        message: reported.message.clone(),
        range: byte_range(reported.span),
    }
}

/// `problems` in source order, each once.
pub(crate) fn in_order(mut problems: Vec<Diagnostic>) -> Vec<Diagnostic> {
    problems.sort_by(|a, b| {
        (a.range, a.severity, &a.code, &a.message).cmp(&(b.range, b.severity, &b.code, &b.message))
    });
    problems.dedup();
    problems
}
