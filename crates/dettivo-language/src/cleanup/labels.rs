//! The tagger's label sets and its `runtime_config.json`: the four heads'
//! label names in the order the model emits them, the structural masks of
//! the action CRF (which tag may start, follow or end a sequence), and the
//! CRF and pair-punctuation weights the decoder reads beside the model.

use serde::Deserialize;

/// The action head's tags: what happens to each atom.
pub const ACTION: [&str; 15] = [
    "KEEP",
    "B_OPENER",
    "I_OPENER",
    "S_FILLER",
    "B_FILLER",
    "I_FILLER",
    "E_FILLER",
    "S_RESTART",
    "B_RESTART",
    "I_RESTART",
    "E_RESTART",
    "B_REPARANDUM",
    "I_REPARANDUM",
    "B_CUE",
    "I_CUE",
];
/// The pair-punctuation head's classes: the mark after a surviving atom.
pub const PUNCT: [&str; 9] = [
    "KEEP_RAW",
    "STRIP_PUNCT",
    "SET_COMMA",
    "SET_PERIOD",
    "SET_QUESTION",
    "SET_EXCLAMATION",
    "SET_COLON",
    "SET_NEWLINE",
    "SET_BULLET",
];
/// The case head's classes.
pub const CASE: [&str; 4] = ["KEEP_RAW", "CAP_FIRST", "LOWER_FIRST", "ALL_CAPS"];
/// The written-form head's BIO tags.
pub const ITN: [&str; 11] = [
    "O", "B_NUMBER", "I_NUMBER", "B_EMAIL", "I_EMAIL", "B_URL", "I_URL", "B_CODE", "I_CODE",
    "B_UNIT", "I_UNIT",
];

/// Width of the pair head's left and right projections.
pub const PROJ: usize = 64;
/// The four seam features after the two projections.
pub const SEAM: usize = 4;
/// Values per atom the engine returns: action, left, right, case, written form.
pub const ROW: usize = ACTION.len() + PROJ + PROJ + CASE.len() + ITN.len();

/// Index of a tag in its label set.
pub(crate) const fn id(labels: &[&str], name: &str) -> usize {
    let mut i = 0;
    while i < labels.len() {
        if eq(labels[i], name) {
            return i;
        }
        i += 1;
    }
    panic!("unknown label");
}

const fn eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// The structural masks of the action CRF: `trans[prev][next]`, the tags a
/// sequence may start with and the tags it may end on. A reparandum must
/// reach its cue, so an orphan deletion never decodes.
pub(crate) struct Masks {
    pub trans: [[bool; 15]; 15],
    pub start: [bool; 15],
    pub end: [bool; 15],
}

pub(crate) fn masks() -> Masks {
    let a = |n| id(&ACTION, n);
    let mut m = Masks {
        trans: [[false; 15]; 15],
        start: [false; 15],
        end: [false; 15],
    };
    let new_starts = [
        "KEEP",
        "S_FILLER",
        "B_FILLER",
        "S_RESTART",
        "B_RESTART",
        "B_REPARANDUM",
    ]
    .map(a);
    m.start[a("B_OPENER")] = true;
    for t in new_starts {
        m.start[t] = true;
    }
    for t in [
        "KEEP",
        "B_OPENER",
        "I_OPENER",
        "S_FILLER",
        "E_FILLER",
        "S_RESTART",
        "E_RESTART",
        "B_CUE",
        "I_CUE",
    ] {
        m.end[a(t)] = true;
    }
    for prev in [
        "KEEP",
        "S_FILLER",
        "E_FILLER",
        "S_RESTART",
        "E_RESTART",
        "B_CUE",
        "I_CUE",
    ] {
        for next in new_starts {
            m.trans[a(prev)][next] = true;
        }
    }
    m.trans[a("KEEP")][a("B_OPENER")] = true;
    for prev in ["B_OPENER", "I_OPENER"] {
        m.trans[a(prev)][a("I_OPENER")] = true;
        for next in new_starts {
            m.trans[a(prev)][next] = true;
        }
    }
    for (b, i, e) in [
        ("B_FILLER", "I_FILLER", "E_FILLER"),
        ("B_RESTART", "I_RESTART", "E_RESTART"),
    ] {
        for prev in [b, i] {
            m.trans[a(prev)][a(i)] = true;
            m.trans[a(prev)][a(e)] = true;
        }
    }
    for prev in ["B_REPARANDUM", "I_REPARANDUM"] {
        m.trans[a(prev)][a("I_REPARANDUM")] = true;
        m.trans[a(prev)][a("B_CUE")] = true;
    }
    m.trans[a("B_CUE")][a("I_CUE")] = true;
    m.trans[a("I_CUE")][a("I_CUE")] = true;
    m
}

