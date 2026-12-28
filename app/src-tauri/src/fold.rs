//! Vietnamese text comparison without a Unicode library: search text typed without accents, the same word written
//! precomposed or decomposed, and recomposing what a Windows-1258 file gives.

use std::collections::HashMap;
use std::sync::OnceLock;

/// Precomposed Vietnamese letters and their canonical decomposition (generated from Unicode NFD).
const TABLE: [(char, &str); 132] = [
    ('à', "a\u{0300}"), ('á', "a\u{0301}"), ('ả', "a\u{0309}"), ('ã', "a\u{0303}"), ('ạ', "a\u{0323}"), ('ă', "a\u{0306}"),
    ('ằ', "a\u{0306}\u{0300}"), ('ắ', "a\u{0306}\u{0301}"), ('ẳ', "a\u{0306}\u{0309}"), ('ẵ', "a\u{0306}\u{0303}"), ('ặ', "a\u{0323}\u{0306}"), ('â', "a\u{0302}"),
    ('ầ', "a\u{0302}\u{0300}"), ('ấ', "a\u{0302}\u{0301}"), ('ẩ', "a\u{0302}\u{0309}"), ('ẫ', "a\u{0302}\u{0303}"), ('ậ', "a\u{0323}\u{0302}"), ('è', "e\u{0300}"),
    ('é', "e\u{0301}"), ('ẻ', "e\u{0309}"), ('ẽ', "e\u{0303}"), ('ẹ', "e\u{0323}"), ('ê', "e\u{0302}"), ('ề', "e\u{0302}\u{0300}"),
    ('ế', "e\u{0302}\u{0301}"), ('ể', "e\u{0302}\u{0309}"), ('ễ', "e\u{0302}\u{0303}"), ('ệ', "e\u{0323}\u{0302}"), ('ì', "i\u{0300}"), ('í', "i\u{0301}"),
    ('ỉ', "i\u{0309}"), ('ĩ', "i\u{0303}"), ('ị', "i\u{0323}"), ('ò', "o\u{0300}"), ('ó', "o\u{0301}"), ('ỏ', "o\u{0309}"),
    ('õ', "o\u{0303}"), ('ọ', "o\u{0323}"), ('ô', "o\u{0302}"), ('ồ', "o\u{0302}\u{0300}"), ('ố', "o\u{0302}\u{0301}"), ('ổ', "o\u{0302}\u{0309}"),
    ('ỗ', "o\u{0302}\u{0303}"), ('ộ', "o\u{0323}\u{0302}"), ('ơ', "o\u{031b}"), ('ờ', "o\u{031b}\u{0300}"), ('ớ', "o\u{031b}\u{0301}"), ('ở', "o\u{031b}\u{0309}"),
    ('ỡ', "o\u{031b}\u{0303}"), ('ợ', "o\u{031b}\u{0323}"), ('ù', "u\u{0300}"), ('ú', "u\u{0301}"), ('ủ', "u\u{0309}"), ('ũ', "u\u{0303}"),
    ('ụ', "u\u{0323}"), ('ư', "u\u{031b}"), ('ừ', "u\u{031b}\u{0300}"), ('ứ', "u\u{031b}\u{0301}"), ('ử', "u\u{031b}\u{0309}"), ('ữ', "u\u{031b}\u{0303}"),
    ('ự', "u\u{031b}\u{0323}"), ('ỳ', "y\u{0300}"), ('ý', "y\u{0301}"), ('ỷ', "y\u{0309}"), ('ỹ', "y\u{0303}"), ('ỵ', "y\u{0323}"),
    ('À', "A\u{0300}"), ('Á', "A\u{0301}"), ('Ả', "A\u{0309}"), ('Ã', "A\u{0303}"), ('Ạ', "A\u{0323}"), ('Ă', "A\u{0306}"),
    ('Ằ', "A\u{0306}\u{0300}"), ('Ắ', "A\u{0306}\u{0301}"), ('Ẳ', "A\u{0306}\u{0309}"), ('Ẵ', "A\u{0306}\u{0303}"), ('Ặ', "A\u{0323}\u{0306}"), ('Â', "A\u{0302}"),
    ('Ầ', "A\u{0302}\u{0300}"), ('Ấ', "A\u{0302}\u{0301}"), ('Ẩ', "A\u{0302}\u{0309}"), ('Ẫ', "A\u{0302}\u{0303}"), ('Ậ', "A\u{0323}\u{0302}"), ('È', "E\u{0300}"),
    ('É', "E\u{0301}"), ('Ẻ', "E\u{0309}"), ('Ẽ', "E\u{0303}"), ('Ẹ', "E\u{0323}"), ('Ê', "E\u{0302}"), ('Ề', "E\u{0302}\u{0300}"),
    ('Ế', "E\u{0302}\u{0301}"), ('Ể', "E\u{0302}\u{0309}"), ('Ễ', "E\u{0302}\u{0303}"), ('Ệ', "E\u{0323}\u{0302}"), ('Ì', "I\u{0300}"), ('Í', "I\u{0301}"),
    ('Ỉ', "I\u{0309}"), ('Ĩ', "I\u{0303}"), ('Ị', "I\u{0323}"), ('Ò', "O\u{0300}"), ('Ó', "O\u{0301}"), ('Ỏ', "O\u{0309}"),
    ('Õ', "O\u{0303}"), ('Ọ', "O\u{0323}"), ('Ô', "O\u{0302}"), ('Ồ', "O\u{0302}\u{0300}"), ('Ố', "O\u{0302}\u{0301}"), ('Ổ', "O\u{0302}\u{0309}"),
    ('Ỗ', "O\u{0302}\u{0303}"), ('Ộ', "O\u{0323}\u{0302}"), ('Ơ', "O\u{031b}"), ('Ờ', "O\u{031b}\u{0300}"), ('Ớ', "O\u{031b}\u{0301}"), ('Ở', "O\u{031b}\u{0309}"),
    ('Ỡ', "O\u{031b}\u{0303}"), ('Ợ', "O\u{031b}\u{0323}"), ('Ù', "U\u{0300}"), ('Ú', "U\u{0301}"), ('Ủ', "U\u{0309}"), ('Ũ', "U\u{0303}"),
    ('Ụ', "U\u{0323}"), ('Ư', "U\u{031b}"), ('Ừ', "U\u{031b}\u{0300}"), ('Ứ', "U\u{031b}\u{0301}"), ('Ử', "U\u{031b}\u{0309}"), ('Ữ', "U\u{031b}\u{0303}"),
    ('Ự', "U\u{031b}\u{0323}"), ('Ỳ', "Y\u{0300}"), ('Ý', "Y\u{0301}"), ('Ỷ', "Y\u{0309}"), ('Ỹ', "Y\u{0303}"), ('Ỵ', "Y\u{0323}"),
];

