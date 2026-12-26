//! Helpers shared by the cases.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

use verter_embed::{
    analyze, BlockKind, ByteRange, Compiler, ComponentAnalysis, ComponentInput, ComponentTarget,
    DefaultValue, FileAccess, Location, NoFiles, OriginalLocation, ReferenceTarget, ScriptBinding,
    TemplateBinding, TypeHostOptions,
};

/// The files of a project that exists nowhere on disk.
#[derive(Clone, Default)]
pub(crate) struct Files(Arc<BTreeMap<&'static str, Vec<u8>>>);

impl Files {
    pub(crate) fn new<'t>(files: impl IntoIterator<Item = (&'static str, &'t str)>) -> Self {
        Self(Arc::new(
            files
                .into_iter()
                .map(|(path, text)| (path, text.as_bytes().to_vec()))
                .collect(),
        ))
    }

    pub(crate) fn with_bytes(mut self, path: &'static str, bytes: &[u8]) -> Self {
        Arc::make_mut(&mut self.0).insert(path, bytes.to_vec());
        self
    }

    pub(crate) fn text(&self, path: &str) -> &str {
        std::str::from_utf8(&self.0[path]).expect("fixture is UTF-8")
    }
}

impl FileAccess for Files {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        self.0.get(path).cloned()
    }
}

pub(crate) fn alone(source: &str) -> ComponentAnalysis {
    analyze(&ComponentInput::new("src/Panel.vue", source), NoFiles).expect("analysis")
}

/// The place in a file its author wrote.
#[track_caller]
pub(crate) fn original(location: Option<Location>) -> OriginalLocation {
    match location {
        Some(Location::Original(original)) => original,
        other => panic!("written nowhere: {other:?}"),
    }
}

/// Whether the location is one in generated text.
pub(crate) fn is_generated(location: Option<Location>) -> bool {
    matches!(location, Some(Location::Generated(_)))
}

/// The text of every location, whichever file it is in, with a `~` behind it
/// where replacing it would not just change the name.
pub(crate) struct Texts<'a> {
    pub(crate) path: &'a str,
    pub(crate) source: &'a str,
    pub(crate) files: &'a Files,
}

impl<'a> Texts<'a> {
    pub(crate) fn at(&self, location: &Location) -> String {
        let location = location.original().expect("an original place");
        let text = if location.path == self.path {
            self.source
        } else {
            self.files.text(&location.path)
        };
        let mark = if location.exact { "" } else { "~" };
        format!("{}{mark}", slice(text, location.range))
    }

    /// The same for a place in the component itself.
    fn here(&self, location: &Location) -> String {
        let found = location.original().expect("an original place");
        assert_eq!(found.path, self.path);
        self.at(location)
    }

    pub(crate) fn maybe(&self, location: Option<&Location>) -> String {
        location.map_or_else(|| "-".to_owned(), |location| self.at(location))
    }
}

pub(crate) fn slice(text: &str, range: ByteRange) -> &str {
    range.slice(text)
}

fn or_dash(text: Option<&str>) -> &str {
    text.unwrap_or("-")
}

