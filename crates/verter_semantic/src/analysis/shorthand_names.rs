//! Names a script writes once for two things.
//!
//! `{ title }` names a property and a variable, `import { title }` the export of
//! a module and the binding for it, and `constructor(readonly title)` a parameter
//! and a property. Changing the bytes of such a name changes both, so whoever
//! edits one of them has to know.

use oxc_ast::ast::{
    AssignmentTargetPropertyIdentifier, BindingPattern, BindingProperty, ExportSpecifier,
    FormalParameter, ImportSpecifier, ObjectProperty, Program,
};
use oxc_ast_visit::{walk, Visit};
use oxc_span::GetSpan;
use verter_span::Span;

/// The names of `program` that stand for two things, in source order.
pub(crate) fn collect_shorthand_names(program: &Program<'_>) -> Vec<Span> {
    let mut visitor = ShorthandNames::default();
    verter_parser::oxc_parse::with_program_stack(program, || visitor.visit_program(program));
    visitor.names.sort_unstable_by_key(|name| name.start);
    visitor.names
}

#[derive(Default)]
struct ShorthandNames {
    names: Vec<Span>,
}

impl ShorthandNames {
    fn add(&mut self, name: oxc_span::Span) {
        self.names.push(Span::new(name.start, name.end));
    }
}

impl<'a> Visit<'a> for ShorthandNames {
    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        if it.shorthand {
            self.add(it.key.span());
        }
        walk::walk_object_property(self, it);
    }

    fn visit_binding_property(&mut self, it: &BindingProperty<'a>) {
        if it.shorthand {
            self.add(it.key.span());
        }
        walk::walk_binding_property(self, it);
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.add(it.binding.span);
        walk::walk_assignment_target_property_identifier(self, it);
    }

    fn visit_formal_parameter(&mut self, it: &FormalParameter<'a>) {
        if it.accessibility.is_some() || it.readonly || it.r#override {
            if let BindingPattern::BindingIdentifier(name) = &it.pattern {
                self.add(name.span);
            }
        }
        walk::walk_formal_parameter(self, it);
    }

    fn visit_import_specifier(&mut self, it: &ImportSpecifier<'a>) {
        if it.imported.span() == it.local.span {
            self.add(it.local.span);
        }
    }

    fn visit_export_specifier(&mut self, it: &ExportSpecifier<'a>) {
        if it.local.span() == it.exported.span() {
            self.add(it.local.span());
        }
    }
}
