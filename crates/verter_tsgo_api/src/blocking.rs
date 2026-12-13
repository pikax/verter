//! A blocking client of the standalone `--api` wire, for a caller that owns the
//! engine process itself and drives it from one thread.
//!
//! [`crate::client::TsgoClient`] spawns the engine and serves many callers
//! through an actor. This client does neither: it is given the two ends of the
//! engine's pipes, sends one request at a time and answers the engine's file
//! callbacks from the [`EngineFiles`] of that request. The frames, their reader
//! and the callback answers are the actor's.

use std::future::Future;
use std::io::{BufReader, Read, Write};
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use base64::Engine as _;
use serde_json::{json, Value};

use crate::actor::{answer_fs_callback, read_one_frame};
use crate::error::{TsgoApiError, TsgoApiResult};
use crate::proto::frame::{decode_frame, encode_frame, MessageType};
use crate::snapshot::EngineFiles;

/// The engine's end of a wire, driven one request at a time.
#[derive(Debug)]
pub struct BlockingClient<R, W> {
    from_engine: Ready<R>,
    to_engine: W,
}

impl<R: Read + Unpin, W: Write> BlockingClient<R, W> {
    /// A client reading the engine's stdout and writing its stdin.
    pub fn new(from_engine: R, to_engine: W) -> Self {
        Self {
            from_engine: Ready(BufReader::new(from_engine)),
            to_engine,
        }
    }

    /// Send one request and wait for its answer, whose bytes are JSON or, for
    /// the operations that say so, binary. An answer without a value is empty.
    ///
    /// [`TsgoApiError::Engine`] means the engine refused this request and the
    /// next one can be sent; after any other error the wire is unusable.
    pub fn request(
        &mut self,
        files: &dyn EngineFiles,
        method: &str,
        params: &Value,
    ) -> TsgoApiResult<Vec<u8>> {
        let params = serde_json::to_vec(params)?;
        self.send(MessageType::Request, method.as_bytes(), &params)?;
        loop {
            let frame = self.receive()?.ok_or(TsgoApiError::Closed)?;
            let (frame, _) = decode_frame(&frame, 0)?;
            match frame.msg_type {
                MessageType::Response if frame.name == method.as_bytes() => {
                    return Ok(frame.payload.to_vec());
                }
                MessageType::Error => {
                    return Err(TsgoApiError::Engine {
                        method: method.to_string(),
                        message: String::from_utf8_lossy(frame.payload).into_owned(),
                    });
                }
                MessageType::Call => {
                    let name = String::from_utf8_lossy(frame.name).into_owned();
                    let (kind, answer) = match answer_fs_callback(files, &name, frame.payload) {
                        Ok(answer) => (MessageType::CallResponse, answer.encode()),
                        Err(message) => (MessageType::CallError, message),
                    };
                    self.send(kind, name.as_bytes(), answer.as_bytes())?;
                }
                other => {
                    return Err(TsgoApiError::Codec(format!(
                        "unexpected {other:?} frame `{}` while waiting for `{method}`",
                        String::from_utf8_lossy(frame.name)
                    )));
                }
            }
        }
    }

