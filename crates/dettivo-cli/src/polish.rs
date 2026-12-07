//! `dettivo polish` and `dettivo llm`: the `polish.*` methods and the
//! Linux `llm.*` additions (ADR 0023, ADR 0026, `docs/polish.md`):
//! providers, endpoints, the language model catalogue and the local
//! engine. `polish test` is the one to reach for first: it shows what
//! each layer would do to a sample without dictating anything.

use clap::Subcommand;
use serde_json::json;

use crate::client::Client;
use crate::commands::strip_nulls;
use crate::exit::Failure;
use crate::{Cli, output};

pub use crate::polish_render::render;

/// `dettivo polish <what>`.
#[derive(Debug, Subcommand)]
pub enum PolishCmd {
    /// Run a sample through the layers and print what each one made of it.
    Test {
        /// The dictated text to try.
        text: String,
        /// The preset (email, code, chat, notes, generic).
        #[arg(long, default_value = "generic")]
        preset: String,
        /// The style (asDictated, formal, casual, veryCasual).
        #[arg(long)]
        style: Option<String>,
        /// The app id the policy resolves for.
        #[arg(long, value_name = "APP_ID")]
        bundle_id: Option<String>,
        /// The browser URL or host the policy resolves for.
        #[arg(long, value_name = "URL")]
        url: Option<String>,
        /// raw, deterministic_polish (the default) or enhanced.
        #[arg(long)]
        mode: Option<String>,
        /// A custom rule to apply, by name; repeatable.
        #[arg(long = "rule", value_name = "NAME")]
        rules: Vec<String>,
    },
    /// The custom rules the Enhanced rewrite carries.
    Rules {
        /// Which rules verb.
        #[command(subcommand)]
        what: RulesCmd,
    },
    /// polish.presets.list: the presets a profile or a test may name.
    Presets,
    /// The per-app presets.
    Apps {
        /// Which apps verb.
        #[command(subcommand)]
        what: AppsCmd,
    },
    /// The per-website presets for browser tabs.
    Sites {
        /// Which sites verb.
        #[command(subcommand)]
        what: SitesCmd,
    },
}

/// `dettivo polish rules <what>`.
#[derive(Debug, Subcommand)]
pub enum RulesCmd {
    /// polish.rules.list
    List,
    /// polish.rules.create
    Add {
        /// The rule's name.
        name: String,
        /// The instruction, at most 500 characters.
        content: String,
        /// Create it switched off.
        #[arg(long)]
        disabled: bool,
    },
    /// polish.rules.update
    Set {
        /// The rule's id (polish rules list prints it).
        rule_id: String,
        /// The new instruction.
        content: String,
        /// Switch the rule off.
        #[arg(long)]
        disabled: bool,
    },
    /// polish.rules.delete
    Remove {
        /// The rule's id.
        rule_id: String,
    },
}

/// `dettivo polish apps <what>`.
#[derive(Debug, Subcommand)]
pub enum AppsCmd {
    /// polish.apps.list
    List,
    /// polish.apps.set
    Set {
        /// The Wayland app id or X11 class ("prefix*" matches a family).
        bundle_id: String,
        /// The preset that app takes.
        preset: String,
    },
}

/// `dettivo polish sites <what>`.
#[derive(Debug, Subcommand)]
pub enum SitesCmd {
    /// polish.sites.list
    List,
    /// polish.sites.set
    Set {
        /// Host or glob pattern (e.g. mail.google.com, outlook.*).
        site: String,
        /// The preset that site takes.
        preset: String,
    },
}

