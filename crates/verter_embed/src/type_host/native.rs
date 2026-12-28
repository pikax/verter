//! The native compiler, over its own programmatic wire.
//!
//! It answers small questions about nodes and symbols, so one query takes
//! several, each of them following from the last. The queries of a part are
//! worked on side by side: in every round each says what it has to know next,
//! and all of that is one exchange with the compiler.

use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::future::{poll_fn, Future};
use std::io::{Read, Write};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use verter_tsgo_api::blocking::{binary, BlockingClient};
use verter_tsgo_api::node_table::NodeId;
use verter_tsgo_api::transport::spawn::build_sync_api_args;
use verter_tsgo_api::{AccessibleEntries, EngineFiles, ReadFileResult, TsgoApiError};

use super::query::{Ask, QueryKind, RawDeclaration, RawSignature, Said};
use super::sources::Sources;
use super::syntax::{Argument, Beside, Given, Handle, Shared, Step, Taken, Tree};
use super::worker::{Engine, Failure, Start};
use super::TypeHostError;

/// `NodeBuilderFlags`: no truncation, and names from outside the scope.
const SIGNATURE_FORMAT: u32 = 1 | 1 << 14;
/// The same, and `unique symbol`.
const TYPE_FORMAT: u32 = SIGNATURE_FORMAT | 1 << 20;
/// `SymbolFlags.Alias`
const ALIAS: u64 = 1 << 21;
/// `SyntaxKind.CallSignature`
const CALL_SIGNATURE: u32 = 181;
/// The `TypeFlags` of a union, and of an intersection as well.
const UNION: u64 = 1 << 27;
const UNION_OR_INTERSECTION: u64 = UNION | 1 << 28;
/// `TypeFlags.TypeParameter`
const TYPE_PARAMETER: u64 = 1 << 19;
/// `TypeFlags.NonPrimitive`, which is `object`, and `TypeFlags.Object`
const OBJECT: u64 = 1 << 17 | 1 << 20;
/// `TypeFlags.Primitive`
const PRIMITIVE: u64 = 12_713_980;
/// `TypeFlags.Instantiable`: what is another type for each type argument.
const INSTANTIABLE: u64 = 132_644_864;
/// `TypeFlags.AnyOrUnknown`
const ANY_OR_UNKNOWN: u64 = 0b11;
/// `TypeFlags.Index`, which is `keyof T`
const INDEX: u64 = 1 << 21;
/// `TypeFlags.Conditional`
const CONDITIONAL: u64 = 1 << 26;
/// `ObjectFlags.Mapped`
const MAPPED: u64 = 1 << 5;
/// The `ObjectFlags` bit of a type with type arguments.
const REFERENCE: u64 = 1 << 2;
/// The `ObjectFlags` bit of a type written out where it is used.
const ANONYMOUS: u64 = 1 << 4;
/// How many types are looked at to find a type parameter in one.
const MENTIONED: usize = 100;
/// The `SignatureKind`s.
const CALL: u32 = 0;
const CONSTRUCT: u32 = 1;
/// The `IndexKind`s.
const STRING_INDEX: u32 = 0;
const NUMBER_INDEX: u32 = 1;
/// `ModuleKind.ESNext`
const MODULE_ESNEXT: u64 = 99;
/// `ModuleKind.Node16` and what follows it.
const MODULE_NODE: std::ops::Range<u64> = 100..200;
/// `ModuleResolutionKind.Bundler`
const RESOLUTION_BUNDLER: u64 = 100;

/// How many programs with a file of their own are kept of a configuration.
const KEPT: usize = 4;

type Client = BlockingClient<Box<dyn Read + Send>, Box<dyn Write + Send>>;

pub(super) struct Native {
    client: Client,
    /// The files in every program.
    roots: Vec<String>,
    configurations: HashMap<Option<String>, Configuration>,
}

struct Configuration {
    options: Value,
    /// The files in all of its programs.
    roots: BTreeSet<String>,
    /// By the file each has besides them; the one used last is the last.
    programs: Vec<(Option<String>, Program)>,
}

/// A program the engine has made.
struct Program {
    made: Made,
    trees: Trees,
}

/// The engine's names for a program.
#[derive(Clone)]
struct Made {
    snapshot: Value,
    project: Value,
}

/// The trees asked for so far; `None` for a file that is not in the program.
type Trees = HashMap<String, Option<Rc<Tree>>>;

impl Native {
    pub(super) fn start(start: &Start<'_>) -> Result<(Self, String), TypeHostError> {
        let Start {
            installation,
            env,
            processes,
            sources,
            ..
        } = start;
        let version = installation.native_version(processes, env)?;
        let arguments = build_sync_api_args(&sources.root.root, true, true);
        let pipes = processes.start(&installation.spec(arguments, env)?)?;
        let mut client = BlockingClient::new(pipes.from, pipes.to);
        let answered = client.request(*sources, "initialize", &Value::Null);
        if processes.is_stopped() {
            return Err(TypeHostError::Stopped);
        }
        // Another process said which version this is.
        installation.ensure_unchanged()?;
        answered.map_err(|error| TypeHostError::StartFailed {
            program: installation.program.display().to_string(),
            message: error.to_string(),
        })?;
        let native = Self {
            client,
            roots: start.roots.clone(),
            configurations: HashMap::new(),
        };
        Ok((native, version))
    }

    fn configuration(
        &mut self,
        name: Option<&str>,
        sources: &Sources,
    ) -> Result<(&mut Client, &mut Configuration), Failure> {
        let configuration = match self.configurations.entry(name.map(str::to_owned)) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(new) => {
                let made = Configuration::new(&mut self.client, name, &self.roots, sources)?;
                new.insert(made)
            }
        };
        Ok((&mut self.client, configuration))
    }
}

impl Engine for Native {
    fn holds(
        &mut self,
        configuration: Option<&str>,
        files: &[String],
        sources: &Sources,
    ) -> Result<Vec<bool>, Failure> {
        let (client, configuration) = self.configuration(configuration, sources)?;
        if configuration.roots.is_empty() {
            return Ok(vec![false; files.len()]);
        }
        let program = configuration.program(client, None, sources)?;
        program.load(client, files, sources)?;
        let held = |file| matches!(program.trees.get(file), Some(Some(_)));
        Ok(files.iter().map(held).collect())
    }

