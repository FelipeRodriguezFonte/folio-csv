use csv::ByteRecord;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, collections::HashSet};

#[derive(Clone, Debug, Deserialize, Serialize, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Query {
    pub search: String,
    pub case_sensitive: bool,
    pub groups: Vec<Group>,
    pub mode: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Group {
    pub mode: String,
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Rule {
    pub column: usize,
    pub op: String,
    pub value: String,
    pub value2: String,
}

#[derive(Clone)]
pub struct Filter {
    search: Option<Regex>,
    groups: Vec<CompiledGroup>,
    mode: MatchMode,
    case_sensitive: bool,
}

#[derive(Clone, Copy)]
enum MatchMode {
    All,
    Any,
}

#[derive(Clone)]
struct CompiledGroup {
    mode: MatchMode,
    rules: Vec<CompiledRule>,
}

#[derive(Clone)]
enum CompiledRule {
    Text {
        column: usize,
        op: TextOp,
        value: String,
        folded: String,
    },
    Empty {
        column: usize,
        negated: bool,
    },
    Compare {
        column: usize,
        op: CompareOp,
        value: Scalar,
        value2: Option<Scalar>,
    },
    Regex {
        column: usize,
        regex: Regex,
    },
    Set {
        column: usize,
        negated: bool,
        values: HashSet<String>,
    },
}

#[derive(Clone, Copy)]
enum TextOp {
    Contains,
    NotContains,
    Eq,
    Exact,
    Neq,
    Starts,
    Ends,
}
#[derive(Clone, Copy)]
enum CompareOp {
    Gt,
    Gte,
    Lt,
    Lte,
    Between,
}
#[derive(Clone, Copy)]
enum Scalar {
    Integer(i128),
    Number(f64),
    Date(i128),
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        self.search.is_none() && self.groups.is_empty()
    }

    pub fn matches(&self, row: &ByteRecord) -> bool {
        if let Some(search) = &self.search {
            if !row
                .iter()
                .any(|field| std::str::from_utf8(field).is_ok_and(|s| search.is_match(s)))
            {
                return false;
            }
        }
        self.matches_fields(|col| row.get(col))
    }
    // Projected scans borrow slices directly from the input buffer. The same
    // comparison logic is used for fully decoded and projected records.
    pub(crate) fn matches_fields<'a>(
        &self,
        mut get: impl FnMut(usize) -> Option<&'a [u8]>,
    ) -> bool {
        if self.groups.is_empty() {
            return true;
        }
        let group = |g: &CompiledGroup| {
            let rule = |r: &CompiledRule| r.matches(&mut get, self.case_sensitive);
            match g.mode {
                MatchMode::All => g.rules.iter().all(rule),
                MatchMode::Any => g.rules.iter().any(rule),
            }
        };
        match self.mode {
            MatchMode::All => self.groups.iter().all(group),
            MatchMode::Any => self.groups.iter().any(group),
        }
    }
}