/// `dettivo llm <what>`.
#[derive(Debug, Subcommand)]
pub enum LlmCmd {
    /// llm.providers.list: which providers answer right now.
    Providers,
    /// llm.endpoints.trust: allow an endpoint that is not on this machine.
    Trust {
        /// The endpoint URL.
        url: String,
    },
    /// llm.endpoints.list: the endpoints in force and which are local.
    Endpoints,
    /// Run a sample through the Enhanced pass (polish.test with mode=enhanced).
    Test {
        /// The dictated text to try.
        text: String,
        /// The preset (email, code, chat, notes, generic).
        #[arg(long, default_value = "generic")]
        preset: String,
    },
    /// llm.models.download: fetch and verify a catalogue language model.
    Download {
        /// Model id, e.g. qwen3-4b-instruct-2507.
        #[arg(long)]
        model: String,
        /// Print progress until the download ends.
        #[arg(long)]
        wait: bool,
    },
    /// llm.models.cancel: stop a download, keeping the partial file.
    Cancel {
        /// Model id.
        #[arg(long)]
        model: String,
    },
    /// llm.models.delete: remove a language model from disk.
    Delete {
        /// Model id.
        #[arg(long)]
        model: String,
        /// Delete even the selected model.
        #[arg(long)]
        force: bool,
    },
    /// llm.models.status: every language model's readiness.
    Status,
    /// llm.engine.status: the local engine process, its backend and memory.
    Engine,
    /// The sideloaded polish fine-tune: status, use, clear.
    Experiment {
        #[command(subcommand)]
        what: crate::experiment::ExperimentCmd,
    },
}

/// Runs a `polish` subcommand.
pub fn polish(cli: &Cli, client: &Client, what: &PolishCmd) -> Result<(), Failure> {
    let (method, params) = match what {
        PolishCmd::Test {
            text,
            preset,
            style,
            bundle_id,
            url,
            mode,
            rules,
        } => (
            "polish.test",
            strip_nulls(json!({
                "input": text,
                "preset": preset,
                "rules": rules,
                "style": style,
                "bundle_id": bundle_id,
                "url": url,
                "mode": mode,
            })),
        ),
        PolishCmd::Presets => ("polish.presets.list", json!({})),
        PolishCmd::Rules { what } => match what {
            RulesCmd::List => ("polish.rules.list", json!({})),
            RulesCmd::Add {
                name,
                content,
                disabled,
            } => (
                "polish.rules.create",
                json!({"name": name, "content": content, "enabled": !disabled}),
            ),
            RulesCmd::Set {
                rule_id,
                content,
                disabled,
            } => (
                "polish.rules.update",
                json!({"rule_id": rule_id, "content": content, "enabled": !disabled}),
            ),
            RulesCmd::Remove { rule_id } => ("polish.rules.delete", json!({ "rule_id": rule_id })),
        },
        PolishCmd::Apps { what } => match what {
            AppsCmd::List => ("polish.apps.list", json!({})),
            AppsCmd::Set { bundle_id, preset } => (
                "polish.apps.set",
                json!({"bundle_id": bundle_id, "preset": preset}),
            ),
        },
        PolishCmd::Sites { what } => match what {
            SitesCmd::List => ("polish.sites.list", json!({})),
            SitesCmd::Set { site, preset } => {
                ("polish.sites.set", json!({"site": site, "preset": preset}))
            }
        },
    };
    let result = client.call(method, params)?;
    output::result(cli, method, &result);
    Ok(())
}

/// Runs an `llm` subcommand.
pub fn llm(cli: &Cli, client: &Client, what: &LlmCmd) -> Result<(), Failure> {
    let (method, params) = match what {
        LlmCmd::Providers => ("llm.providers.list", json!({})),
        LlmCmd::Trust { url } => ("llm.endpoints.trust", json!({ "url": url })),
        LlmCmd::Endpoints => ("llm.endpoints.list", json!({})),
        LlmCmd::Test { text, preset } => (
            "polish.test",
            json!({"input": text, "preset": preset, "rules": [], "mode": "enhanced"}),
        ),
        LlmCmd::Download { model, wait } => {
            let params = json!({ "model": model });
            let result = client.call("llm.models.download", params.clone())?;
            if !*wait {
                output::result(cli, "llm.models.download", &result);
                return Ok(());
            }
            return crate::speech::follow_download(cli, client, "llm.models.status", params);
        }
        LlmCmd::Cancel { model } => ("llm.models.cancel", json!({ "model": model })),
        LlmCmd::Delete { model, force } => (
            "llm.models.delete",
            json!({ "model": model, "force": force }),
        ),
        LlmCmd::Status => ("llm.models.status", json!({})),
        LlmCmd::Engine => ("llm.engine.status", json!({})),
        LlmCmd::Experiment { what } => return crate::experiment::run(cli, client, what),
    };
    let result = client.call(method, params)?;
    output::result(cli, method, &result);
    Ok(())
}
