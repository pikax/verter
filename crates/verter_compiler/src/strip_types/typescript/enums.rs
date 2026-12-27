//! A TypeScript enum as the JavaScript that builds its object.
//!
//! The initialisers stay where the author wrote them and are stripped like any
//! other expression; what is written goes around them. No constant is folded:
//! an initialiser that only the running program can tell a string from a number
//! is asked then, because a string has no reverse mapping.

use oxc_ast::ast::*;
use oxc_span::GetSpan;
use oxc_syntax::operator::{BinaryOperator, UnaryOperator};
use rustc_hash::{FxHashMap, FxHashSet};

use super::TypeStripper;
use crate::code_transform::CodeTransform;
use crate::utils::oxc::bindings::collect_expression_value_refs;

/// The members of the enums of one scope that are written so far, by the name
/// of their enum. Declarations of one name are one enum.
#[derive(Default)]
pub(crate) struct Enums(FxHashMap<String, FxHashMap<String, Value>>);

/// What is known of a member's value without running the program.
#[derive(Clone, Copy)]
enum Value {
    Number(Option<f64>),
    String,
    Unknown,
}

/// Write the statements that add the members of `ts_enum` to the object of its
/// name in the place of the declaration.
pub(crate) fn strip_enum_members<'a, M: verter_audit::observe::ObserveExec>(
    ts_enum: &TSEnumDeclaration,
    code_transform: &mut CodeTransform<'a, M>,
    source: &'a str,
    enums: &mut Enums,
) {
    let mut stripper = TypeStripper {
        code_transform,
        base_offset: 0,
        source,
        skip_imports: true,
        keeps_enum_exports: false,
        enums: std::mem::take(enums),
    };
    stripper.write_enum(ts_enum, "", "");
    *enums = stripper.enums;
}

impl<'a, M: verter_audit::observe::ObserveExec> TypeStripper<'a, '_, M> {
    /// Convert a TypeScript enum to a JavaScript IIFE pattern.
    pub(super) fn convert_enum(&mut self, ts_enum: &TSEnumDeclaration) {
        let name = ts_enum.id.name.as_str();
        self.write_enum(
            ts_enum,
            &format!("var {name}; (function({name}) {{\n"),
            &format!("}})({name} || ({name} = {{}}))"),
        );
    }

    fn write_enum(&mut self, ts_enum: &TSEnumDeclaration, head: &str, tail: &str) {
        let name = ts_enum.id.name.as_str();
        // A member can name every other one of its enum.
        let mut members = self.enums.0.remove(name).unwrap_or_default();
        for member in &ts_enum.body.members {
            members.insert(member.id.static_name().to_string(), Value::Unknown);
        }

        let mut written = head.to_owned();
        let mut at = ts_enum.span.start;
        let mut previous: Option<(String, Value)> = None;
        for member in &ts_enum.body.members {
            let id = member.id.static_name().to_string();
            let key = format!("{name}[\"{}\"]", escape_js_string(&id));
            let label = escape_js_string(&id);
            let value = match &member.initializer {
                None => {
                    let (text, value) = following(previous.as_ref());
                    written.push_str(&format!("  {name}[{key} = {text}] = \"{label}\";\n"));
                    value
                }
                Some(Expression::StringLiteral(literal)) => {
                    let text = escape_js_string(literal.value.as_str());
                    written.push_str(&format!("  {key} = \"{text}\";\n"));
                    Value::String
                }
                Some(Expression::NumericLiteral(literal)) if literal.value.is_finite() => {
                    let text = literal.value;
                    written.push_str(&format!("  {name}[{key} = {text}] = \"{label}\";\n"));
                    Value::Number(Some(text))
                }
                Some(initializer) => {
                    let value = self.enums.value_of(initializer, name, &members);
                    let (before, after) = match value {
                        Value::Number(_) => {
                            (format!("{name}[{key} = "), format!("] = \"{label}\";\n"))
                        }
                        Value::String => (format!("{key} = "), ";\n".to_owned()),
                        Value::Unknown => (
                            format!("if (typeof ({key} = "),
                            format!(") !== \"string\") {name}[{key}] = \"{label}\";\n"),
                        ),
                    };
                    let span = initializer.span();
                    written.push_str("  ");
                    written.push_str(&before);
                    self.overwrite(at, span.start, &written);
                    self.write_initializer(initializer, name, &members);
                    written = after;
                    at = span.end;
                    value
                }
            };
            members.insert(id, value);
            previous = Some((key, value));
        }
        written.push_str(tail);
        self.overwrite(at, ts_enum.span.end, &written);
        self.enums.0.insert(name.to_owned(), members);
    }

    /// The initialiser without its types. A name of a member is a property of
    /// the enum's object.
    fn write_initializer(
        &mut self,
        initializer: &Expression,
        name: &str,
        members: &FxHashMap<String, Value>,
    ) {
        self.visit_expression(initializer);
        let mut reads = FxHashSet::default();
        collect_expression_value_refs(initializer, self.source, &mut reads);
        for read in reads {
            let member = self.source_text(read.span.start, read.span.end);
            if members.contains_key(member) {
                let key = if read.shorthand {
                    format!("{member}: ")
                } else {
                    String::new()
                };
                let property = format!("{key}{name}.{member}");
                self.overwrite(read.span.start, read.span.end, &property);
            }
        }
    }
}