fn maps() -> &'static (HashMap<char, &'static str>, HashMap<&'static str, char>) {
    static MAPS: OnceLock<(HashMap<char, &'static str>, HashMap<&'static str, char>)> = OnceLock::new();
    MAPS.get_or_init(|| (TABLE.iter().copied().collect(), TABLE.iter().map(|&(c, d)| (d, c)).collect()))
}

pub fn is_mark(c: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&c)
}

/// Canonical order of the marks that occur in Vietnamese: horn, then dot below, then the marks above.
fn rank(c: char) -> u8 {
    match c {
        '\u{31b}' => 1,
        '\u{323}' => 2,
        _ => 3,
    }
}

fn decompose_into(c: char, out: &mut Vec<char>) {
    match maps().0.get(&c) {
        Some(d) => out.extend(d.chars()),
        None => out.push(c),
    }
}

/// Lower case, decomposed, marks in canonical order.
fn canon(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        decompose_into(c, &mut out);
    }
    let mut i = 0;
    while i < out.len() {
        let n = out[i..].iter().take_while(|c| is_mark(**c)).count();
        out[i..i + n].sort_by_key(|c| rank(*c));
        i += n.max(1);
    }
    out.into_iter().collect()
}

/// Lower case without any accent; `đ` becomes `d`.
pub(crate) fn plain(s: &str) -> String {
    canon(s).chars().filter(|c| !is_mark(*c)).map(|c| if c == 'đ' { 'd' } else { c }).collect()
}

/// The letter a character is built on (`ấ` -> `a`).
pub fn base(c: char) -> char {
    maps().0.get(&c).and_then(|d| d.chars().next()).unwrap_or(c)
}

/// Joins letters and combining marks into precomposed Vietnamese letters.
pub fn compose(s: &str) -> String {
    let mut out: Vec<char> = Vec::with_capacity(s.len());
    for c in s.chars() {
        if is_mark(c) {
            if let Some(&prev) = out.last() {
                let mut parts = Vec::new();
                decompose_into(prev, &mut parts);
                parts.push(c);
                parts[1..].sort_by_key(|c| rank(*c));
                let key: String = parts.into_iter().collect();
                if let Some(&joined) = maps().1.get(key.as_str()) {
                    out.pop();
                    out.push(joined);
                    continue;
                }
            }
        }
        out.push(c);
    }
    out.into_iter().collect()
}

