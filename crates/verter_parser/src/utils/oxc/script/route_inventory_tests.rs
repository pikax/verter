use super::route_inventory::{
    build_script_route_inventory, build_script_route_inventory_with_owners,
    triple_slash_path_references,
};
use crate::oxc_parse::Parser;
use oxc_allocator::Allocator;
use oxc_span::SourceType;
use verter_session_query::analysis::route_inventory::{
    RouteCapability, RouteImportForm, RouteImportedName, ScriptExportAssignmentRoute,
    ScriptImportRoute, ScriptLocalExportRoute, ScriptReexportRoute, ScriptRouteCounts,
    ScriptSideEffectImport, ScriptWildcardRoute,
};
use verter_type_expr::TopLevelOwnerId;

fn parse(source: &str) -> oxc_parser::ParserReturn<'_> {
    let allocator = Box::leak(Box::new(Allocator::default()));
    Parser::new(allocator, source, SourceType::ts()).parse()
}

#[test]
fn module_identity_comes_from_top_level_syntax_even_without_route_rows() {
    for (source, expected) in [
        ("export {};", true),
        ("export = 42;", true),
        ("import x = require('x');", true),
        ("import X = N.X;", false),
        ("export import X = N.X;", true),
        ("namespace N { export interface X {} }", false),
        ("import('x');", false),
        ("if (ok) /; export {}/.test(x);", false),
        ("if (ok) /; export {}/.test(x); export {};", true),
    ] {
        let parsed = parse(source);
        assert!(
            parsed.diagnostics.is_empty(),
            "{source}: {:?}",
            parsed.diagnostics
        );
        assert_eq!(
            build_script_route_inventory(&parsed.program).has_module_syntax,
            expected,
            "{source}"
        );
    }
}

