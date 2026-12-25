//! Projects one Svelte component, outside any project, onto the
//! content-mapper plane.
//!
//! The text is the module the editor checks. Like the standalone transform of
//! `sfc_projection_mapper`, it is made from the content it is given alone,
//! behind an unwind boundary, and nothing is retained.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;

use verter_compiler::assembly::source_unit::source_unit_id;
use verter_compiler::framework_common::virtual_file_naming::CarrierCompanionKind;
use verter_compiler::framework_common::vue_projection_backend::{AuthoredRoles, Constructs};
use verter_compiler::svelte::ide::{project_svelte_standalone, DiagnosticSeverity};
use verter_identity::identity::ContentId;
use verter_span::path::canonicalize_path;
use verter_span::Span;

use crate::content_mapper::ContentMapper;
use crate::framework::descriptor::{svelte_descriptor, FrameworkAdapterDescriptor};

/// The logical role the projected module's lineage is minted under.
const CHECKING_UNIT_ROLE: &str = "checking";

/// Something the projection has to say about the component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvelteProjectionDiagnostic {
    pub severity: SvelteProjectionSeverity,
    pub code: &'static str,
    pub message: String,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvelteProjectionSeverity {
    /// The module does not cover the construct.
    Error,
    /// The construct is checked but not stable.
    Information,
}

/// One component's projected module.
#[derive(Debug, Clone)]
pub struct SvelteTransform {
    /// The name the module has in a TypeScript program.
    pub virtual_file: String,
    pub is_jsx: bool,
    pub text: String,
    pub diagnostics: Vec<SvelteProjectionDiagnostic>,
    /// `None` when the projection failed.
    pub plane: Option<Arc<ContentMapper>>,
    /// What the authored ranges the module maps back to are for.
    pub roles: AuthoredRoles,
    /// What the synthesized text stands for.
    pub constructs: Constructs,
    /// Whether the module covers the whole component.
    pub complete: bool,
}

/// Projects Svelte components and names their modules.
pub struct SvelteProjector {
    descriptor: FrameworkAdapterDescriptor,
}

impl SvelteProjector {
    #[must_use]
    pub fn new() -> Self {
        Self {
            descriptor: svelte_descriptor(),
        }
    }

    /// Whether `file_name` is a Svelte component.
    #[must_use]
    pub fn owns(&self, file_name: &str) -> bool {
        let canonical = canonicalize_path(file_name);
        self.modules(&canonical)
            .next()
            .is_some_and(|module| self.component_of_module(&module).as_deref() == Some(&*canonical))
    }

    /// The component whose projected module would sit at `path`. `None` for
    /// any other path, the component's other companions included.
    #[must_use]
    pub fn component_of_module(&self, path: &str) -> Option<String> {
        let companion = self
            .descriptor
            .virtual_file_naming
            .as_ref()?
            .carrier_source_for_companion(
                &canonicalize_path(path),
                self.descriptor.carrier_extension().as_deref(),
            )?;
        (companion.kind == CarrierCompanionKind::Ide).then_some(companion.source)
    }

    /// Every name the module of the component at `canonical` can have, in the
    /// order TypeScript tries them.
    pub fn modules(&self, canonical: &str) -> impl Iterator<Item = String> {
        self.descriptor
            .virtual_file_naming
            .as_ref()
            .map(|naming| naming.ide_carrier_identities(canonical))
            .unwrap_or_default()
            .into_iter()
    }

    /// Project the component at `file_name`. A panic is a diagnostic on the
    /// whole component.
    #[must_use]
    pub fn transform(&self, file_name: &str, content: &str) -> SvelteTransform {
        let canonical = canonicalize_path(file_name);
        // The TypeScript name comes first, the JavaScript one last.
        let mut names = self.modules(&canonical);
        let typed = names.next();
        let Ok(projected) = catch_unwind(AssertUnwindSafe(|| project_svelte_standalone(content)))
        else {
            return SvelteTransform {
                virtual_file: typed.unwrap_or_else(|| canonical.to_string()),
                is_jsx: false,
                text: "export {};".to_string(),
                diagnostics: vec![SvelteProjectionDiagnostic {
                    severity: SvelteProjectionSeverity::Error,
                    code: "svelte-projection-failed",
                    message: "the projection of this component failed".to_string(),
                    span: Span::new(0, content.len() as u32),
                }],
                plane: None,
                roles: AuthoredRoles::default(),
                constructs: Constructs::default(),
                complete: false,
            };
        };
        let name = if projected.is_jsx {
            names.last().or(typed)
        } else {
            typed
        };
        let mut diagnostics: Vec<SvelteProjectionDiagnostic> = projected
            .parse_diagnostics
            .into_iter()
            .map(|reported| SvelteProjectionDiagnostic {
                severity: SvelteProjectionSeverity::Error,
                code: reported.official_code.unwrap_or(reported.code),
                message: reported.message,
                span: reported.span,
            })
            .collect();
        diagnostics.extend(projected.diagnostics.into_iter().map(|reported| {
            SvelteProjectionDiagnostic {
                severity: match reported.severity {
                    DiagnosticSeverity::Error => SvelteProjectionSeverity::Error,
                    DiagnosticSeverity::Information => SvelteProjectionSeverity::Information,
                },
                code: reported.code,
                message: reported.message,
                span: reported.span,
            }
        }));
        SvelteTransform {
            virtual_file: name.unwrap_or_else(|| canonical.to_string()),
            is_jsx: projected.is_jsx,
            text: projected.code,
            complete: diagnostics
                .iter()
                .all(|reported| reported.severity == SvelteProjectionSeverity::Information),
            diagnostics,
            plane: Some(Arc::new(ContentMapper::project(
                source_unit_id(&canonical, CHECKING_UNIT_ROLE),
                &ContentId::from_content_bytes(content.as_bytes()),
                projected.mapping,
            ))),
            roles: projected.roles,
            constructs: projected.constructs,
        }
    }
}

impl Default for SvelteProjector {
    fn default() -> Self {
        Self::new()
    }
}
