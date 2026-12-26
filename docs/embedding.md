# Embedding Verter

`verter_embed` is Verter as a Rust library. Give it the bytes of a component and
it returns the component's blocks, its public surface, what every identifier in
its template refers to, and the components it uses, each with the range it was
written at. It can also generate the TypeScript module that stands for a
component in type analysis, with a mapping between the two. With a TypeScript
compiler you name, it answers what TypeScript resolves at a position.

It does not need the language server or a project on disk. Only the type host,
which runs that compiler, starts a process.

## Add the crate

A released version of the crate is Verter's Git tag of that version, `v<version>`
(the first with the crate is the one after `v0.0.1-beta.7`), which you pin by its
revision in your manifest, `git = "https://github.com/pikax/verter"` with
`rev = "<revision of the tag>"`; the crate is not published to crates.io. From a
checkout of Verter it is a path dependency:

```toml
[dependencies]
verter_embed = { path = "../verter/crates/verter_embed" }
```

It builds on Windows, Linux and macOS with the Rust version named in Verter's
root `Cargo.toml`. It is the only Verter crate to depend on: the others are
internal.

## Example

```rust
use verter_embed::{analyze, ComponentInput, FileAccess, ReferenceTarget};

struct Disk;

impl FileAccess for Disk {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        std::fs::read(path).ok()
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = "/app/src/Cart.vue";
    let source = std::fs::read_to_string(path)?;
    let analysis = analyze(&ComponentInput::new(path, &source), Disk)?;

    for prop in &analysis.surface.props {
        println!("prop {}: {:?}", prop.name, prop.type_text);
    }
    for reference in &analysis.references {
        if reference.target == ReferenceTarget::Unresolved {
            println!("{} is not defined", reference.range.slice(&source));
        }
    }
    Ok(())
}
```

