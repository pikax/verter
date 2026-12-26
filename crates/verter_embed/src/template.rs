//! The template of one component, in the form its language is read in.

use verter_session::SvelteMarkup;
use verter_session_query::analysis::template::{
    TemplateAnalysisSnapshot, TemplateDiagnosticSeverity, TemplateIdentifierReference,
};
use verter_span::Span;

use crate::model::{Diagnostic, Severity};
use crate::session::{byte_range, Session};

pub(crate) enum Template {
    Vue(Box<TemplateAnalysisSnapshot>),
    Svelte(Box<SvelteMarkup>),
}

/// A `<slot>` element.
pub(crate) struct Outlet<'t> {
    pub(crate) name: &'t str,
    pub(crate) span: Span,
    /// The names of the values it hands to its content.
    pub(crate) props: Vec<&'t str>,
}

impl Template {
    pub(crate) fn read(session: &Session) -> Option<Self> {
        let file = &session.paths.file;
        if session.svelte {
            let markup = session.host.svelte_markup(file)?;
            Some(Self::Svelte(Box::new(markup)))
        } else {
            let template = session.host.own_template_analysis(file)?;
            Some(Self::Vue(Box::new(template)))
        }
    }

    pub(crate) fn references(&self) -> &[TemplateIdentifierReference] {
        match self {
            Self::Vue(template) => &template.identifier_references,
            Self::Svelte(markup) => &markup.references,
        }
    }

    /// The names that stand for two things at once, such as the `count` of
    /// `:count`.
    pub(crate) fn shorthand_names(&self) -> impl Iterator<Item = Span> + '_ {
        self.references().iter().flat_map(|reference| {
            let declaration = reference.declaration.as_ref();
            [
                reference.shorthand.then_some(reference.span),
                declaration.and_then(|name| name.shorthand.then_some(name.span)),
            ]
            .into_iter()
            .flatten()
        })
    }

    pub(crate) fn outlets(&self) -> Vec<Outlet<'_>> {
        match self {
            Self::Vue(template) => template
                .defined_slots
                .iter()
                .map(|slot| Outlet {
                    name: &slot.name,
                    span: slot.span,
                    props: slot.binding_names.iter().map(String::as_str).collect(),
                })
                .collect(),
            Self::Svelte(markup) => markup
                .inventory
                .outlets
                .iter()
                .map(|slot| Outlet {
                    name: &slot.name,
                    span: slot.span,
                    props: slot.props.iter().map(|(name, _)| name.as_str()).collect(),
                })
                .collect(),
        }
    }

    /// Whether every expression and construct was understood.
    pub(crate) fn is_complete(&self) -> bool {
        match self {
            Self::Vue(template) => !template.has_expression_errors,
            Self::Svelte(markup) => !markup.inventory.incomplete,
        }
    }

    /// Whether the markup stops being read partway, and with it every block that
    /// follows.
    pub(crate) fn is_cut_short(&self) -> bool {
        match self {
            Self::Vue(_) => false,
            Self::Svelte(markup) => markup.inventory.cut_short,
        }
    }

    /// What reading the expressions reported, beside the parser's own
    /// diagnostics.
    pub(crate) fn diagnostics(&self, source: &str) -> Vec<Diagnostic> {
        match self {
            Self::Vue(template) => template
                .expression_diagnostics
                .iter()
                .map(|diagnostic| Diagnostic {
                    severity: match diagnostic.severity {
                        TemplateDiagnosticSeverity::Error => Severity::Error,
                        TemplateDiagnosticSeverity::Warning => Severity::Warning,
                        TemplateDiagnosticSeverity::Info => Severity::Info,
                    },
                    code: diagnostic.code.to_string(),
                    message: diagnostic.message.to_string(),
                    range: byte_range(diagnostic.span),
                })
                .collect(),
            Self::Svelte(markup) => markup
                .inventory
                .problems(source)
                .into_iter()
                .map(|problem| Diagnostic {
                    severity: Severity::Error,
                    code: problem.code.to_owned(),
                    message: problem.message,
                    range: byte_range(problem.span),
                })
                .collect(),
        }
    }
}
