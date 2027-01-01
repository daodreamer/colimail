//! How the user wants to see the time, which web pages are not told.

use windows::{
    Win32::Globalization::{GetLocaleInfoEx, LOCALE_SSHORTTIME},
    core::PCWSTR,
};

/// Longer than any format that Windows accepts.
const LONGEST: usize = 128;

/// Whether the clock has 24 hours, or `None` if Windows does not say.
#[expect(unsafe_code, reason = "calls Windows")]
pub fn has_24_hours() -> Option<bool> {
    let mut buffer = [0; LONGEST];
    // SAFETY: A null name stands for the settings of the user, and the buffer comes with its length.
    let length = unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_SSHORTTIME, Some(&mut buffer)) };
    // The length includes the zero at the end.
    let end = usize::try_from(length).ok()?.checked_sub(1)?;
    hours_of(&String::from_utf16_lossy(buffer.get(..end)?))
}

/// The same for a format like `h:mm tt`. What is in quotes is text.
fn hours_of(format: &str) -> Option<bool> {
    let mut letters = format.split('\'').step_by(2).flat_map(str::chars);
    letters
        .find(|letter| letter.eq_ignore_ascii_case(&'h'))
        .map(|letter| letter == 'H')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_hour_outside_of_quotes_decides() {
        assert_eq!(hours_of("HH:mm"), Some(true));
        assert_eq!(hours_of("tt h:mm"), Some(false));
        assert_eq!(hours_of("h:mm tt"), Some(false));
        assert_eq!(hours_of("'h' H 'h' mm"), Some(true));
        assert_eq!(hours_of(""), None);
    }

    #[test]
    fn windows_knows_it() {
        assert!(has_24_hours().is_some());
    }
}
