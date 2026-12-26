//! The signature in the text of a message (`signature.ts`). The editor keeps it in a block with a
//! digest of what it was, which must not get into messages that are sent.

/// How the editor writes it. It never puts another `<div>` into a text.
const START: &str = "<div data-signature=\"";
const END: &str = "</div>";

/// 32 bits of FNV-1a, as in the editor.
fn digest(html: &str) -> String {
    let hash = html.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    format!("{hash:08x}")
}

/// Changes the text with `change`. A signature that nobody has touched is still one afterwards.
pub(crate) fn with_digests(html: &str, change: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some((before, after)) = rest.split_once(START) {
        out.push_str(&change(before));
        out.push_str(START);
        rest = after;
        let Some((mark, content)) = after.split_once("\">") else {
            // It is broken, so nothing of the rest is a mark.
            break;
        };
        let content = &content[..content.find(END).unwrap_or(content.len())];
        let changed = change(content);
        let new = if mark == digest(content) {
            digest(&changed)
        } else {
            mark.to_owned()
        };
        out.push_str(&new);
        out.push_str("\">");
        out.push_str(&changed);
        rest = &after[mark.len() + 2 + content.len()..];
    }
    out.push_str(&change(rest));
    out
}

/// Calls `keep` with the digest and the content of every signature, and leaves out those for which it
/// is false. The marks of all of them are removed.
fn unmark(html: &str, keep: impl Fn(&str, &str) -> bool) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some((before, after)) = rest.split_once(START) {
        out.push_str(before);
        let Some((mark, after)) = after.split_once("\">") else {
            // It is broken, so nothing of the rest is a mark.
            rest = after;
            continue;
        };
        let (content, after) = after.split_once(END).unwrap_or((after, ""));
        if keep(mark, content) {
            out.push_str(content);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The text with its signatures, but without what the editor knows about them.
pub(crate) fn without_marks(html: &str) -> String {
    unmark(html, |_, _| true)
}

/// What the user has written: the text without signatures that are as they were put there.
pub fn own_html(html: &str) -> String {
    unmark(html, |mark, content| mark != digest(content))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digests_are_like_those_of_the_editor() {
        // The same as in `signature.test.ts`.
        assert_eq!(digest(""), "811c9dc5");
        assert_eq!(digest("<p>Ann – 安</p>"), "b0e272be");
    }

    #[test]
    fn a_signature_stays_untouched_when_its_links_change() {
        let change = |html: &str| html.replace("old", "newer");
        let marked = |html: &str| format!("{START}{}\">{html}{END}", digest(html));
        let html = format!("<p>old</p>{}<p>old</p>", marked("<p>old</p>"));
        let changed = with_digests(&html, change);
        assert_eq!(
            changed,
            format!("<p>newer</p>{}<p>newer</p>", marked("<p>newer</p>"))
        );
        assert_eq!(own_html(&changed), "<p>newer</p><p>newer</p>");
        // One that the user has changed stays that, too.
        let html = format!("{START}00000000\"><p>old</p>");
        let changed = with_digests(&html, change);
        assert_eq!(changed, format!("{START}00000000\"><p>newer</p>"));
        assert_eq!(
            with_digests(&format!("a{START}old"), change),
            format!("a{START}newer")
        );
    }

    #[test]
    fn marks_are_removed_and_the_own_text_is_found() {
        let content = "<p>Ann</p>";
        let signature = |mark: &str| format!("<div data-signature=\"{mark}\">{content}</div>");
        let own = format!("<p>Hi</p>{}<p>x</p>", signature(&digest(content)));
        assert_eq!(without_marks(&own), "<p>Hi</p><p>Ann</p><p>x</p>");
        assert_eq!(own_html(&own), "<p>Hi</p><p>x</p>");
        let changed = format!("<p></p>{}", signature("00000000"));
        assert_eq!(own_html(&changed), "<p></p><p>Ann</p>");
        assert_eq!(without_marks("<p>a</p>"), "<p>a</p>");
        for broken in ["<div data-signature=\"x", "<div data-signature=\"x\"><p>"] {
            assert!(!without_marks(broken).contains("data-signature"));
        }
    }
}