impl CompiledRule {
    fn matches<'a>(
        &self,
        mut get: impl FnMut(usize) -> Option<&'a [u8]>,
        case_sensitive: bool,
    ) -> bool {
        let field = match self {
            Self::Text { column, .. }
            | Self::Empty { column, .. }
            | Self::Compare { column, .. }
            | Self::Regex { column, .. }
            | Self::Set { column, .. } => get(*column),
        };
        let bytes = field.unwrap_or_default();
        let Ok(text) = std::str::from_utf8(bytes) else {
            return false;
        };
        match self {
            Self::Text {
                op, value, folded, ..
            } => {
                let hay = text;
                match op {
                    TextOp::Contains => {
                        if case_sensitive {
                            hay.contains(value)
                        } else {
                            hay.to_lowercase().contains(folded)
                        }
                    }
                    TextOp::NotContains => {
                        if case_sensitive {
                            !hay.contains(value)
                        } else {
                            !hay.to_lowercase().contains(folded)
                        }
                    }
                    TextOp::Exact => hay == value,
                    TextOp::Eq | TextOp::Neq => {
                        let equal = if case_sensitive {
                            hay == value
                        } else if hay.is_ascii() {
                            // A Unicode pattern such as K can lowercase to ASCII.
                            hay.eq_ignore_ascii_case(folded)
                        } else {
                            hay.to_lowercase() == *folded
                        };
                        equal == matches!(op, TextOp::Eq)
                    }
                    TextOp::Starts => {
                        if case_sensitive {
                            hay.starts_with(value)
                        } else {
                            hay.to_lowercase().starts_with(folded)
                        }
                    }
                    TextOp::Ends => {
                        if case_sensitive {
                            hay.ends_with(value)
                        } else {
                            hay.to_lowercase().ends_with(folded)
                        }
                    }
                }
            }
            Self::Empty { negated, .. } => {
                if *negated {
                    !text.is_empty()
                } else {
                    text.is_empty()
                }
            }
            Self::Regex { regex, .. } => regex.is_match(text),
            Self::Set {
                negated, values, ..
            } => {
                let found = if case_sensitive {
                    values.contains(text)
                } else {
                    values.contains(&text.to_lowercase())
                };
                found != *negated
            }
            Self::Compare {
                op, value, value2, ..
            } => parse_scalar(text)
                .and_then(|actual| {
                    compare_scalars(actual, *value).map(|ord| match op {
                        CompareOp::Gt => ord == Ordering::Greater,
                        CompareOp::Gte => ord != Ordering::Less,
                        CompareOp::Lt => ord == Ordering::Less,
                        CompareOp::Lte => ord != Ordering::Greater,
                        CompareOp::Between => value2
                            .and_then(|v2| compare_scalars(actual, v2))
                            .is_some_and(|hi| ord != Ordering::Less && hi != Ordering::Greater),
                    })
                })
                .unwrap_or(false),
        }
    }
}

