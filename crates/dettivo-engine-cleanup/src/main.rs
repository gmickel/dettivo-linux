//! `dettivo-engine-cleanup`: the dictation cleanup tagger in its own
//! process (ADR 0003, ADR 0110). Protocol mode (the default) speaks frames
//! on stdin/stdout for the daemon's supervisor; CLI mode tags a JSON file
//! of `tag` requests and prints the results, so the parity test runs the
//! exact path. ONNX Runtime is loaded into this binary alone.

mod tagger;
mod windows;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use dettivo_engine_proto::{LoadParams, host_cleanup};

/// Package names of the workspace crates this binary builds on.
const UPSTREAM: &[&str] = &[dettivo_engine_proto::CRATE_NAME];

#[derive(Debug, Parser)]
#[command(
    name = "dettivo-engine-cleanup",
    version,
    about = "Dictation cleanup tagger engine process (ONNX Runtime)"
)]
struct Cli {
    /// CLI mode: a JSON array of `tag` requests to answer.
    #[arg(long, value_name = "FILE")]
    requests: Option<PathBuf>,
    /// Model directory holding the model, tokenizer.json and
    /// runtime_config.json (CLI mode).
    #[arg(long, value_name = "DIR")]
    model: Option<PathBuf>,
    /// Threads; 0 is the core count capped at four.
    #[arg(long, default_value_t = 0)]
    threads: u32,
}

fn main() -> ExitCode {
    let _ = UPSTREAM;
    let cli = Cli::parse();
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_target(false)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let Some(requests) = cli.requests else {
        return host_cleanup::serve::<tagger::Tagger>();
    };
    let Some(model) = cli.model else {
        eprintln!("dettivo-engine-cleanup: --model is required with --requests");
        return ExitCode::from(4);
    };
    let load = LoadParams {
        model: model.to_string_lossy().into_owned(),
        backend_preference: Default::default(),
        vad_model: None,
        context_length: None,
        lora: None,
        threads: (cli.threads > 0).then_some(cli.threads),
    };
    match host_cleanup::run_cli::<tagger::Tagger>(&load, &requests) {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("dettivo-engine-cleanup: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn upstream_edges_resolve() {
        assert_eq!(super::UPSTREAM, &["dettivo-engine-proto"]);
    }
}
