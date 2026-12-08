//! `dettivo transcribe <file>`: stdout-first file transcription (audio or
//! video) through the running daemon without polluting History unless `--save`
//! is passed.

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::Args;
use dettivo_proto::transfer_io::{self, Failure as TransferFailure};
use serde_json::{Value, json};

use crate::Cli;
use crate::client::Client;
use crate::exit::{Exit, Failure};
use crate::transfer::{content_type_of, transfer_error, upload_chunk_bytes};

/// Maximum wait for a standalone transcription RPC (long recordings).
const TRANSCRIBE_WAIT: Duration = Duration::from_secs(3600);

/// Arguments for `dettivo transcribe`.
#[derive(Debug, Args)]
pub struct TranscribeArgs {
    /// Local audio or video file to transcribe (.wav, .mp3, .flac, .m4a, .ogg, .opus, .mp4, .mkv, .mov, .webm, ...).
    pub file: PathBuf,
    /// Output format: txt, srt, vtt, or json (default: txt).
    #[arg(long, default_value = "txt")]
    pub format: String,
    /// Language code or `auto` (default: `[dictation] language`).
    #[arg(
        long,
        default_value = "",
        help = "Language code or auto (default: [dictation] language)"
    )]
    pub language: String,
    /// Speech provider override (default: `[speech] provider`).
    #[arg(long, help = "Speech provider override (default: [speech] provider)")]
    pub provider: Option<String>,
    /// Speech model override (default: `[speech] model`).
    #[arg(long, help = "Speech model override (default: [speech] model)")]
    pub model: Option<String>,
    /// Text processing mode: raw, polish (deterministic_polish), or enhanced.
    #[arg(long, default_value = "raw")]
    pub mode: String,
    /// Save the transcript into History as an audio import (off by default).
    #[arg(long)]
    pub save: bool,
}

fn normalize_format(raw: &str) -> Result<&'static str, Failure> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "txt" | "text" => Ok("txt"),
        "srt" => Ok("srt"),
        "vtt" | "webvtt" => Ok("vtt"),
        "json" => Ok("json"),
        other => Err(Failure::new(
            Exit::InvalidArgs,
            format!("{other} is not a transcribe format (txt, srt, vtt, json)"),
        )),
    }
}

fn normalize_mode(raw: &str) -> Result<&'static str, Failure> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "raw" => Ok("raw"),
        "polish" | "deterministic_polish" => Ok("deterministic_polish"),
        "enhanced" => Ok("enhanced"),
        other => Err(Failure::new(
            Exit::InvalidArgs,
            format!("{other} is not a mode (raw, polish, enhanced)"),
        )),
    }
}