/// Every fact of an analysis as lines, each range shown as the text it names.
impl Texts<'_> {
    fn quoted(&self, range: ByteRange) -> String {
        format!("{:?}", slice(self.source, range))
    }

    pub(crate) fn blocks(&self, analysis: &ComponentAnalysis) -> Vec<String> {
        let mut lines = Vec::new();
        for block in &analysis.blocks {
            let text = slice(self.source, block.range);
            let tagged = text.starts_with('<') && text.ends_with('>');
            assert!(tagged || block.kind == BlockKind::Markup, "{text:?}");
            lines.push(format!(
                "{:?} {} {}",
                block.kind,
                block.name,
                self.quoted(block.content_range)
            ));
            for attribute in &block.attributes {
                lines.push(format!(
                    "  {}: {} = {}",
                    slice(self.source, attribute.range),
                    slice(self.source, attribute.name_range),
                    attribute.value_range.map_or("-", |r| slice(self.source, r)),
                ));
            }
        }
        lines
    }

    pub(crate) fn surface(&self, analysis: &ComponentAnalysis) -> Vec<String> {
        let surface = &analysis.surface;
        let default = |default: &Option<DefaultValue>| match default {
            None => String::new(),
            Some(value) => format!(" = {}", or_dash(value.text.as_deref())),
        };
        let mark = |required: bool| if required { "!" } else { "?" };
        let mut lines = Vec::new();
        if let Some(name) = &surface.name {
            let declaration = self.maybe(name.declaration.as_ref());
            lines.push(format!("name {} @ {declaration}", name.name));
        }
        for prop in &surface.props {
            lines.push(format!(
                "prop {}{}: {}{} @ {}",
                prop.name,
                mark(prop.required),
                or_dash(prop.type_text.as_deref()),
                default(&prop.default),
                self.maybe(prop.declaration.as_ref()),
            ));
        }
        for event in &surface.events {
            lines.push(format!(
                "event {}: {} @ {}",
                event.name,
                or_dash(event.type_text.as_deref()),
                self.maybe(event.declaration.as_ref()),
            ));
        }
        for slot in &surface.slots {
            let props: Vec<_> = slot
                .props
                .iter()
                .map(|p| format!("{}: {}", p.name, or_dash(p.type_text.as_deref())))
                .collect();
            lines.push(format!(
                "slot {}{} ({}) @ {}",
                slot.name,
                mark(slot.required),
                props.join(", "),
                self.maybe(slot.declaration.as_ref()),
            ));
        }
        for exposed in &surface.exposed {
            lines.push(format!(
                "exposed {}: {} @ {}",
                exposed.name,
                or_dash(exposed.type_text.as_deref()),
                self.maybe(exposed.declaration.as_ref()),
            ));
        }
        for model in &surface.models {
            lines.push(format!(
                "model {}{}: {}{} @ {}",
                model.name,
                mark(model.required),
                or_dash(model.type_text.as_deref()),
                default(&model.default),
                self.at(&model.declaration),
            ));
        }
        for generic in &surface.generics {
            lines.push(format!(
                "generic {}: {} = {} @ {}",
                generic.name,
                or_dash(generic.constraint.as_deref()),
                or_dash(generic.default.as_deref()),
                self.at(&generic.declaration),
            ));
        }
        lines
    }

    /// `text access -> what it refers to @ line of the declaration`.
    pub(crate) fn references(&self, analysis: &ComponentAnalysis) -> Vec<String> {
        analysis
            .references
            .iter()
            .map(|reference| {
                let target = match &reference.target {
                    ReferenceTarget::Script(binding) => self.binding(binding),
                    ReferenceTarget::Template(binding) => self.template_binding(binding),
                    other => format!("{other:?}"),
                };
                let text = self.here(&reference.location);
                let written = if text == reference.name {
                    String::new()
                } else {
                    format!(" (written {text})")
                };
                format!(
                    "{}{written} {:?} -> {target}",
                    reference.name, reference.access
                )
            })
            .collect()
    }

    fn template_binding(&self, binding: &TemplateBinding) -> String {
        let declaration = binding.declaration.original().expect("an original place");
        let before = &self.source[..declaration.range.start];
        format!(
            "{:?} {} on line {}",
            binding.kind,
            self.here(&binding.declaration),
            before.matches('\n').count() + 1
        )
    }

    fn binding(&self, binding: &ScriptBinding) -> String {
        format!(
            "{:?} {} @ {}",
            binding.kind,
            binding.name,
            self.maybe(binding.declaration.as_ref())
        )
    }

    pub(crate) fn usages(&self, analysis: &ComponentAnalysis) -> Vec<String> {
        let source = self.source;
        let value = |range: Option<ByteRange>| range.map_or("-", |r| slice(source, r));
        let mut lines = Vec::new();
        for usage in &analysis.usages {
            let element = slice(source, usage.range);
            assert!(
                element.starts_with(&format!("<{}", usage.name)) && element.ends_with('>'),
                "{element:?}"
            );
            let tag = self.here(&usage.name_location);
            assert_eq!(tag.trim_end_matches('~'), usage.name);
            if let Some(closing) = &usage.closing_name_location {
                assert_eq!(self.here(closing), tag);
                assert!(element.ends_with(&format!("</{}>", usage.name)));
            }
            let target = match &usage.target {
                ComponentTarget::Import {
                    binding,
                    specifier,
                    path,
                    ..
                } => format!(
                    "import {} from {specifier} = {}",
                    self.binding(binding),
                    or_dash(path.as_deref())
                ),
                ComponentTarget::Script(binding) => self.binding(binding),
                ComponentTarget::Template(binding) => self.template_binding(binding),
                ComponentTarget::Registered {
                    name,
                    declaration,
                    specifier,
                    path,
                    ..
                } => format!(
                    "registered {name} @ {} from {} = {}",
                    self.at(declaration),
                    or_dash(specifier.as_deref()),
                    or_dash(path.as_deref())
                ),
                other => format!("{other:?}"),
            };
            lines.push(format!("<{tag}> {target}"));
            for prop in &usage.props {
                lines.push(format!(
                    "  prop {} [{}] {}{} in {}",
                    or_dash(prop.name.as_deref()),
                    self.here(&prop.name_location),
                    if prop.bound { "bound " } else { "" },
                    value(prop.value_range),
                    slice(source, prop.range),
                ));
            }
            for event in &usage.events {
                lines.push(format!(
                    "  event {} [{}] {:?} {} in {}",
                    or_dash(event.name.as_deref()),
                    self.here(&event.name_location),
                    event.modifiers,
                    value(event.handler_range),
                    slice(source, event.range),
                ));
            }
            for slot in &usage.slots {
                let written = slot.name_location.as_ref();
                lines.push(format!(
                    "  slot {}{} {} content {}",
                    or_dash(slot.name.as_deref()),
                    written.map_or(String::new(), |at| format!(" [{}]", self.here(at))),
                    slice(source, slot.range),
                    self.quoted(slot.content_range),
                ));
            }
            for directive in &usage.directives {
                lines.push(format!(
                    "  v-{} {} {:?} {} in {}",
                    directive.name,
                    or_dash(directive.argument.as_deref()),
                    directive.modifiers,
                    value(directive.value_range),
                    slice(source, directive.range),
                ));
            }
        }
        lines
    }

    pub(crate) fn diagnostics(&self, analysis: &ComponentAnalysis) -> Vec<String> {
        analysis
            .diagnostics
            .iter()
            .map(|d| format!("{:?} {} {}", d.severity, d.code, self.quoted(d.range)))
            .collect()
    }
}