    fn answer(
        &mut self,
        configuration: Option<&str>,
        extra: Option<&str>,
        asks: &[Ask],
        sources: &Sources,
    ) -> Result<Vec<Option<Vec<Said>>>, Failure> {
        let (client, configuration) = self.configuration(configuration, sources)?;
        let program = configuration.program(client, extra, sources)?;
        let files: BTreeSet<&String> = asks.iter().map(|ask| &ask.file).collect();
        let files: Vec<String> = files.into_iter().cloned().collect();
        program.load(client, &files, sources)?;
        let made = program.made.clone();
        let questions = Questions {
            made,
            rounds: Rounds::default(),
        };
        let mut positions = Vec::new();
        for ask in asks {
            if let Some(Some(tree)) = program.trees.get(&ask.file) {
                positions.extend(ask.at.iter().map(|at| (ask, Rc::clone(tree), *at)));
            }
        }
        let work: Vec<Work<'_, Result<Found, Failure>>> = positions
            .iter()
            .map(|(ask, tree, at)| -> Work<'_, _> { Box::pin(questions.found(ask, tree, *at)) })
            .collect();
        let found = questions
            .rounds
            .run(work, |asked| exchange(client, asked, sources))?
            .into_iter()
            .collect::<Result<Vec<Found>, Failure>>()?;

        let handles: BTreeSet<&String> = found.iter().flat_map(Found::handles).collect();
        let files = handles.iter().filter_map(|handle| Handle::parse(handle));
        let declaring: BTreeSet<&str> = files.map(|handle| handle.file).collect();
        let declaring: Vec<String> = declaring.into_iter().map(str::to_owned).collect();
        program.load(client, &declaring, sources)?;
        let keys: Vec<_> = handles
            .into_iter()
            .filter_map(|handle| {
                let declared = Handle::parse(handle)?;
                let tree = program.trees.get(declared.file)?.as_ref()?;
                let name = tree.own_name_at(declared.index)?;
                Some((handle, tree, name, tree.shared_at(declared.index)))
            })
            .collect();
        let work: Vec<Work<'_, Result<bool, Failure>>> = keys
            .iter()
            .map(|(_, tree, name, shared)| -> Work<'_, _> {
                Box::pin(questions.is_shared(tree, *name, shared.as_ref()))
            })
            .collect();
        let fills = questions
            .rounds
            .run(work, |asked| exchange(client, asked, sources))?
            .into_iter()
            .collect::<Result<Vec<bool>, Failure>>()?;
        let filling = keys.iter().zip(fills).filter(|(_, fills)| *fills);
        let filling: BTreeSet<String> =
            filling.map(|((handle, ..), _)| (*handle).clone()).collect();
        let mut found = found.into_iter();
        asks.iter()
            .map(|ask| {
                if !matches!(program.trees.get(&ask.file), Some(Some(_))) {
                    return Ok(None);
                }
                let said = found.by_ref().take(ask.at.len());
                said.map(|found| found.said(&program.trees, &filling))
                    .collect::<Result<_, _>>()
                    .map(Some)
            })
            .collect()
    }
}

impl Configuration {
    fn new(
        client: &mut Client,
        configuration: Option<&str>,
        roots: &[String],
        sources: &Sources,
    ) -> Result<Self, Failure> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Parsed {
            options: Map<String, Value>,
            file_names: Option<Vec<String>>,
        }
        let (options, files) = match configuration {
            None => {
                let mut options = Map::new();
                options.insert("strict".to_owned(), true.into());
                options.insert("target".to_owned(), 99.into());
                options.insert("module".to_owned(), MODULE_ESNEXT.into());
                (options, Vec::new())
            }
            Some(file) => {
                let parsed = client.request(sources, "parseConfigFile", &json!({ "file": file }));
                let parsed: Parsed = serde_json::from_slice(&parsed?).map_err(ended)?;
                (parsed.options, parsed.file_names.unwrap_or_default())
            }
        };
        let named = files.iter().map(|name| sources.program_name(name));
        Ok(Self {
            options: Value::Object(prepare(options)),
            roots: named.chain(roots.iter().cloned()).collect(),
            programs: Vec::new(),
        })
    }

    /// The program with the file `extra`, if there is one, added.
    fn program(
        &mut self,
        client: &mut Client,
        extra: Option<&str>,
        sources: &Sources,
    ) -> Result<&mut Program, Failure> {
        let known = |(added, _): &(Option<String>, Program)| added.as_deref() == extra;
        let found = match self.programs.iter().position(known) {
            Some(place) => self.programs.remove(place),
            None => (extra.map(str::to_owned), self.make(client, extra, sources)?),
        };
        self.programs.push(found);
        let own = |(added, _): &(Option<String>, Program)| added.is_some();
        // Only now that the new one is made: what both hold is parsed once.
        while self.programs.iter().filter(|program| own(program)).count() > KEPT {
            let Some(oldest) = self.programs.iter().position(own) else {
                break;
            };
            let (_, oldest) = self.programs.remove(oldest);
            let released = json!({ "snapshot": oldest.made.snapshot });
            client.request(sources, "release", &released)?;
        }
        let last = self.programs.last_mut().map(|(_, program)| program);
        last.ok_or_else(|| Failure::Request("the program is gone".to_owned()))
    }

    fn make(
        &self,
        client: &mut Client,
        extra: Option<&str>,
        sources: &Sources,
    ) -> Result<Program, Failure> {
        #[derive(Deserialize)]
        struct Created {
            snapshot: Value,
            projects: Vec<Project>,
        }
        #[derive(Deserialize)]
        struct Project {
            id: Value,
        }
        let mut files: BTreeSet<&str> = self.roots.iter().map(String::as_str).collect();
        files.extend(extra);
        let wanted = json!({
            "createPrograms": [{ "rootFiles": files, "compilerOptions": self.options }],
        });
        let created = client.request(sources, "createSnapshot", &wanted)?;
        let created: Created = serde_json::from_slice(&created).map_err(ended)?;
        let project = created.projects.into_iter().next();
        Ok(Program {
            made: Made {
                snapshot: created.snapshot,
                project: project.ok_or_else(|| ended("it made no program"))?.id,
            },
            trees: Trees::new(),
        })
    }
}

impl Program {
    /// Have the trees of `files`.
    fn load(
        &mut self,
        client: &mut Client,
        files: &[String],
        sources: &Sources,
    ) -> Result<(), Failure> {
        let files: Vec<&String> = files
            .iter()
            .filter(|file| !self.trees.contains_key(*file))
            .collect();
        if files.is_empty() {
            return Ok(());
        }
        let asked: Vec<(&'static str, Value)> = files
            .iter()
            .map(|file| ("getSourceFile", self.made.asked(json!({ "file": file }))))
            .collect();
        let answers = exchange(client, &asked, sources)?;
        for (file, answer) in files.into_iter().zip(answers) {
            let tree = match (binary(&answer)?, sources.read(file)) {
                (Some(bytes), Some(source)) => {
                    Some(Rc::new(Tree::new(file.clone(), bytes, source)?))
                }
                _ => None,
            };
            self.trees.insert(file.clone(), tree);
        }
        Ok(())
    }
}

impl Made {
    /// `params` of a question about this program.
    fn asked(&self, mut params: Value) -> Value {
        params["snapshot"] = self.snapshot.clone();
        params["project"] = self.project.clone();
        params
    }
}

/// Give virtual documents the options they need; see
/// [`REQUIRED_COMPILER_OPTIONS`](crate::REQUIRED_COMPILER_OPTIONS).
fn prepare(mut options: Map<String, Value>) -> Map<String, Value> {
    options.remove("plugins");
    // The engine's own note of where the options are from.
    options.remove("configFilePath");
    options.insert("noEmit".to_owned(), true.into());
    options.insert("allowJs".to_owned(), true.into());
    if let Some(Value::Array(libraries)) = options.get_mut("lib") {
        let complete = |name: &str| {
            let name = name
                .strip_prefix("lib.")
                .and_then(|name| name.strip_suffix(".d.ts"));
            let edition = name.map(|name| name.strip_suffix(".full").unwrap_or(name));
            edition.is_some_and(|edition| {
                edition == "es6"
                    || edition == "esnext"
                    || edition.len() == 6 && edition.starts_with("es20")
            })
        };
        if !libraries.iter().filter_map(Value::as_str).any(complete) {
            libraries.push("lib.es2015.d.ts".into());
        }
        if !libraries.iter().any(|name| name == "lib.dom.d.ts") {
            libraries.push("lib.dom.d.ts".into());
        }
    }
    // Resolution as Node.js does it finds no document by a component's name,
    // and the engine has no other that is not the bundlers'.
    options.insert("moduleResolution".to_owned(), RESOLUTION_BUNDLER.into());
    let module = options.get("module").and_then(Value::as_u64);
    if module.is_some_and(|module| MODULE_NODE.contains(&module)) {
        options.insert("module".to_owned(), MODULE_ESNEXT.into());
    }
    options
}

/// The engine sees the caller's files and its own library, and is never sent
/// to the disk for a path neither has.
impl EngineFiles for Sources {
    fn read_file(&self, path: &str) -> ReadFileResult {
        match self.read(path) {
            Some(source) => ReadFileResult::Found(source.text.as_ref().to_owned()),
            None => ReadFileResult::NotFound,
        }
    }

