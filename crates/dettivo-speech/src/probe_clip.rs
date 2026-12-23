//! Bundled 4-second 16 kHz speech clip for the integrated-GPU backend probe:
//! the opening four seconds of John F. Kennedy's 1961 inaugural address
//! (public domain), stored as 8-bit ITU-T G.711 mu-law and expanded to signed
//! 16-bit PCM in memory so probing needs no downloaded fixtures or external
//! decoders.

const ULAW: &[u8] = include_bytes!("../assets/probe-4s.ulaw");

/// Expands one ITU-T G.711 mu-law byte to signed 16-bit linear PCM.
fn decode_ulaw(byte: u8) -> i16 {
    let b = !byte;
    let sign = b & 0x80;
    let exp = ((b >> 4) & 0x07) as i32;
    let mant = (b & 0x0f) as i32;
    let sample = ((mant << 3) + 0x84) << exp;
    let linear = sample - 0x84;
    if sign != 0 {
        -(linear as i16)
    } else {
        linear as i16
    }
}

/// Returns the 4-second 16 kHz mono signed 16-bit PCM probe clip.
pub fn speech_pcm16k() -> Vec<i16> {
    ULAW.iter().copied().map(decode_ulaw).collect()
}

/// Fixed prompt for the LLM integrated-GPU probe (32 raw tokens at
/// temperature 0, measuring steady-state decode speed).
pub const LLM_PROBE_PROMPT: &str = "Rewrite cleanly: um so i think we should uh ship the fix tomorrow morning after checking the tests.\nRewritten:";

/// Token budget for the LLM integrated-GPU probe.
pub const LLM_PROBE_MAX_TOKENS: u32 = 32;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_clip_decodes_four_seconds_of_real_speech() {
        let pcm = speech_pcm16k();
        assert_eq!(pcm.len(), 4 * 16_000);
        let energy: f64 = pcm
            .iter()
            .map(|&s| f64::from(s) * f64::from(s))
            .sum::<f64>()
            / pcm.len() as f64;
        assert!(
            energy.sqrt() > 500.0,
            "expected audible speech, got rms {}",
            energy.sqrt()
        );
    }
}
