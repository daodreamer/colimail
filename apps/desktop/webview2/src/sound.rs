//! Plays a short sound as one of the system, so its volume is that of the sounds of Windows and not
//! one of its own.

use windows::{
    Win32::{
        Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT, SND_SYSTEM},
        UI::Shell::{QUNS_ACCEPTS_NOTIFICATIONS, SHQueryUserNotificationState},
    },
    core::PCWSTR,
};

/// Starts to play a WAV file and returns. What was still playing stops. Without a device for sound,
/// nothing happens.
///
/// It is static because Windows reads it until the end of the sound.
#[expect(unsafe_code, reason = "calls Windows")]
pub fn play(file: &'static [u8]) -> bool {
    let options = SND_MEMORY | SND_ASYNC | SND_NODEFAULT | SND_SYSTEM;
    // SAFETY: With `SND_MEMORY`, the pointer is to a file in memory. It is there as long as the
    // process, and only read. How long it is, is in its header.
    unsafe { PlaySoundW(PCWSTR(file.as_ptr().cast()), None, options) }.as_bool()
}

/// Whether the user is there and no application fills the screen, so that Windows shows
/// notifications.
#[expect(unsafe_code, reason = "calls Windows")]
pub fn is_expected() -> bool {
    // SAFETY: It has no arguments.
    let state = unsafe { SHQueryUserNotificationState() };
    state == Ok(QUNS_ACCEPTS_NOTIFICATIONS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Half a second of silence. The computers of the CI have no device to play it.
    #[test]
    fn neither_a_missing_device_nor_a_broken_file_does_harm() {
        const RATE: u32 = 8000;
        let samples = vec![0; RATE as usize];
        let mut file = b"RIFF".to_vec();
        let size = u32::try_from(samples.len()).unwrap();
        file.extend((36 + size).to_le_bytes());
        file.extend(b"WAVEfmt ");
        file.extend(16u32.to_le_bytes());
        for word in [1u16, 1] {
            file.extend(word.to_le_bytes());
        }
        file.extend(RATE.to_le_bytes());
        file.extend((2 * RATE).to_le_bytes());
        for word in [2u16, 16] {
            file.extend(word.to_le_bytes());
        }
        file.extend(b"data");
        file.extend(size.to_le_bytes());
        file.extend(samples);
        // Whether it can be played depends on the computer.
        let _ = play(file.leak());
        let _ = play(&[0; 64]);
    }
}