#[test]
fn script_route_inventory_captures_only_closed_route_facts() {
    let source = r#"
import type DefaultType from './default'
import { Foo as LocalFoo, type Bar } from './named'
import * as NS from './namespace'
import './side-effect'
import {} from './empty'
export { LocalFoo as PublicFoo, type Bar as PublicBar }
export { Source as Alias, type TypeSource } from './direct'
export * from './star'
export type * from './types'
export * as Bag from './bag'
export interface Shape { value: string }
export class Klass {}
export const value = 1
export default value
export = NS
type Hidden = { ignored: true }
"#;
    let parsed = parse(source);
    assert!(!parsed.fatal_error, "fixture must parse");
    let inventory = build_script_route_inventory(&parsed.program);
    let owner = TopLevelOwnerId::ordinary_file();

    assert_eq!(
        inventory.counts,
        ScriptRouteCounts {
            top_level_statement_count: parsed.program.body.len(),
            import_binding_count: 4,
            bindingless_import_count: 2,
            direct_reexport_count: 2,
            wildcard_reexport_count: 3,
            local_export_count: 6,
            export_assignment_count: 1,
        }
    );
    assert_eq!(
        inventory.imports,
        [
            ScriptImportRoute {
                owner,
                local: "DefaultType".into(),
                source: "./default".into(),
                form: RouteImportForm::Default,
                capability: RouteCapability::TypeOnly,
                imported: RouteImportedName::Name("default".into()),
            },
            ScriptImportRoute {
                owner,
                local: "LocalFoo".into(),
                source: "./named".into(),
                form: RouteImportForm::Named,
                capability: RouteCapability::TypeAndValue,
                imported: RouteImportedName::Name("Foo".into()),
            },
            ScriptImportRoute {
                owner,
                local: "Bar".into(),
                source: "./named".into(),
                form: RouteImportForm::Named,
                capability: RouteCapability::TypeOnly,
                imported: RouteImportedName::Name("Bar".into()),
            },
            ScriptImportRoute {
                owner,
                local: "NS".into(),
                source: "./namespace".into(),
                form: RouteImportForm::Namespace,
                capability: RouteCapability::TypeAndValue,
                imported: RouteImportedName::Namespace,
            },
        ]
    );
    assert_eq!(
        inventory.bindingless_imports,
        [
            ScriptSideEffectImport {
                owner,
                source: "./side-effect".into(),
            },
            ScriptSideEffectImport {
                owner,
                source: "./empty".into(),
            },
        ]
    );
    assert_eq!(
        inventory.reexports,
        [
            ScriptReexportRoute {
                owner,
                exported: "Alias".into(),
                source: "./direct".into(),
                imported: "Source".into(),
                capability: RouteCapability::TypeAndValue,
            },
            ScriptReexportRoute {
                owner,
                exported: "TypeSource".into(),
                source: "./direct".into(),
                imported: "TypeSource".into(),
                capability: RouteCapability::TypeOnly,
            },
        ]
    );
    assert_eq!(
        inventory.wildcard_reexports,
        [
            ScriptWildcardRoute {
                owner,
                source: "./star".into(),
                capability: RouteCapability::TypeAndValue,
                exported_namespace: None,
            },
            ScriptWildcardRoute {
                owner,
                source: "./types".into(),
                capability: RouteCapability::TypeOnly,
                exported_namespace: None,
            },
            ScriptWildcardRoute {
                owner,
                source: "./bag".into(),
                capability: RouteCapability::TypeAndValue,
                exported_namespace: Some("Bag".into()),
            },
        ]
    );
    assert_eq!(
        inventory.local_exports,
        [
            ScriptLocalExportRoute {
                owner,
                exported: "PublicFoo".into(),
                local: "LocalFoo".into(),
                capability: RouteCapability::TypeAndValue,
            },
            ScriptLocalExportRoute {
                owner,
                exported: "PublicBar".into(),
                local: "Bar".into(),
                capability: RouteCapability::TypeOnly,
            },
            ScriptLocalExportRoute {
                owner,
                exported: "Shape".into(),
                local: "Shape".into(),
                capability: RouteCapability::TypeOnly,
            },
            ScriptLocalExportRoute {
                owner,
                exported: "Klass".into(),
                local: "Klass".into(),
                capability: RouteCapability::TypeAndValue,
            },
            ScriptLocalExportRoute {
                owner,
                exported: "value".into(),
                local: "value".into(),
                capability: RouteCapability::ValueOnly,
            },
            ScriptLocalExportRoute {
                owner,
                exported: "default".into(),
                local: "value".into(),
                capability: RouteCapability::ValueOnly,
            },
        ]
    );
    assert_eq!(
        inventory.export_assignments,
        [ScriptExportAssignmentRoute {
            owner,
            local: "NS".into(),
        }]
    );
}

#[test]
fn script_route_inventory_is_body_independent_and_owner_exact() {
    let before = parse(
        "export interface Shared { before: string }\n\
         export { Shared as Public }\n",
    );
    let after = parse(
        "export interface Shared<T> extends Base<T> { after: T; nested: { x: number } }\n\
         export { Shared as Public }\n",
    );
    let module = TopLevelOwnerId::module(0);
    let instance = TopLevelOwnerId::instance(0);
    let owners = [module, instance];
    let before_inventory =
        build_script_route_inventory_with_owners(&before.program, &owners).expect("owner table");
    let after_inventory =
        build_script_route_inventory_with_owners(&after.program, &owners).expect("owner table");

    assert_eq!(before_inventory, after_inventory);
    assert_eq!(before_inventory.local_exports[0].owner, module);
    assert_eq!(before_inventory.local_exports[1].owner, instance);

    let invalid = build_script_route_inventory_with_owners(&after.program, &[module])
        .expect_err("incomplete owner table must fail");
    assert_eq!(invalid.statement_count(), 2);
    assert_eq!(invalid.owner_count(), 1);
}