/// `runtime_config.json`: the label sets the model was trained with and
/// the weights of the CRF and the pair-punctuation head, which run here
/// rather than in the model because they depend on what survives.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RuntimeConfig {
    /// 1.
    pub schema_version: u32,
    /// The action labels, in emission order.
    pub action_labels: Vec<String>,
    /// The punctuation classes.
    pub punct_labels: Vec<String>,
    /// The case classes.
    pub case_labels: Vec<String>,
    /// The written-form tags.
    pub itn_labels: Vec<String>,
    /// `[prev][next]` transition scores.
    pub crf_transitions: Vec<Vec<f32>>,
    /// Start scores per tag.
    pub crf_start: Vec<f32>,
    /// End scores per tag.
    pub crf_end: Vec<f32>,
    /// The pair head's weight, `[class][left ++ right ++ seam]`.
    pub punct_pair_weight: Vec<Vec<f32>>,
    /// The pair head's bias per class.
    pub punct_pair_bias: Vec<f32>,
}

impl RuntimeConfig {
    /// Parses and checks the file: schema 1, the label sets this decoder
    /// knows in the same order, and weights of the shapes it reads.
    pub fn parse(text: &str) -> Result<Self, String> {
        let cfg: Self =
            serde_json::from_str(text).map_err(|e| format!("runtime_config.json: {e}"))?;
        if cfg.schema_version != 1 {
            return Err(format!(
                "runtime_config.json: schema_version {} (this build reads 1)",
                cfg.schema_version
            ));
        }
        for (name, have, want) in [
            ("action_labels", &cfg.action_labels, &ACTION[..]),
            ("punct_labels", &cfg.punct_labels, &PUNCT[..]),
            ("case_labels", &cfg.case_labels, &CASE[..]),
            ("itn_labels", &cfg.itn_labels, &ITN[..]),
        ] {
            if have.iter().map(String::as_str).ne(want.iter().copied()) {
                return Err(format!(
                    "runtime_config.json: {name} differ from this build's"
                ));
            }
        }
        let k = ACTION.len();
        let pair = 2 * PROJ + SEAM;
        let shaped = cfg.crf_transitions.len() == k
            && cfg.crf_transitions.iter().all(|r| r.len() == k)
            && cfg.crf_start.len() == k
            && cfg.crf_end.len() == k
            && cfg.punct_pair_weight.len() == PUNCT.len()
            && cfg.punct_pair_weight.iter().all(|r| r.len() == pair)
            && cfg.punct_pair_bias.len() == PUNCT.len();
        if !shaped {
            return Err("runtime_config.json: a weight has the wrong shape".into());
        }
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reparandum_must_reach_its_cue_and_no_span_ends_open() {
        let m = masks();
        let a = |n| id(&ACTION, n);
        assert!(m.trans[a("B_REPARANDUM")][a("B_CUE")]);
        assert!(!m.trans[a("B_REPARANDUM")][a("KEEP")]);
        assert!(!m.end[a("B_REPARANDUM")]);
        assert!(!m.end[a("B_FILLER")]);
        assert!(m.start[a("B_OPENER")]);
        assert!(!m.trans[a("S_FILLER")][a("B_OPENER")]);
        assert!(m.trans[a("KEEP")][a("B_OPENER")]);
        assert_eq!(ROW, 158);
    }

    #[test]
    fn a_config_of_another_schema_or_shape_is_refused() {
        let good = serde_json::json!({
            "schema_version": 1,
            "action_labels": ACTION, "punct_labels": PUNCT, "case_labels": CASE, "itn_labels": ITN,
            "crf_transitions": vec![vec![0.0; 15]; 15], "crf_start": vec![0.0; 15],
            "crf_end": vec![0.0; 15], "punct_pair_weight": vec![vec![0.0; 132]; 9],
            "punct_pair_bias": vec![0.0; 9],
        });
        assert!(RuntimeConfig::parse(&good.to_string()).is_ok());
        let mut v2 = good.clone();
        v2["schema_version"] = 2.into();
        assert!(
            RuntimeConfig::parse(&v2.to_string())
                .unwrap_err()
                .contains("schema_version 2")
        );
        let mut short = good.clone();
        short["crf_start"] = serde_json::json!([0.0]);
        assert!(
            RuntimeConfig::parse(&short.to_string())
                .unwrap_err()
                .contains("shape")
        );
        let mut renamed = good;
        renamed["case_labels"] =
            serde_json::json!(["KEEP_RAW", "CAP_FIRST", "LOWER_FIRST", "UPPER"]);
        assert!(
            RuntimeConfig::parse(&renamed.to_string())
                .unwrap_err()
                .contains("case_labels")
        );
    }
}