/// A search phrase, ignoring case. Typed without accents it also finds accented text; with accents (or `đ`) they
/// have to match.
pub struct Needle {
    text: String,
    accented: bool,
}

impl Needle {
    pub fn new(query: &str) -> Needle {
        let c = canon(query);
        let accented = c.chars().any(|c| is_mark(c) || c == 'đ');
        Needle { text: if accented { c } else { plain(query) }, accented }
    }

    pub fn is_in(&self, line: &str) -> bool {
        if line.is_ascii() {
            return !self.accented && line.to_ascii_lowercase().contains(&self.text);
        }
        if !self.accented {
            return plain(line).contains(&self.text);
        }
        // A match must not stop in the middle of a letter: "cô" is not in "cố".
        let hay = canon(line);
        hay.match_indices(&self.text).any(|(i, m)| !hay[i + m.len()..].starts_with(is_mark))
    }
}

const TONES: [char; 5] = ['\u{300}', '\u{301}', '\u{303}', '\u{309}', '\u{323}'];

/// Bytes that are not UTF-8 read as Windows-1258, when nearly every accented byte sits where Vietnamese would put it.
/// `shift_jis_ok` is whether the same bytes are also valid Shift_JIS, which then needs a sign only Vietnamese has.
pub fn decode_windows_1258(bytes: &[u8], shift_jis_ok: bool) -> Option<String> {
    let text = encoding_rs::WINDOWS_1258.decode_without_bom_handling(bytes).0;
    let chars: Vec<char> = text.chars().collect();
    let letter = |c: char| c.is_ascii_alphabetic() || "đĐơƠưƯăĂâÂêÊôÔàÀáÁèÈéÉìÌíÍòÓùÙúÚ".contains(c);
    let (mut high, mut fits, mut strong) = (0usize, 0usize, false);
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii() {
            continue;
        }
        high += 1;
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        let next = chars.get(i + 1).copied();
        let ok = if TONES.contains(&c) {
            let after_vowel = prev.is_some_and(|p| "aeiouy".contains(base(p).to_ascii_lowercase()) || "ơƠưƯăĂâÂêÊôÔ".contains(p));
            strong |= after_vowel;
            after_vowel
        } else if letter(c) {
            let in_word = prev.is_some_and(letter) || next.is_some_and(letter) || "đĐ".contains(c);
            strong |= in_word && "đĐơƠưƯ".contains(c);
            in_word
        } else {
            // Quotes, dashes, the dong sign: they stand next to a space or the end.
            c == '₫' || next.is_none_or(|n| n.is_ascii() && !n.is_ascii_alphanumeric())
        };
        fits += usize::from(ok);
    }
    (high > 0 && fits * 10 >= high * 9 && (strong || !shift_jis_ok)).then(|| compose(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finds(q: &str, line: &str) -> bool {
        Needle::new(q).is_in(line)
    }

    #[test]
    fn text_typed_without_accents_finds_accented_text_but_not_the_reverse() {
        assert!(finds("thanh toan", "Điều khoản Thanh Toán trong 45 ngày") && finds("dieu", "ĐIỀU 1") && finds("TOAN", "toan"));
        assert!(finds("thanh toán", "THANH TOÁN") && !finds("thanh toán", "thanh toan") && !finds("toán", "toàn"));
        assert!(!finds("cô", "cố đô") && finds("cô", "cô giáo") && !finds("đa", "da thịt"));
        // the same word written decomposed, in either order of the marks
        assert!(finds("thanh toán", "thanh toa\u{301}n") && finds("ậ", "a\u{302}\u{323}") && finds("toan", "toa\u{301}n"));
        assert!(finds("支払", "支払条件") && finds("paid", "Paid"));
    }

    #[test]
    fn windows_1258_is_told_from_shift_jis_and_recomposed() {
        // Windows-1258 stores most tones as a byte of their own after the letter.
        let text = "Tên,Tiê\u{300}n\nHa\u{300}ng đươ\u{323}c giao,5000\n";
        let (bytes, _, lost) = encoding_rs::WINDOWS_1258.encode(text);
        assert!(!lost);
        for ok in [true, false] {
            assert_eq!(decode_windows_1258(&bytes, ok).as_deref(), Some("Tên,Tiền\nHàng được giao,5000\n"));
        }
        for japanese in ["名前,金額\n山田,100\n", "品名,金額\nりんご,120\nみかん,80\n", "ﾘﾝｺﾞ,ﾄﾞｳ,1\n", "東京都,大阪府\n"] {
            let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode(japanese);
            assert_eq!(decode_windows_1258(&bytes, true), None, "{japanese}");
        }
        assert_eq!(compose("Nghi\u{303}a"), "Nghĩa");
    }
}