impl Enums {
    /// Whether an enum of this name is written already in the scope.
    pub(super) fn is_written(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    /// What the syntax of an initialiser of the enum `own` says of its value.
    fn value_of(
        &self,
        expression: &Expression,
        own: &str,
        members: &FxHashMap<String, Value>,
    ) -> Value {
        let of = |expression: &Expression| self.value_of(expression, own, members);
        let member_of = |object: &Expression, property: &str| match object.get_inner_expression() {
            Expression::Identifier(object) if object.name == own => members.get(property).copied(),
            Expression::Identifier(object) if !members.contains_key(object.name.as_str()) => self
                .0
                .get(object.name.as_str())
                .and_then(|members| members.get(property).copied()),
            _ => None,
        };
        match expression.get_inner_expression() {
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => Value::String,
            Expression::NumericLiteral(literal) => Value::Number(Some(literal.value)),
            Expression::Identifier(read) => members
                .get(read.name.as_str())
                .copied()
                .unwrap_or(Value::Unknown),
            Expression::StaticMemberExpression(read) => {
                member_of(&read.object, read.property.name.as_str()).unwrap_or(Value::Unknown)
            }
            Expression::ComputedMemberExpression(read) => match &read.expression {
                Expression::StringLiteral(property) => {
                    member_of(&read.object, property.value.as_str()).unwrap_or(Value::Unknown)
                }
                _ => Value::Unknown,
            },
            Expression::UnaryExpression(unary) => {
                let value = match of(&unary.argument) {
                    Value::Number(value) => value,
                    _ => None,
                };
                match unary.operator {
                    UnaryOperator::UnaryNegation => Value::Number(value.map(|value| -value)),
                    UnaryOperator::UnaryPlus => Value::Number(value),
                    UnaryOperator::BitwiseNot => Value::Number(None),
                    _ => Value::Unknown,
                }
            }
            Expression::BinaryExpression(binary) => match binary.operator {
                BinaryOperator::Addition => match (of(&binary.left), of(&binary.right)) {
                    (Value::String, _) | (_, Value::String) => Value::String,
                    (Value::Number(_), Value::Number(_)) => Value::Number(None),
                    _ => Value::Unknown,
                },
                operator if operator.is_arithmetic() || operator.is_bitwise() => {
                    Value::Number(None)
                }
                _ => Value::Unknown,
            },
            _ => Value::Unknown,
        }
    }
}

/// The value of a member without an initialiser: one more than the `previous`.
fn following(previous: Option<&(String, Value)>) -> (String, Value) {
    match previous {
        None => ("0".to_owned(), Value::Number(Some(0.0))),
        Some((_, Value::Number(Some(value)))) if value.is_finite() => {
            let next = value + 1.0;
            (next.to_string(), Value::Number(Some(next)))
        }
        Some((key, _)) => (format!("{key} + 1"), Value::Number(None)),
    }
}

fn escape_js_string(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}