pub fn compile(query: &Query, width: usize) -> Result<Filter, String> {
    let mode = parse_mode(&query.mode, "filtro")?;
    let search = if query.search.is_empty() {
        None
    } else {
        let pattern = regex::escape(&query.search);
        let flags = if query.case_sensitive {
            "(?s)"
        } else {
            "(?is)"
        };
        Some(
            Regex::new(&format!("{flags}{pattern}"))
                .map_err(|e| format!("Búsqueda no válida: {e}"))?,
        )
    };
    let mut groups = Vec::with_capacity(query.groups.len());
    for (gi, group) in query.groups.iter().enumerate() {
        let group_mode = parse_mode(&group.mode, &format!("grupo {}", gi + 1))?;
        let mut rules = Vec::with_capacity(group.rules.len());
        for (ri, rule) in group.rules.iter().enumerate() {
            if rule.column >= width {
                return Err(format!(
                    "La columna {} de la regla {} del grupo {} no existe (hay {} columnas)",
                    rule.column + 1,
                    ri + 1,
                    gi + 1,
                    width
                ));
            }
            let context = format!("regla {} del grupo {}", ri + 1, gi + 1);
            let folded = if query.case_sensitive {
                String::new()
            } else {
                rule.value.to_lowercase()
            };
            let compiled = match rule.op.as_str() {
                "contains" => CompiledRule::Text {
                    column: rule.column,
                    op: TextOp::Contains,
                    value: rule.value.clone(),
                    folded,
                },
                "notContains" => CompiledRule::Text {
                    column: rule.column,
                    op: TextOp::NotContains,
                    value: rule.value.clone(),
                    folded,
                },
                "exact" => CompiledRule::Text {
                    column: rule.column,
                    op: TextOp::Exact,
                    value: rule.value.clone(),
                    folded,
                },
                "eq" => CompiledRule::Text {
                    column: rule.column,
                    op: TextOp::Eq,
                    value: rule.value.clone(),
                    folded,
                },
                "neq" => CompiledRule::Text {
                    column: rule.column,
                    op: TextOp::Neq,
                    value: rule.value.clone(),
                    folded,
                },
                "starts" => CompiledRule::Text {
                    column: rule.column,
                    op: TextOp::Starts,
                    value: rule.value.clone(),
                    folded,
                },
                "ends" => CompiledRule::Text {
                    column: rule.column,
                    op: TextOp::Ends,
                    value: rule.value.clone(),
                    folded,
                },
                "empty" => CompiledRule::Empty {
                    column: rule.column,
                    negated: false,
                },
                "notEmpty" => CompiledRule::Empty {
                    column: rule.column,
                    negated: true,
                },
                "gt" | "gte" | "lt" | "lte" | "between" => {
                    let value = parse_scalar(&rule.value).ok_or_else(|| {
                        format!(
                            "Valor '{}' no es un número ni una fecha válida (AAAA-MM-DD o DD/MM/AAAA) en {context}",
                            rule.value
                        )
                    })?;
                    let op = match rule.op.as_str() {
                        "gt" => CompareOp::Gt,
                        "gte" => CompareOp::Gte,
                        "lt" => CompareOp::Lt,
                        "lte" => CompareOp::Lte,
                        _ => CompareOp::Between,
                    };
                    let value2 = if matches!(op, CompareOp::Between) {
                        Some(parse_scalar(&rule.value2).ok_or_else(|| {
                            format!(
                                "Segundo valor '{}' no es un número ni una fecha válida (AAAA-MM-DD o DD/MM/AAAA) en {context}",
                                rule.value2
                            )
                        })?)
                    } else {
                        None
                    };
                    if let Some(v2) = value2 {
                        if compare_scalars(value, v2) == Some(Ordering::Greater) {
                            return Err(format!(
                                "El primer límite supera al segundo en {context}."
                            ));
                        }
                        if compare_scalars(value, v2).is_none() {
                            return Err(format!(
                                "Los límites del intervalo deben ser del mismo tipo en {context}"
                            ));
                        }
                    }
                    CompiledRule::Compare {
                        column: rule.column,
                        op,
                        value,
                        value2,
                    }
                }
                "regex" => {
                    let pattern = if query.case_sensitive {
                        rule.value.clone()
                    } else {
                        format!("(?i){}", rule.value)
                    };
                    CompiledRule::Regex {
                        column: rule.column,
                        regex: Regex::new(&pattern)
                            .map_err(|e| format!("Regex no válida en {context}: {e}"))?,
                    }
                }
                "in" | "notIn" => {
                    let values = split_list(&rule.value)
                        .into_iter()
                        .map(|v| {
                            if query.case_sensitive {
                                v
                            } else {
                                v.to_lowercase()
                            }
                        })
                        .collect();
                    CompiledRule::Set {
                        column: rule.column,
                        negated: rule.op == "notIn",
                        values,
                    }
                }
                other => return Err(format!("Operador '{}' desconocido en {context}", other)),
            };
            rules.push(compiled);
        }
        groups.push(CompiledGroup {
            mode: group_mode,
            rules,
        });
    }
    Ok(Filter {
        search,
        groups,
        mode,
        case_sensitive: query.case_sensitive,
    })
}

fn parse_mode(mode: &str, context: &str) -> Result<MatchMode, String> {
    match mode {
        "" | "all" => Ok(MatchMode::All),
        "any" => Ok(MatchMode::Any),
        _ => Err(format!(
            "Modo '{}' no válido en {context}; use 'all' o 'any'",
            mode
        )),
    }
}

