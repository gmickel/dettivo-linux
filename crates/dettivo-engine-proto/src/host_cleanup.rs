//! The engine side of the protocol for the cleanup tagger (ADR 0110):
//! `load` names the model directory and the thread count, `tag` answers a
//! batch of atoms, `status`, `unload` and `cancel` work as for every
//! engine, and any other request is refused with the protocol's error
//! shape. A tag runs in tens of milliseconds, so requests are answered in
//! order on the loop thread and a `cancel` only acknowledges. The CLI mode
//! tags a JSON file of requests and prints the results.

use std::io::{self, BufReader, BufWriter};
use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};

use crate::frame::{Frame, FrameError, read_frame, write_frame};
use crate::host::EngineError;
use crate::messages::{
    CancelParams, Empty, ErrorEvent, LoadParams, LoadedResult, StatusResult, TagParams, TagResult,
};

/// What the cleanup engine binary implements; the host loop does the rest.
pub trait CleanupTagger: Sized {
    /// Loads the model directory `params.model` names.
    fn load(params: &LoadParams) -> Result<Self, EngineError>;
    /// The `loaded` payload.
    fn loaded(&self) -> LoadedResult;
    /// Tags one batch of atoms.
    fn tag(&mut self, params: &TagParams) -> Result<TagResult, EngineError>;
}

fn error_frame(id: u64, code: &str, message: &str) -> Frame {
    Frame::response(
        id,
        "error",
        serde_json::to_value(ErrorEvent {
            request_id: id,
            code: code.to_string(),
            message: message.to_string(),
        })
        .unwrap_or(Value::Null),
    )
}

fn respond<T: serde::Serialize>(id: u64, name: &str, result: Result<T, EngineError>) -> Frame {
    match result {
        Ok(v) => Frame::response(id, name, serde_json::to_value(v).unwrap_or(Value::Null)),
        Err(EngineError { code, message }) => error_frame(id, code, &message),
    }
}

/// Answers one request frame, updating the loaded engine.
fn handle<E: CleanupTagger>(engine: &mut Option<E>, frame: &Frame) -> Frame {
    let id = frame.id;
    match frame.name.as_str() {
        "load" => {
            let loaded = serde_json::from_value::<LoadParams>(frame.payload.clone())
                .map_err(|e| EngineError::new("bad_request", e.to_string()))
                .and_then(|params| {
                    drop(engine.take());
                    let loaded = E::load(&params)?;
                    let result = loaded.loaded().for_wire();
                    *engine = Some(loaded);
                    Ok(result)
                });
            respond(id, "load", loaded)
        }
        "unload" => {
            *engine = None;
            tracing::info!("model unloaded");
            Frame::response(id, "unload", json!({}))
        }
        "status" => {
            let loaded = engine.as_ref().map(E::loaded);
            respond(
                id,
                "status",
                Ok(StatusResult {
                    loaded: loaded.is_some(),
                    model: loaded.as_ref().map(|l| l.model.clone()),
                    backend: loaded.as_ref().map(|l| l.backend),
                    busy: false,
                    memory_bytes: None,
                }),
            )
        }
        "cancel" => respond(
            id,
            "cancel",
            serde_json::from_value::<CancelParams>(frame.payload.clone())
                .map(|_| Empty {})
                .map_err(|e| EngineError::new("bad_request", e.to_string())),
        ),
        "tag" => {
            let result = serde_json::from_value::<TagParams>(frame.payload.clone())
                .map_err(|e| EngineError::new("bad_request", e.to_string()))
                .and_then(|p| match engine.as_mut() {
                    Some(e) => e.tag(&p),
                    None => Err(EngineError::new(
                        "bad_request",
                        "no model is loaded; send load first",
                    )),
                });
            respond(id, "tag", result)
        }
        "recognize" | "detect_speech" | "feed_speech" | "generate" | "diarize" | "embed" => {
            error_frame(
                id,
                "bad_request",
                "this engine does not implement that request",
            )
        }
        other => error_frame(id, "bad_request", &format!("unknown request {other:?}")),
    }
}

