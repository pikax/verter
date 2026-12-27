//! What the identifiers of template expressions refer to.

use std::collections::{HashMap, HashSet};

use verter_compiler::{camelize, to_pascal_case};
use verter_parser::svelte_reactivity::RUNE_ROOT_NAMES;
use verter_parser::utils::oxc::bindings::keywords::{is_global, is_keyword};
use verter_session_query::analysis::file_analysis::FileAnalysisSnapshot;
use verter_session_query::analysis::template::{
    TemplateDeclarationKind, TemplateIdentifierAccess, TemplateIdentifierDeclaration,
    TemplateIdentifierReference,
};
use verter_session_query::analysis::types::{AnalyzedBindingKind, LocalDeclarationKind};

use crate::location::Location;
use crate::model::{
    Access, BindingKind, Block, BlockKind, ComponentSurface, ReferenceTarget, ScriptBinding,
    TemplateBinding, TemplateBindingKind, TemplateReference,
};
use crate::session::Session;
use crate::surface::{file_name, svelte_syntax};
use crate::template::Template;

/// The names the script makes visible to the template.
pub(crate) struct Scope {
    values: HashMap<String, ScriptBinding>,
    types: HashMap<String, ScriptBinding>,
    /// The names among `values` a tag can refer to.
    setup: HashSet<String>,
    /// The names a tag may call this component by.
    own_names: Vec<String>,
    svelte: bool,
}

impl Scope {
    pub(crate) fn new(
        session: &Session,
        facts: &FileAnalysisSnapshot,
        blocks: &[Block],
        surface: &ComponentSurface,
    ) -> Self {
        if session.svelte {
            return Self::of_svelte(session, facts, surface);
        }
        let mut scope = Self {
            values: HashMap::new(),
            types: HashMap::new(),
            setup: HashSet::new(),
            svelte: false,
            own_names: surface
                .name
                .iter()
                .map(|name| name.name.as_str())
                .chain(file_name(session))
                .map(str::to_owned)
                .collect(),
        };
        // Without `<script setup>` a script's own bindings stay in its module
        // and the template sees the component instance only.
        if blocks
            .iter()
            .any(|block| block.kind == BlockKind::ScriptSetup)
        {
            scope.add_module(session, facts);
        }
        scope.setup = scope.values.keys().cloned().collect();
        if let Some(options) = &facts.options_api {
            for (kind, fields) in [
                (BindingKind::Setup, &options.setup_fields),
                (BindingKind::Data, &options.data_fields),
            ] {
                for field in fields {
                    let declaration = session.own_location(field.span, &field.name);
                    scope.add_value(&field.name, kind, Some(declaration));
                }
            }
        }
        for prop in &surface.props {
            scope.add_value(&prop.name, BindingKind::Prop, prop.declaration.clone());
        }
        if let Some(options) = &facts.options_api {
            for (kind, fields) in [
                (BindingKind::Computed, &options.computed_fields),
                (BindingKind::Method, &options.methods),
                (BindingKind::Inject, &options.inject_keys),
            ] {
                for field in fields {
                    let declaration = session.own_location(field.span, &field.name);
                    scope.add_value(&field.name, kind, Some(declaration));
                }
            }
        }
        for parameter in &surface.generics {
            scope.add_type(&parameter.name, Some(parameter.declaration.clone()));
        }
        scope
    }

    /// Svelte's markup sees every top-level name of both scripts, and a tag
    /// spells the name exactly.
    fn of_svelte(
        session: &Session,
        facts: &FileAnalysisSnapshot,
        surface: &ComponentSurface,
    ) -> Self {
        let mut scope = Self {
            values: HashMap::new(),
            types: HashMap::new(),
            setup: HashSet::new(),
            own_names: Vec::new(),
            svelte: true,
        };
        scope.add_module(session, facts);
        let script = session
            .host
            .resolve_svelte_script_facts(&session.paths.file);
        for name in svelte_syntax(&script)
            .iter()
            .flat_map(|syntax| syntax.implicit_declarations.iter())
        {
            let declaration = session.own_location(name.name_span, &name.name);
            scope.add_value(&name.name, BindingKind::Let, Some(declaration));
        }
        for parameter in &surface.generics {
            scope.add_type(&parameter.name, Some(parameter.declaration.clone()));
        }
        scope
    }