#[test]
fn default_export_surfaces_route_through_the_default_symbol() {
    let owner = TopLevelOwnerId::ordinary_file();
    for (source, capability) in [
        (
            "export default class Props { label!: string }",
            RouteCapability::TypeAndValue,
        ),
        (
            "export default interface Props { label: string }",
            RouteCapability::TypeOnly,
        ),
        (
            "export default { label: 'ok' } as const",
            RouteCapability::ValueOnly,
        ),
    ] {
        let parsed = parse(source);
        assert!(!parsed.fatal_error, "fixture must parse: {source}");

        let inventory = build_script_route_inventory(&parsed.program);
        assert_eq!(
            inventory.local_exports,
            [ScriptLocalExportRoute {
                owner,
                exported: "default".into(),
                local: "default".into(),
                capability,
            }],
            "the route must target the canonical default header: {source}",
        );
    }
}

fn parse_as(source: &str, source_type: SourceType) -> oxc_parser::ParserReturn<'_> {
    let allocator = Box::leak(Box::new(Allocator::default()));
    Parser::new(allocator, source, source_type).parse()
}

fn exported_names(source: &str, source_type: SourceType) -> Vec<String> {
    let parsed = parse_as(source, source_type);
    assert!(
        parsed.diagnostics.is_empty(),
        "{source}: {:?}",
        parsed.diagnostics
    );
    let mut names: Vec<String> = build_script_route_inventory(&parsed.program)
        .local_exports
        .into_iter()
        .map(|route| route.exported)
        .collect();
    names.sort();
    names
}

#[test]
fn a_declaration_file_module_without_export_declarations_exports_every_declaration() {
    let source = "export function top(): 1;\ndeclare function hidden(): 2;\n\
                  declare namespace N { const c: 3; }\ninterface I {}\ndeclare global { var g: 4; }\n";
    assert_eq!(
        exported_names(source, SourceType::d_ts()),
        ["I", "N", "hidden", "top"]
    );
    // An export declaration ends the implicit exports.
    assert_eq!(
        exported_names(&format!("{source}export {{}};\n"), SourceType::d_ts()),
        ["top"]
    );
    // Outside a declaration file only `export` exports.
    assert_eq!(exported_names(source, SourceType::ts()), ["top"]);
    // A declaration file without module syntax is a global script.
    assert!(exported_names("declare function hidden(): 2;\n", SourceType::d_ts()).is_empty());
}

#[test]
fn an_import_assignment_is_an_import_route() {
    let parsed =
        parse("import N = require('./n');\nimport type T = require('./t');\nimport Q = N.Q;\n");
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let imports = build_script_route_inventory(&parsed.program).imports;
    assert_eq!(
        imports
            .iter()
            .map(|route| (
                route.local.as_str(),
                route.source.as_str(),
                route.form,
                route.capability
            ))
            .collect::<Vec<_>>(),
        [
            (
                "N",
                "./n",
                RouteImportForm::ImportEquals,
                RouteCapability::TypeAndValue
            ),
            (
                "T",
                "./t",
                RouteImportForm::ImportEquals,
                RouteCapability::TypeOnly
            ),
        ]
    );
}

#[test]
fn export_declarations_are_not_export_modifiers() {
    use super::route_inventory::statements_have_export_declarations;
    for (source, expected) in [
        ("export {};", true),
        ("export { a };", true),
        ("export * from './a';", true),
        ("export = a;", true),
        ("export default 1;", true),
        ("export const a = 1;", false),
        ("export function f() {}", false),
        ("export default function f() {}", false),
        ("declare const a: 1;", false),
    ] {
        let parsed = parse(source);
        assert_eq!(
            statements_have_export_declarations(&parsed.program.body),
            expected,
            "{source}"
        );
    }
}

fn program_references_of(
    source: &str,
    source_type: SourceType,
) -> verter_session_query::analysis::route_inventory::ProgramReferences {
    let allocator = Box::leak(Box::new(Allocator::default()));
    let parsed = Parser::new(allocator, source, source_type).parse();
    assert!(
        parsed.diagnostics.is_empty(),
        "{source}: {:?}",
        parsed.diagnostics
    );
    build_script_route_inventory(&parsed.program).program_references
}