    fn file_exists(&self, path: &str) -> Option<bool> {
        Some(self.read(path).is_some())
    }

    fn directory_exists(&self, _: &str) -> Option<bool> {
        // Known only from the files in it.
        Some(true)
    }

    fn realpath(&self, path: &str) -> Option<String> {
        Some(self.real_path(path).unwrap_or_else(|| path.to_owned()))
    }

    fn get_accessible_entries(&self, _: &str) -> Option<AccessibleEntries> {
        // No directory is listed.
        Some(AccessibleEntries::default())
    }
}

/// What the engine finds at a position, with declarations by their handles.
enum Found {
    Definition(Vec<Declared>),
    Type(Option<String>),
    Signature(Option<Selected>),
}

struct Declared {
    handle: String,
    /// What a shorthand property is the value of.
    value: Vec<String>,
    /// Whether what was asked about can be one that no declaration names.
    open: bool,
}

struct Selected {
    text: String,
    declaration: Option<String>,
    named: Vec<Declared>,
}

impl Found {
    /// All of its declarations.
    fn handles(&self) -> Vec<&String> {
        let (signature, declared) = match self {
            Self::Definition(declared) => (None, declared.as_slice()),
            Self::Signature(Some(selected)) => {
                (selected.declaration.as_ref(), selected.named.as_slice())
            }
            Self::Type(_) | Self::Signature(None) => (None, [].as_slice()),
        };
        let declared = declared
            .iter()
            .flat_map(|declared| std::iter::once(&declared.handle).chain(&declared.value));
        signature.into_iter().chain(declared).collect()
    }

