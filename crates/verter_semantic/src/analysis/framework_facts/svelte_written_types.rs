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
/// written. A caller can leave out a parameter with a default, unless one after
/// it is required: then the caller passes `undefined` for it.
fn signature(
    type_parameters: Option<&TSTypeParameterDeclaration<'_>>,
    this: Option<&TSThisParameter<'_>>,
    parameters: &FormalParameters<'_>,
    result: Option<&TSTypeAnnotation<'_>>,
    source: &str,
) -> Option<String> {
    let result = type_syntax_display(&result?.type_annotation, source)?;
    let slice = |span: oxc_span::Span| source.get(span.start as usize..span.end as usize);
    let required = parameters
        .items
        .iter()
        .rposition(|parameter| !parameter.optional && parameter.initializer.is_none());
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
    for (index, parameter) in parameters.items.iter().enumerate() {
        let mut text = slice(parameter.pattern.span())?.to_string();
        let annotation = parameter.type_annotation.as_deref();
        let omissible = parameter.optional || parameter.initializer.is_some();
        let before_required = required.is_some_and(|required| index < required);
        if omissible && !before_required {
            text.push('?');
        }
        let mut text = annotated(text, annotation)?;
        if let Some(annotation) = annotation.filter(|_| omissible && before_required) {
            if ends_in_a_type_of_its_own(&annotation.type_annotation) {
                let written = slice(annotation.type_annotation.span())?;
                text.insert(text.len() - written.len(), '(');
                text.push(')');
            }
            text.push_str(" | undefined");
        }
        written.push(text);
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

/// Whether a `|` behind the type would belong to its last part.
fn ends_in_a_type_of_its_own(written: &TSType<'_>) -> bool {
    matches!(
        written,
        TSType::TSFunctionType(_) | TSType::TSConstructorType(_) | TSType::TSConditionalType(_)
    )
}
