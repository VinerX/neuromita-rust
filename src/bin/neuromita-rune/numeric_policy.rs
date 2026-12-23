//! Exact numeric validation using Rune's native fixed-decimal codec.
use rune_kit::FixedDecimalCodec;

/// Parses a non-negative decimal in integer storage units. Extra fractional zeros are
/// permitted only where the existing form accepts them; no rounding or clamping occurs.
/// The UI grammar is ordinary decimal notation, not scientific notation.
pub(super) fn parse_decimal(text: &str, scale: u8, comma: bool, extra_zeros: bool) -> Option<u32> {
    let codec = FixedDecimalCodec::new(scale);
    let text = text.trim();
    let raw =
        if let Some((whole, fractional)) = text.split_once(|c| c == '.' || (comma && c == ',')) {
            let digits = whole.strip_prefix(['+', '-']).unwrap_or(whole);
            if !digits.bytes().all(|b| b.is_ascii_digit())
                || !fractional.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let frac = if extra_zeros {
                fractional.trim_end_matches('0')
            } else {
                fractional
            };
            if frac.len() > usize::from(scale) {
                return None;
            }
            if frac.is_empty() {
                if matches!(whole, "" | "+" | "-") {
                    if fractional.is_empty() {
                        return None;
                    }
                    codec.parse_scaled("0")?
                } else {
                    codec.parse_scaled(whole)?
                }
            } else {
                codec.parse_scaled(&format!("{whole}.{frac}"))?
            }
        } else {
            codec.parse_scaled(text)?
        };
    u32::try_from(raw).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_native_codec_never_rounds_nonintegral_storage_units() {
        for (text, expected) in [
            ("0.345", 345),
            ("0,345000", 345),
            (".345", 345),
            ("1.", 1000),
            ("+.000", 0),
            ("4294967.295", u32::MAX),
        ] {
            assert_eq!(parse_decimal(text, 3, true, true), Some(expected), "{text}");
        }
        for text in [
            "0.345000001",
            "0.344999999",
            "-0.000000001",
            "0.999999999",
            "4294967.296",
            "1e0",
            "NaN",
            "Inf",
            ".",
            "1.,0",
            "1,2.0",
            "1 .0",
            "1. 0",
            "",
            "++1",
        ] {
            assert_eq!(parse_decimal(text, 3, true, true), None, "{text}");
        }
        assert_eq!(parse_decimal("512.000", 0, true, true), Some(512));
        assert_eq!(parse_decimal("512.000001", 0, true, true), None);
        assert_eq!(parse_decimal("0.5000", 3, false, false), None);
        assert_eq!(parse_decimal("0,5", 3, false, false), None);
    }
}