    fn add_module(&mut self, session: &Session, facts: &FileAnalysisSnapshot) {
        for binding in &facts.bindings {
            let declaration = session.own_location(binding.span, &binding.name);
            self.add_value(&binding.name, binding_kind(binding.kind), Some(declaration));
        }
        for import in &facts.imports {
            for binding in &import.bindings {
                let declaration = Some(session.own_location(binding.span, &binding.name));
                if import.is_type_only || binding.is_type_only {
                    self.add(false, &binding.name, BindingKind::Import, declaration);
                } else {
                    self.add_value(&binding.name, BindingKind::Import, declaration);
                }
            }
        }
        let script = session.host.scheduler_script_analysis(&session.paths.file);
        for binding in script.iter().flat_map(|script| &script.exported_bindings) {
            let declaration = session.own_location(binding.span, &binding.name);
            self.add_value(&binding.name, binding_kind(binding.kind), Some(declaration));
        }
        // What is neither a runtime binding nor an import: types and enums.
        for entry in script.iter().flat_map(|script| &script.declaration_entries) {
            let declaration = Some(session.own_location(entry.name_span, &entry.name));
            match entry.kind {
                LocalDeclarationKind::Type => self.add_type(&entry.name, declaration),
                // A class is already among the bindings.
                LocalDeclarationKind::TypeAndValue => {
                    self.add_value(&entry.name, BindingKind::Enum, declaration);
                }
                LocalDeclarationKind::Value => {}
            }
        }
    }

    fn add(&mut self, value: bool, name: &str, kind: BindingKind, declaration: Option<Location>) {
        let names = if value {
            &mut self.values
        } else {
            &mut self.types
        };
        names
            .entry(name.to_owned())
            .or_insert_with(|| ScriptBinding {
                name: name.to_owned(),
                kind,
                declaration,
            });
    }

    fn add_value(&mut self, name: &str, kind: BindingKind, declaration: Option<Location>) {
        self.add(true, name, kind, declaration);
    }

    fn add_type(&mut self, name: &str, declaration: Option<Location>) {
        self.add(false, name, BindingKind::Type, declaration);
    }

    pub(crate) fn target(
        &self,
        session: &Session,
        reference: &TemplateIdentifierReference,
    ) -> ReferenceTarget {
        if let Some(declaration) = &reference.declaration {
            return ReferenceTarget::Template(template_binding(
                session,
                &reference.name,
                declaration,
            ));
        }
        let name = reference.name.as_str();
        let value = self.values.get(name).or_else(|| {
            // `$count` is the value of the store `count`.
            let store = name.strip_prefix('$').filter(|_| self.svelte)?;
            self.values.get(store)
        });
        let binding = if reference.access == TemplateIdentifierAccess::Type {
            self.types.get(name).or(value)
        } else {
            value
        };
        match binding {
            Some(binding) => ReferenceTarget::Script(binding.clone()),
            None if self.svelte && is_svelte_builtin(name) => ReferenceTarget::Builtin,
            None if !self.svelte && is_builtin(name) => ReferenceTarget::Builtin,
            None => ReferenceTarget::Unresolved,
        }
    }

    /// The script's value `name`.
    pub(crate) fn value(&self, name: &str) -> Option<&ScriptBinding> {
        self.values.get(name)
    }

    /// Whether `tag` names this component itself.
    pub(crate) fn is_own_name(&self, tag: &str) -> bool {
        let tag = to_pascal_case(tag);
        self.own_names
            .iter()
            .any(|name| to_pascal_case(name) == tag)
    }

    /// Whether `tag` is this component's name, letter by letter.
    pub(crate) fn spells_own_name(&self, tag: &str) -> bool {
        self.own_names.iter().any(|name| name == tag)
    }

    /// The script binding a component tag names. A tag may spell the
    /// binding's name in kebab-case or camelCase. `<user-card>` is compiled to
    /// `UserCard` when there is one, and to `userCard` only without it.
    pub(crate) fn component(&self, tag: &str) -> Option<&ScriptBinding> {
        if self.svelte {
            return self.values.get(tag);
        }
        let [written, camel, pascal] = spellings(tag);
        [written, pascal, camel]
            .iter()
            .find(|name| self.setup.contains(*name))
            .and_then(|name| self.values.get(name))
    }
}

/// The names a tag may refer to, in the order Vue tries them on what is
/// registered.
pub(crate) fn spellings(tag: &str) -> [String; 3] {
    [
        tag.to_owned(),
        camelize(tag).into_owned(),
        to_pascal_case(tag),
    ]
}

