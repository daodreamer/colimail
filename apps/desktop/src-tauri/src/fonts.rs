//! The fonts of this computer, for writing messages. They are looked up each time a window needs them,
//! so a font that was just installed is there as well.

use std::collections::BTreeMap;

use mail_engine::preferences::{FontKind, FontView};
use tracing::warn;
use ttf_parser::{Language, PlatformId, cmap, name, name_id};

use crate::Answer;

/// Fonts of pictures and those that only complete others. Text in them is not readable.
const NOT_FOR_TEXT: [&str; 9] = [
    " icons",
    "mdl2",
    "emoji",
    "symbol",
    "extb",
    "extg",
    "marlett",
    "lastresort",
    "braille",
];

#[tauri::command]
pub async fn query_fonts() -> Answer<Vec<FontView>> {
    let fonts = tauri::async_runtime::spawn_blocking(installed).await;
    Ok(fonts.unwrap_or_else(|error| {
        warn!(%error, "cannot read the fonts of the system");
        Vec::new()
    }))
}

/// Sorted by name.
fn installed() -> Vec<FontView> {
    let mut fonts = BTreeMap::new();
    for font in system::fonts() {
        let key = font.family.to_lowercase();
        // Names with a dot are for the system itself, on macOS.
        let is_for_text =
            !key.starts_with('.') && !NOT_FOR_TEXT.iter().any(|part| key.contains(part));
        if !is_for_text || fonts.contains_key(&key) {
            continue;
        }
        let Some(traits) = Traits::of(&font) else {
            continue;
        };
        let chinese_name = font
            .names
            .iter()
            .find(|(language, _)| *language == Language::Chinese_PeoplesRepublicOfChina)
            .map(|(_, name)| name.clone())
            .filter(|name| *name != font.family);
        let kind = traits.kind(font.is_monospaced, &key);
        let view = FontView::new(font.family, chinese_name, kind, traits.is_chinese);
        if let Some(view) = view {
            fonts.insert(key, view);
        }
    }
    fonts.into_values().collect()
}

/// A font as the system has it, with parts of its file (see the OpenType specification).
struct Font {
    /// The name that finds it on the pages.
    family: String,
    names: Vec<(Language, String)>,
    is_monospaced: bool,
    cmap: Vec<u8>,
    os2: Option<Vec<u8>>,
}

/// The names of the family, the better ones first.
fn names(table: &[u8]) -> Vec<(Language, String)> {
    let Some(table) = name::Table::parse(table) else {
        return Vec::new();
    };
    [name_id::TYPOGRAPHIC_FAMILY, name_id::FAMILY]
        .into_iter()
        .flat_map(|id| {
            table
                .names
                .into_iter()
                .filter(move |name| name.name_id == id)
        })
        .filter_map(|name| Some((name.language(), name.to_string()?)))
        .collect()
}

/// The pages use DirectWrite to find fonts. It puts them into families in its own way, so not every
/// name in a file is known there: "Eras Medium ITC" is a part of "Eras ITC".
#[cfg(windows)]
mod system {
    use dwrote::{FontCollection, FontFamily};
    use ttf_parser::Language;

    use super::{Font, names};

    pub fn fonts() -> impl Iterator<Item = Font> {
        // With the fonts that were installed since the start of the application.
        let system = FontCollection::get_system(true);
        let count = system.get_font_family_count();
        (0..count).filter_map(move |index| font(&system, &system.font_family(index).ok()?))
    }

    fn font(system: &FontCollection, family: &FontFamily) -> Option<Font> {
        let first = family.font(0).ok()?;
        let face = first.create_font_face();
        let table = |tag: &[u8; 4]| face.font_table(u32::from_le_bytes(*tag)).ok().flatten();
        let names = table(b"name")
            .map(|table| names(&table))
            .unwrap_or_default();
        // This one is in the language of the system.
        let own_name = family.family_name().ok()?;
        let is_same = |name: &str| {
            let found = system.font_family_by_name(name).ok().flatten();
            found.and_then(|found| found.family_name().ok()).as_ref() == Some(&own_name)
        };
        let english = names
            .iter()
            .find(|(language, name)| *language == Language::English_UnitedStates && is_same(name));
        Some(Font {
            family: english.map_or_else(|| own_name.clone(), |(_, name)| name.clone()),
            is_monospaced: first.is_monospace().unwrap_or_default(),
            cmap: table(b"cmap")?,
            os2: table(b"OS/2"),
            names,
        })
    }
}