/// `Texts` for a component analysed without other files.
pub(crate) fn texts<'a>(source: &'a str, files: &'a Files) -> Texts<'a> {
    Texts {
        path: "src/Panel.vue",
        source,
        files,
    }
}

/// Compare with one expected line per row, showing what differs.
#[track_caller]
pub(crate) fn assert_lines(actual: &[String], expected: &str) {
    let expected: Vec<&str> = expected
        .lines()
        .map(|line| line.strip_prefix("        ").unwrap_or(line))
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert!(
        actual
            .iter()
            .map(String::as_str)
            .eq(expected.iter().copied()),
        "\n--- expected\n{}\n--- actual\n{}\n",
        expected.join("\n"),
        actual.join("\n")
    );
}

/// The files on disk.
pub(crate) struct Disk;

impl FileAccess for Disk {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        std::fs::read(path).ok()
    }

    fn real_path(&self, path: &str) -> Option<String> {
        Some(spelled(&std::fs::canonicalize(path).ok()?))
    }
}

/// As the library spells it: with forward slashes and a drive letter in lower
/// case, and without the prefix Windows puts on real paths.
pub(crate) fn spelled(path: &Path) -> String {
    let path = path.to_str().expect("a UTF-8 path").replace('\\', "/");
    let mut path = path.strip_prefix("//?/").unwrap_or(&path).to_owned();
    if path.as_bytes().get(1) == Some(&b':') {
        path[..1].make_ascii_lowercase();
    }
    path
}

/// The files of a project, by path, in front of those on disk.
#[derive(Clone, Default)]
pub(crate) struct Overlay(pub(crate) Arc<BTreeMap<String, String>>);

impl Overlay {
    pub(crate) fn new<const N: usize>(root: &str, files: [(&str, &str); N]) -> Self {
        let files = files.map(|(name, text)| (format!("{root}/{name}"), text.to_owned()));
        Self(Arc::new(files.into_iter().collect()))
    }
}

impl FileAccess for Overlay {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        match self.0.get(path) {
            Some(text) => Some(text.clone().into_bytes()),
            None => Disk.read_file(path),
        }
    }

    fn real_path(&self, path: &str) -> Option<String> {
        match self.0.contains_key(path) {
            true => Some(path.to_owned()),
            false => Disk.real_path(path),
        }
    }
}

/// The Node.js binary itself, and not a script that looks for one.
pub(crate) fn node() -> &'static Path {
    static NODE: OnceLock<PathBuf> = OnceLock::new();
    NODE.get_or_init(|| {
        let mut asked = Command::new("node");
        asked.args(["-p", "process.execPath"]);
        let output = asked.output().expect("node starts");
        PathBuf::from(String::from_utf8(output.stdout).expect("a path").trim())
    })
}

/// A host's options, with the least environment its processes need.
pub(crate) fn options(root: &str, compiler: Compiler) -> TypeHostOptions {
    let options = TypeHostOptions::new(root, compiler);
    match std::env::var("SystemRoot") {
        Ok(system) if cfg!(windows) => options.env("SystemRoot", system),
        _ => options,
    }
}