/// The members of a component instance, and what Vue's compiler leaves alone.
fn is_builtin(name: &str) -> bool {
    is_global(name.as_bytes())
        || is_keyword(name.as_bytes())
        || matches!(
            name,
            "$" | "$attrs"
                | "$data"
                | "$el"
                | "$emit"
                | "$event"
                | "$forceUpdate"
                | "$host"
                | "$nextTick"
                | "$options"
                | "$parent"
                | "$props"
                | "$refs"
                | "$root"
                | "$slots"
                | "$watch"
                | "arguments"
        )
}

/// The runes, the legacy component members, and what every module in a browser
/// sees. A name declared nowhere and missing here is unresolved, so the list
/// holds the globals markup commonly reads.
fn is_svelte_builtin(name: &str) -> bool {
    is_global(name.as_bytes())
        || is_keyword(name.as_bytes())
        || RUNE_ROOT_NAMES.contains(&name)
        || matches!(
            name,
            "$$props" | "$$restProps" | "$$slots" | "arguments" | "globalThis"
        )
        || BROWSER_GLOBALS.contains(&name)
}

const BROWSER_GLOBALS: &[&str] = &[
    "AbortController",
    "AbortSignal",
    "Blob",
    "CustomEvent",
    "DOMParser",
    "Document",
    "Element",
    "Event",
    "File",
    "FileReader",
    "FormData",
    "HTMLElement",
    "Headers",
    "IntersectionObserver",
    "KeyboardEvent",
    "MouseEvent",
    "MutationObserver",
    "Node",
    "Request",
    "ResizeObserver",
    "Response",
    "TextDecoder",
    "TextEncoder",
    "URL",
    "URLSearchParams",
    "WebSocket",
    "Window",
    "alert",
    "atob",
    "btoa",
    "cancelAnimationFrame",
    "clearInterval",
    "clearTimeout",
    "confirm",
    "crypto",
    "customElements",
    "document",
    "fetch",
    "getComputedStyle",
    "getSelection",
    "history",
    "localStorage",
    "location",
    "matchMedia",
    "navigator",
    "performance",
    "prompt",
    "queueMicrotask",
    "requestAnimationFrame",
    "screen",
    "sessionStorage",
    "setInterval",
    "setTimeout",
    "structuredClone",
    "window",
];

/// What the template declares as `name`, as callers see it.
pub(crate) fn template_binding(
    session: &Session,
    name: &str,
    declaration: &TemplateIdentifierDeclaration,
) -> TemplateBinding {
    TemplateBinding {
        kind: match declaration.kind {
            TemplateDeclarationKind::ForAlias => TemplateBindingKind::ForAlias,
            TemplateDeclarationKind::SlotParameter => TemplateBindingKind::SlotProp,
            TemplateDeclarationKind::Markup => TemplateBindingKind::Markup,
            TemplateDeclarationKind::ExpressionLocal => TemplateBindingKind::Local,
        },
        declaration: session.written(
            declaration.span,
            !declaration.shorthand && session.is_written(declaration.span, name),
        ),
    }
}

pub(crate) fn references(
    session: &Session,
    template: &Template,
    scope: &Scope,
) -> Vec<TemplateReference> {
    template
        .references()
        .iter()
        .map(|reference| {
            let target = scope.target(session, reference);
            // `$count` reads the store `count`.
            let referred = match &target {
                ReferenceTarget::Script(binding) => &binding.name,
                _ => &reference.name,
            };
            let exact = !reference.shorthand && session.is_written(reference.span, referred);
            TemplateReference {
                name: reference.name.clone(),
                location: session.written(reference.span, exact),
                access: match reference.access {
                    TemplateIdentifierAccess::Read => Access::Read,
                    TemplateIdentifierAccess::Write => Access::Write,
                    TemplateIdentifierAccess::Call => Access::Call,
                    TemplateIdentifierAccess::Type => Access::Type,
                },
                target,
            }
        })
        .collect()
}

fn binding_kind(kind: AnalyzedBindingKind) -> BindingKind {
    match kind {
        AnalyzedBindingKind::Const => BindingKind::Const,
        AnalyzedBindingKind::Let => BindingKind::Let,
        AnalyzedBindingKind::Var => BindingKind::Var,
        AnalyzedBindingKind::Function | AnalyzedBindingKind::AsyncFunction => BindingKind::Function,
        AnalyzedBindingKind::Class => BindingKind::Class,
    }
}
