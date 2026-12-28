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
use super::syntax::{Handle, Tree};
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
                Some((handle, tree, tree.key_at(declared.index)?))
            })
            .collect();
        let work: Vec<Work<'_, Result<bool, Failure>>> = keys
            .iter()
            .map(|(_, tree, (key, element))| -> Work<'_, _> {
                Box::pin(questions.fills_property(tree, *key, element))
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
}

struct Selected {
    text: String,
    declaration: Option<String>,
    tag: Vec<Declared>,
}

impl Found {
    /// All of its declarations.
    fn handles(&self) -> Vec<&String> {
        let (signature, declared) = match self {
            Self::Definition(declared) => (None, declared.as_slice()),
            Self::Signature(Some(selected)) => {
                (selected.declaration.as_ref(), selected.tag.as_slice())
            }
            Self::Type(_) | Self::Signature(None) => (None, [].as_slice()),
        };
        let declared = declared
            .iter()
            .flat_map(|declared| std::iter::once(&declared.handle).chain(&declared.value));
        signature.into_iter().chain(declared).collect()
    }

    /// The answer, where the names of the declarations `filling` are those of
    /// a property expected there.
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
                tag: all(selected.tag)?,
            })),
        })
    }
}

#[derive(Deserialize)]
struct Symbol {
    reference: Value,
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

#[derive(Deserialize)]
struct Type {
    id: Value,
}

#[derive(Deserialize)]
struct Signature {
    id: Value,
    declaration: Option<String>,
    parameters: Option<Vec<Value>>,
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
        let mut symbol = self.expected_property(tree, node).await?;
        if symbol.is_none() {
            let asked = json!({ "location": tree.handle(node) });
            symbol = self.ask("getSymbolAtLocation", asked).await?;
        }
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
            declared.push(Declared { handle, value });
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

    /// The property an object literal's key fills in the type expected of it.
    async fn expected_property(
        &self,
        tree: &Tree,
        node: NodeId,
    ) -> Result<Option<Symbol>, Failure> {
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
        Ok(property.filter(Symbol::is_declared))
    }

    /// Whether `key`, which is that of `element` in an object literal, is that
    /// of a property the type expected there declares, as `value` in the
    /// descriptor of a property.
    async fn fills_property(
        &self,
        tree: &Tree,
        key: NodeId,
        element: &str,
    ) -> Result<bool, Failure> {
        let property = self.expected_property(tree, key).await?;
        let declared = property.and_then(|property| property.declarations);
        // A type inferred from the literal has the literal's own properties.
        Ok(declared.is_some_and(|handles| handles.iter().any(|handle| handle != element)))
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
            tag: if component {
                self.definitions(tree, node).await?
            } else {
                Vec::new()
            },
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