// Single-pass list splitter for `in` / `notIn`: splits on unescaped `|`,
// supports `\|` and `\\` without double-decoding, and trims padding around `|`.
pub(crate) fn split_list(input: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for c in input.chars() {
        if escaped {
            match c {
                '|' | '\\' => current.push(c),
                other => {
                    current.push('\\');
                    current.push(other);
                }
            }
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '|' {
            items.push(current.trim().to_owned());
            current.clear();
        } else {
            current.push(c);
        }
    }
    if escaped {
        current.push('\\');
    }
    items.push(current.trim().to_owned());
    items
}

// Los números aceptan punto o coma decimal, sin separadores de miles. Las fechas
// aceptan YYYY-MM-DD, DD/MM/YYYY o fecha/hora ISO con segundos, fracción y Z/offset.
fn parse_scalar(s: &str) -> Option<Scalar> {
    let s = s.trim();
    if let Some(date) = parse_date(s) {
        return Some(Scalar::Date(date));
    }
    if let Ok(n) = s.parse::<i128>() {
        return Some(Scalar::Integer(n));
    }
    decimal(s).map(Scalar::Number)
}

pub(crate) fn parse_date(s: &str) -> Option<i128> {
    parse_iso_date(s).or_else(|| parse_dmy_date(s))
}

pub(crate) fn parse_dmy_date(s: &str) -> Option<i128> {
    let b = s.as_bytes();
    if b.len() != 10 || b[2] != b'/' || b[5] != b'/' {
        return None;
    }
    let day = digits(&b[0..2])? as i64;
    let month = digits(&b[3..5])? as i64;
    let year = digits(&b[6..10])? as i64;
    civil_seconds(year, month, day).map(|secs| i128::from(secs) * 1_000_000_000)
}

fn civil_seconds(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=12).contains(&month) {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if day < 1 || day > days[(month - 1) as usize] {
        return None;
    }
    Some(civil_days(year, month, day) * 86400)
}

// Compare plain decimal strings exactly, without rounding long integers.
// Leading zero identifiers are intentionally kept as text.
pub(crate) fn canonical_decimal(s: &str) -> Option<String> {
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (whole, frac) = match unsigned.split_once([',', '.']) {
        Some((_, "")) => return None,
        Some(parts) => parts,
        None => (unsigned, ""),
    };
    let whole = if whole.is_empty() && !frac.is_empty() { "0" } else { whole };
    if whole.is_empty()
        || (whole.len() > 1 && whole.starts_with('0'))
        || !whole
            .bytes()
            .chain(frac.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let frac = frac.trim_end_matches('0');
    let sign = if s.starts_with('-') && (whole != "0" || !frac.is_empty()) {
        "-"
    } else {
        ""
    };
    Some(if frac.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{frac}")
    })
}

// A single comma is ambiguous. Callers must also see an unambiguous
// grouped value in the column before opting into this interpretation.
pub(crate) fn grouped_number(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    let mut chunks = raw.strip_prefix(['+', '-']).unwrap_or(raw).split(',');
    let first = chunks.next()?;
    if !raw.contains(',')
        || !(1..=3).contains(&first.len())
        || first.starts_with('0')
        || !first.bytes().all(|b| b.is_ascii_digit())
        || !chunks.all(|v| v.len() == 3 && v.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    decimal(&raw.replace(',', ""))
}

pub(crate) fn decimal(s: &str) -> Option<f64> {
    let s = s.trim();
    if let Some(i) = s.find(',') {
        if s.contains('.') {
            return None;
        }
        if s.len() <= 64 {
            let mut buf = [0; 64];
            buf[..s.len()].copy_from_slice(s.as_bytes());
            buf[i] = b'.';
            return std::str::from_utf8(&buf[..s.len()])
                .ok()?
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite());
        }
        return s
            .replace(',', ".")
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite());
    }
    s.parse::<f64>().ok().filter(|n| n.is_finite())
}

pub(crate) fn cmp_int_float(a: i128, b: f64) -> Ordering {
    if b >= 2.0_f64.powi(127) {
        return Ordering::Less;
    }
    if b < -2.0_f64.powi(127) {
        return Ordering::Greater;
    }
    a.cmp(&(b as i128))
        .then_with(|| 0.0f64.partial_cmp(&b.fract()).unwrap_or(Ordering::Equal))
}

fn compare_scalars(a: Scalar, b: Scalar) -> Option<Ordering> {
    match (a, b) {
        (Scalar::Integer(a), Scalar::Integer(b)) => Some(a.cmp(&b)),
        (Scalar::Integer(a), Scalar::Number(b)) => Some(cmp_int_float(a, b)),
        (Scalar::Number(a), Scalar::Integer(b)) => Some(cmp_int_float(b, a).reverse()),
        (Scalar::Number(a), Scalar::Number(b)) => a.partial_cmp(&b),
        (Scalar::Date(a), Scalar::Date(b)) => Some(a.cmp(&b)),
        _ => None,
    }
}

