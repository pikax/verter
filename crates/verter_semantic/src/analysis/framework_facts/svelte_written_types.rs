//! The types an instance script writes on its own declarations, as text.

use rustc_hash::FxHashMap;

use oxc_ast::ast::{
    FormalParameters, Function, TSThisParameter, TSTypeAnnotation, TSTypeParameterDeclaration,
};

use super::*;

#[derive(Clone, Copy)]
enum Declared<'p, 'a> {
    Variable(&'p VariableDeclarator<'a>),
    Function(&'p Function<'a>),
}

/// The top-level variables and functions of one script, by name.
///
/// A name declared more than once, such as an overloaded function, has no
/// single written type and holds `None`.
#[derive(Default)]
pub(super) struct WrittenTypes<'p, 'a>(FxHashMap<&'p str, Option<Declared<'p, 'a>>>);

impl<'p, 'a> WrittenTypes<'p, 'a> {
    pub(super) fn add_statement(&mut self, statement: &'p Statement<'a>) {
        let declaration = match statement {
            Statement::ExportDeclaration(export) => Some(&export.declaration),
            other => other.as_declaration(),
        };
        match declaration {
            Some(Declaration::VariableDeclaration(variables)) => {
                for variable in &variables.declarations {
                    if let BindingPattern::BindingIdentifier(id) = &variable.id {
                        self.add(id.name.as_str(), Declared::Variable(variable));
                    }
                }
            }
            Some(Declaration::FunctionDeclaration(function)) => {
                if let Some(id) = &function.id {
                    self.add(id.name.as_str(), Declared::Function(function));
                }
            }
            _ => {}
        }
    }

    fn add(&mut self, name: &'p str, declared: Declared<'p, 'a>) {
        self.0
            .entry(name)
            .and_modify(|known| *known = None)
            .or_insert(Some(declared));
    }

    /// The type written on `name`, or `None` where nothing is written.
    pub(super) fn text(&self, name: &str, source: &str) -> Option<String> {
        match (*self.0.get(name)?)? {
            Declared::Variable(variable) => variable_type(variable, source),
            Declared::Function(function) => function_type(function, source),
        }
    }
}

/// The variable's annotation, or the type of the function it is set to.
fn variable_type(variable: &VariableDeclarator<'_>, source: &str) -> Option<String> {
    if let Some(annotation) = &variable.type_annotation {
        return type_syntax_display(&annotation.type_annotation, source);
    }
    match variable.init.as_ref()? {
        Expression::ArrowFunctionExpression(arrow) => signature(
            arrow.type_parameters.as_deref(),
            None,
            &arrow.params,
            arrow.return_type.as_deref(),
            source,
        ),
        Expression::FunctionExpression(function) => function_type(function, source),
        _ => None,
    }
}

fn function_type(function: &Function<'_>, source: &str) -> Option<String> {
    signature(
        function.type_parameters.as_deref(),
        function.this_param.as_deref(),
        &function.params,
        function.return_type.as_deref(),
        source,
    )
}

/// `(id: number, at?: string) => void` for a function whose result type is
/// written. A parameter with a default is optional to a caller.
fn signature(
    type_parameters: Option<&TSTypeParameterDeclaration<'_>>,
    this: Option<&TSThisParameter<'_>>,
    parameters: &FormalParameters<'_>,
    result: Option<&TSTypeAnnotation<'_>>,
    source: &str,
) -> Option<String> {
    let result = type_syntax_display(&result?.type_annotation, source)?;
    let slice = |span: oxc_span::Span| source.get(span.start as usize..span.end as usize);
    let annotated = |mut text: String, annotation: Option<&TSTypeAnnotation<'_>>| {
        if let Some(annotation) = annotation {
            text.push_str(": ");
            text.push_str(slice(annotation.type_annotation.span())?);
        }
        Some(text)
    };
    let mut written = Vec::new();
    if let Some(this) = this {
        let annotation = this.type_annotation.as_deref();
        written.push(annotated("this".to_string(), annotation)?);
    }
    for parameter in &parameters.items {
        let mut text = slice(parameter.pattern.span())?.to_string();
        if parameter.optional || parameter.initializer.is_some() {
            text.push('?');
        }
        written.push(annotated(text, parameter.type_annotation.as_deref())?);
    }
    if let Some(rest) = &parameters.rest {
        let text = format!("...{}", slice(rest.rest.argument.span())?);
        written.push(annotated(text, rest.type_annotation.as_deref())?);
    }
    let type_parameters = match type_parameters {
        Some(declared) => slice(declared.span)?,
        None => "",
    };
    let parameters = written.join(", ");
    Some(format!("{type_parameters}({parameters}) => {result}"))
}
