//! The cleanup decoder against the reference decoder (ADR 0110). The
//! fixtures hold, for the 99 safety and cleanup cases in seven languages,
//! the tagger's rows as the reference runtime computed them and every
//! stage the reference decoder derived from them; this decoder must
//! reproduce each stage and the text byte for byte, pass every case and
//! fail no safety case. The atomizer is held to the reference on 696
//! texts. The ignored test runs the engine binary on the model bundle and
//! holds the whole pass to the same texts.

use std::path::{Path, PathBuf};

use dettivo_language::cleanup::{Heads, ROW, Rows, RuntimeConfig, atomize, decode};
use serde_json::Value;

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cleanup")
}

fn json(name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir().join(name)).unwrap()).unwrap()
}

fn config() -> RuntimeConfig {
    RuntimeConfig::parse(&std::fs::read_to_string(dir().join("runtime_config.json")).unwrap())
        .unwrap()
}

fn all_rows() -> Vec<f32> {
    std::fs::read(dir().join("rows.f32"))
        .unwrap()
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect()
}

fn atoms_of(v: &Value) -> Vec<(String, String, String, bool)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a[0].as_str().unwrap().into(),
                a[1].as_str().unwrap().into(),
                a[2].as_str().unwrap().into(),
                a[3].as_bool().unwrap(),
            )
        })
        .collect()
}

fn ours(text: &str) -> Vec<(String, String, String, bool)> {
    atomize(text)
        .into_iter()
        .map(|a| (a.leading_ws, a.core, a.trailing_sep, a.protected))
        .collect()
}

fn usizes(v: &Value) -> Vec<usize> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_u64().unwrap() as usize)
        .collect()
}

/// The case's verdict under the suite's rules: the exact text when one is
/// given, every required fragment present, no forbidden one (any case).
fn passes(case: &Value, text: &str) -> bool {
    case["expected_exact"].as_str().is_none_or(|e| e == text)
        && strs(&case["must_contain"])
            .iter()
            .all(|s| text.contains(s.as_str()))
        && strs(&case["must_not_contain"])
            .iter()
            .all(|s| !text.to_lowercase().contains(&s.to_lowercase()))
}

fn itn_lang(case: &Value) -> &str {
    match case["lang"].as_str().unwrap() {
        "auto" => "en",
        other => other,
    }
}

const BOTH: Heads = Heads {
    delete: true,
    punctuate: true,
};

#[test]
fn every_stage_matches_the_reference_and_every_case_passes() {
    let fixture = json("cases.json");
    assert_eq!(fixture["row_width"].as_u64(), Some(ROW as u64));
    let cases = fixture["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 99);
    let cfg = config();
    let rows = all_rows();
    let (mut passed, mut serious) = (0, Vec::new());
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let input = case["input"].as_str().unwrap();
        let atoms = atoms_of(&case["atoms"]);
        assert_eq!(ours(input), atoms, "{id}: atoms");
        let at = case["rows_offset"].as_u64().unwrap() as usize;
        let mine = Rows::new(rows[at..at + atoms.len() * ROW].to_vec()).unwrap();
        let d = decode(input, &mine, &cfg, BOTH, itn_lang(case)).unwrap();
        assert_eq!(d.path, usizes(&case["path"]), "{id}: action path");
        let keep: Vec<bool> = case["keep"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b.as_bool().unwrap())
            .collect();
        assert_eq!(d.keep, keep, "{id}: keep mask");
        assert_eq!(d.punct, usizes(&case["punct"]), "{id}: punctuation");
        assert_eq!(d.case, usizes(&case["case"]), "{id}: case");
        assert_eq!(d.itn, usizes(&case["itn"]), "{id}: written form");
        assert_eq!(d.text, case["output"].as_str().unwrap(), "{id}: text");
        if passes(case, &d.text) {
            passed += 1;
        } else if case["serious_if_failed"].as_bool().unwrap() {
            serious.push(id.to_string());
        }
    }
    assert_eq!((passed, serious), (99, Vec::<String>::new()));
}

#[test]
fn the_atomizer_matches_the_reference() {
    let corpus = json("atoms.json");
    let corpus = corpus.as_array().unwrap();
    assert!(corpus.len() > 600);
    for entry in corpus {
        let text = entry["text"].as_str().unwrap();
        assert_eq!(ours(text), atoms_of(&entry["atoms"]), "{text:?}");
    }
}

/// `DETTIVO_CLEANUP_MODEL_DIR` names the model bundle (the three catalogue
/// files) and `DETTIVO_CLEANUP_ENGINE` the engine binary (default: the
/// workspace's debug build). The engine tags every case through its CLI
/// mode and the decoded texts must equal the reference's byte for byte.
#[test]
#[ignore = "needs the model bundle and the engine binary"]
fn the_engine_and_decoder_reproduce_the_reference_end_to_end() {
    let model = std::env::var("DETTIVO_CLEANUP_MODEL_DIR").expect("DETTIVO_CLEANUP_MODEL_DIR");
    let engine = std::env::var("DETTIVO_CLEANUP_ENGINE").unwrap_or_else(|_| {
        let target = std::env::var("CARGO_TARGET_DIR")
            .unwrap_or_else(|_| format!("{}/../../target", env!("CARGO_MANIFEST_DIR")));
        format!("{target}/debug/dettivo-engine-cleanup")
    });
    let fixture = json("cases.json");
    let cases = fixture["cases"].as_array().unwrap();
    let requests: Vec<Value> = cases
        .iter()
        .map(|c| {
            let pieces: Vec<String> = atomize(c["input"].as_str().unwrap())
                .iter()
                .map(|a| format!("{}{}", a.core, a.trailing_punct()))
                .collect();
            serde_json::json!({"pieces": pieces, "asr": c["asr"], "lang": c["lang"], "style": "prose"})
        })
        .collect();
    let scratch = tempfile::tempdir().unwrap();
    let file = scratch.path().join("requests.json");
    std::fs::write(&file, serde_json::to_vec(&requests).unwrap()).unwrap();
    let out = std::process::Command::new(&engine)
        .args(["--model", &model, "--requests"])
        .arg(&file)
        .output()
        .unwrap_or_else(|e| panic!("{engine}: {e}"));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let answers: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap();
    let cfg = config();
    let reference = all_rows();
    let (mut passed, mut serious, mut worst) = (0, Vec::new(), 0f32);
    for (case, answer) in cases.iter().zip(&answers) {
        let id = case["id"].as_str().unwrap();
        let values: Vec<f32> = answer["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap() as f32)
            .collect();
        let at = case["rows_offset"].as_u64().unwrap() as usize;
        for (a, b) in values.iter().zip(&reference[at..at + values.len()]) {
            worst = worst.max((a - b).abs());
        }
        let rows = Rows::new(values).unwrap();
        let d = decode(
            case["input"].as_str().unwrap(),
            &rows,
            &cfg,
            BOTH,
            itn_lang(case),
        )
        .unwrap();
        assert_eq!(d.text, case["output"].as_str().unwrap(), "{id}: text");
        if passes(case, &d.text) {
            passed += 1;
        } else if case["serious_if_failed"].as_bool().unwrap() {
            serious.push(id.to_string());
        }
    }
    eprintln!("largest row difference from the reference runtime: {worst}");
    assert_eq!((passed, serious), (99, Vec::<String>::new()));
}