#[cfg(not(windows))]
mod system {
    use fontdb::Database;
    use ttf_parser::{RawFace, Tag};

    use super::{Font, names};

    pub fn fonts() -> impl Iterator<Item = Font> {
        let mut database = Database::new();
        database.load_system_fonts();
        let faces: Vec<_> = database.faces().cloned().collect();
        faces.into_iter().filter_map(move |info| {
            let read = |data: &[u8], index| {
                let face = RawFace::parse(data, index).ok()?;
                let table = |tag| face.table(Tag::from_bytes(tag)).map(<[u8]>::to_vec);
                Some(Font {
                    // The first one is in English.
                    family: info.families.first()?.0.clone(),
                    is_monospaced: info.monospaced,
                    cmap: table(b"cmap")?,
                    os2: table(b"OS/2"),
                    names: names(&table(b"name")?),
                })
            };
            database.with_face_data(info.id, read).flatten()
        })
    }
}

struct Traits {
    is_chinese: bool,
    /// How the font describes its own look (`panose`).
    look: [u8; 10],
}

impl Traits {
    /// Returns `None` for a font that has no letters.
    fn of(font: &Font) -> Option<Self> {
        let tables = cmap::Table::parse(&font.cmap)?.subtables;
        // Fonts of symbols have their pictures in the places of letters, but say that these are none.
        let mut all = tables.into_iter();
        if all.any(|table| table.platform_id == PlatformId::Windows && table.encoding_id == 0) {
            return None;
        }
        let has = |c| {
            tables
                .into_iter()
                .any(|table| table.is_unicode() && table.glyph_index(u32::from(c)).is_some())
        };
        // This character is only used in simplified Chinese.
        let is_chinese = has('这');
        if !(is_chinese || (has('a') && has('Z'))) {
            return None;
        }
        let look = font
            .os2
            .as_deref()
            .and_then(|table| table.get(32..42)?.try_into().ok())
            .unwrap_or_default();
        Some(Self { is_chinese, look })
    }

    fn kind(&self, is_monospaced: bool, name: &str) -> FontKind {
        if self.is_chinese {
            // All of them have the same width for every character, which does not say anything.
            let is_serif = [
                "simsun", "song", "ming", "serif", "kai", "fang", "xinwei", "libian", "liti",
                "lisu", "shuti",
            ]
            .iter()
            .any(|part| name.contains(part));
            return if is_serif {
                FontKind::Serif
            } else {
                FontKind::SansSerif
            };
        }
        // The numbers of the specification: text in Latin letters, and its serifs.
        let [family, serifs, ..] = self.look;
        match (is_monospaced, family, serifs) {
            (true, ..) => FontKind::Monospace,
            (_, 2, 2..=10) => FontKind::Serif,
            _ => FontKind::SansSerif,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every system that this runs on has some, but not the same.
    #[test]
    fn the_fonts_of_the_system_are_found() {
        let start = std::time::Instant::now();
        let fonts = installed();
        println!("{} fonts in {:?}", fonts.len(), start.elapsed());
        for font in &fonts {
            assert!(!font.family.starts_with('.') && font.stack.contains(','));
        }
        // The crate for Windows is not there on other systems, so `cfg!` would not do.
        #[cfg(windows)]
        {
            let find = |name: &str| fonts.iter().find(|font| font.family == name);
            let arial = find("Arial").unwrap();
            assert_eq!((arial.kind, arial.is_chinese), (FontKind::SansSerif, false));
            assert_eq!(find("Times New Roman").unwrap().kind, FontKind::Serif);
            assert_eq!(find("Consolas").unwrap().kind, FontKind::Monospace);
            let system = dwrote::FontCollection::system();
            for font in &fonts {
                let found = system.font_family_by_name(&font.family).ok().flatten();
                assert!(found.is_some(), "pages cannot find {}", font.family);
            }
            for symbols in [
                "Wingdings",
                "Webdings",
                "Symbol",
                "Marlett",
                "Segoe UI Emoji",
            ] {
                assert!(find(symbols).is_none(), "{symbols}");
            }
        }
    }
}