/// A file pulls its program files in TypeScript's visiting order: leading
/// triple-slash references by kind, then import specifiers in statement
/// order, then dynamic imports and import types in source order. An
/// augmented module name pulls nothing in: TypeScript adds only imported
/// files to the program. A directive after the first token is no
/// directive.
#[test]
fn program_references_follow_typescript_collection_order() {
    let source = r#"#!/usr/bin/env node
/// <reference path="./late.ts" />
// an ordinary comment between directives
/// <reference types="node" />
/// <Reference lib='es2015' />
/// <reference no-default-lib="true" />
/// <reference path="./early.d.ts" />
/* a block comment */
import type { A } from './a';
const lazy = () => import('./dynamic');
type T = import('./typed').T;
export * from './star';
declare module './augmented' { interface A {} }
export { b } from './b';
/// <reference path="./ignored.ts" />
"#;
    let references = program_references_of(source, SourceType::ts());
    assert_eq!(references.paths, ["./late.ts", "./early.d.ts"]);
    assert_eq!(references.types, ["node"]);
    assert_eq!(references.libs, ["es2015"]);
    assert_eq!(
        references.module_names,
        ["./a", "./star", "./b", "./dynamic", "./typed"]
    );
}

/// In a script, a `declare module "m"` declares an ambient module rather
/// than augmenting one: its body's non-relative imports are the file's,
/// and an ambient module nested in it augments its name, which pulls
/// nothing in.
#[test]
fn script_ambient_module_bodies_contribute_their_bare_imports() {
    let source = r#"
declare module 'host' {
    import { x } from 'dep';
    import { y } from './relative';
    module 'nested' {}
}
declare module './not-ambient-in-a-script';
"#;
    let references = program_references_of(source, SourceType::ts());
    assert_eq!(references.module_names, ["dep"]);
}

/// `require("m")` pulls `m` in only from a JavaScript file.
#[test]
fn require_calls_name_program_files_only_in_javascript() {
    let source = "const a = require('./a');\nimport('./b');\n";
    assert_eq!(
        program_references_of(source, SourceType::cjs()).module_names,
        ["./a", "./b"]
    );
    assert_eq!(
        program_references_of(source, SourceType::ts()).module_names,
        ["./b"]
    );
}

/// A JavaScript file imports types in its JSDoc; the names keep their place
/// among the file's other imports. Prose and other comments name nothing.
#[test]
fn jsdoc_imports_name_program_files_only_in_javascript() {
    let source = r#"
/** Like import('./prose').
 * @typedef {{ a: import('./a').A, b: reimport('./no') }} Both
 */
/* @type {import('./plain-comment')} */
const lazy = import('./dynamic');
/** @type {Map<import("./key").K, import(
 *   './value'
 * )>} */
const map = /** @type {any} */ (null);
/** @import { C } from './c'
 * @import * as d from "./d"
 * @import './e'
 * @importance 'not a module' */
/** @typedef {import('./last').Z} Z */
"#;
    assert_eq!(
        program_references_of(source, SourceType::mjs()).module_names,
        [
            "./a",
            "./dynamic",
            "./key",
            "./value",
            "./c",
            "./d",
            "./e",
            "./last"
        ]
    );
    assert_eq!(
        program_references_of(source, SourceType::ts()).module_names,
        ["./dynamic"]
    );
}

#[test]
fn path_references_carry_the_range_of_their_quoted_value() {
    let source =
        "/// <reference types=\"node\" />\n///   <reference path='./early.d.ts' />\nexport {};\n";
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::ts()).parse();
    let references = triple_slash_path_references(&parsed.program);
    assert_eq!(references.len(), 1);
    let (range, value) = &references[0];
    assert_eq!(value, "./early.d.ts");
    assert_eq!(&source[range.clone()], "'./early.d.ts'");
}