[`examples/embedding`](https://github.com/pikax/verter/tree/main/examples/embedding)
is a complete program that prints the analysis of a component:

```sh
cargo run --manifest-path examples/embedding/Cargo.toml
```

## Files

The library never reads the file system, the environment or the network, and
never runs project code; the [type host](#type-host) says where it differs. It
asks the `FileAccess` you pass for each file it needs: imported modules, `tsconfig.json`, `package.json` and type declarations.

- Paths look like the component's own path, with forward slashes. If you name
  the component `src/App.vue`, you are asked for paths such as `src/types.ts`.
  A drive letter is always in lower case: `c:/app/src/types.ts`.
- Each path is asked for at most once per call.
- `None` means there is no such file and is an ordinary answer. Resolving one
  import tries many candidate names, several hundred when the module is missing,
  so keep `read_file` cheap.
- Lookups for configuration and packages go up to the root of the file system,
  or up to the directory you pass to `ComponentInput::with_root`. In a project of
  several inputs each keeps its own root. If several of them lead to the same
  file, that file has one answer in the project: the one of the widest of their
  roots around it. The declarations a configuration makes global belong to all
  its inputs.
- A path is what you say it is. If packages are installed as symbolic links, as
  pnpm does, implement `real_path` as well and return where a file is really
  stored: a linked package's own dependencies are found only from there.

`requested_files` in the result lists every path asked for with its outcome,
including the ones not found. Analyse again when one of them changes, appears or
disappears.

Pass `NoFiles` to analyse a component on its own. What depends on another file
is then missing, and `surface.complete` is `false` if that affects the surface.

## Ranges

Every range is half-open and holds zero-based **UTF-8 byte offsets** into the
bytes you passed. `&source[range.start..range.end]` is the text it names,
whatever the line endings, multibyte characters or byte order mark. A
`Location` adds the path of the file, because a prop may be declared in another
file.

- The range of a name covers the name as written, with its quotes if it has any.
- A diagnostic's range can be empty, at the point where something is missing. A
  diagnostic with no known position covers the whole component.

## What is reported

| Field             | Contents                                                                                             |
| ----------------- | ---------------------------------------------------------------------------------------------------- |
| `blocks`          | Every top-level block, custom ones included, with attributes and content range                       |
| `diagnostics`     | Errors in the component's code; the rest of the result holds what could still be understood          |
| `surface`         | Name, props, events, slots, exposed members, models and type parameters, for every declaration style |
| `references`      | Every identifier in a template expression, how it is used and what it refers to                      |
| `usages`          | Every component in the template with its props, events, slots and directives                         |
| `template_status` | Whether `references` and `usages` cover the whole template                                           |
| `requested_files` | Every path asked for                                                                                 |

On a component, `v-model:title="title"` is listed as the prop `title`, the event
`update:title` and the directive `model`. Without an argument the prop is
`modelValue`. Modifiers are on the directive alone, and a dynamic argument
leaves the prop and the event without a name.

`type_text` is a type as its author wrote it, such as `string | undefined` or
`[String, Number]`. A function a Svelte component exports is written as the type
`(id: number) => void`. Nothing is inferred: it is absent where no type is
written, a function's return type included.

## Virtual code

TypeScript cannot read a component. `virtual_document` generates the module that
stands for it: the script, the template as type-checked expressions, and the
component as the default export.

```rust
use verter_embed::{virtual_document, ComponentInput};

let source = "<script setup lang=\"ts\">\nconst n = 1\n</script>\n<template>{{ n }}</template>\n";
let document = virtual_document(&ComponentInput::new("src/Count.vue", source))?;

assert_eq!(document.file_name, "src/Count.vue.ts");
```

| Field         | Contents                                                                            |
| ------------- | ----------------------------------------------------------------------------------- |
| `file_name`   | The document's name in a TypeScript program, next to the component                  |
| `script_kind` | `Ts`, `Tsx`, `Js` or `Jsx`, after the script's `lang`; a script without one is `Js` |
| `text`        | The generated module                                                                |
| `segments`    | What each part of `text` stands for                                                 |
| `diagnostics` | Why the document may not say everything the component does, such as a syntax error  |
| `complete`    | Whether it covers the whole component; if not, `diagnostics` says why               |

The document depends only on the component's path and bytes. Its text is meant
for TypeScript, not for people or for running, and changes between versions.

### Mapping

`segments` divides the whole text into runs, in order and without gaps. A run
nobody wrote is synthetic and has no `original`. Any other names the original
range it stands for, the kind of construct it comes from (`origin`: script,
template expression, prop binding, event handler, slot, component tag, element
tag, directive), and whether it is `exact`, a byte-for-byte copy. A run
that is not exact stands for its range only as a whole, as `maxSize` does for
`max-size`.

Look ranges up in either direction:

- `document.to_original(range)` answers the original range, or `None` when
  nothing in the range was written by the author or its parts come from separate
  places.
- `document.to_generated(range)` answers every generated range that stands for
  an original one. There can be several, because generated code repeats some of
  what is written once, or none.

Neither ever answers with the nearest position instead.

The part of the document that declares the component for its importers repeats
the arguments of `defineProps`, `defineEmits` and the other macros. It is
synthetic, because an error there is not one the author made. But it is where
TypeScript finds the declaration of a prop. `document.to_declaration(range)`
answers as `to_original` does and also follows those repetitions, so use it for
declarations and `to_original` for diagnostics.

Most declarations in synthetic text were generated for something the author
wrote. `document.stands_for(range)` says for what, given the range of the
declaration's name:

```rust
use verter_embed::{ConstructKind, StandsFor};

match document.stands_for(declared) {
    // The author's own text: `to_original` answers.
    None => {}
    // Generated for this construct of the component.
    Some(StandsFor::Construct { kind, range, .. }) => {
        let declares_props = kind == ConstructKind::Props;
        let written = &source[range.start..range.end];
    }
    // `Helper`: for no construct. `Unknown`: Verter does not know.
    Some(_) => {}
}
```

| `ConstructKind`      | The construct at `range`                                                        |
| -------------------- | ------------------------------------------------------------------------------- |
| `Component`          | The default export, or the whole file when there is none                        |
| `Props`              | `defineProps(…)` or one of its props, or the type of Svelte's `$props()`        |
| `Emits`              | `defineEmits(…)` or one of its events                                           |
| `Slots`              | `defineSlots(…)` or one of its slots                                            |
| `Exposed`            | `defineExpose(…)`                                                               |
| `Model`              | `defineModel(…)`, for its prop, its modifiers and its event                     |
| `GenericParameter`   | A parameter in `generic="…"`                                                    |
| `TemplateRef`        | The script's name for a template reference                                      |
| `ScriptBinding`      | A name the script declares, a macro's result among them, as the template has it |
| `ComponentUse`       | The tag of a component in the template, or the value of its `is`                |
| `Element`            | The tag of a native element or a `<slot>`                                       |
| `ProvidedSlot`       | The dynamic name of a slot given to a component                                 |
| `EventHandler`       | An inline event handler                                                         |
| `TemplateExpression` | Another expression of the template, such as the list of a `v-for`               |

A component that declares no props, events or slots has generated types for them
all the same, and those stand for the component. The answer is recorded when the
code is generated, never read from a generated name, so what was not recorded is
`Unknown`. The names of generated declarations may change in any release.

The members a component passes to `defineExpose` are the author's own text in
the document, so a use of one leads to the author's text and `to_original` answers.

The type parameters in a `generic="…"` attribute are checked, but the code
generated for them is synthetic: they have no mapping. No code is generated for
a `v-bind()` in a style, so it is neither checked nor mapped.

All ranges are UTF-8 byte ranges. TypeScript counts in UTF-16 code units:
`document.offsets()` converts for the document, and `Utf16Offsets::new(text)`
for any other text. An offset inside a character has no counterpart.

### A TypeScript program over components

`virtual_project` collects everything a TypeScript program over some components
needs. Pass the components, and any modules that import components:

```rust
use verter_embed::{virtual_project, ComponentInput};

let inputs = [ComponentInput::new("/app/src/App.vue", &source).with_root("/app")];
let project = virtual_project(&inputs, Disk)?;
```

- `configuration` is the `tsconfig.json` the inputs belong to. Give the program
  its options.
- `roots` lists the files to start the program from: your inputs, and the global
  declarations their `tsconfig.json` brings in.
- `documents` holds the virtual document of each component, given or imported.
- `files` holds the text of every other source file of the program: the modules
  you gave, the modules and declaration files they import, and Vue's own
  declarations, which the generated code relies on.
- `imports` says which file each import names. For an import of a component this
  is its virtual file.
- `requested_files` lists every path asked of your `FileAccess`.

Call `ts.createProgram` with `roots`, and a compiler host needs no file system
beyond TypeScript's own `lib.*.d.ts`:

| Compiler host method                      | Answer                                                                   |
| ----------------------------------------- | ------------------------------------------------------------------------ |
| `getSourceFile`, `readFile`, `fileExists` | The text in `documents` or `files`, or TypeScript's own library file     |
| `resolveModuleNameLiterals`               | The entry of `imports` with this importer, `ImportKind::Module` and name |
| `resolveTypeReferenceDirectiveReferences` | The same with `ImportKind::TypeReference`                                |

Files that belong to different `tsconfig.json` files are not one program: each has
its own options and global declarations. `virtual_project` refuses them with
`AnalyzeError::MixedConfigurations`. `virtual_projects` takes any inputs and
returns a complete project for each configuration among them.

An import without a `target` was not found; answer "not resolved" and TypeScript
reports it. Only an entry of `types` has no such question; see below.

As in TypeScript, an import of a package leads to its declarations, its own or
those of its `@types` package, before it leads to the package's code. What `paths`
name comes before the package, whether it is declarations or code. Only the oldest
values of `moduleResolution`, `node`, `node10` and `classic`, look for declarations
everywhere first, so that code `paths` name without its extension comes last. A
target that is a package's JavaScript file is not in `files`: the package has no
types.

The global declarations are the declaration files a `tsconfig.json` names in
`files`, or in `include` without a pattern, and the packages in its `types`. As
in TypeScript, where `typeRoots` is configured an entry of `types` is looked up
there and nowhere else, while a `/// <reference types>` in a file goes on to the
installed packages. Both name declarations: `paths` do not apply to them, and a
package that has only code is not found.

Leave `types` out of the program's own options, since `roots` has those packages.
TypeScript then does not know of an entry that was not found,
so report it yourself: it is in `imports` with the `tsconfig.json` as its
`importer` and without a `target`, and `tsc` says "Cannot find type definition file
for 'name'." (TS2688). A directory cannot be listed through `FileAccess`, so two kinds
of file are not found: a declaration file that only a pattern such as `src/**/*`
matches, which you pass as an input, and an `@types` package that no `types` names,
which you add to `types`. A `"*"` in `types`, by which TypeScript 6 means every
package in the type roots, brings none in for the same reason and is not in
`imports`: name the packages beside it. The other modules a `tsconfig.json` names are not part of the program
unless something imports them.

Vue has to be installed where the components can import it, since its
declarations are read from the project. A diagnostic of a virtual document maps
back with `offsets()` and `to_original`; one that maps to nothing is about
generated code only.
[A complete host](https://github.com/pikax/verter/blob/main/crates/verter_embed/tests/fixtures/typescript_host.cjs)
is part of the tests.

`REQUIRED_COMPILER_OPTIONS` lists the options the program must have:

| Option    | Value                       | Reason                                                                                     |
| --------- | --------------------------- | ------------------------------------------------------------------------------------------ |
| `noEmit`  | `true`                      | The documents are only for checking                                                        |
| `allowJs` | `true`                      | A component without a `lang` is JavaScript; set `checkJs` too for errors in it             |
| `lib`     | At least `ES2015` and `DOM` | The types of elements and events; TypeScript's default has them for a `target` from ES2015 |

Everything else, `strict` included, is the project's choice. A `.tsx` or `.jsx`
document needs the project's `jsx` option. With `module: nodenext` the host has
to set `impliedNodeFormat` on each file itself, as for any other file.

`SUPPORTED_TYPESCRIPT` is the range of versions the documents are written for,
`>=5.4.5 <7.2.0`.

## Type host

`TypeHost` runs a TypeScript compiler over your files and answers what it
resolves at a position of a `.vue`, TypeScript or JavaScript file. Positions go
in and come back in the files as they were written.

```rust
use std::time::{Duration, Instant};
use verter_embed::{
    Answer, Compiler, Place, Query, RequestOptions, TypeHost, TypeHostOptions,
};

let compiler = Compiler::classic("/opt/tools/node_modules/typescript", "/usr/bin/node");
let host = TypeHost::start(TypeHostOptions::new("/app", compiler), Disk)?;

// `offset` is where a character of the name asked about starts, in bytes.
let queries = [Query::definition("src/App.vue", offset), Query::signature("src/App.vue", offset)];
let limit = RequestOptions::new().deadline(Instant::now() + Duration::from_secs(5));
for answer in host.query(&queries, &limit)? {
    if let Answer::Definition(found) = answer {
        for declaration in found {
            if let Place::Original { path, range, .. } = declaration.name {
                println!("{path}: {}..{}", range.start, range.end);
            }
        }
    }
}
host.shutdown();
```

### The compiler

You name the compiler, and it is the only one that is ever used. Verter does
not search for one, download one or fall back to another. When the one you named
is missing, is of an unsupported version or does not start, `start` fails with an
error that names it, and no process is left.

| Compiler                              | What to pass                                                                                                                     | Versions              |
| ------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------- | --------------------- |
| `Compiler::classic(package, runtime)` | The directory of the `typescript` package, and the Node.js binary (18 or later) that runs it, or a link to it                    | `>=5.4.5 <7.0.0`      |
| `Compiler::native(binary)`            | The `tsc` binary inside `@typescript/typescript-<platform>`, beside its `lib.*.d.ts`, and not the script a package manager links | `>=7.1.0-beta <7.2.0` |

`host.capabilities()` lists the kind and version in use, the supported versions,
the queries answered for each type of file, and which of the options below are
on. A query for a type of file that is not listed is answered `Unsupported`.

Links are followed once, when the compiler is checked, and the files found then
are the ones that are started. Whether they are still the same is looked at again
before each process starts and after the last one has loaded; see
[Limits](#limits) for what that does not cover.

So the runtime has to be the Node.js binary itself: the shim of a version manager,
which chooses a binary by the name it is called by, does not work.

### Running project code

A project can come from anyone, so nothing it supplies is run by default. Each
of these runs project code and is turned on for one host by its own option:

| Off by default                                                                  | Option                     |
| ------------------------------------------------------------------------------- | -------------------------- |
| A compiler or runtime inside the root, such as the project's own `node_modules` | `allow_workspace_compiler` |
| Language-service plugins named in `tsconfig.json`; classic compiler only        | `allow_plugins`            |
| Program transformers named in `tsconfig.json`; classic compiler only            | `allow_transformers`       |
| A script of the project's `package.json`, run before the compiler starts        | `run_package_script`       |

A compiler inside the root is refused before any process is started, also when a
symbolic link leads there. The error names the option. An option the compiler
has nothing for is refused too.

### Processes

The host's processes get the environment variables you add with `env` and no
others. On Windows, Node.js needs `SystemRoot`. To start them yourself, for
example in a sandbox, pass a function to `start_process`: every process is
started with it, with the program, arguments, environment and directory it is
given. The host ends a process through the `kill` of what your function returns,
so that has to end whatever the process started.

`shutdown`, or dropping the host, ends every process and waits until they are
gone. If the compiler ends by itself, every request that waits fails with `Crashed`,
also while your `FileAccess` holds a file, and `restart` starts it again.

### What is read

The project's files come from your `FileAccess`: sources, `tsconfig.json`,
`package.json` and type declarations, including those of directories above the
root, where packages may be installed. The compiler itself reads these from disk:

- its own program and its `lib.*.d.ts`;
- plugins, transformers and package scripts, and what they read, when you have
  allowed them.

Each path is read once. A host therefore shows one state of the project; call
`restart` after a change, or start a second host. A `FileAccess` call that is
under way when the host is shut down may still finish.

A directory cannot be listed, so the `include` patterns of a `tsconfig.json`
bring in no file. A program holds the files asked about, what they import, and
the configuration's `files`. Add others, such as a file of global declarations,
with `program_files`. Name the packages with global types in the
configuration's `types`.

What a file sees does not depend on what else you ask about. A file that is
neither in `files` or `program_files` nor imported by one of those is answered
in a program of its own, which TypeScript has to make first. To ask about many
files, name them in `program_files`, and one program holds them all.

Compiler options come from the `tsconfig.json` or `jsconfig.json` an editor would
choose for the file, or from the one you pass to `tsconfig`. That is the nearest
one that covers the file, itself or through its `references`; the search goes on
in the directories above unless `disableSolutionSearching` ends it. For a file
that none of them covers an editor has no project. Here the options of the nearest
one apply.

### Queries

| Query        | Answer                                                                                                                        |
| ------------ | ----------------------------------------------------------------------------------------------------------------------------- |
| `definition` | Every declaration of the name at the position: all overloads of a function, for example                                       |
| `type_at`    | The type of the name or literal, as TypeScript prints it                                                                      |
| `signature`  | For the name that is called at the position: the overload selected, and its declaration. For a component's tag, the component |

- `query` answers any number of queries in order, and gives the same answers as
  asking one at a time.
- The `name` of a declaration is a `Place`. `Original` has a file and a byte
  range, and `exact` says whether the range is just what TypeScript was given.
  `Generated` is code Verter generated: it has no position, and is never given
  one.
- A component is declared by its whole file. Its name is the empty range at the
  start, and is not `exact`.
- The definition of the name of an event a component is listened to for, as in
  `@save`, is `Unsupported`: TypeScript cannot follow it to the event.
- A type that involves generated code may name helpers of that code.
- `Unavailable` says why a position could not be asked about. One reason is
  `HiddenBy`: the project has a file of its own, such as `App.vue.ts`, that
  TypeScript takes in the component's place.
- The native compiler resolves a project with `module: nodenext` or `node16` as
  it does one with `bundler`.

A request fails with `Timeout` when its deadline passes and with `Cancelled` when
its `CancelToken` is cancelled. A host works on one request at a time. Several
hosts share nothing and can run side by side.

## Limits

- Only `.vue` files and, experimentally, [`.svelte` files](#svelte) are read.
- A block whose content is in another file (`src="…"`) is listed but not
  followed. Its template is `Unavailable`, and its script leaves the surface
  incomplete. A template in another language (`lang="pug"`) is `Unavailable`
  too. The virtual document of such a component is empty and not `complete`.
- `mixins` and `extends` are not followed.
- A name the project adds to every component (`app.config.globalProperties`,
  such as `$t` or `$route`), a browser global that Vue does not allow in
  templates (`window`) and a type from TypeScript's own library are reported as
  `Unresolved`. So is a component that is registered globally.
- While a script has a syntax error its bindings are unknown, so template
  references to them are `Unresolved`.
- `analyze` resolves the imports of each file with the configuration nearest to
  that file. A virtual program resolves all of them with its own configuration,
  as TypeScript does, so the two can differ for a file of another project.
- A compiler that lies in the root, or is reached through it, is kept out.
  Whoever can write outside the root, where the compiler lies, could replace it
  before the check as well: a swap by them is not something the check protects
  from, and no portable start can rule it out. Looking at the files again before
  each process starts and after loading is a guard against an update in the middle
  of a start. It does not notice a file that was put back before it looks, one
  rewritten in place to the same length and given its old time back, or, on Windows,
  where files have no number to compare, another file of the same length and times.
- Two decisions of the maintainer, 26 December 2026. The change to the process
  supervisor (`verter_supervise`: how the watchdog releases a program and reports
  its exit) belongs to the work that adds this library. Replacement of the
  compiler is checked by looking at its files before every start and after
  loading, and nothing more.
- Without `moduleResolution`, an import is looked up as TypeScript 6 does it for
  the value of `module`. TypeScript 5 takes an older way for more of them; set
  `moduleResolution` if that matters. Of two `paths` patterns with the same text
  before the wildcard TypeScript takes the one written first; here the targets of
  both are tried. In an ES module under `node16` or `nodenext`, TypeScript finds
  neither a `paths` target without its extension nor a package's `index` that
  needs one. Here both are found. A directory that `paths` name leads to its
  `index` under `classic` too. TypeScript files and declarations in a directory
  come before JavaScript of the same name beside it, as in `node10`, under every
  `moduleResolution`.
- Known on 26 December 2026, repaired in a follow-up: in a virtual program whose
  inputs have different roots, a declaration that the input of an earlier root
  reached only over a link that later disappears keeps that root for its own
  package lookups, so a package above it can be missed (`Walk::settle` in
  `virtual_project.rs`).
- Known on 26 December 2026, repaired in a follow-up: under `node10`, a `paths`
  mapping that names a JavaScript file explicitly after a wildcard that leads to
  the same file prefers the package of declarations (`@types`) to that file
  (`tsconfig_paths_resolution.rs`).
- `typesVersions` in a `package.json` and `${configDir}` in a `tsconfig.json` are
  not read.
- The `exports` of a package are followed under every `moduleResolution`, and their
  conditions are tried in the order `types`, `import`, `default`, whatever order
  the package has them in.
- A name that is an expression (`:[name]`, `@[name]`) and a `<component :is>` that
  is given one leave a virtual document not `complete`. No diagnostic says so.

## Svelte

Support for `.svelte` files is experimental: what is returned for them may change
in any version, and the promise under [Stability](#stability) does not cover it.
The calls, the input and the result types are the ones for Vue. `support` tells
what a language has without reading a file:

```rust
use verter_embed::{support, ComponentLanguage};

let svelte = support(ComponentLanguage::Svelte);
assert!(svelte.virtual_code.is_supported());
assert!(!svelte.type_queries.is_supported());
```

| Capability     | Svelte       | What a Svelte component gives                                                                      |
| -------------- | ------------ | -------------------------------------------------------------------------------------------------- |
| `structure`    | Experimental | The module script, the instance script, the style and each stretch of markup (`Markup`)            |
| `surface`      | Experimental | Props, events, snippets and slots, exported members and `generics`, with and without runes         |
| `bindings`     | Experimental | Every identifier in the markup, with `$store` names, `$:` declarations and block variables         |
| `usages`       | Experimental | Components with their props, `on:` and `bind:` directives, snippets and slot content               |
| `virtual_code` | Experimental | The module that stands for the component, `.svelte.tsx` with `lang="ts"` and `.svelte.jsx` without |
| `type_queries` | Unsupported  | A `TypeHost` answers `Unsupported` inside a `.svelte` file                                         |

A few things have no counterpart in Vue:

- A snippet the component accepts is both a prop and a slot. Content written
  between a component's tags is the slot `default`.
- `bind:open={value}` on a component is the prop `open` and a directive `bind`.
- What the instance script exports is under `exposed`.
- In a virtual project, a component that imports a Svelte component sees the
  props annotated on `$props()` in that file. Props declared another way accept
  any value. The same goes for `<svelte:self>`, and what its `$props` stands for
  is that annotation, or the whole component where there is none.

What Verter does not know is reported, never left out in silence:

| Code                           | Meaning                                                                                 |
| ------------------------------ | --------------------------------------------------------------------------------------- |
| `svelte-unsupported-construct` | A block, tag, `svelte:` element or directive Verter does not support                    |
|                                | A `$props()` that takes props neither a pattern nor a type names                        |
| `svelte-unreadable-expression` | An expression that is not valid JavaScript or TypeScript                                |
| `nesting-too-deep`             | An element or block inside 128 others; neither its content nor what follows it was read |

Each sets `template_status` to `Partial` and leaves the virtual document not
`complete`; except after `nesting-too-deep`, the names and components in the rest
of the markup are still listed. The `$props()` case is about the script: it
leaves only `surface` not `complete`.

A module of runes (`.svelte.ts`, `.svelte.js`) is a script, not a
component, and is refused.

## Concurrency

A call shares nothing with any other call. Analyse as many files as you like, or
several versions of one file, from any threads at once. Equal inputs give equal
results.

## Stability

Everything `verter_embed` exports is a stable API, except what it returns for
[Svelte](#svelte). A breaking change to it comes only with a new version and has
an entry in the changelog.
[API Stability](/api-stability) has the details.