    /// Send several requests in one frame, and answer each in order as
    /// [`Self::request`] would. The engine may answer them in parts.
    pub fn batch(
        &mut self,
        files: &dyn EngineFiles,
        requests: &[(&'static str, Value)],
    ) -> TsgoApiResult<Vec<TsgoApiResult<Value>>> {
        let listed: Vec<Value> = requests
            .iter()
            .map(|(method, params)| json!({ "method": method, "params": params }))
            .collect();
        let mut params = json!({ "requests": listed });
        let mut answers = Vec::with_capacity(requests.len());
        while answers.len() < requests.len() {
            let part: BatchPart =
                serde_json::from_slice(&self.request(files, "batchRequests", &params)?)?;
            let first = answers.len();
            answers.extend(part.responses.into_iter().zip(&requests[first..]).map(
                |(answer, (method, _))| match answer.error {
                    None => Ok(answer.result),
                    Some(message) => Err(TsgoApiError::Engine {
                        method: (*method).to_owned(),
                        message,
                    }),
                },
            ));
            match part.continuation_token {
                Some(token) => {
                    params = json!({ "requests": [], "continuationToken": token });
                }
                None if answers.len() < requests.len() => {
                    return Err(TsgoApiError::Codec(format!(
                        "{} of {} batched requests were answered",
                        answers.len(),
                        requests.len()
                    )));
                }
                None => {}
            }
        }
        Ok(answers)
    }

    fn send(&mut self, kind: MessageType, name: &[u8], payload: &[u8]) -> TsgoApiResult<()> {
        let frame = encode_frame(kind, name, payload);
        self.to_engine
            .write_all(&frame)
            .and_then(|()| self.to_engine.flush())
            .map_err(|error| TsgoApiError::Transport(format!("write frame: {error}")))
    }

    fn receive(&mut self) -> TsgoApiResult<Option<Vec<u8>>> {
        let mut frame = std::pin::pin!(read_one_frame(&mut self.from_engine));
        match frame.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(frame) => frame,
            Poll::Pending => unreachable!("a blocking reader is always ready"),
        }
    }
}

/// The bytes of a batched answer that is binary; `None` for one without a value.
pub fn binary(answer: &Value) -> TsgoApiResult<Option<Vec<u8>>> {
    let Some(data) = answer.get("data").and_then(Value::as_str) else {
        return Ok(None);
    };
    let bytes = base64::engine::general_purpose::STANDARD.decode(data);
    let bytes = bytes.map_err(|error| TsgoApiError::Codec(format!("binary answer: {error}")))?;
    Ok((!bytes.is_empty()).then_some(bytes))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchPart {
    responses: Vec<BatchedAnswer>,
    #[serde(default)]
    continuation_token: Option<Value>,
}

#[derive(serde::Deserialize)]
struct BatchedAnswer {
    #[serde(default)]
    result: Value,
    #[serde(default)]
    error: Option<String>,
}

/// A blocking reader as an asynchronous one that never has to be polled again:
/// it blocks inside the poll.
#[derive(Debug)]
struct Ready<R>(BufReader<R>);

impl<R: Read + Unpin> tokio::io::AsyncRead for Ready<R> {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        into: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let reader = &mut self.get_mut().0;
        let read = loop {
            match reader.read(into.initialize_unfilled()) {
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                read => break read?,
            }
        };
        into.advance(read);
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::OverlaySnapshot;
    use serde_json::json;

    /// What an engine that says `frames` is sent while `method` is asked.
    fn exchange(frames: &[Vec<u8>], method: &str) -> (TsgoApiResult<Vec<u8>>, Vec<Vec<u8>>) {
        let files = OverlaySnapshot::builder().file("/a.ts", "let a").build();
        let mut sent = Vec::new();
        let mut client = BlockingClient::new(std::io::Cursor::new(frames.concat()), &mut sent);
        let answer = client.request(&files, method, &json!({ "file": "/a.ts" }));
        let mut frames = Vec::new();
        let mut at = 0;
        while at < sent.len() {
            let (_, length) = decode_frame(&sent, at).unwrap();
            frames.push(sent[at..at + length].to_vec());
            at += length;
        }
        (answer, frames)
    }

    #[test]
    fn callbacks_are_answered_until_the_response_arrives() {
        let (answer, sent) = exchange(
            &[
                encode_frame(MessageType::Call, b"readFile", br#""/a.ts""#),
                encode_frame(MessageType::Call, b"unheardOf", br#""/a.ts""#),
                encode_frame(MessageType::Response, b"parse", b"\x00\xff"),
            ],
            "parse",
        );
        assert_eq!(answer.unwrap(), b"\x00\xff");
        assert_eq!(
            sent,
            [
                encode_frame(MessageType::Request, b"parse", br#"{"file":"/a.ts"}"#),
                encode_frame(
                    MessageType::CallResponse,
                    b"readFile",
                    br#"{"kind":"value","value":"let a"}"#
                ),
                encode_frame(
                    MessageType::CallError,
                    b"unheardOf",
                    b"unknown callback `unheardOf`"
                ),
            ]
        );
    }

    #[test]
    fn a_batch_answered_in_parts_is_put_together_in_order() {
        let part = |body: Value| {
            encode_frame(
                MessageType::Response,
                b"batchRequests",
                body.to_string().as_bytes(),
            )
        };
        let from_engine = [
            part(json!({ "responses": [{ "result": 1 }], "continuationToken": "t" })),
            part(json!({ "responses": [
                { "result": null, "error": "bad handle" },
                { "result": { "data": "AAE=" } },
            ] })),
        ]
        .concat();
        let mut sent = Vec::new();
        let mut client = BlockingClient::new(std::io::Cursor::new(from_engine), &mut sent);
        let files = OverlaySnapshot::builder().build();
        let requests = ["a", "b", "c"].map(|method| (method, Value::Null));
        let answers = client.batch(&files, &requests).unwrap();
        assert_eq!(*answers[0].as_ref().unwrap(), json!(1));
        assert!(matches!(
            &answers[1],
            Err(TsgoApiError::Engine { method, .. }) if method == "b"
        ));
        assert_eq!(
            binary(answers[2].as_ref().unwrap()).unwrap(),
            Some(vec![0, 1])
        );
        let (_, first) = decode_frame(&sent, 0).unwrap();
        let (second, _) = decode_frame(&sent, first).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(second.payload).unwrap(),
            json!({ "requests": [], "continuationToken": "t" })
        );
    }

    #[test]
    fn a_refused_request_is_told_apart_from_a_broken_wire() {
        let refused = encode_frame(MessageType::Error, b"parse", b"no such file");
        assert!(matches!(
            exchange(&[refused], "parse").0,
            Err(TsgoApiError::Engine { method, message })
                if method == "parse" && message == "no such file"
        ));
        assert!(matches!(
            exchange(&[], "parse").0,
            Err(TsgoApiError::Closed)
        ));
        let other = encode_frame(MessageType::Response, b"print", b"");
        assert!(matches!(
            exchange(&[other], "parse").0,
            Err(TsgoApiError::Codec(_))
        ));
    }
}