fn parse_iso_date(s: &str) -> Option<i128> {
    let b = s.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let year = digits(&b[0..4])? as i64;
    let month = digits(&b[5..7])? as i64;
    let day = digits(&b[8..10])? as i64;
    let mut seconds = civil_seconds(year, month, day)?;
    if b.len() == 10 {
        return Some(i128::from(seconds) * 1_000_000_000);
    }
    if b.len() < 19 || !matches!(b[10], b'T' | b't' | b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let h = digits(&b[11..13])? as i64;
    let m = digits(&b[14..16])? as i64;
    let sec = digits(&b[17..19])? as i64;
    if h > 23 || m > 59 || sec > 59 {
        return None;
    }
    seconds += h * 3600 + m * 60 + sec;
    let mut nanos = 0i128;
    let mut i = 19;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        for j in 0..9 {
            nanos = nanos * 10
                + i128::from(if j < i - start {
                    b[start + j] - b'0'
                } else {
                    0
                });
        }
        if i == start {
            return None;
        }
    }
    if i < b.len() {
        if b[i].eq_ignore_ascii_case(&b'Z') {
            i += 1;
        } else if b[i] == b'+' || b[i] == b'-' {
            let sign = if b[i] == b'+' { 1 } else { -1 };
            i += 1;
            let oh = digits(b.get(i..i + 2)?)? as i64;
            i += 2;
            if b.get(i) == Some(&b':') {
                i += 1;
            }
            let om = digits(b.get(i..i + 2)?)? as i64;
            i += 2;
            if oh > 23 || om > 59 {
                return None;
            }
            seconds -= sign * (oh * 3600 + om * 60);
        } else {
            return None;
        }
    }
    if i == b.len() {
        Some(i128::from(seconds) * 1_000_000_000 + nanos)
    } else {
        None
    }
}

fn digits(b: &[u8]) -> Option<u32> {
    if b.iter().all(u8::is_ascii_digit) {
        std::str::from_utf8(b).ok()?.parse().ok()
    } else {
        None
    }
}

