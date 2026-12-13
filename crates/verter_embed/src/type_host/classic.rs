//! The classic compiler: the `typescript` package in a JavaScript runtime,
//! driven by the program `classic.cjs`.

use std::io::{BufRead, BufReader, Read, Write};

use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};

use super::compiler::CompilerKind;
use super::process::Pipes;
use super::query::{components, Ask, QueryKind, RawDeclaration, RawSignature, Said};
use super::sources::Sources;
use super::worker::{Engine, Failure, Start};
use super::TypeHostError;

const DRIVER: &str = include_str!("classic.cjs");

/// Runs the driver, which is the first line of the input as a JSON string: a
/// command line cannot hold it on every system, and it is no file on disk.
const BOOTSTRAP: &str = concat!(
    r#"const f=require("fs"),b=Buffer.alloc(1),p=[];"#,
    r#"while(f.readSync(0,b,0,1,null)&&b[0]!==10)p.push(b[0]);"#,
    r#"module.constructor.prototype._compile.call(module,"#,
    r#"JSON.parse(Buffer.from(p).toString()),"type-host.cjs")"#,
);

pub(super) struct Classic {
    wire: Wire,
}

impl Classic {
    pub(super) fn start(start: &Start<'_>) -> Result<(Self, String), TypeHostError> {
        let Start {
            installation,
            sources,
            ..
        } = start;
        let arguments = vec!["-e".to_owned(), BOOTSTRAP.to_owned()];
        let pipes = start
            .processes
            .start(&installation.spec(arguments, start.env)?)?;
        let mut wire = Wire::new(pipes);
        let options = json!({
            "typescript": installation.compiler,
            "root": sources.root.root,
            "components": components().collect::<Vec<_>>(),
            "roots": start.roots,
            "plugins": start.plugins,
            "transformers": start.transformers,
        });
        let version = wire
            .send(&DRIVER)
            .and_then(|()| wire.exchange::<String>(&options, sources));
        if start.processes.is_stopped() {
            return Err(TypeHostError::Stopped);
        }
        installation.ensure_unchanged()?;
        let version = version.map_err(|failure| {
            let (Failure::Ended(message) | Failure::Request(message)) = failure;
            TypeHostError::StartFailed {
                program: installation.program.display().to_string(),
                message,
            }
        })?;
        // The package's manifest named a version too, but this one runs.
        let version = CompilerKind::Classic.supported(&version)?;
        Ok((Self { wire }, version))
    }
}

impl Engine for Classic {
    fn holds(
        &mut self,
        configuration: Option<&str>,
        files: &[String],
        sources: &Sources,
    ) -> Result<Vec<bool>, Failure> {
        let request = json!({ "config": configuration, "holds": files });
        self.wire.exchange(&request, sources)
    }

    fn answer(
        &mut self,
        configuration: Option<&str>,
        extra: Option<&str>,
        asks: &[Ask],
        sources: &Sources,
    ) -> Result<Vec<Option<Vec<Said>>>, Failure> {
        let queries: Vec<Value> = asks
            .iter()
            .map(|ask| {
                json!({
                    "file": ask.file,
                    "kind": match ask.kind {
                        QueryKind::Definition => "definition",
                        QueryKind::Type => "type",
                        QueryKind::Signature => "signature",
                    },
                    "component": ask.component,
                    "at": ask.at,
                })
            })
            .collect();
        let request = json!({ "config": configuration, "extra": extra, "queries": queries });
        let answers: Vec<Option<Value>> = self.wire.exchange(&request, sources)?;
        answers
            .into_iter()
            .zip(asks)
            .map(|(answer, ask)| {
                let Some(answer) = answer else {
                    return Ok(None);
                };
                Ok(Some(match ask.kind {
                    QueryKind::Definition => {
                        let said: Vec<Vec<RawDeclaration>> = parse(answer)?;
                        said.into_iter().map(Said::Definition).collect()
                    }
                    QueryKind::Type => {
                        let said: Vec<Option<String>> = parse(answer)?;
                        said.into_iter().map(Said::Type).collect()
                    }
                    QueryKind::Signature => {
                        let said: Vec<Option<RawSignature>> = parse(answer)?;
                        said.into_iter().map(Said::Signature).collect()
                    }
                }))
            })
            .collect()
    }
}

/// What the driver writes.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Message {
    /// It wants the text of a file.
    Read(String),
    /// It wants to know where a file is really stored.
    Real(String),
    Done(Value),
    Failed(String),
}

/// JSON messages, one per line.
struct Wire {
    to: Box<dyn Write + Send>,
    from: BufReader<Box<dyn Read + Send>>,
}

impl Wire {
    fn new(Pipes { to, from }: Pipes) -> Self {
        Self {
            to,
            from: BufReader::new(from),
        }
    }

    /// Send `request`, and serve files until its answer is there.
    fn exchange<T: DeserializeOwned>(
        &mut self,
        request: &Value,
        sources: &Sources,
    ) -> Result<T, Failure> {
        self.send(request)?;
        loop {
            match self.receive()? {
                Message::Read(name) => {
                    let source = sources.read(&name);
                    self.send(&source.as_ref().map(|source| &*source.text))?;
                }
                Message::Real(name) => self.send(&sources.real_path(&name))?,
                Message::Done(answer) => return parse(answer),
                Message::Failed(message) => return Err(Failure::Request(message)),
            }
        }
    }

    fn send<T: serde::Serialize + ?Sized>(&mut self, message: &T) -> Result<(), Failure> {
        let mut line = serde_json::to_vec(message).map_err(ended)?;
        line.push(b'\n');
        self.to
            .write_all(&line)
            .and_then(|()| self.to.flush())
            .map_err(ended)
    }

    fn receive(&mut self) -> Result<Message, Failure> {
        let mut line = Vec::new();
        self.from.read_until(b'\n', &mut line).map_err(ended)?;
        if line.is_empty() {
            return Err(ended("it closed its output"));
        }
        serde_json::from_slice(&line).map_err(ended)
    }
}

fn parse<T: DeserializeOwned>(answer: Value) -> Result<T, Failure> {
    serde_json::from_value(answer).map_err(ended)
}

fn ended(reason: impl ToString) -> Failure {
    Failure::Ended(reason.to_string())
}
