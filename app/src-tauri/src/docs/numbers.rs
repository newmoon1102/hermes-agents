//! Numbers written as text. Files from Vietnam write `1.200,50`, files from Japan or the US `1,200.50`; reading one
//! as the other gives a wrong total without any sign, so the separators are interpreted per column and every guess
//! is reported.

/// Which mark a column uses for decimals, judged from the values that can only mean one thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Style {
    #[default]
    Unknown,
    CommaDecimal,
    DotDecimal,
    Mixed,
}

impl Style {
    pub fn add(&mut self, evidence: Option<Style>) {
        let Some(e) = evidence else { return };
        *self = match *self {
            Style::Unknown => e,
            s if s == e => s,
            _ => Style::Mixed,
        };
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Number {
    /// No separator at all.
    Plain(f64),
    /// The separators allow one reading only; `decimal` is the decimal mark that reading implies.
    Clear { value: f64, decimal: char },
    /// One separator followed by three digits (`1.200`, `1,200`): thousands or decimals.
    Either { mark: char, grouped: f64, fraction: f64 },
}

impl Number {
    pub fn evidence(self) -> Option<Style> {
        match self {
            Number::Clear { decimal: ',', .. } => Some(Style::CommaDecimal),
            Number::Clear { .. } => Some(Style::DotDecimal),
            _ => None,
        }
    }

    /// The value in a column of this style, and whether it had to be assumed. Without evidence a lone separator
    /// before three digits is read as a thousands separator.
    pub fn value(self, style: Style) -> (f64, bool) {
        match self {
            Number::Plain(v) | Number::Clear { value: v, .. } => (v, false),
            Number::Either { mark, grouped, fraction } => match style {
                Style::CommaDecimal => (if mark == ',' { fraction } else { grouped }, false),
                Style::DotDecimal => (if mark == '.' { fraction } else { grouped }, false),
                Style::Unknown | Style::Mixed => (grouped, true),
            },
        }
    }
}

const UNITS: [&str; 10] = ["vnđ", "vnd", "yen", "usd", "jpy", "đ", "円", "%", "₫", "k¥"];
const SIGNS: [char; 5] = ['¥', '￥', '$', '€', '£'];

/// A number as a person writes it, with currency marks, thousands separators (`.`, `,`, space) or parentheses for a
/// negative amount. None for anything else (dates, codes, versions, "1,20,000").
pub fn parse(s: &str) -> Option<Number> {
    let mut t = s.trim().to_lowercase();
    let mut negative = false;
    if let Some(inner) = t.strip_prefix('(').and_then(|x| x.strip_suffix(')')) {
        negative = true;
        t = inner.trim().to_string();
    }
    loop {
        let before = t.len();
        t = t.trim().trim_start_matches(SIGNS).trim_end_matches(SIGNS).to_string();
        for u in UNITS {
            if let Some(x) = t.strip_suffix(u) {
                t = x.to_string();
            }
        }
        if let Some(x) = t.strip_prefix('-') {
            negative = !negative;
            t = x.to_string();
        } else if let Some(x) = t.strip_prefix('+') {
            t = x.to_string();
        }
        if t.len() == before {
            break;
        }
    }
    let n = unsigned(&t)?;
    let flip = |v: f64| if negative { -v } else { v };
    Some(match n {
        Number::Plain(v) => Number::Plain(flip(v)),
        Number::Clear { value, decimal } => Number::Clear { value: flip(value), decimal },
        Number::Either { mark, grouped, fraction } => Number::Either { mark, grouped: flip(grouped), fraction: flip(fraction) },
    })
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `1 234 567` or `1'234'567` joined into one run of digits (a decimal part may follow the last group).
fn join_spaced(t: &str) -> Option<String> {
    let parts: Vec<&str> = t.split(|c: char| c.is_whitespace() || c == '\'').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return parts.first().map(|p| p.to_string());
    }
    let ok = parts.iter().enumerate().all(|(i, p)| {
        let head = p.split(['.', ',']).next().unwrap_or("");
        let whole = head.len() == p.len() || i == parts.len() - 1;
        whole && digits(head) && if i == 0 { head.len() <= 3 } else { head.len() == 3 }
    });
    ok.then(|| parts.concat())
}

fn unsigned(t: &str) -> Option<Number> {
    let t = join_spaced(t)?;
    if !t.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',') || !t.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let dots = t.matches('.').count();
    let commas = t.matches(',').count();
    let num = |s: String| s.parse::<f64>().ok().filter(|n| n.is_finite());
    let grouped = |s: &str, mark: char| -> Option<String> {
        let g: Vec<&str> = s.split(mark).collect();
        let ok = g.iter().enumerate().all(|(i, p)| digits(p) && if i == 0 { p.len() <= 3 } else { p.len() == 3 });
        ok.then(|| g.concat())
    };
    match (dots, commas) {
        (0, 0) => num(t).map(Number::Plain),
        (d, c) if d > 0 && c > 0 => {
            let decimal = if t.rfind('.') > t.rfind(',') { '.' } else { ',' };
            let group = if decimal == '.' { ',' } else { '.' };
            let (whole, frac) = t.rsplit_once(decimal)?;
            if whole.contains(decimal) || !digits(frac) {
                return None;
            }
            num(format!("{}.{frac}", grouped(whole, group)?)).map(|value| Number::Clear { value, decimal })
        }
        (d, c) if d + c > 1 => {
            let mark = if d > 0 { '.' } else { ',' };
            let decimal = if mark == '.' { ',' } else { '.' };
            num(grouped(&t, mark)?).map(|value| Number::Clear { value, decimal })
        }
        (d, _) => {
            let mark = if d == 1 { '.' } else { ',' };
            let (whole, frac) = t.split_once(mark)?;
            let fraction = num(format!("{}.{}", if whole.is_empty() { "0" } else { whole }, if frac.is_empty() { "0" } else { frac }))?;
            if frac.len() == 3 && (1..=3).contains(&whole.len()) && !whole.starts_with('0') {
                num(format!("{whole}{frac}")).map(|g| Number::Either { mark, grouped: g, fraction })
            } else {
                Some(Number::Clear { value: fraction, decimal: mark })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str, style: Style) -> Option<f64> {
        parse(s).map(|n| n.value(style).0)
    }

    #[test]
    fn both_conventions_are_read_and_the_ambiguous_case_follows_the_column() {
        use Style::*;
        for (s, want) in [("1.200,50", 1200.5), ("1,200.50", 1200.5), ("2.500.000", 2_500_000.0), ("1,200,000", 1_200_000.0), ("1,5", 1.5), ("12.5", 12.5), ("0,125", 0.125), ("(300)", -300.0), ("-1,5", -1.5), ("500 đ", 500.0), ("1.200.000 VNĐ", 1_200_000.0), ("¥3,948", 3948.0), ("3 948", 3948.0), ("12%", 12.0), ("007", 7.0)] {
            assert_eq!(v(s, Unknown), Some(want), "{s}");
        }
        assert_eq!(v("1.200", Unknown), Some(1200.0));
        assert_eq!(v("1.200", DotDecimal), Some(1.2));
        assert_eq!(v("1,200", CommaDecimal), Some(1.2));
        assert_eq!(v("1,200", DotDecimal), Some(1200.0));
        assert!(parse("1.200").unwrap().value(Unknown).1, "a guess is flagged");
        for s in ["", "abc", "1.2.3", "12.03.2025", "2025-03-01", "1,20,000", "090 1234", "A-12", "=B2*C2"] {
            assert_eq!(parse(s), None, "{s}");
        }
        let mut st = Unknown;
        st.add(parse("1,5").unwrap().evidence());
        st.add(parse("1.200").unwrap().evidence());
        assert_eq!(st, CommaDecimal);
        st.add(parse("2.5").unwrap().evidence());
        assert_eq!(st, Mixed);
    }
}
