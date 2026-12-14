use std::sync::OnceLock;

use arabic_reshaper::ArabicReshaper;
use unicode_bidi::BidiInfo;

static RESHAPER: OnceLock<ArabicReshaper<'static>> = OnceLock::new();

fn get_reshaper() -> &'static ArabicReshaper<'static> {
    RESHAPER.get_or_init(ArabicReshaper::new)
}

pub fn contains_arabic_or_persian(text: &str) -> bool {
    text.chars().any(|c| {
        ('\u{0600}'..='\u{06FF}').contains(&c)
            || ('\u{0750}'..='\u{077F}').contains(&c)
            || ('\u{08A0}'..='\u{08FF}').contains(&c)
            || ('\u{FB50}'..='\u{FDFF}').contains(&c)
            || ('\u{FE70}'..='\u{FEFF}').contains(&c)
    })
}

/// Reshapes Persian/Arabic text into connected contextual glyphs and applies
/// Unicode Bidi visual reordering so RTL and mixed Persian+English strings render cleanly in egui.
pub fn format_display_text(text: &str) -> String {
    if !contains_arabic_or_persian(text) {
        return text.to_string();
    }

    let reshaped = get_reshaper().reshape(text);
    // Strip ZWNJ / ZWJ after contextual shaping so fonts without zero-width glyphs don't draw boxes.
    let cleaned: String = reshaped
        .chars()
        .filter(|&c| c != '\u{200C}' && c != '\u{200D}')
        .collect();

    let mut out = String::with_capacity(cleaned.len());
    for (idx, line) in cleaned.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if line.is_empty() {
            continue;
        }
        let bidi = BidiInfo::new(line, None);
        if let Some(para) = bidi.paragraphs.first() {
            out.push_str(&bidi.reorder_line(para, para.range.clone()));
        } else {
            out.push_str(line);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_text_passes_through_unchanged() {
        assert!(!contains_arabic_or_persian("Hello Ekip 123"));
        assert_eq!(format_display_text("Hello Ekip 123"), "Hello Ekip 123");
    }

    #[test]
    fn persian_text_shapes_and_reorders_without_zwnj_boxes() {
        let input = "سلام بچه‌ها! RNNoise عالیه";
        assert!(contains_arabic_or_persian(input));
        let formatted = format_display_text(input);
        assert!(!formatted.contains('\u{200C}'));
        // Latin word RNNoise stays in logical LTR order inside the RTL sentence
        assert!(formatted.contains("RNNoise"));
        // Output should contain shaped Arabic presentation forms (FB50..FEFF)
        assert!(formatted
            .chars()
            .any(|c| ('\u{FB50}'..='\u{FEFF}').contains(&c)));
    }
}
