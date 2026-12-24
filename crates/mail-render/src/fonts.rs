//! What a message says about fonts. It cannot bring any along, so each one is followed by similar ones
//! that other systems have, also for Chinese text.

/// The usual size of text, in pixels.
pub const DEFAULT_SIZE: u32 = 14;
const SIZES: std::ops::RangeInclusive<u32> = 6..=96;

/// What a font looks like, for whoever does not have it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FontKind {
    #[default]
    SansSerif,
    Serif,
    Monospace,
}

impl FontKind {
    pub fn keyword(self) -> &'static str {
        match self {
            Self::SansSerif => "sans-serif",
            Self::Serif => "serif",
            Self::Monospace => "monospace",
        }
    }

    pub fn from_keyword(word: &str) -> Option<Self> {
        [Self::SansSerif, Self::Serif, Self::Monospace]
            .into_iter()
            .find(|kind| kind.keyword().eq_ignore_ascii_case(word))
    }
}

/// How text looks that says nothing about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BaseFont {
    pub family: String,
    pub kind: FontKind,
    /// In pixels.
    pub size: u32,
}

impl Default for BaseFont {
    fn default() -> Self {
        Self {
            family: "Arial".to_owned(),
            kind: FontKind::SansSerif,
            size: DEFAULT_SIZE,
        }
    }
}

/// Whether the name can be written into a style. Names with anything else are left out everywhere.
pub fn is_font_name(name: &str) -> bool {
    let is_allowed = |c: char| c.is_alphanumeric() || " -_.&+()".contains(c);
    (1..=100).contains(&name.chars().count())
        && name.trim() == name
        && name.chars().any(char::is_alphanumeric)
        && name.chars().all(is_allowed)
}

/// Whether text can have this size, in pixels.
pub fn is_font_size(size: u32) -> bool {
    SIZES.contains(&size)
}

/// The value of `font-family` for a font, with single quotes. Returns the default for a name that is
/// not allowed.
pub fn font_stack(family: &str, kind: FontKind) -> String {
    if !is_font_name(family) {
        let BaseFont { family, kind, .. } = BaseFont::default();
        return font_stack(&family, kind);
    }
    let name = family.to_lowercase();
    let has = |parts: &[&str]| parts.iter().any(|part| name.contains(part));
    let similar: &[&str] = if has(&["fangsong", "仿宋"]) {
        &["FangSong", "STFangsong", "SimSun", "Songti SC"]
    } else if has(&["kaiti", "fzkai", "楷"]) {
        &["KaiTi", "Kaiti SC", "STKaiti", "SimSun", "Songti SC"]
    } else {
        match kind {
            FontKind::SansSerif => &["Arial", "Microsoft YaHei", "PingFang SC"],
            FontKind::Serif => &["Times New Roman", "SimSun", "Songti SC"],
            FontKind::Monospace => &["Consolas", "Menlo", "Microsoft YaHei", "PingFang SC"],
        }
    };
    let mut stack = quoted(family);
    for font in similar.iter().filter(|font| font.to_lowercase() != name) {
        stack.push(',');
        stack.push_str(&quoted(font));
    }
    // The last resort is a Chinese font as well if the system has one.
    let last = if similar.contains(&"SimSun") {
        FontKind::Serif
    } else {
        kind
    };
    stack.push(',');
    stack.push_str(last.keyword());
    stack
}

fn quoted(name: &str) -> String {
    let is_word = name.chars().all(|c| c.is_ascii_alphabetic() || c == '-');
    // Otherwise a font with such a name would be taken for the keyword.
    if is_word && !name.starts_with('-') && FontKind::from_keyword(name).is_none() {
        name.to_owned()
    } else {
        format!("'{name}'")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_font_is_followed_by_similar_ones() {
        let stack = |name: &str, kind| font_stack(name, kind);
        assert_eq!(
            stack("Arial", FontKind::SansSerif),
            "Arial,'Microsoft YaHei','PingFang SC',sans-serif"
        );
        assert_eq!(
            stack("Georgia", FontKind::Serif),
            "Georgia,'Times New Roman',SimSun,'Songti SC',serif"
        );
        // On both sides of Windows and macOS.
        assert!(stack("Songti SC", FontKind::Serif).contains(",SimSun,serif"));
        assert!(stack("SimSun", FontKind::Serif).contains(",'Songti SC',serif"));
        assert_eq!(
            stack("STKaiti", FontKind::SansSerif),
            "STKaiti,KaiTi,'Kaiti SC',SimSun,'Songti SC',serif"
        );
        assert!(stack("Modern No. 20", FontKind::Serif).starts_with("'Modern No. 20',"));
        assert!(stack("微软雅黑", FontKind::SansSerif).starts_with("'微软雅黑',Arial,"));
        assert!(stack("Monospace", FontKind::Monospace).starts_with("'Monospace',"));
    }

    #[test]
    fn a_name_cannot_contain_another_style() {
        for name in [
            "",
            " ",
            " Arial",
            "a;b",
            "a'b",
            "a\"b",
            "a,b",
            "url(x):",
            "a\\27",
            "a\nb",
            "a<b",
            "a{b",
            "--",
            &"a".repeat(101),
        ] {
            assert!(!is_font_name(name), "{name}");
            assert!(font_stack(name, FontKind::Serif).starts_with("Arial,"));
        }
        for name in [
            "Arial",
            "方正舒体",
            "MingLiU_HKSCS",
            "Gill Sans MT",
            "Modern No. 20",
        ] {
            assert!(is_font_name(name), "{name}");
        }
    }
}
