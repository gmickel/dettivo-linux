use super::*;
use crate::cleanup::RuntimeConfig;
use crate::policy::Backend;
use crate::polish::{PostProcessor, Preset};
use std::path::Path;
use std::sync::Mutex;

fn policy(preset: Preset, transforms: &[Transform]) -> EffectivePolicy {
    EffectivePolicy {
        preset,
        style: Style::AsDictated,
        transforms: transforms.iter().copied().collect(),
        custom_rules: String::new(),
        backend: Backend::Disabled,
        post_processors: vec![PostProcessor::NormalizeSpokenLists],
        target_app_id: None,
        browser_host: None,
        app_class: None,
    }
}

fn fixtures() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cleanup")
}

/// An engine that answers one fixture case's rows, or fails.
struct Fixture {
    rows: Option<Vec<f32>>,
    asked: Mutex<Vec<(Vec<String>, Hints)>>,
}

impl Fixture {
    fn case(id: &str) -> (Self, String, String) {
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(fixtures().join("cases.json")).unwrap())
                .unwrap();
        let case = doc["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap()
            .clone();
        let all: Vec<f32> = std::fs::read(fixtures().join("rows.f32"))
            .unwrap()
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        let at = case["rows_offset"].as_u64().unwrap() as usize;
        let n = case["atoms"].as_array().unwrap().len();
        let engine = Self {
            rows: Some(all[at..at + n * crate::cleanup::ROW].to_vec()),
            asked: Mutex::new(Vec::new()),
        };
        (
            engine,
            case["input"].as_str().unwrap().into(),
            case["output"].as_str().unwrap().into(),
        )
    }
}

impl CleanupEngine for Fixture {
    fn model(&self) -> String {
        "dettivo-cleanup-v1".into()
    }

    fn tag(
        &self,
        pieces: &[String],
        hints: &Hints,
        _: Duration,
    ) -> Result<(Rows, Arc<RuntimeConfig>), String> {
        self.asked
            .lock()
            .unwrap()
            .push((pieces.to_vec(), hints.clone()));
        let rows = self.rows.clone().ok_or("the engine is not installed")?;
        let text = std::fs::read_to_string(fixtures().join("runtime_config.json")).unwrap();
        Ok((
            Rows::new(rows).unwrap(),
            Arc::new(RuntimeConfig::parse(&text)?),
        ))
    }
}

fn run(engine: Fixture, input: &str, policy: &EffectivePolicy) -> (Polished, Arc<Fixture>) {
    let fixture = Arc::new(engine);
    let engine: Arc<dyn CleanupEngine> = fixture.clone();
    let cleanup = Cleanup {
        engine: &engine,
        asr: "parakeet",
        language: "en-US",
    };
    (polish(input, policy, Some(&cleanup)), fixture)
}

fn asked(fixture: &Fixture) -> Vec<(Vec<String>, Hints)> {
    fixture.asked.lock().unwrap().clone()
}

#[test]
fn the_tagger_cleans_the_text_and_names_its_model() {
    let all = policy(Preset::Generic, &Transform::ALL);
    let (engine, input, output) = Fixture::case("fill_en_uh_commas");
    let (out, engine) = run(engine, &input, &all);
    assert_eq!(out.text, output);
    assert_eq!(out.text, "I think we should ship tomorrow.");
    assert_eq!(out.model, "cleanup:dettivo-cleanup-v1");
    let asked = asked(&engine);
    assert_eq!(
        asked[0].0,
        ["I,", "uh,", "think", "we", "should", "ship", "tomorrow."]
    );
    assert_eq!(
        asked[0].1,
        Hints {
            asr: "parakeet".into(),
            lang: "en".into(),
            style: "prose".into()
        }
    );
}

#[test]
fn any_failure_runs_the_rules_and_says_so() {
    let all = policy(Preset::Generic, &Transform::ALL);
    let input = "um so we ship it";
    let rules = crate::enhanced::deterministic(input, &all);
    let failing = Fixture {
        rows: None,
        asked: Mutex::new(Vec::new()),
    };
    let (out, _) = run(failing, input, &all);
    assert_eq!(
        out,
        Polished {
            text: rules.clone(),
            model: "deterministic".into()
        }
    );
    // Rows for another text: the word counts differ, so the rules run.
    let (wrong, _, _) = Fixture::case("fill_en_uh_commas");
    let (out, _) = run(wrong, input, &all);
    assert_eq!(
        out,
        Polished {
            text: rules,
            model: "deterministic".into()
        }
    );
    assert_eq!(polish(input, &all, None).model, "deterministic");
}

#[test]
fn the_code_preset_deletes_but_never_punctuates_or_recases() {
    let code = policy(
        Preset::Code,
        &[Transform::FixGrammar, Transform::RemoveFillers],
    );
    let (engine, input, _) = Fixture::case("pc_en_lower_noperiod");
    let (out, _) = run(engine, &input, &code);
    assert_eq!(out.text, "we need to ship the update tomorrow");
    let none = policy(Preset::Code, &[]);
    let (engine, input, _) = Fixture::case("pc_en_lower_noperiod");
    let (out, engine) = run(engine, &input, &none);
    assert_eq!(out.model, "deterministic");
    assert!(asked(&engine).is_empty(), "no head applies");
}

#[test]
fn batches_end_at_a_sentence_and_languages_map_to_the_tagger_s() {
    let text = (0..450)
        .map(|i| if i == 150 { "end." } else { "word" })
        .collect::<Vec<_>>()
        .join(" ");
    let atoms = atomize(&text);
    assert_eq!(batches(&atoms), vec![0..151, 151..351, 351..450]);
    assert_eq!(batches(&atoms[..10]), vec![0..10]);
    assert_eq!(language("de-CH"), "de");
    assert_eq!(language("pt_BR"), "pt");
    assert_eq!(language("ja"), "auto");
    assert_eq!(language("auto"), "auto");
}

/// An engine that records the time it was given and never answers.
#[derive(Default)]
struct Budget(Mutex<Vec<Duration>>);

impl CleanupEngine for Budget {
    fn model(&self) -> String {
        "dettivo-cleanup-v1".into()
    }

    fn tag(
        &self,
        _: &[String],
        _: &Hints,
        timeout: Duration,
    ) -> Result<(Rows, Arc<RuntimeConfig>), String> {
        self.0.lock().unwrap().push(timeout);
        Err("no answer".into())
    }
}

#[test]
fn the_tagger_never_gets_more_than_its_caller_s_budget() {
    let all = policy(Preset::Generic, &Transform::ALL);
    let budget = Arc::new(Budget::default());
    let engine: Arc<dyn CleanupEngine> = budget.clone();
    let cleanup = Cleanup {
        engine: &engine,
        asr: "parakeet",
        language: "en",
    };
    let text = "um we ship it tomorrow";
    let ms = Duration::from_millis(250);
    assert_eq!(
        polish_within(text, &all, Some(&cleanup), ms).model,
        "deterministic"
    );
    polish_within(text, &all, Some(&cleanup), Duration::from_secs(10));
    polish(text, &all, Some(&cleanup));
    let given = budget.0.lock().unwrap().clone();
    assert_eq!(given.len(), 3);
    assert!(given[0] <= ms, "{given:?}");
    assert!(given[1] <= TIMEOUT && given[2] <= TIMEOUT, "{given:?}");
}
