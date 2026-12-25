use std::sync::OnceLock;

use arabic_reshaper::ArabicReshaper;
use unicode_bidi::BidiInfo;

static RESHAPER: OnceLock<ArabicReshaper<'static>> = OnceLock::new();
static RESHAPER_1TO1: OnceLock<ArabicReshaper<'static>> = OnceLock::new();

fn get_reshaper() -> &'static ArabicReshaper<'static> {
    RESHAPER.get_or_init(ArabicReshaper::new)
}

fn get_1to1_reshaper() -> &'static ArabicReshaper<'static> {
    RESHAPER_1TO1.get_or_init(|| {
        let mut r = ArabicReshaper::new();
        r.configuration.insert("support_ligatures", false);
        r.configuration.insert("delete_harakat", false);
        r.configuration.insert("delete_tatweel", false);
        r.configuration.insert("support_zwj", false);
        r
    })
}

/// Shapes Persian/Arabic text into connected contextual glyphs with strict 1:1
/// character count first, then applies Unicode Bidi visual reordering so `TextEdit`
/// renders connected RTL text in-place while preserving exact cursor/backspace alignment.
pub fn format_editor_text(text: &str) -> String {
    if !contains_arabic_or_persian(text) {
        return text.to_string();
    }
    let shaped = get_1to1_reshaper().reshape(text);
    if shaped.chars().count() != text.chars().count() {
        return text.to_string();
    }

    let mut out = String::with_capacity(shaped.len());
    for (idx, line) in shaped.split('\n').enumerate() {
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

    if out.chars().count() == text.chars().count() {
        out
    } else {
        shaped
    }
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

    #[test]
    fn format_editor_text_shapes_first_then_reorders_1to1() {
        let input = "سلام چخبر";
        let out = format_editor_text(input);
        assert_eq!(out.chars().count(), input.chars().count());
        let chars: Vec<char> = out.chars().collect();
        // Last logical letter ('ر' final/isolated) must appear first visually (leftmost),
        // and first logical letter ('س' initial \u{FEB3}) must appear last visually (rightmost).
        assert_eq!(chars.last().copied(), Some('\u{FEB3}'));
        assert!(out
            .chars()
            .any(|c| ('\u{FB50}'..='\u{FEFF}').contains(&c)));

        let with_lam_alef = "سلام دنیا! لا";
        let out2 = format_editor_text(with_lam_alef);
        assert_eq!(out2.chars().count(), with_lam_alef.chars().count());

        let with_zwnj = "می‌خوام test";
        let out3 = format_editor_text(with_zwnj);
        assert_eq!(out3.chars().count(), with_zwnj.chars().count());
        assert!(out3.contains("test"));
    }
}
