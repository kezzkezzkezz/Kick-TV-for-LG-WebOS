//! Emoji segmentation for Twemoji images. The TV has no colour emoji font, so emoji are drawn as Twemoji
//! PNGs (same CDN, version and icon ids as the web app, commit 31f00ee) and never as tofu.

pub const TWEMOJI_BASE: &str = "https://cdn.jsdelivr.net/gh/jdecked/twemoji@15.1.0/assets/72x72/";

#[derive(Clone, Debug, PartialEq)]
pub enum Seg { Text(String), Emoji(String) }

fn is_ri(c: u32) -> bool { (0x1F1E6..=0x1F1FF).contains(&c) }
fn is_mod(c: u32) -> bool { (0x1F3FB..=0x1F3FF).contains(&c) }
fn is_tag(c: u32) -> bool { (0xE0020..=0xE007F).contains(&c) }

/// Pictographs that are emoji even without FE0F (emoji presentation by default, or treated so by Twemoji's parser).
fn is_pict(c: u32) -> bool {
    matches!(c, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2300..=0x23FF | 0x2B05..=0x2B07 | 0x2B1B | 0x2B1C | 0x2B50 | 0x2B55
        | 0x2934 | 0x2935 | 0x3030 | 0x303D | 0x3297 | 0x3299 | 0x2194..=0x2199 | 0x21A9 | 0x21AA | 0x25AA | 0x25AB | 0x25B6 | 0x25C0 | 0x25FB..=0x25FE
        | 0x203C | 0x2049 | 0x2139 | 0x24C2)
}
/// Text-default symbols that are emoji only when followed by FE0F.
fn needs_fe0f(c: u32) -> bool { matches!(c, 0x00A9 | 0x00AE | 0x2122) }
fn is_keycap_base(c: u32) -> bool { matches!(c, 0x23 | 0x2A | 0x30..=0x39) }

/// Length in chars of the emoji sequence starting at cs[i], or 0.
fn emoji_len(cs: &[char], i: usize) -> usize {
    let at = |k: usize| cs.get(k).map(|c| *c as u32);
    let c = cs[i] as u32;
    // keycap: base [FE0F] 20E3
    if is_keycap_base(c) {
        return match (at(i + 1), at(i + 2)) {
            (Some(0x20E3), _) => 2,
            (Some(0xFE0F), Some(0x20E3)) => 3,
            _ => 0,
        };
    }
    if is_ri(c) { return if at(i + 1).map(is_ri).unwrap_or(false) { 2 } else { 1 }; }
    if needs_fe0f(c) { return if at(i + 1) == Some(0xFE0F) { 2 } else { 0 }; }
    if !is_pict(c) || at(i + 1) == Some(0xFE0E) { return 0; }
    let mut k = i + 1;
    loop {
        if at(k) == Some(0xFE0F) { k += 1; }
        if at(k).map(is_mod).unwrap_or(false) { k += 1; }
        while at(k).map(is_tag).unwrap_or(false) { k += 1; }
        if at(k) == Some(0x200D) {
            if let Some(n) = at(k + 1) { if is_pict(n) || needs_fe0f(n) { k += 2; continue; } }
        }
        break;
    }
    k - i
}

/// Twemoji icon id: code points in lower-case hex joined by '-', with FE0F removed unless the sequence has a ZWJ.
pub fn icon_id(seq: &str) -> String {
    let zwj = seq.contains('\u{200D}');
    seq.chars().filter(|c| zwj || *c != '\u{FE0F}').map(|c| format!("{:x}", c as u32)).collect::<Vec<_>>().join("-")
}

pub fn twemoji_url(id: &str) -> String { format!("{TWEMOJI_BASE}{id}.png") }

/// Split text into plain runs and emoji (as Twemoji ids). Stray selectors and joiners are dropped.
pub fn segment(s: &str) -> Vec<Seg> {
    let cs: Vec<char> = s.chars().collect();
    let mut out = vec![];
    let mut text = String::new();
    let mut i = 0;
    while i < cs.len() {
        let n = emoji_len(&cs, i);
        if n > 0 {
            if !text.is_empty() { out.push(Seg::Text(std::mem::take(&mut text))); }
            let seq: String = cs[i..i + n].iter().collect();
            out.push(Seg::Emoji(icon_id(&seq)));
            i += n;
            continue;
        }
        let c = cs[i] as u32;
        if !matches!(c, 0xFE00..=0xFE0F | 0x200D | 0x20E3) && !is_tag(c) && !is_mod(c) { text.push(cs[i]); }
        i += 1;
    }
    if !text.is_empty() { out.push(Seg::Text(text)); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ids(s: &str) -> Vec<String> { segment(s).into_iter().filter_map(|x| if let Seg::Emoji(e) = x { Some(e) } else { None }).collect() }

    #[test]
    fn ids_match_twemoji_file_names() {
        assert_eq!(ids("hi 😂"), ["1f602"]);
        assert_eq!(ids("❤️"), ["2764"], "FE0F stripped without ZWJ");
        assert_eq!(ids("❤"), ["2764"]);
        assert_eq!(ids("👍🏽"), ["1f44d-1f3fd"]);
        assert_eq!(ids("🇯🇵🇳🇿"), ["1f1ef-1f1f5", "1f1f3-1f1ff"]);
        assert_eq!(ids("👨‍👩‍👧"), ["1f468-200d-1f469-200d-1f467"]);
        assert_eq!(ids("🏳️‍🌈"), ["1f3f3-fe0f-200d-1f308"], "FE0F kept with ZWJ");
        assert_eq!(ids("1️⃣"), ["31-20e3"]);
        assert_eq!(ids("🏴󠁧󠁢󠁳󠁣󠁴󠁿"), ["1f3f4-e0067-e0062-e0073-e0063-e0074-e007f"]);
        assert_eq!(ids("©️ ok"), ["a9"]);
    }

    #[test]
    fn text_stays_text() {
        assert_eq!(segment("© 2026 #1 abc 日本"), vec![Seg::Text("© 2026 #1 abc 日本".into())]);
        assert_eq!(segment("a😂b"), vec![Seg::Text("a".into()), Seg::Emoji("1f602".into()), Seg::Text("b".into())]);
        assert_eq!(segment("☺︎"), vec![Seg::Text("☺".into())], "text presentation selector keeps it as text");
        assert_eq!(twemoji_url("1f602"), "https://cdn.jsdelivr.net/gh/jdecked/twemoji@15.1.0/assets/72x72/1f602.png");
    }
}