/// Runs the protocol on stdin/stdout until stdin closes.
pub fn serve<E: CleanupTagger>() -> ExitCode {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut out = BufWriter::new(stdout.lock());
    let mut engine: Option<E> = None;
    tracing::info!("engine ready");
    loop {
        let reply = match read_frame(&mut reader) {
            Ok((frame, _)) => handle(&mut engine, &frame),
            Err(FrameError::Eof) => break,
            Err(FrameError::Malformed(m)) => {
                tracing::warn!(detail = %m, "malformed frame");
                Frame::event(
                    0,
                    "error",
                    json!({"request_id": 0, "code": "bad_request", "message": m}),
                )
            }
            Err(FrameError::Io(e)) => {
                tracing::warn!(error = %e, "transport closed");
                break;
            }
        };
        if let Err(e) = write_frame(&mut out, &reply, &[]) {
            tracing::error!(error = %e, "could not send a frame; the engine stops");
            break;
        }
    }
    tracing::info!("engine exiting");
    ExitCode::SUCCESS
}

/// CLI mode: loads the model and tags every request in `requests` (a JSON
/// array of `tag` payloads), returning the array of results.
pub fn run_cli<E: CleanupTagger>(
    load: &LoadParams,
    requests: &Path,
) -> Result<String, EngineError> {
    let text = std::fs::read_to_string(requests)
        .map_err(|e| EngineError::new("bad_request", format!("{}: {e}", requests.display())))?;
    let requests: Vec<TagParams> = serde_json::from_str(&text)
        .map_err(|e| EngineError::new("bad_request", format!("{}: {e}", requests.display())))?;
    let mut engine = E::load(load)?;
    let results = requests
        .iter()
        .map(|r| engine.tag(r))
        .collect::<Result<Vec<_>, _>>()?;
    serde_json::to_string(&results).map_err(|e| EngineError::new("internal", e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::Backend;

    /// Answers one row of the piece count per piece.
    struct Counting;

    impl CleanupTagger for Counting {
        fn load(params: &LoadParams) -> Result<Self, EngineError> {
            if params.model == "missing" {
                return Err(EngineError::new(
                    "model_missing",
                    "missing is not a directory",
                ));
            }
            Ok(Self)
        }
        fn loaded(&self) -> LoadedResult {
            LoadedResult {
                model: "m".into(),
                backend: Backend::Cpu,
                reason: "cpu".into(),
                fallback_reason: None,
                device_kind: Some(crate::DeviceKind::Cpu),
                device_name: None,
            }
        }
        fn tag(&mut self, params: &TagParams) -> Result<TagResult, EngineError> {
            Ok(TagResult {
                rows: vec![params.pieces.len() as f32; 158 * params.pieces.len()],
            })
        }
    }

    fn request(name: &str, payload: Value) -> Frame {
        Frame::request(1, name, payload)
    }

    #[test]
    fn tag_needs_a_load_and_answers_a_row_per_piece() {
        let mut engine: Option<Counting> = None;
        let tag = json!({"pieces": ["so.", "we"], "lang": "en"});
        let refused = handle(&mut engine, &request("tag", tag.clone()));
        assert_eq!(refused.name, "error");
        assert_eq!(refused.payload["code"], "bad_request");
        let missing = handle(&mut engine, &request("load", json!({"model": "missing"})));
        assert_eq!(missing.payload["code"], "model_missing");
        let loaded = handle(&mut engine, &request("load", json!({"model": "/m"})));
        assert_eq!(loaded.payload["backend"], "cpu");
        if !crate::backend::client_supports_device_metadata() {
            assert!(
                loaded.payload.get("device_kind").is_none()
                    && loaded.payload.get("device_name").is_none(),
                "cleanup host must omit device metadata without opt-in: {}",
                loaded.payload
            );
        }
        let answer = handle(&mut engine, &request("tag", tag));
        assert_eq!(answer.name, "tag");
        assert_eq!(answer.payload["rows"].as_array().unwrap().len(), 316);
        let status = handle(&mut engine, &request("status", json!({})));
        assert_eq!(status.payload["loaded"], true);
        let other = handle(&mut engine, &request("recognize", json!({})));
        assert_eq!(other.payload["code"], "bad_request");
        let bad = handle(&mut engine, &request("tag", json!({"words": []})));
        assert_eq!(bad.payload["code"], "bad_request");
    }
}
