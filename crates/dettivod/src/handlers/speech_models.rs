//! `speech.models.add` and `speech.models.discover` (Linux additions):
//! a local speech model file registered as a custom model, and catalogue
//! models taken in from the Hugging Face cache.

use dettivo_proto::error::JsonRpcError;
use dettivo_proto::methods::speech_models::{
    DiscoverParams, DiscoverResult, DiscoverState, DiscoveredModel, ModelAddParams, ModelAddResult,
};
use dettivo_speech::hf_cache::Placed;
use serde_json::Value;

use super::speech::{model_error, selected};
use super::{json, params};
use crate::daemon::Daemon;

/// `speech.models.add`: verifies the file's header for the provider's
/// engine, links or copies it under `<models>/custom/`, hashes it and
/// answers its row; `[speech] model` can name it from then on.
pub fn add(daemon: &Daemon, params_value: Value) -> Result<Value, JsonRpcError> {
    let p: ModelAddParams = params(params_value)?;
    let added = daemon
        .models()
        .add_custom(
            &p.provider,
            std::path::Path::new(&p.path),
            p.id.as_deref(),
            p.display_name.as_deref(),
        )
        .map_err(model_error)?;
    let (sp, sm) = selected(daemon);
    json(ModelAddResult {
        linked: added.linked,
        model: daemon.models().status_of(&added.entry, (&sp, &sm)),
    })
}

/// `speech.models.discover`: the missing catalogue models the Hugging
/// Face cache holds with the catalogue's checksum; `apply` takes them in.
pub fn discover(daemon: &Daemon, params_value: Value) -> Result<Value, JsonRpcError> {
    let p: DiscoverParams = if params_value.is_null() {
        DiscoverParams::default()
    } else {
        params(params_value)?
    };
    let (hub, found) = daemon
        .models()
        .discover(p.apply, |k| std::env::var(k).ok())
        .map_err(model_error)?;
    json(DiscoverResult {
        hub_dir: hub.map(|h| h.to_string_lossy().into_owned()),
        models: found
            .into_iter()
            .map(|d| DiscoveredModel {
                provider: d.provider,
                model: d.id,
                source: d.source.to_string_lossy().into_owned(),
                state: match d.placed {
                    Placed::Found => DiscoverState::Found,
                    Placed::Linked => DiscoverState::Linked,
                    Placed::Copied => DiscoverState::Copied,
                },
            })
            .collect(),
    })
}
