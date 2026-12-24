//! What the identifiers of template expressions refer to.

use std::collections::{HashMap, HashSet};

use verter_compiler::{camelize, to_pascal_case};
use verter_parser::utils::oxc::bindings::keywords::{is_global, is_keyword};
use verter_session_query::analysis::file_analysis::FileAnalysisSnapshot;
use verter_session_query::analysis::template::{
    TemplateAnalysisSnapshot, TemplateDeclarationKind, TemplateIdentifierAccess,
    TemplateIdentifierReference,
};
use verter_session_query::analysis::types::{AnalyzedBindingKind, LocalDeclarationKind};

use crate::model::{
    Access, BindingKind, Block, BlockKind, ComponentSurface, Location, ReferenceTarget,
    ScriptBinding, TemplateBinding, TemplateBindingKind, TemplateReference,
};
use crate::session::{byte_range, Session};
use crate::surface::file_name;

/// The names the script makes visible to the template.
pub(crate) struct Scope {
    values: HashMap<String, ScriptBinding>,
    types: HashMap<String, ScriptBinding>,
    /// The names among `values` a tag can refer to.
    setup: HashSet<String>,
    /// The names, in PascalCase, a tag may call this component by.
    own_names: Vec<String>,
}

impl Scope {
    pub(crate) fn new(
        session: &Session,
        facts: &FileAnalysisSnapshot,
        blocks: &[Block],
        surface: &ComponentSurface,
    ) -> Self {
        let mut scope = Self {
            values: HashMap::new(),
            types: HashMap::new(),
            setup: HashSet::new(),
            own_names: surface
                .name
                .iter()
                .map(|name| name.name.as_str())
                .chain(file_name(session))
                .map(to_pascal_case)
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
                    scope.add_value(&field.name, kind, Some(session.own_location(field.span)));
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
                    scope.add_value(&field.name, kind, Some(session.own_location(field.span)));
                }
            }
        }
        for parameter in &surface.generics {
            scope.add_type(&parameter.name, Some(parameter.declaration.clone()));
        }
        scope
    }

    fn add_module(&mut self, session: &Session, facts: &FileAnalysisSnapshot) {
        for binding in &facts.bindings {
            let kind = match binding.kind {
                AnalyzedBindingKind::Const => BindingKind::Const,
                AnalyzedBindingKind::Let => BindingKind::Let,
                AnalyzedBindingKind::Var => BindingKind::Var,
                AnalyzedBindingKind::Function | AnalyzedBindingKind::AsyncFunction => {
                    BindingKind::Function
                }
                AnalyzedBindingKind::Class => BindingKind::Class,
            };
            let declaration = session.own_location(binding.span);
            self.add_value(&binding.name, kind, Some(declaration));
        }
        for import in &facts.imports {
            for binding in &import.bindings {
                let declaration = Some(session.own_location(binding.span));
                if import.is_type_only || binding.is_type_only {
                    self.add(false, &binding.name, BindingKind::Import, declaration);
                } else {
                    self.add_value(&binding.name, BindingKind::Import, declaration);
                }
            }
        }
        // What is neither a runtime binding nor an import: types and enums.
        let script = session.host.scheduler_script_analysis(&session.paths.file);
        for entry in script.iter().flat_map(|script| &script.declaration_entries) {
            let declaration = Some(session.own_location(entry.name_span));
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

    fn target(&self, reference: &TemplateIdentifierReference) -> ReferenceTarget {
        if let Some(declaration) = &reference.declaration {
            return ReferenceTarget::Template(TemplateBinding {
                kind: match declaration.kind {
                    TemplateDeclarationKind::ForAlias => TemplateBindingKind::ForAlias,
                    TemplateDeclarationKind::SlotParameter => TemplateBindingKind::SlotProp,
                    TemplateDeclarationKind::ExpressionLocal => TemplateBindingKind::Local,
                },
                declaration: byte_range(declaration.span),
            });
        }
        let name = reference.name.as_str();
        let value = self.values.get(name);
        let binding = if reference.access == TemplateIdentifierAccess::Type {
            self.types.get(name).or(value)
        } else {
            value
        };
        match binding {
            Some(binding) => ReferenceTarget::Script(binding.clone()),
            None if is_builtin(name) => ReferenceTarget::Builtin,
            None => ReferenceTarget::Unresolved,
        }
    }

    /// Whether `tag` names this component itself.
    pub(crate) fn is_own_name(&self, tag: &str) -> bool {
        self.own_names.contains(&to_pascal_case(tag))
    }

    /// The script binding a component tag names. A tag may spell the
    /// binding's name in kebab-case or camelCase.
    pub(crate) fn component(&self, tag: &str) -> Option<&ScriptBinding> {
        spellings(tag)
            .iter()
            .find(|name| self.setup.contains(*name))
            .and_then(|name| self.values.get(name))
    }
}

/// The names a tag may refer to, in the order Vue tries them.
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

pub(crate) fn references(
    template: &TemplateAnalysisSnapshot,
    scope: &Scope,
) -> Vec<TemplateReference> {
    template
        .identifier_references
        .iter()
        .map(|reference| TemplateReference {
            name: reference.name.clone(),
            range: byte_range(reference.span),
            access: match reference.access {
                TemplateIdentifierAccess::Read => Access::Read,
                TemplateIdentifierAccess::Write => Access::Write,
                TemplateIdentifierAccess::Call => Access::Call,
                TemplateIdentifierAccess::Type => Access::Type,
            },
            target: scope.target(reference),
        })
        .collect()
}
