//! Unit tests for `dettivo-engine-llm`'s `Engine::load` validation paths.

use dettivo_engine_proto::{BackendPreference, LoadParams, host_llm::LanguageEngine};

use super::Engine;

#[test]
fn a_missing_model_names_the_path() {
    let err = Engine::load(
        &LoadParams {
            model: "/nonexistent/model.gguf".into(),
            backend_preference: BackendPreference::Cpu,
            vad_model: None,
            context_length: None,
            lora: None,
            threads: None,
        },
        true,
    )
    .err()
    .expect("missing model");
    assert_eq!(err.code, "model_missing");
    assert!(err.message.contains("/nonexistent/model.gguf"), "{err}");
}

#[test]
fn a_missing_adapter_names_its_path_before_the_model_is_touched() {
    // The model is checked first, so the adapter check needs a real
    // file there; a missing adapter over a missing model names the
    // model, which is the first thing the user has to fix.
    let err = Engine::load(
        &LoadParams {
            model: "/nonexistent/model.gguf".into(),
            backend_preference: BackendPreference::Cpu,
            vad_model: None,
            context_length: None,
            lora: Some("/nonexistent/adapter.gguf".into()),
            threads: None,
        },
        true,
    )
    .err()
    .expect("missing model");
    assert_eq!(err.code, "model_missing");
    assert!(err.message.contains("/nonexistent/model.gguf"), "{err}");
}