fn civil_days(y: i64, m: i64, d: i64) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(fields: &[&str]) -> ByteRecord {
        fields.iter().collect()
    }
    fn rule(op: &str, value: &str) -> Rule {
        Rule {
            column: 0,
            op: op.into(),
            value: value.into(),
            value2: String::new(),
        }
    }

    #[test]
    fn defaults_and_search_groups_are_anded() {
        let q = Query {
            search: "CAFÉ".into(),
            groups: vec![Group {
                rules: vec![rule("contains", "x")],
                ..Default::default()
            }],
            ..Default::default()
        };
        let f = compile(&q, 1).unwrap();
        assert!(f.matches(&row(&["café x"])));
        assert!(f.matches(&row(&["x café"])));
        assert!(!f.matches(&row(&["solo café"])));
        assert!(compile(&Query::default(), 0).unwrap().is_empty());
    }

    #[test]
    fn group_modes_and_case_insensitive_unicode() {
        let q = Query {
            groups: vec![Group {
                mode: "any".into(),
                rules: vec![rule("contains", "é"), rule("starts", "NO")],
            }],
            ..Default::default()
        };
        let f = compile(&q, 1).unwrap();
        assert!(f.matches(&row(&["Éclair"])));
        assert!(f.matches(&row(&["norte"])));
        assert!(!f.matches(&row(&["abc"])));
    }

    #[test]
    fn edge6_unicode_equality_is_symmetric_for_ascii_cells() {
        for (text, pattern) in [("K", "K"), ("K", "k"), ("kelvin", "KELVIN")] {
            for (op, expected) in [("eq", true), ("neq", false)] {
                let mut q = Query {
                    groups: vec![Group {
                        rules: vec![rule(op, pattern)],
                        ..Default::default()
                    }],
                    ..Default::default()
                };
                assert_eq!(compile(&q, 1).unwrap().matches(&row(&[text])), expected);
                q.case_sensitive = true;
                assert_eq!(compile(&q, 1).unwrap().matches(&row(&[text])), !expected);
            }
        }
    }

    #[test]
    fn numeric_comma_and_iso_dates() {
        let mut q = Query {
            groups: vec![Group {
                rules: vec![rule("gte", "2,5")],
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(compile(&q, 1).unwrap().matches(&row(&["2.5"])));
        assert!(compile(&q, 1).unwrap().matches(&row(&["3,1"])));
        q.groups[0].rules[0] = rule("between", "2024-02-29");
        q.groups[0].rules[0].value2 = "2024-03-01T01:00:00+01:00".into();
        assert!(compile(&q, 1).unwrap().matches(&row(&["2024-03-01"])));
        q.groups[0].rules[0].value = "2023-02-29".into();
        assert!(compile(&q, 1).is_err());
    }

    #[test]
    fn regex_sets_empty_and_clear_errors() {
        let mut q = Query {
            groups: vec![Group {
                rules: vec![rule("regex", "^a.+")],
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(compile(&q, 1).unwrap().matches(&row(&["abc"])));
        q.groups[0].rules[0] = rule("in", "a|b");
        assert!(compile(&q, 1).unwrap().matches(&row(&["B"])));
        q.groups[0].rules[0] = rule("empty", "");
        assert!(compile(&q, 1).unwrap().matches(&row(&[""])));
        q.groups[0].rules[0] = rule("bogus", "");
        assert!(compile(&q, 1).err().unwrap().contains("desconocido"));
        q.groups[0].rules[0] = rule("eq", "");
        q.groups[0].rules[0].column = 2;
        assert!(compile(&q, 1).err().unwrap().contains("columna"));
    }

    #[test]
    fn dmy_dates_compare_with_iso_and_reject_invalid_calendar_and_codes() {
        let q = Query {
            groups: vec![Group {
                rules: vec![Rule {
                    column: 0,
                    op: "between".into(),
                    value: "29/02/2024".into(),
                    value2: "2024-03-02".into(),
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let f = compile(&q, 1).unwrap();
        assert!(f.matches(&row(&["29/02/2024"])));
        assert!(f.matches(&row(&["01/03/2024"])));
        assert!(f.matches(&row(&["2024-03-01"])));
        assert!(!f.matches(&row(&["28/02/2024"])));
        assert!(!f.matches(&row(&["ES/MA/0001"])));
        for bad in ["29/02/2023", "31/04/2024", "00/05/2024", "ES/MA/0001", "99/99/9999"] {
            let bad_q = Query {
                groups: vec![Group {
                    rules: vec![rule("gte", bad)],
                    ..Default::default()
                }],
                ..Default::default()
            };
            assert!(compile(&bad_q, 1).is_err(), "should reject {bad}");
        }
    }

    #[test]
    fn in_list_single_pass_escapes_and_trims_without_double_decoding() {
        assert_eq!(split_list(" Madrid | Bilbao "), vec!["Madrid", "Bilbao"]);
        assert_eq!(split_list(r"a\|b | c"), vec!["a|b", "c"]);
        // Single pass: `\\` becomes literal `\`, then unescaped `|` splits.
        assert_eq!(split_list(r"a\\|b"), vec![r"a\", "b"]);
        assert_eq!(split_list(r"a\\\|b"), vec![r"a\|b"]);
        assert_eq!(split_list(r"C:\dir\file|otro"), vec![r"C:\dir\file", "otro"]);
        assert_eq!(split_list(r"fin\"), vec![r"fin\"]);

        let q = Query {
            groups: vec![Group {
                rules: vec![rule("in", r" Madrid | a\|b | x\\|y ")],
                ..Default::default()
            }],
            ..Default::default()
        };
        let f = compile(&q, 1).unwrap();
        assert!(f.matches(&row(&["madrid"])));
        assert!(f.matches(&row(&["A|B"])));
        assert!(f.matches(&row(&[r"x\"])));
        assert!(f.matches(&row(&["y"])));
        assert!(!f.matches(&row(&[" Madrid "])));
        assert!(!f.matches(&row(&[r"x\|y"])));
    }
}
