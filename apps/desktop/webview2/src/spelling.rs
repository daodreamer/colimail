//! What a word could be that is spelled wrong. The browser knows it, but its menu does not say it, so
//! this asks Windows, as the browser does.

use windows::{
    Win32::{
        Foundation::S_OK,
        Globalization::{ISpellCheckerFactory, SpellCheckerFactory},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IEnumString},
    },
    core::{HSTRING, PWSTR, Result},
};

use crate::{language, take_text};

/// As many as the browser has.
const MOST: usize = 3;
/// Nobody looks for longer ones, and what is selected can be anything.
const LONGEST: usize = 64;

/// Empty if there is nothing better, or no dictionary. Must be called in a thread that uses COM.
pub fn suggestions(word: &str) -> Vec<String> {
    let word = word.trim();
    if word.is_empty() || word.chars().count() > LONGEST || word.contains(char::is_whitespace) {
        return Vec::new();
    }
    ask(word).unwrap_or_default()
}

/// The next texts of a list, which end with the first that is missing.
#[expect(unsafe_code, reason = "calls Windows")]
fn texts(list: IEnumString) -> impl Iterator<Item = String> {
    std::iter::from_fn(move || {
        let mut text = [PWSTR::null()];
        // SAFETY: It gets a valid place for one result, which is ours if there is one.
        let status = unsafe { list.Next(&mut text, None) };
        (status == S_OK).then(|| take_text(text[0]))
    })
}

/// Whether two names like `en-US` and `en-GB` are of the same language.
fn is_same(one: &str, other: &str) -> bool {
    let first = |name: &str| name.split('-').next().map(str::to_ascii_lowercase);
    first(one) == first(other)
}

#[expect(unsafe_code, reason = "calls Windows")]
fn ask(word: &str) -> Result<Vec<String>> {
    let text = HSTRING::from(word);
    // SAFETY: The texts live until the calls return.
    unsafe {
        let factory: ISpellCheckerFactory =
            CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER)?;
        // The browser has the language that we have told it. If Windows only knows that of another
        // country, it is still the same language.
        let own = language();
        let others = texts(factory.SupportedLanguages()?).filter(|it| is_same(it, &own));
        let languages = std::iter::once(own.clone()).chain(others);
        for language in languages {
            let language = HSTRING::from(language);
            if !factory.IsSupported(&language)?.as_bool() {
                continue;
            }
            let checker = factory.CreateSpellChecker(&language)?;
            let mut mistake = None;
            if checker.Check(&text)?.Next(&mut mistake) != S_OK {
                continue;
            }
            let found: Vec<_> = texts(checker.Suggest(&text)?)
                .filter(|it| it != word)
                .take(MOST)
                .collect();
            if !found.is_empty() {
                return Ok(found);
            }
        }
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

    use super::*;

    /// Which dictionaries there are is up to the computer.
    #[test]
    #[expect(unsafe_code, reason = "calls Windows")]
    fn only_single_words_have_suggestions() {
        // SAFETY: The thread ends with the test.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        for text in ["", " ", "two wrods", "a\nb", &"x".repeat(LONGEST + 1)] {
            assert!(suggestions(text).is_empty(), "{text}");
        }
        let found = suggestions(" beautifulll ");
        assert!(found.len() <= MOST);
        assert!(found.iter().all(|word| word != "beautifulll"));
        // SAFETY: It gets no pointers.
        let factory: Result<ISpellCheckerFactory> =
            unsafe { CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER) };
        // SAFETY: The same.
        let list = factory.and_then(|it| unsafe { it.SupportedLanguages() });
        let has_english = is_same(&language(), "en")
            && list.is_ok_and(|list| texts(list).any(|name| is_same(&name, "en")));
        if has_english {
            assert!(found.iter().any(|word| word == "beautiful"), "{found:?}");
        }
    }

    #[test]
    fn countries_do_not_matter() {
        assert!(is_same("en-US", "en-GB") && is_same("de", "DE-at"));
        assert!(!is_same("en-US", "de-AT") && !is_same("en", "enm"));
    }
}