/// Runs `dettivo transcribe <file>`.
pub fn run(cli: &Cli, client: &Client, args: &TranscribeArgs) -> Result<(), Failure> {
    let format = normalize_format(&args.format)?;
    let mode = normalize_mode(&args.mode)?;
    let content_type = content_type_of(&args.file)
        .filter(|t| *t != "application/zip")
        .ok_or_else(|| {
            Failure::new(
                Exit::InvalidArgs,
                format!(
                    "{}: unsupported media file type (supported: wav, mp3, flac, m4a, aac, caf, aiff, ogg, opus, mp4, mov, mkv, webm)",
                    args.file.display()
                ),
            )
        })?;

    let mut reader = std::fs::File::open(&args.file).map_err(|e| {
        Failure::new(
            Exit::InvalidArgs,
            format!("cannot read {}: {e}", args.file.display()),
        )
    })?;
    let size = reader
        .metadata()
        .map_err(|e| Failure::new(Exit::InvalidArgs, e.to_string()))?
        .len();

    let begun = client.call(
        "transfer.begin",
        json!({"direction": "upload", "content_type": content_type, "size_hint": size}),
    )?;
    let transfer = begun["transfer_id"].as_str().unwrap_or("").to_string();

    let show_progress = !cli.quiet
        && !cli.json
        && std::io::stdout().is_terminal()
        && std::io::stderr().is_terminal();
    let done = Arc::new(AtomicBool::new(false));
    let progress_thread = if show_progress {
        client
            .subscribe(&["job.progress"], Duration::from_millis(300))
            .ok()
            .map(|mut sub| {
                let done = Arc::clone(&done);
                std::thread::spawn(move || {
                    while !done.load(Ordering::Relaxed) {
                        let mut line = String::new();
                        match sub.read_line(&mut line) {
                            Ok(0) => break,
                            Ok(_) => {
                                let event: Value =
                                    serde_json::from_str(line.trim_end()).unwrap_or(Value::Null);
                                let payload = &event["params"]["payload"];
                                let job_id = payload["job_id"].as_str().unwrap_or("");
                                if event["params"]["topic"] == "job.progress"
                                    && job_id.starts_with("job_transcribe_")
                                {
                                    let stage = payload["stage"].as_str().unwrap_or("");
                                    match (
                                        payload["chunks_done"].as_u64(),
                                        payload["chunks_total"].as_u64(),
                                    ) {
                                        (Some(d), Some(t)) if t > 0 => {
                                            eprintln!("{stage} chunk {d}/{t}");
                                        }
                                        _ if !stage.is_empty() && stage != "done" => {
                                            eprintln!("{stage}...");
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                                ) => {}
                            Err(_) => break,
                        }
                    }
                })
            })
    } else {
        None
    };

    let long_client = Client {
        timeout: client.timeout.max(TRANSCRIBE_WAIT),
        ..client.clone()
    };
    let call_fast = |method: &str, params| client.call(method, params);
    let result = transfer_io::guarded(call_fast, &transfer, || {
        let chunk_bytes = upload_chunk_bytes(client, &begun, &transfer)
            .map_err(|e| TransferFailure::remote("stream_chunk_failed", e))?;
        transfer_io::upload(call_fast, &transfer, &mut reader, chunk_bytes)?;
        let filename = args
            .file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "transcribe".into());
        let mut params = json!({
            "transfer_id": transfer,
            "filename": filename,
            "language": args.language,
            "mode": mode,
            "format": format,
            "save": args.save,
        });
        if let Some(p) = &args.provider {
            params["provider"] = json!(p);
        }
        if let Some(m) = &args.model {
            params["model"] = json!(m);
        }
        long_client
            .call("transcripts.transcribe", params)
            .map_err(|e| TransferFailure::remote("transcribe_failed", e))
    })
    .map_err(transfer_error);

    done.store(true, Ordering::Relaxed);
    if let Some(handle) = progress_thread {
        let _ = handle.join();
    }

    let result = result?;
    if cli.quiet {
        return Ok(());
    }
    let mut stdout = std::io::stdout().lock();
    let payload = if cli.json {
        format!("{result}\n")
    } else if format == "json" {
        let mut pretty =
            serde_json::to_string_pretty(&result).unwrap_or_else(|_| result.to_string());
        pretty.push('\n');
        pretty
    } else {
        result["rendered"].as_str().unwrap_or("").to_string()
    };
    stdout
        .write_all(payload.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|e| Failure::new(Exit::Failure, format!("cannot write stdout: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_modes_normalize_cleanly() {
        assert_eq!(normalize_format("txt").unwrap(), "txt");
        assert_eq!(normalize_format("SRT").unwrap(), "srt");
        assert_eq!(normalize_format("vtt").unwrap(), "vtt");
        assert_eq!(normalize_format("json").unwrap(), "json");
        assert!(normalize_format("docx").is_err());

        assert_eq!(normalize_mode("raw").unwrap(), "raw");
        assert_eq!(normalize_mode("polish").unwrap(), "deterministic_polish");
        assert_eq!(
            normalize_mode("deterministic_polish").unwrap(),
            "deterministic_polish"
        );
        assert_eq!(normalize_mode("enhanced").unwrap(), "enhanced");
        assert!(normalize_mode("unknown").is_err());
    }
}
