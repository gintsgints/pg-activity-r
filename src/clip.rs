//! Putting text into the clipboard from inside the TUI.

use std::io::{self, Write};

use anyhow::{bail, Context, Result};

/// Largest payload we hand to the terminal. tmux refuses OSC 52 sequences a little
/// above 74 KB, and a silently truncated statement is worse than no copy at all.
const MAX_BYTES: usize = 64 * 1024;

/// Copy `text` into the clipboard of the terminal we are drawing on.
///
/// This uses the OSC 52 escape sequence, which the terminal emulator itself acts on,
/// so it keeps working when pg-activity-r runs on a remote database host over SSH --
/// unlike the OS clipboard APIs, which need a local display. The terminal has to
/// support OSC 52 (iTerm2, kitty, WezTerm, Alacritty, Ghostty, Windows Terminal and
/// foot do; Terminal.app does not), and inside tmux `set-clipboard` must not be `off`.
///
/// With the `os-clipboard` feature the OS clipboard is written as well, which covers
/// local terminals without OSC 52 support.
pub fn copy(text: &str) -> Result<()> {
    if text.is_empty() {
        bail!("nothing to copy");
    }
    if text.len() > MAX_BYTES {
        bail!("{} bytes is too large to copy ({MAX_BYTES} byte limit)", text.len());
    }

    #[cfg(feature = "os-clipboard")]
    os_clipboard(text);

    let mut out = io::stdout().lock();
    write_osc52(&mut out, text)
}

/// Write the OSC 52 sequence `ESC ] 52 ; c ; <base64> BEL` carrying `text`.
pub fn write_osc52(w: &mut impl Write, text: &str) -> Result<()> {
    write!(w, "\x1b]52;c;{}\x07", base64(text.as_bytes()))
        .context("writing clipboard escape sequence")?;
    w.flush().context("flushing clipboard escape sequence")
}

/// Best-effort write to the OS clipboard; failures are expected on a remote host,
/// where the OSC 52 sequence is the one that counts.
#[cfg(feature = "os-clipboard")]
fn os_clipboard(text: &str) {
    if let Ok(mut cb) = arboard::Clipboard::new() {
        let _ = cb.set_text(text);
    }
}

fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = u32::from_be_bytes([
            0,
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ]);
        out.push(ALPHABET[(n >> 18 & 63) as usize] as char);
        out.push(ALPHABET[(n >> 12 & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6 & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_vectors() {
        // RFC 4648 test vectors, which also cover both padding lengths
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        assert_eq!(base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn base64_handles_high_bytes() {
        assert_eq!(base64(&[0xff, 0xff, 0xff]), "////");
        assert_eq!(base64("ü".as_bytes()), "w7w=");
    }

    #[test]
    fn osc52_sequence_is_framed() {
        let mut buf = Vec::new();
        write_osc52(&mut buf, "SELECT 1").unwrap();
        assert_eq!(String::from_utf8(buf).unwrap(), "\x1b]52;c;U0VMRUNUIDE=\x07");
    }

    #[test]
    fn oversized_and_empty_payloads_are_refused() {
        assert_eq!(copy("").unwrap_err().to_string(), "nothing to copy");
        let big = "x".repeat(MAX_BYTES + 1);
        assert!(copy(&big).unwrap_err().to_string().contains("too large"));
    }
}