    /// The answer, where the names of the declarations `filling` are those of
    /// something else as well.
    fn said(self, trees: &Trees, filling: &BTreeSet<String>) -> Result<Said, Failure> {
        let one = |handle: &String| -> Result<RawDeclaration, Failure> {
            let found = Handle::parse(handle).and_then(|handle| {
                let tree = trees.get(handle.file)?.as_ref()?;
                tree.describe(handle.index)
            });
            let mut found = found
                .ok_or_else(|| Failure::Request(format!("there is no declaration `{handle}`")))?;
            found.exact &= !filling.contains(handle);
            Ok(found)
        };
        let all = |declared: Vec<Declared>| -> Result<Vec<RawDeclaration>, Failure> {
            let described = declared.iter().map(|declared| {
                let mut found = one(&declared.handle)?;
                found.exact &= !declared.open;
                found.value = declared.value.iter().map(one).collect::<Result<_, _>>()?;
                Ok(found)
            });
            described.collect()
        };
        Ok(match self {
            Self::Definition(declared) => Said::Definition(all(declared)?),
            Self::Type(text) => Said::Type(text),
            Self::Signature(None) => Said::Signature(None),
            Self::Signature(Some(selected)) => Said::Signature(Some(RawSignature {
                text: selected.text,
                declaration: selected.declaration.as_ref().map(one).transpose()?,
                named: all(selected.named)?,
            })),
        })
    }
}

#[derive(Deserialize)]
struct Symbol {
    reference: Value,
    #[serde(default)]
    name: String,
    #[serde(default)]
    flags: u64,
    declarations: Option<Vec<String>>,
}

impl Symbol {
    fn is_declared(&self) -> bool {
        self.declarations
            .as_ref()
            .is_some_and(|declarations| !declarations.is_empty())
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Type {
    id: Value,
    #[serde(default)]
    flags: u64,
    #[serde(default)]
    object_flags: u64,
}

/// What a generic function declares for a part of an argument.
struct Passed {
    call: NodeId,
    types: Vec<Type>,
    /// Whether there can be more to them than can be seen.
    open: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexInfo {
    value_type: Type,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Signature {
    id: Value,
    declaration: Option<String>,
    parameters: Option<Vec<Value>>,
    /// The generic one this is an instance of.
    target: Option<Value>,
    type_parameters: Option<Vec<Value>>,
    this_parameter: Option<Value>,
}

/// What a signature says of one of its parameters, as in `it is Ready`.
#[derive(Deserialize)]
struct Predicate {
    #[serde(rename = "type")]
    of: Option<Type>,
}

/// Adds those of `parts` to `types` that are not there.
fn add(types: &mut Vec<Type>, parts: Vec<Type>) {
    for part in parts {
        if types.iter().all(|known| known.id != part.id) {
            types.push(part);
        }
    }
}

/// The questions queries consist of, about one program.
struct Questions {
    made: Made,
    rounds: Rounds,
}

impl Questions {
    async fn found(&self, ask: &Ask, tree: &Tree, at: u32) -> Result<Found, Failure> {
        let node = tree.node_at(at);
        Ok(match ask.kind {
            QueryKind::Definition => Found::Definition(self.definitions(tree, node).await?),
            QueryKind::Type if !tree.is_named(node) => Found::Type(None),
            QueryKind::Type => {
                let location = tree.handle(node);
                let found: Option<Type> = self
                    .ask("getTypeAtLocation", json!({ "location": location }))
                    .await?;
                let Some(found) = found else {
                    return Ok(Found::Type(None));
                };
                let asked = json!({ "type": found.id, "location": location, "flags": TYPE_FORMAT });
                Found::Type(self.ask("typeToString", asked).await?)
            }
            QueryKind::Signature => {
                Found::Signature(self.selected(tree, node, ask.component).await?)
            }
        })
    }

    async fn definitions(&self, tree: &Tree, node: NodeId) -> Result<Vec<Declared>, Failure> {
        let expected = self.expected_property(tree, node).await?;
        let (symbol, open) = if let Some((symbol, of, name)) = expected {
            (Some(symbol), self.is_undeclared_in(&of, name).await?)
        } else {
            let asked = json!({ "location": tree.handle(node) });
            let symbol = self.ask("getSymbolAtLocation", asked).await?;
            let mut open = false;
            if let Some((owner, name)) = tree.member_of(node) {
                let asked = json!({ "location": tree.handle(owner) });
                if let Some(of) = self.ask("getTypeAtLocation", asked).await? {
                    open = self.is_undeclared_in(&of, name).await?;
                }
            }
            (symbol, open)
        };
        let mut declared = Vec::new();
        for handle in self.declarations(symbol).await? {
            // `{ count }` declares a property that is another name for `count`.
            let value = if Handle::parse(&handle).is_some_and(|handle| handle.is_shorthand()) {
                let asked = json!({ "location": handle });
                let value = self.ask("getShorthandAssignmentValueSymbol", asked).await?;
                self.declarations(value).await?
            } else {
                Vec::new()
            };
            declared.push(Declared {
                handle,
                value,
                open,
            });
        }
        Ok(declared)
    }

    /// The declarations of what `symbol` stands for in the end.
    async fn declarations(&self, symbol: Option<Symbol>) -> Result<Vec<String>, Failure> {
        let Some(symbol) = symbol else {
            return Ok(Vec::new());
        };
        if symbol.flags & ALIAS != 0 {
            let asked = json!({ "symbol": symbol.reference });
            let target: Option<Symbol> = self.ask("getAliasedSymbol", asked).await?;
            if let Some(target) = target.filter(Symbol::is_declared) {
                return Ok(target.declarations.unwrap_or_default());
            }
        }
        Ok(symbol.declarations.unwrap_or_default())
    }

    /// The property an object literal's key fills in the type expected of it,
    /// that type, and the key.
    async fn expected_property<'a>(
        &self,
        tree: &'a Tree,
        node: NodeId,
    ) -> Result<Option<(Symbol, Type, &'a str)>, Failure> {
        let Some((literal, name)) = tree.key_of(node) else {
            return Ok(None);
        };
        let asked = json!({ "location": tree.handle(literal) });
        let Some(expected) = self.ask::<Option<Type>>("getContextualType", asked).await? else {
            return Ok(None);
        };
        let asked = json!({ "objectId": expected.id });
        let Some(expected) = self
            .ask::<Option<Type>>("getNonNullableType", asked)
            .await?
        else {
            return Ok(None);
        };
        let asked = json!({ "type": expected.id, "name": name });
        let property: Option<Symbol> = self.ask("getPropertyOfType", asked).await?;
        let property = property.filter(Symbol::is_declared);
        Ok(property.map(|property| (property, expected, name)))
    }

    /// Whether a value of the type `of` can have its member `name` from a type
    /// that has no declaration of it: a mapped type, one with any key, a type
    /// parameter.
    async fn is_undeclared_in(&self, of: &Type, name: &str) -> Result<bool, Failure> {
        let parts = self.members(of).await?;
        if parts.len() > 1 {
            let mut own = Vec::with_capacity(parts.len());
            for part in parts {
                if !self.has_keys_of_another(&part).await? {
                    own.push(part);
                }
            }
            if self.is_more_than_known(&own).await? {
                return Ok(true);
            }
        }
        for choice in self.choices(of).await? {
            let asked = json!({ "type": choice.id, "name": name });
            let member: Option<Symbol> = self.ask("getPropertyOfType", asked).await?;
            if member.is_none() {
                let asked = json!({ "type": choice.id });
                let keys: Option<Vec<Value>> = self.ask("getIndexInfosOfType", asked).await?;
                if keys.is_some_and(|keys| !keys.is_empty()) {
                    return Ok(true);
                }
                continue;
            }
            for part in self.members(&choice).await? {
                let asked = json!({ "type": part.id, "name": name });
                let member: Option<Symbol> = self.ask("getPropertyOfType", asked).await?;
                if member.is_some_and(|member| !member.is_declared())
                    && !self.has_keys_of_another(&part).await?
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Whether `of` maps the keys of another type and says nothing more of that
    /// one, as the `{ [K in Keys]: boolean }` with `Keys extends keyof T` that
    /// Vue adds to props. With defaults it asks there whether `K` has one, and
    /// gives a `boolean` either way. TypeScript itself names the declarations of
    /// `T` for one such as `Pick<T, Keys>`.
    async fn has_keys_of_another(&self, of: &Type) -> Result<bool, Failure> {
        if of.object_flags & MAPPED == 0 {
            return Ok(false);
        }
        let asked = json!({ "objectId": of.id });
        let name: Option<Type> = self.ask("getNameTypeOfMappedType", asked.clone()).await?;
        if name.is_some() {
            return Ok(false);
        }
        let key: Type = self
            .ask("getTypeParameterOfMappedType", asked.clone())
            .await?;
        // As it is written, without type arguments.
        let keys = self.declared_constraint(&key).await?;
        let Some(keys) = keys.filter(|keys| keys.flags & TYPE_PARAMETER != 0) else {
            return Ok(false);
        };
        let known = self.declared_constraint(&keys).await?;
        if known.is_none_or(|known| known.flags & INDEX == 0) {
            return Ok(false);
        }
        let value: Type = self.ask("getTemplateTypeOfMappedType", asked).await?;
        let values = self.members(&value).await?;
        let open = INSTANTIABLE & !CONDITIONAL;
        Ok(values.iter().all(|part| part.flags & open == 0))
    }

    /// What the type parameter `of` extends where it is declared.
    async fn declared_constraint(&self, of: &Type) -> Result<Option<Type>, Failure> {
        let asked = json!({ "objectId": of.id });
        let named: Option<Symbol> = self.ask("getSymbolOfType", asked).await?;
        let Some(named) = named else {
            return Ok(None);
        };
        let asked = json!({ "symbol": named.reference });
        let declared: Type = self.ask("getDeclaredTypeOfSymbol", asked).await?;
        let asked = json!({ "objectId": declared.id });
        self.ask("getConstraintOfTypeParameter", asked).await
    }

    /// Whether there can be more in one of `parts` than is known, as in a type
    /// parameter. Keys such as `data-${string}` are no more than they say.
    async fn is_more_than_known(&self, parts: &[Type]) -> Result<bool, Failure> {
        for part in parts {
            for computed in self.computed_parts(part).await? {
                let asked = json!({ "type": computed.id });
                let base: Option<Type> = self.ask("getBaseConstraintOfType", asked).await?;
                if base.is_none_or(|base| base.id != computed.id) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Whether `name`, that of a declaration, is something else's as well:
    /// another declaration's, as that of an overload is, or what `shared` says.
    async fn is_shared(
        &self,
        tree: &Tree,
        name: NodeId,
        shared: Option<&Shared<'_>>,
    ) -> Result<bool, Failure> {
        let asked = json!({ "location": tree.handle(name) });
        let symbol: Option<Symbol> = self.ask("getSymbolAtLocation", asked).await?;
        let declarations = symbol.and_then(|symbol| symbol.declarations);
        if declarations.is_some_and(|declarations| declarations.len() > 1) {
            return Ok(true);
        }
        match shared {
            Some(Shared::Key { key, element }) => self.fills_property(tree, *key, element).await,
            Some(Shared::Member { name, beside }) => {
                self.is_declared_beside(tree, name, beside).await
            }
            None => Ok(false),
        }
    }

    /// Whether `key`, which is that of `element` in an object literal, can be
    /// that of a property a type asks for there, as `value` in the descriptor
    /// of a property.
    async fn fills_property(
        &self,
        tree: &Tree,
        key: NodeId,
        element: &str,
    ) -> Result<bool, Failure> {
        let Some((literal, name)) = tree.key_of(key) else {
            return Ok(false);
        };
        let asked = json!({ "location": tree.handle(literal) });
        let expected: Option<Type> = self.ask("getContextualType", asked).await?;
        let properties = match &expected {
            Some(expected) => self.properties(expected, name).await?,
            None => Vec::new(),
        };
        // One of a mapped type has no declaration.
        if !properties.iter().all(Symbol::is_declared) {
            return Ok(true);
        }
        let mut others = properties
            .iter()
            .flat_map(|property| property.declarations.iter().flatten())
            .filter(|handle| *handle != element);
        let Some(passed) = self.passed_to(tree, literal).await? else {
            return Ok(others.next().is_some() || self.is_asked_elsewhere(tree, literal).await?);
        };
        // What is inferred from the call has the properties of the literals in
        // it.
        let inferred = |handle: &String| {
            Handle::parse(handle).is_some_and(|handle| tree.has_element(passed.call, &handle))
        };
        if passed.open || !others.all(inferred) {
            return Ok(true);
        }
        for of in &passed.types {
            if !self.properties(of, name).await?.is_empty() {
                return Ok(true);
            }
        }
        self.is_asked_elsewhere(tree, literal).await
    }

    /// Whether a member `name` can be declared by one of `beside` as well, or
    /// may be, as nobody knows what is in it.
    async fn is_declared_beside(
        &self,
        tree: &Tree,
        name: &str,
        beside: &Beside,
    ) -> Result<bool, Failure> {
        for node in &beside.types {
            let asked = json!({ "location": tree.handle(*node) });
            let found: Option<Type> = self.ask("getTypeAtLocation", asked).await?;
            let Some(found) = found.filter(|found| found.flags & ANY_OR_UNKNOWN == 0) else {
                return Ok(true);
            };
            let parts = self.members(&found).await?;
            if self.is_more_than_known(&parts).await? {
                return Ok(true);
            }
            for choice in self.choices(&found).await? {
                let asked = json!({ "type": choice.id, "name": name });
                let member: Option<Symbol> = self.ask("getPropertyOfType", asked).await?;
                if member.is_some() {
                    return Ok(true);
                }
            }
        }
        let Some(declared) = beside.declared else {
            return Ok(false);
        };
        // What the other declarations extend is not looked at.
        let asked = json!({ "location": tree.handle(declared) });
        let Some(of): Option<Type> = self.ask("getTypeAtLocation", asked).await? else {
            return Ok(true);
        };
        let asked = json!({ "objectId": of.id });
        let named: Option<Symbol> = self.ask("getSymbolOfType", asked).await?;
        let declarations = named.and_then(|named| named.declarations);
        let types = declarations.into_iter().flatten().filter(|declaration| {
            Handle::parse(declaration).is_some_and(|handle| handle.is_type_with_members())
        });
        Ok(types.count() > 1)
    }

    /// Whether a type may ask something of `literal` in a place the compiler
    /// expects nothing of it for, as `need` does in
    /// `need((() => ({ ready }))())`. Which part of the type would be for the
    /// literal is not known there.
    async fn is_asked_elsewhere(&self, tree: &Tree, literal: NodeId) -> Result<bool, Failure> {
        let mut node = literal;
        while let Some(taken) = tree.taken_from(node) {
            let Taken::By(by) = taken else {
                return Ok(true);
            };
            node = by;
            if self.is_handed_on(tree, node).await? {
                return Ok(true);
            }
            let types = match self.passed_to(tree, node).await? {
                Some(passed) if passed.open => return Ok(true),
                Some(passed) => passed.types,
                None => {
                    let asked = json!({ "location": tree.handle(node) });
                    let expected: Option<Type> = self.ask("getContextualType", asked).await?;
                    expected.into_iter().collect()
                }
            };
            for found in &types {
                for part in self.members(found).await? {
                    if self.asks(&part).await? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// Whether `node` is a call of a member that hands what it is a member of
    /// to something that asks for more than any value, as in
    /// `[value].forEach(need)`.
    async fn is_handed_on(&self, tree: &Tree, node: NodeId) -> Result<bool, Failure> {
        for given in tree.given_with(node) {
            let (at, value) = match given {
                Given::Value(at) => (at, true),
                Given::Parameter(at) => (at, false),
            };
            let asked = json!({ "location": tree.handle(at) });
            let found: Option<Type> = self.ask("getTypeAtLocation", asked).await?;
            let Some(found) = found else {
                continue;
            };
            for part in self.members(&found).await? {
                let calls = if value {
                    self.signatures(&part, CALL).await?
                } else {
                    Vec::new()
                };
                let mut types = Vec::new();
                for call in &calls {
                    for index in 0..call.parameters.as_ref().map_or(0, Vec::len) {
                        types.extend(self.parameter(call, index).await?);
                    }
                }
                if calls.is_empty() {
                    types.push(part);
                }
                for of in &types {
                    for part in self.members(of).await? {
                        if self.asks(&part).await? {
                            return Ok(true);
                        }
                    }
                }
            }
        }
        Ok(false)
    }

    /// Whether `of`, which is no union, says anything of the objects it is for.
    async fn asks(&self, of: &Type) -> Result<bool, Failure> {
        let mut known = vec![of.clone()];
        if of.flags & TYPE_PARAMETER != 0 {
            let asked = json!({ "type": of.id });
            known = match self.ask("getBaseConstraintOfType", asked).await? {
                Some(base) => self.members(&base).await?,
                None => Vec::new(),
            };
        }
        for part in &known {
            if part.flags & (ANY_OR_UNKNOWN | PRIMITIVE) != 0 {
                continue;
            }
            let of = json!({ "type": part.id });
            let listed = |found: Option<Vec<Value>>| found.is_some_and(|found| !found.is_empty());
            if part.flags & OBJECT == 0
                || listed(self.ask("getPropertiesOfType", of.clone()).await?)
                || listed(self.ask("getIndexInfosOfType", of).await?)
                || !self.signatures(part, CALL).await?.is_empty()
                || !self.signatures(part, CONSTRUCT).await?.is_empty()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The properties called `name` of the objects a value of the type `of` can
    /// be.
    async fn properties(&self, of: &Type, name: &str) -> Result<Vec<Symbol>, Failure> {
        let mut found = Vec::new();
        for choice in self.choices(of).await? {
            let asked = json!({ "type": choice.id, "name": name });
            let property: Option<Symbol> = self.ask("getPropertyOfType", asked).await?;
            if property.is_some() && self.is_made_by_literal(&choice).await? {
                found.extend(property);
            }
        }
        Ok(found)
    }

    /// Whether an object literal can make a value of the type `of`.
    async fn is_made_by_literal(&self, of: &Type) -> Result<bool, Failure> {
        let asked = json!({ "type": of.id });
        Ok(of.flags & PRIMITIVE == 0
            && !self.ask("isArrayLikeType", asked).await?
            && self.signatures(of, CALL).await?.is_empty())
    }

    /// The types a value of the type `of` has one of, at the least.
    async fn choices(&self, of: &Type) -> Result<Vec<Type>, Failure> {
        let asked = json!({ "type": of.id });
        let base: Option<Type> = self.ask("getBaseConstraintOfType", asked).await?;
        let asked = json!({ "objectId": base.as_ref().unwrap_or(of).id });
        let Some(known) = self
            .ask::<Option<Type>>("getNonNullableType", asked)
            .await?
        else {
            return Ok(Vec::new());
        };
        if known.flags & UNION == 0 {
            return Ok(vec![known]);
        }
        let asked = json!({ "objectId": known.id });
        let choices: Option<Vec<Type>> = self.ask("getTypesOfType", asked).await?;
        Ok(choices.unwrap_or_default())
    }

    /// The signatures a value of the type `of` can be called or constructed
    /// with.
    async fn signatures(&self, of: &Type, kind: u32) -> Result<Vec<Signature>, Failure> {
        let asked = json!({ "type": of.id, "kind": kind });
        let found: Option<Vec<Signature>> = self.ask("getSignaturesOfType", asked).await?;
        Ok(found.unwrap_or_default())
    }

    /// What the generic function that `literal` is passed to declares for it,
    /// before anything is inferred from the call.
    async fn passed_to(&self, tree: &Tree, literal: NodeId) -> Result<Option<Passed>, Failure> {
        let Some(argument) = tree.argument_of(literal) else {
            return Ok(None);
        };
        let asked = json!({ "location": tree.handle(argument.call) });
        let used: Option<Signature> = self.ask("getResolvedSignature", asked).await?;
        let Some(used) = used.filter(|used| used.target.is_some()) else {
            return Ok(None);
        };
        let asked = json!({ "objectId": used.id });
        let generic: Signature = self.ask("getTargetOfSignature", asked).await?;
        let own = generic.type_parameters.as_ref();
        if own.is_none_or(|own| own.is_empty()) {
            return Ok(None);
        }
        let mut open = argument.index.is_none();
        let mut types = Vec::new();
        if let Some(index) = argument.index {
            types.extend(self.parameter(&generic, index).await?);
        }
        let mut parameters = Vec::new();
        open |= self.is_open(&types, &mut parameters).await?;
        for step in &argument.steps {
            let mut parts: Vec<Type> = Vec::new();
            for found in &types {
                for choice in self.choices(found).await? {
                    let some = self.part(&choice, step).await?;
                    open |= some.is_empty() && self.hides(&choice, step).await?;
                    add(&mut parts, some);
                }
            }
            types = parts;
            open |= self.is_open(&types, &mut parameters).await?;
        }
        if !open && !parameters.is_empty() {
            open = self
                .is_given_elsewhere(tree, literal, &argument, &generic, &parameters)
                .await?;
        }
        Ok(Some(Passed {
            call: argument.call,
            types,
            open,
        }))
    }

    /// The type of the parameter that the argument at `index` is for.
    async fn parameter(&self, of: &Signature, index: usize) -> Result<Option<Type>, Failure> {
        let asked = json!({ "signature": of.id, "index": index });
        self.ask("getParameterType", asked).await
    }

    /// Whether more than `literal` says what `parameters` of `signature` stand
    /// for in the call that `argument` is of: another argument, another part of
    /// the same one, what the call is of a member of, or what the result is for.
    async fn is_given_elsewhere(
        &self,
        tree: &Tree,
        literal: NodeId,
        argument: &Argument<'_>,
        signature: &Signature,
        parameters: &[Value],
    ) -> Result<bool, Failure> {
        let asked = json!({ "location": tree.handle(argument.call) });
        let wanted: Option<Type> = self.ask("getContextualType", asked).await?;
        if wanted.is_some_and(|wanted| wanted.flags & ANY_OR_UNKNOWN == 0) {
            return Ok(true);
        }
        if let Some(this) = self.this_of(signature).await? {
            if self.mentions(&[this], parameters).await? {
                return Ok(true);
            }
        }
        for (index, other) in argument.all.iter().enumerate() {
            let Some(declared) = self.parameter(signature, index).await? else {
                continue;
            };
            let given = if Some(index) == argument.index {
                self.is_given_beside(tree, *other, literal, declared, parameters)
                    .await?
            } else {
                let declared = [declared];
                self.mentions(&declared, parameters).await?
                    && (self.is_open(&declared, &mut Vec::new()).await?
                        || !self.is_primitive(tree, *other).await?)
            };
            if given {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether something beside `literal` in `argument` can say what `parameters`
    /// stand for, as `need` does in `store({ state: { ready }, view: need })`. The
    /// generic function declares `declared` for it. What is declared with one of
    /// the parameters counts, unless its value cannot say anything of them.
    async fn is_given_beside(
        &self,
        tree: &Tree,
        argument: NodeId,
        literal: NodeId,
        declared: Type,
        parameters: &[Value],
    ) -> Result<bool, Failure> {
        // The last is whether it makes one value with a part on the way.
        let mut open = vec![(argument, vec![declared], false)];
        while let Some((node, types, united)) = open.pop() {
            if node == literal {
                continue;
            }
            if types.len() > MENTIONED {
                return Ok(true);
            }
            if let Some(inner) = tree.in_parentheses(node) {
                open.push((inner, types, united));
                continue;
            }
            let on_way = tree.is_in(literal, node) || (united && tree.is_object(node));
            if !on_way {
                if self.is_open(&types, &mut Vec::new()).await? {
                    return Ok(true);
                }
                if self.is_primitive(tree, node).await?
                    || !self.mentions(&types, parameters).await?
                {
                    continue;
                }
            }
            let Some(parts) = tree.values_in(node, on_way) else {
                if self.mentions(&types, parameters).await? {
                    return Ok(true);
                }
                continue;
            };
            let mut values = Vec::new();
            // What is in a value of a type parameter is only inferred, but another
            // value of it has to be the same.
            let mut inferred = false;
            let mut rest = Vec::new();
            for of in &types {
                add(&mut values, self.choices(of).await?);
                for member in self.members(of).await? {
                    if parameters.contains(&member.id) {
                        inferred = true;
                    } else {
                        rest.push(member);
                    }
                }
            }
            let on = |(part, step): &(NodeId, Option<Step<'_>>)| {
                step.is_some() && tree.is_in(literal, *part)
            };
            let own = parts.iter().position(on).filter(|_| tree.is_object(node));
            for (index, (part, step)) in parts.into_iter().enumerate() {
                let Some(step) = step else {
                    // The property on the way takes the place of one from there.
                    if inferred
                        && own.is_some_and(|own| index < own)
                        && !self.has_part_for(tree, part, &rest).await?
                    {
                        continue;
                    }
                    open.push((part, types.clone(), on_way));
                    continue;
                };
                let mut found = Vec::new();
                let mut apart = matches!(step, Step::Property(_));
                for of in &values {
                    add(&mut found, self.part(of, &step).await?);
                    apart |= matches!(step, Step::Element) && self.is_tuple(of).await?;
                }
                if !found.is_empty() {
                    open.push((part, found, on_way && !apart));
                    continue;
                }
                let silent = on_way
                    && (inferred
                        || tree.is_in(literal, part)
                        || self.is_primitive(tree, part).await?);
                if !silent {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Whether the value of `node` can have a part that one of `types` declares.
    async fn has_part_for(
        &self,
        tree: &Tree,
        node: NodeId,
        types: &[Type],
    ) -> Result<bool, Failure> {
        if types.is_empty() {
            return Ok(false);
        }
        let asked = json!({ "location": tree.handle(node) });
        let given: Option<Type> = self.ask("getTypeAtLocation", asked).await?;
        let Some(given) = given else {
            return Ok(true);
        };
        for given in self.members(&given).await? {
            if given.flags & PRIMITIVE != 0 {
                continue;
            }
            let properties = self.properties_of(&given).await?;
            if given.flags & OBJECT == 0 || properties.len() > MENTIONED {
                return Ok(true);
            }
            for property in properties {
                let step = Step::Property(Some(&property.name));
                for of in types {
                    if !self.part(of, &step).await?.is_empty() {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// The properties of a value of the type `of`.
    async fn properties_of(&self, of: &Type) -> Result<Vec<Symbol>, Failure> {
        let asked = json!({ "type": of.id });
        let found: Option<Vec<Symbol>> = self.ask("getPropertiesOfType", asked).await?;
        Ok(found.unwrap_or_default())
    }

    /// Whether each element of a value of the type `of` has a type of its own.
    async fn is_tuple(&self, of: &Type) -> Result<bool, Failure> {
        let asked = json!({ "type": of.id });
        Ok(self.ask("isArrayLikeType", asked.clone()).await?
            && !self.ask::<bool>("isArrayType", asked).await?)
    }

    /// Whether one of `types` has one of `parameters` in it or in what its own
    /// type parameters extend. It counts as if it had one if it is too large to
    /// tell. `ThisType` is left out: nothing is inferred from what is passed for it.
    async fn mentions(&self, types: &[Type], parameters: &[Value]) -> Result<bool, Failure> {
        let mut seen = types.to_vec();
        let mut at = 0;
        while let Some(of) = seen.get(at).cloned() {
            at += 1;
            if parameters.contains(&of.id) || seen.len() > MENTIONED {
                return Ok(true);
            }
            let asked = json!({ "type": of.id });
            let mut parts = Vec::new();
            if of.flags & UNION_OR_INTERSECTION != 0 {
                parts = self.members(&of).await?;
            } else if of.flags & TYPE_PARAMETER != 0 {
                let asked = json!({ "objectId": of.id });
                parts.extend(
                    self.ask::<Option<Type>>("getConstraintOfTypeParameter", asked)
                        .await?,
                );
            } else if self.is_computed(&of).await? {
                return Ok(true);
            } else if of.object_flags & REFERENCE != 0 {
                let asked = json!({ "objectId": of.id });
                let named: Option<Symbol> = self.ask("getSymbolOfType", asked).await?;
                let marker = named.is_some_and(|named| named.name == "ThisType");
                if !marker || !self.properties_of(&of).await?.is_empty() {
                    parts = self.arguments(&of).await?;
                }
            } else if of.object_flags & (ANONYMOUS | MAPPED) != 0 {
                let properties = self.properties_of(&of).await?;
                if properties.len() > MENTIONED {
                    return Ok(true);
                }
                for property in properties {
                    let asked = json!({ "symbol": property.reference });
                    parts.push(self.ask("getTypeOfSymbol", asked).await?);
                }
                for kind in [CALL, CONSTRUCT] {
                    for call in self.signatures(&of, kind).await? {
                        parts.extend(self.types_in(&call).await?);
                    }
                }
                let indexes: Option<Vec<IndexInfo>> =
                    self.ask("getIndexInfosOfType", asked).await?;
                parts.extend(indexes.into_iter().flatten().map(|index| index.value_type));
            }
            add(&mut seen, parts);
        }
        Ok(false)
    }

    /// What the signature `of` takes, returns and says of what it takes.
    async fn types_in(&self, of: &Signature) -> Result<Vec<Type>, Failure> {
        let asked = json!({ "objectId": of.id });
        let mut found = vec![self.ask("getReturnTypeOfSignature", asked).await?];
        found.extend(self.this_of(of).await?);
        let asked = json!({ "signature": of.id });
        let said: Option<Predicate> = self.ask("getTypePredicateOfSignature", asked).await?;
        found.extend(said.and_then(|said| said.of));
        for index in 0..of.parameters.as_ref().map_or(0, Vec::len) {
            found.extend(self.parameter(of, index).await?);
        }
        Ok(found)
    }

    /// The type of what the signature `of` is called on, if it declares one.
    async fn this_of(&self, of: &Signature) -> Result<Option<Type>, Failure> {
        if of.this_parameter.is_none() {
            return Ok(None);
        }
        let asked = json!({ "objectId": of.id });
        let this: Symbol = self.ask("getThisParameterOfSignature", asked).await?;
        let asked = json!({ "symbol": this.reference });
        self.ask("getTypeOfSymbol", asked).await
    }

    /// The type arguments of the reference `of`.
    async fn arguments(&self, of: &Type) -> Result<Vec<Type>, Failure> {
        let asked = json!({ "type": of.id });
        let found: Option<Vec<Type>> = self.ask("getTypeArguments", asked).await?;
        Ok(found.unwrap_or_default())
    }

    /// Whether `node` has a value that is no object.
    async fn is_primitive(&self, tree: &Tree, node: NodeId) -> Result<bool, Failure> {
        let asked = json!({ "location": tree.handle(node) });
        let found: Option<Type> = self.ask("getTypeAtLocation", asked).await?;
        Ok(found.is_some_and(|found| found.flags & PRIMITIVE != 0))
    }

    /// The types of what `step` leads to from a value of the type `of`.
    async fn part(&self, of: &Type, step: &Step<'_>) -> Result<Vec<Type>, Failure> {
        let index = match step {
            Step::Property(name) => {
                if let Some(name) = name {
                    let asked = json!({ "type": of.id, "name": name });
                    let property: Option<Type> = self.ask("getTypeOfPropertyOfType", asked).await?;
                    if property.is_some() {
                        return Ok(property.into_iter().collect());
                    }
                }
                STRING_INDEX
            }
            Step::Element => NUMBER_INDEX,
            Step::Result => {
                let mut results = Vec::new();
                for call in self.signatures(of, CALL).await? {
                    let asked = json!({ "objectId": call.id });
                    let result: Type = self.ask("getReturnTypeOfSignature", asked).await?;
                    for result in self.members(&result).await? {
                        results.extend(self.awaited(&result).await?);
                        results.push(result);
                    }
                }
                return Ok(results);
            }
            Step::Parameter(index) => {
                let mut taken = Vec::new();
                for call in self.signatures(of, CALL).await? {
                    taken.extend(self.parameter(&call, *index).await?);
                }
                return Ok(taken);
            }
            Step::Iterated => return Ok(Vec::new()),
        };
        let asked = json!({ "type": of.id, "kind": index });
        let index: Option<IndexInfo> = self.ask("getIndexInfoOfType", asked).await?;
        Ok(index.into_iter().map(|index| index.value_type).collect())
    }

    /// The types that a promise of the type `of` is one of.
    async fn awaited(&self, of: &Type) -> Result<Vec<Type>, Failure> {
        let mut found = Vec::new();
        if of.flags & INSTANTIABLE != 0 {
            return Ok(found);
        }
        let asked = json!({ "type": of.id });
        if let Some(awaited) = self.ask::<Option<Type>>("getAwaitedType", asked).await? {
            for part in self.members(&awaited).await? {
                // What a type parameter is awaited as is a type computed from
                // it.
                found.push(if part.flags & CONDITIONAL == 0 {
                    part
                } else {
                    let asked = json!({ "objectId": part.id });
                    self.ask("getCheckTypeOfType", asked).await?
                });
            }
        }
        Ok(found)
    }

    /// Whether `step` can lead to something from a value of the type `of`,
    /// although none is known.
    async fn hides(&self, of: &Type, step: &Step<'_>) -> Result<bool, Failure> {
        let named = match step {
            Step::Iterated => return Ok(true),
            Step::Result | Step::Parameter(_) => return Ok(false),
            Step::Property(name) => name.is_some(),
            Step::Element => false,
        };
        if !self.is_made_by_literal(of).await? {
            return Ok(false);
        }
        let asked = json!({ "type": of.id });
        let indexes: Option<Vec<Value>> = self.ask("getIndexInfosOfType", asked).await?;
        if indexes.is_some_and(|indexes| !indexes.is_empty()) {
            return Ok(true);
        }
        let asked = json!({ "type": of.id });
        let properties: Option<Vec<Value>> = self.ask("getPropertiesOfType", asked).await?;
        Ok(!named && properties.is_some_and(|properties| !properties.is_empty()))
    }

    /// Whether what can be passed for one of `types` depends on what is
    /// inferred, as the defaults do that belong to some props. Their type
    /// parameters go to `parameters`.
    async fn is_open(&self, types: &[Type], parameters: &mut Vec<Value>) -> Result<bool, Failure> {
        let mut computed = false;
        for found in types {
            for part in self.members(found).await? {
                if part.flags & TYPE_PARAMETER == 0 {
                    computed |= self.is_computed(&part).await?;
                    // Those of `[...T]` are not to be seen in what it has as
                    // elements.
                    let asked = json!({ "type": part.id });
                    if part.object_flags & REFERENCE != 0
                        && self.ask("isArrayLikeType", asked).await?
                    {
                        let own = self.arguments(&part).await?;
                        let own = own.iter().filter(|part| part.flags & TYPE_PARAMETER != 0);
                        parameters.extend(own.map(|part| part.id.clone()));
                    }
                    continue;
                }
                let asked = json!({ "objectId": part.id });
                parameters.push(part.id);
                let constraint: Option<Type> =
                    self.ask("getConstraintOfTypeParameter", asked).await?;
                if let Some(constraint) = constraint {
                    for part in self.members(&constraint).await? {
                        computed |= self.is_computed(&part).await?;
                    }
                }
            }
        }
        Ok(computed)
    }

    /// Whether `of` is another type for each type argument, or has other keys.
    async fn is_computed(&self, of: &Type) -> Result<bool, Failure> {
        Ok(!self.computed_parts(of).await?.is_empty())
    }

    /// What makes `of` computed: it is that itself, or some of its keys are.
    async fn computed_parts(&self, of: &Type) -> Result<Vec<Type>, Failure> {
        let mut parts = if of.object_flags & MAPPED == 0 {
            vec![of.clone()]
        } else {
            let asked = json!({ "objectId": of.id });
            let keys: Option<Type> = self.ask("getConstraintTypeOfMappedType", asked).await?;
            self.members(keys.as_ref().unwrap_or(of)).await?
        };
        parts.retain(|part| part.flags & INSTANTIABLE != 0);
        Ok(parts)
    }

    /// The types that `of` is made of.
    async fn members(&self, of: &Type) -> Result<Vec<Type>, Failure> {
        let mut found = vec![of.clone()];
        let mut at = 0;
        while let Some(part) = found.get(at) {
            if part.flags & UNION_OR_INTERSECTION == 0 {
                at += 1;
                continue;
            }
            let asked = json!({ "objectId": part.id });
            let parts: Option<Vec<Type>> = self.ask("getTypesOfType", asked).await?;
            found.swap_remove(at);
            found.extend(parts.unwrap_or_default());
        }
        Ok(found)
    }

    async fn selected(
        &self,
        tree: &Tree,
        node: NodeId,
        component: bool,
    ) -> Result<Option<Selected>, Failure> {
        let Some(call) = tree.call_of(node, component) else {
            return Ok(None);
        };
        let location = tree.handle(call);
        let asked = json!({ "location": location });
        let mut signature: Option<Signature> = self.ask("getResolvedSignature", asked).await?;
        if let Some(used) = signature.take_if(|_| component) {
            signature = self.own_signature(tree.handle(node), used).await?;
        }
        let Some(signature) = signature else {
            return Ok(None);
        };
        let asked = json!({
            "signature": signature.id,
            "kind": CALL_SIGNATURE,
            "location": location,
            "flags": SIGNATURE_FORMAT,
        });
        let node_data: Value = self.ask("signatureToSignatureDeclaration", asked).await?;
        let text: Option<String> = self
            .ask("printNode", json!({ "data": node_data["data"] }))
            .await?;
        let written =
            |handle: &String| Handle::parse(handle).is_some_and(|handle| !handle.is_comment());
        Ok(Some(Selected {
            text: one_line(&text.unwrap_or_default()),
            declaration: signature.declaration.filter(written),
            named: self.definitions(tree, node).await?,
        }))
    }

    /// The signature the component itself has for the use `used` stands for:
    /// the only one it has, or the one that takes the same props.
    async fn own_signature(
        &self,
        tag: String,
        used: Signature,
    ) -> Result<Option<Signature>, Failure> {
        let asked = json!({ "location": tag });
        let Some(found) = self.ask::<Option<Type>>("getTypeAtLocation", asked).await? else {
            return Ok(None);
        };
        let mut own = Vec::new();
        // Those it is constructed with, or else those it is called with.
        for kind in [1, 0] {
            let asked = json!({ "type": found.id, "kind": kind });
            let some: Option<Vec<Signature>> = self.ask("getSignaturesOfType", asked).await?;
            own = some.unwrap_or_default();
            if !own.is_empty() {
                break;
            }
        }
        if own.len() < 2 {
            return Ok(own.pop());
        }
        let wanted = self.props(&used).await?;
        for signature in own {
            if self.props(&signature).await? == wanted {
                return Ok(Some(signature));
            }
        }
        Ok(None)
    }

    /// The type of the first parameter of `signature`.
    async fn props(&self, signature: &Signature) -> Result<Option<Value>, Failure> {
        if signature.parameters.as_ref().is_none_or(Vec::is_empty) {
            return Ok(None);
        }
        let asked = json!({ "signature": signature.id, "index": 0 });
        let found: Option<Type> = self.ask("getParameterType", asked).await?;
        Ok(found.map(|found| found.id))
    }

    async fn ask<T: DeserializeOwned>(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<T, Failure> {
        let answer = self.rounds.ask(method, self.made.asked(params)).await;
        serde_json::from_value(answer).map_err(ended)
    }
}

/// A signature the engine prints as a member, on one line.
fn one_line(printed: &str) -> String {
    let printed = printed.trim();
    let lines = printed.strip_suffix(';').unwrap_or(printed).lines();
    lines.map(str::trim).collect::<Vec<_>>().join(" ")
}

type Work<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// Runs queries side by side, all of them one question further at a time.
#[derive(Default)]
struct Rounds {
    asked: RefCell<Vec<(&'static str, Value)>>,
    answered: RefCell<Vec<Value>>,
}

impl Rounds {
    /// Ask in this round, and have the answer in the next.
    fn ask(&self, method: &'static str, params: Value) -> impl Future<Output = Value> + '_ {
        let mut question = Some((method, params));
        let mut place = 0;
        poll_fn(move |_| {
            if let Some(question) = question.take() {
                let mut asked = self.asked.borrow_mut();
                place = asked.len();
                asked.push(question);
                return Poll::Pending;
            }
            let mut answered = self.answered.borrow_mut();
            Poll::Ready(answered.get_mut(place).map_or(Value::Null, Value::take))
        })
    }

    /// Do all `work`, each piece asking one question at a time.
    fn run<T>(
        &self,
        work: Vec<Work<'_, T>>,
        mut exchange: impl FnMut(&[(&'static str, Value)]) -> Result<Vec<Value>, Failure>,
    ) -> Result<Vec<T>, Failure> {
        let mut done: Vec<Option<T>> = work.iter().map(|_| None).collect();
        let mut work: Vec<(usize, Work<'_, T>)> = work.into_iter().enumerate().collect();
        let mut context = Context::from_waker(Waker::noop());
        while !work.is_empty() {
            work.retain_mut(|(index, piece)| match piece.as_mut().poll(&mut context) {
                Poll::Pending => true,
                Poll::Ready(result) => {
                    done[*index] = Some(result);
                    false
                }
            });
            let asked = self.asked.take();
            if !asked.is_empty() {
                self.answered.replace(exchange(&asked)?);
            }
        }
        Ok(done.into_iter().flatten().collect())
    }
}

/// Put `asked` to the engine at once. One question it cannot answer fails all.
fn exchange(
    client: &mut Client,
    asked: &[(&'static str, Value)],
    sources: &Sources,
) -> Result<Vec<Value>, Failure> {
    let answers = client.batch(sources, asked)?;
    let answers = answers.into_iter().collect::<Result<_, _>>()?;
    Ok(answers)
}

impl From<TsgoApiError> for Failure {
    fn from(error: TsgoApiError) -> Self {
        match error {
            TsgoApiError::Engine { .. } => Self::Request(error.to_string()),
            _ => ended(error),
        }
    }
}

fn ended(reason: impl ToString) -> Failure {
    Failure::Ended(reason.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_goes_side_by_side_one_question_a_round() {
        let rounds = Rounds::default();
        let count = |times: u64| {
            let rounds = &rounds;
            async move {
                let mut last = Value::from(times);
                for _ in 0..times {
                    last = rounds.ask("next", last).await;
                }
                last
            }
        };
        let work: Vec<Work<'_, Value>> =
            vec![Box::pin(count(1)), Box::pin(count(0)), Box::pin(count(3))];
        let mut sizes = Vec::new();
        let done = rounds.run(work, |asked| {
            sizes.push(asked.len());
            let next = |(_, last): &(_, Value)| (last.as_u64().unwrap_or(0) * 10).into();
            Ok(asked.iter().map(next).collect())
        });
        let done = done.expect("every question is answered");
        assert_eq!(done, [Value::from(10), 0.into(), 3000.into()]);
        assert_eq!(sizes, [2, 1, 1]);
    }

    #[test]
    fn printed_signatures_are_put_on_one_line() {
        assert_eq!(one_line("(a: string): void;"), "(a: string): void");
        assert_eq!(
            one_line("(a: {\n    b: string;\n}): void;\n"),
            "(a: { b: string; }): void"
        );
    }
}
