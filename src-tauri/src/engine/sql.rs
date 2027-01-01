//! Read-only SQL query engine over open Folio CSV documents.
//! Supports SELECT [DISTINCT], FROM, INNER/LEFT/RIGHT/FULL JOIN (hash join for
//! equi-predicates, bounded nested-loop otherwise), WHERE, GROUP BY, HAVING,
//! ORDER BY (alias, ordinal, or expression), LIMIT/OFFSET, CASE WHEN, scalar &
//! aggregate functions, O(n·m) iterative LIKE/ILIKE, cancellation, and atomic
//! streaming CSV/TSV/JSON/JSONL export.
use super::*;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::time::Instant;
use tempfile::NamedTempFile;

pub const MAX_SQL_DEPTH: usize = 64;
pub const MAX_SQL_NODES: usize = 1_024;
pub const SQL_UI_ROW_CAP: usize = 5_000;
pub const SQL_MAX_ROWS: usize = 500_000;
const MAX_JOIN_PROBES: usize = 5_000_000;
const MAX_LIKE_OPS: usize = 2_000_000;

/// An open document exposed as a SQL table.
pub struct SqlSource {
    pub id: u32,
    pub name: String,
    pub doc: Arc<Document>,
}

/// Metadata shown in the SQL console UI.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlTableInfo {
    pub id: u32,
    pub name: String,
    pub alias: String,
    pub columns: Vec<String>,
    pub rows: u64,
    pub row_limit: usize,
}

/// Result returned to the UI (rows capped at `SQL_UI_ROW_CAP`).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub total_rows: u64,
    pub truncated: bool,
    pub elapsed_ms: u64,
}

struct CancelGuard<'a> {
    sources: &'a [SqlSource],
    tokens: Vec<u64>,
}

impl<'a> CancelGuard<'a> {
    fn start(sources: &'a [SqlSource]) -> Self {
        let mut tokens = Vec::with_capacity(sources.len());
        for (i, s) in sources.iter().enumerate() {
            if i == 0 {
                tokens.push(s.doc.start());
            } else {
                tokens.push(s.doc.generation.load(Relaxed));
            }
        }
        Self { sources, tokens }
    }

    fn check(&self) -> Result<()> {
        for (s, &tok) in self.sources.iter().zip(&self.tokens) {
            s.doc.active(tok)?;
        }
        Ok(())
    }
}

// ---------- Alias normalization & public table listing ----------

fn normalize_alias(name: &str) -> String {
    let trimmed = name.trim();
    let bytes = trimmed.as_bytes();
    let no_gz = if bytes.len() >= 3 && bytes[bytes.len() - 3..].eq_ignore_ascii_case(b".gz") {
        &trimmed[..trimmed.len() - 3]
    } else {
        trimmed
    };
    let stem = no_gz
        .rsplit_once('.')
        .map_or(no_gz, |(left, _)| if left.is_empty() { no_gz } else { left });
    let mut out = String::with_capacity(stem.len());
    let mut prev_us = false;
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_us = false;
        } else if !prev_us && !out.is_empty() {
            out.push('_');
            prev_us = true;
        }
    }
    let out = out.trim_matches('_').to_owned();
    if out.is_empty() {
        "tabla".into()
    } else if out.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
        format!("t_{out}")
    } else {
        out
    }
}

fn assign_aliases(sources: &[SqlSource]) -> Vec<String> {
    let mut used: HashSet<String> = HashSet::new();
    let mut aliases = Vec::with_capacity(sources.len());
    for s in sources {
        let base = normalize_alias(&s.name);
        let mut candidate = base.clone();
        let mut n = 2usize;
        while used.contains(&candidate) {
            candidate = format!("{base}_{n}");
            n += 1;
        }
        used.insert(candidate.clone());
        aliases.push(candidate);
    }
    aliases
}

pub fn list_sql_tables(sources: &[SqlSource]) -> Vec<SqlTableInfo> {
    let aliases = assign_aliases(sources);
    sources
        .iter()
        .zip(aliases)
        .map(|(s, alias)| {
            let info = s.doc.info();
            SqlTableInfo {
                id: s.id,
                name: s.name.clone(),
                alias,
                columns: info.columns.into_iter().map(|c| c.name).collect(),
                rows: info.status.total,
                row_limit: SQL_MAX_ROWS,
            }
        })
        .collect()
}

// ---------- Value representation & strict total ordering ----------

#[derive(Clone, Debug)]
enum Val {
    Null,
    Bool(bool),
    Num(f64),
    Text(String),
}

impl Val {
    fn from_cell(s: &str) -> Self {
        if s.is_empty() {
            Self::Null
        } else {
            Self::Text(s.to_owned())
        }
    }

    fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    fn is_truthy(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Num(n) => *n != 0.0 && n.is_finite(),
            _ => false,
        }
    }

    fn as_num(&self) -> Option<f64> {
        match self {
            Self::Num(n) => n.is_finite().then_some(*n),
            Self::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            Self::Text(s) => parse_sql_number(s),
            Self::Null => None,
        }
    }

    fn as_text(&self) -> String {
        match self {
            Self::Null => String::new(),
            Self::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
            Self::Num(n) => format_num(*n),
            Self::Text(s) => s.clone(),
        }
    }

    fn frame_into(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("N;"),
            Self::Bool(b) => out.push_str(if *b { "B1;" } else { "B0;" }),
            Self::Num(n) => {
                let v = if *n == 0.0 { 0.0 } else { *n };
                let s = format_num(v);
                let _ = write!(out, "D{}:{s};", s.len());
            }
            Self::Text(s) => {
                if let Some(d) = filter::parse_date(s.trim()) {
                    let _ = write!(out, "T{d};");
                } else if let Some(n) = parse_canonical_number_for_key(s) {
                    let _ = write!(out, "D{}:{n};", n.len());
                } else {
                    let _ = write!(out, "S{}:{s};", s.len());
                }
            }
        }
    }

    // Hash candidates broadly and
    // verify the ON predicate before marking either row as matched.
    fn frame_join_candidate(&self, out: &mut String) {
        let number = match self {
            Self::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            Self::Text(s) if s.eq_ignore_ascii_case("true") => Some(1.0),
            Self::Text(s) if s.eq_ignore_ascii_case("false") => Some(0.0),
            Self::Text(s) => parse_sql_number(s),
            _ => None,
        };
        if let Some(n) = number {
            Self::Num(n).frame_into(out);
        } else {
            self.frame_into(out);
        }
    }

    fn frame_distinct(&self, out: &mut String) {
        if let Val::Text(s) = self {
            let _ = write!(out, "S{}:{s};", s.len());
        } else {
            self.frame_into(out);
        }
    }
}

fn format_num(n: f64) -> String {
    if !n.is_finite() {
        return String::new();
    }
    let v = if n == 0.0 { 0.0 } else { n };
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{:.0}", v)
    } else {
        format!("{v}")
    }
}

/// Parses Spanish-comma or dot decimals while rejecting trailing separators (`"1."`, `"1,"`).
fn parse_sql_number(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() || s.ends_with('.') || s.ends_with(',') {
        return None;
    }
    filter::decimal(s)
}

/// Only treats plain numbers (without leading-zero IDs like `"001"` and without
/// >15-digit integer IDs that would lose precision in `f64`) as canonical numeric keys.
fn parse_canonical_number_for_key(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.ends_with('.') || s.ends_with(',') || s.starts_with('+') {
        return None;
    }
    let unsigned = s.strip_prefix('-').unwrap_or(s);
    if unsigned.len() > 1
        && unsigned.starts_with('0')
        && !unsigned.starts_with("0.")
        && !unsigned.starts_with("0,")
    {
        return None;
    }
    if s.contains('.') && s.contains(',') {
        return None;
    }
    let (whole, frac) = match unsigned.split_once([',', '.']) {
        Some(("", _)) | Some((_, "")) => return None,
        Some(parts) => parts,
        None => (unsigned, ""),
    };
    if !whole
        .bytes()
        .chain(frac.bytes())
        .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let sig_digits = whole.trim_start_matches('0').len() + frac.trim_end_matches('0').len();
    if sig_digits > 15 {
        return None;
    }
    let n = filter::decimal(s)?;
    Some(format_num(n))
}

fn comparable_number(raw: &str) -> Option<f64> {
    let t = raw.trim().trim_start_matches(['+', '-']);
    if t.starts_with('0') && t.as_bytes().get(1).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let n = parse_sql_number(raw)?;
    if t.len() > 15 && t.bytes().all(|b| b.is_ascii_digit())
        && filter::canonical_decimal(raw.trim()) != filter::canonical_decimal(&n.to_string())
    {
        return None;
    }
    Some(n)
}

/// Strict total ordering key (prevents non-transitive cycles in `slice::sort_by`).
enum OrderKey<'a> {
    Integer(i128),
    Bool(bool),
    Num(f64),
    Date(i128),
    Text(&'a str),
}

impl<'a> OrderKey<'a> {
    fn from_val(v: &'a Val) -> Option<Self> {
        match v {
            Val::Null => None,
            Val::Bool(b) => Some(Self::Bool(*b)),
            Val::Num(n) if n.is_finite() => Some(Self::Num(if *n == 0.0 { 0.0 } else { *n })),
            Val::Num(_) => None,
            Val::Text(s) => {
                if let Some(d) = filter::parse_date(s.trim()) {
                    return Some(Self::Date(d));
                }
                let t = s.trim();
                if let Ok(i) = t.parse::<i128>() {
                    if i.to_string() == t {
                        return Some(Self::Integer(i));
                    }
                }
                if let Some(n) = comparable_number(t) {
                    return Some(Self::Num(if n == 0.0 { 0.0 } else { n }));
                }
                Some(Self::Text(s.as_str()))
            }
        }
    }

    fn rank(&self) -> u8 {
        match self {
            Self::Bool(_) => 0,
            Self::Num(_) | Self::Integer(_) => 1,
            Self::Date(_) => 2,
            Self::Text(_) => 3,
        }
    }

    fn cmp_total(&self, other: &Self) -> Ordering {
        self.rank()
            .cmp(&other.rank())
            .then_with(|| match (self, other) {
                (Self::Bool(a), Self::Bool(b)) => a.cmp(b),
                (Self::Integer(a), Self::Integer(b)) => a.cmp(b),
                (Self::Integer(a), Self::Num(b)) => filter::cmp_int_float(*a, *b),
                (Self::Num(a), Self::Integer(b)) => filter::cmp_int_float(*b, *a).reverse(),
                (Self::Num(a), Self::Num(b)) => a.total_cmp(b),
                (Self::Date(a), Self::Date(b)) => a.cmp(b),
                (Self::Text(a), Self::Text(b)) => a.cmp(b),
                _ => Ordering::Equal,
            })
    }
}

/// SQL comparison semantics for `=`, `<`, `<=`, `>`, `>=`, `IN`, `BETWEEN`, `CASE`.
fn cmp_vals(a: &Val, b: &Val) -> Option<Ordering> {
    match (a, b) {
        (Val::Null, _) | (_, Val::Null) => None,
        (Val::Num(x), Val::Num(y)) => x.partial_cmp(y),
        (Val::Num(_), Val::Text(_)) | (Val::Text(_), Val::Num(_)) => {
            Some(cmp_vals_order(a, b, false))
        }
        (Val::Num(x), Val::Bool(y)) => x.partial_cmp(&if *y { 1.0 } else { 0.0 }),
        (Val::Bool(x), Val::Num(y)) => (if *x { 1.0 } else { 0.0 }).partial_cmp(y),
        (Val::Bool(x), Val::Bool(y)) => Some(x.cmp(y)),
        (Val::Text(_), Val::Text(_)) => Some(cmp_vals_order(a, b, false)),
        (Val::Text(s), Val::Bool(b)) | (Val::Bool(b), Val::Text(s))
            if s.eq_ignore_ascii_case(if *b { "true" } else { "false" }) =>
        {
            Some(Ordering::Equal)
        }
        _ => Some(a.as_text().cmp(&b.as_text())),
    }
}

/// Strict total order for `ORDER BY`, `MIN`, `MAX`: NULL last in ASC, first in DESC.
fn cmp_vals_order(a: &Val, b: &Val, desc: bool) -> Ordering {
    match (OrderKey::from_val(a), OrderKey::from_val(b)) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => if desc { Ordering::Less } else { Ordering::Greater },
        (Some(_), None) => if desc { Ordering::Greater } else { Ordering::Less },
        (Some(ka), Some(kb)) => {
            let ord = ka.cmp_total(&kb);
            if desc { ord.reverse() } else { ord }
        }
    }
}

// ---------- Precompiled O(n·m) iterative LIKE / ILIKE ----------

#[derive(Clone, Copy, Debug)]
enum LikePat {
    Any,
    One,
    Lit(char),
}

#[derive(Clone, Debug)]
struct CompiledLike {
    pat: Vec<LikePat>,
    insensitive: bool,
}

impl CompiledLike {
    fn compile(pattern: &str, escape: Option<char>, insensitive: bool) -> Result<Self> {
        let eff_escape = if insensitive {
            escape.and_then(|c| c.to_lowercase().next())
        } else {
            escape
        };
        let raw_p: Vec<char> = if insensitive {
            pattern.to_lowercase().chars().collect()
        } else {
            pattern.chars().collect()
        };
        let mut pat = Vec::with_capacity(raw_p.len());
        let mut i = 0;
        while i < raw_p.len() {
            let c = raw_p[i];
            if eff_escape == Some(c) {
                if i + 1 >= raw_p.len() {
                    return Err(
                        "Carácter de escape al final del patrón LIKE sin carácter siguiente.".into(),
                    );
                }
                pat.push(LikePat::Lit(raw_p[i + 1]));
                i += 2;
            } else if c == '%' {
                if !matches!(pat.last(), Some(LikePat::Any)) {
                    pat.push(LikePat::Any);
                }
                i += 1;
            } else if c == '_' {
                pat.push(LikePat::One);
                i += 1;
            } else {
                pat.push(LikePat::Lit(c));
                i += 1;
            }
        }
        Ok(Self { pat, insensitive })
    }

    fn matches(&self, text: &str) -> Result<bool> {
        let t: Vec<char> = if self.insensitive {
            text.to_lowercase().chars().collect()
        } else {
            text.chars().collect()
        };
        let m = self.pat.len();
        if t.len().saturating_mul(m) > MAX_LIKE_OPS {
            return Err("El patrón LIKE supera el coste máximo permitido sobre una celda.".into());
        }
        let mut prev = vec![false; m + 1];
        let mut curr = vec![false; m + 1];
        prev[0] = true;
        for j in 1..=m {
            prev[j] = matches!(self.pat[j - 1], LikePat::Any) && prev[j - 1];
        }
        for &tc in &t {
            curr[0] = false;
            for j in 1..=m {
                curr[j] = match self.pat[j - 1] {
                    LikePat::Any => prev[j] || curr[j - 1],
                    LikePat::One => prev[j - 1],
                    LikePat::Lit(pc) => prev[j - 1] && tc == pc,
                };
            }
            std::mem::swap(&mut prev, &mut curr);
        }
        Ok(prev[m])
    }
}

fn extract_date_parts(s: &str) -> Option<(i32, i32, i32)> {
    let days = filter::parse_date(s.trim())?.div_euclid(86_400_000_000_000);
    let (year, month, day) = super::formula::days_to_ymd(days);
    Some((year as i32, month as i32, day as i32))
}

// ---------- Lexer ----------

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Word(String),
    Quoted(String),
    Str(String),
    Num(String),
    Star,
    Comma,
    Dot,
    Semi,
    LParen,
    RParen,
    Plus,
    Minus,
    Slash,
    Percent,
    Concat,
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
    Eof,
}

fn lex(input: &str) -> Result<Vec<Tok>> {
    let mut tokens = Vec::new();
    let mut chars = input.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        if c == '-' {
            let mut look = chars.clone();
            look.next();
            if look.peek() == Some(&'-') {
                chars.next();
                chars.next();
                for ch in chars.by_ref() {
                    if ch == '\n' {
                        break;
                    }
                }
                continue;
            }
        }
        if c == '/' {
            let mut look = chars.clone();
            look.next();
            if look.peek() == Some(&'*') {
                chars.next();
                chars.next();
                let mut closed = false;
                while let Some(ch) = chars.next() {
                    if ch == '*' && chars.peek() == Some(&'/') {
                        chars.next();
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    return Err("Comentario /* sin cerrar en la consulta SQL.".into());
                }
                continue;
            }
        }
        match c {
            '*' => {
                chars.next();
                tokens.push(Tok::Star);
            }
            ',' => {
                chars.next();
                tokens.push(Tok::Comma);
            }
            '.' => {
                chars.next();
                tokens.push(Tok::Dot);
            }
            ';' => {
                chars.next();
                tokens.push(Tok::Semi);
            }
            '(' => {
                chars.next();
                tokens.push(Tok::LParen);
            }
            ')' => {
                chars.next();
                tokens.push(Tok::RParen);
            }
            '+' => {
                chars.next();
                tokens.push(Tok::Plus);
            }
            '-' => {
                chars.next();
                tokens.push(Tok::Minus);
            }
            '/' => {
                chars.next();
                tokens.push(Tok::Slash);
            }
            '%' => {
                chars.next();
                tokens.push(Tok::Percent);
            }
            '=' => {
                chars.next();
                tokens.push(Tok::Eq);
            }
            '|' => {
                chars.next();
                if chars.peek() == Some(&'|') {
                    chars.next();
                    tokens.push(Tok::Concat);
                } else {
                    return Err("Carácter '|' inesperado; usa '||' para concatenar.".into());
                }
            }
            '!' => {
                chars.next();
                if chars.peek() == Some(&'=') {
                    chars.next();
                    tokens.push(Tok::Neq);
                } else {
                    return Err("Carácter '!' inesperado; usa '!=' o '<>'.".into());
                }
            }
            '<' => {
                chars.next();
                if chars.peek() == Some(&'=') {
                    chars.next();
                    tokens.push(Tok::Lte);
                } else if chars.peek() == Some(&'>') {
                    chars.next();
                    tokens.push(Tok::Neq);
                } else {
                    tokens.push(Tok::Lt);
                }
            }
            '>' => {
                chars.next();
                if chars.peek() == Some(&'=') {
                    chars.next();
                    tokens.push(Tok::Gte);
                } else {
                    tokens.push(Tok::Gt);
                }
            }
            '\'' => {
                chars.next();
                let mut s = String::new();
                let mut closed = false;
                while let Some(ch) = chars.next() {
                    if ch == '\'' {
                        if chars.peek() == Some(&'\'') {
                            chars.next();
                            s.push('\'');
                        } else {
                            closed = true;
                            break;
                        }
                    } else {
                        s.push(ch);
                    }
                }
                if !closed {
                    return Err("Literal de texto sin cerrar.".into());
                }
                tokens.push(Tok::Str(s));
            }
            '"' | '`' => {
                let q = chars.next().unwrap();
                let mut s = String::new();
                let mut closed = false;
                while let Some(ch) = chars.next() {
                    if ch == q {
                        if chars.peek() == Some(&q) {
                            chars.next();
                            s.push(q);
                        } else {
                            closed = true;
                            break;
                        }
                    } else {
                        s.push(ch);
                    }
                }
                if !closed || s.is_empty() {
                    return Err("Identificador entrecomillado no válido.".into());
                }
                tokens.push(Tok::Quoted(s));
            }
            '[' => {
                chars.next();
                let mut s = String::new();
                let mut closed = false;
                while let Some(ch) = chars.next() {
                    if ch == '\\' {
                        let Some(esc) = chars.next() else {
                            return Err("Escape incompleto en identificador [...].".into());
                        };
                        if matches!(esc, ']' | '\\') {
                            s.push(esc);
                        } else {
                            s.push('\\');
                            s.push(esc);
                        }
                    } else if ch == ']' {
                        closed = true;
                        break;
                    } else {
                        s.push(ch);
                    }
                }
                if !closed || s.is_empty() {
                    return Err("Identificador [columna] no válido.".into());
                }
                tokens.push(Tok::Quoted(s));
            }
            '0'..='9' => {
                let mut s = String::new();
                while let Some(&ch) = chars.peek() {
                    if ch.is_ascii_digit() {
                        s.push(ch);
                        chars.next();
                    } else {
                        break;
                    }
                }
                if chars.peek() == Some(&'.') {
                    let mut look = chars.clone();
                    look.next();
                    if look.peek().is_some_and(char::is_ascii_digit) {
                        s.push(chars.next().unwrap());
                        while let Some(&ch) = chars.peek() {
                            if ch.is_ascii_digit() {
                                s.push(ch);
                                chars.next();
                            } else {
                                break;
                            }
                        }
                    }
                }
                if chars.peek().is_some_and(|ch| matches!(ch, 'e' | 'E')) {
                    let mut look = chars.clone();
                    look.next();
                    let next_sign = look.peek().is_some_and(|ch| matches!(ch, '+' | '-'));
                    if next_sign {
                        look.next();
                    }
                    if look.peek().is_some_and(char::is_ascii_digit) {
                        s.push(chars.next().unwrap());
                        if next_sign {
                            s.push(chars.next().unwrap());
                        }
                        while let Some(&ch) = chars.peek() {
                            if ch.is_ascii_digit() {
                                s.push(ch);
                                chars.next();
                            } else {
                                break;
                            }
                        }
                    }
                }
                tokens.push(Tok::Num(s));
            }
            ch if ch.is_alphabetic() || ch == '_' => {
                let mut s = String::new();
                while let Some(&nc) = chars.peek() {
                    if nc.is_alphanumeric() || nc == '_' {
                        s.push(nc);
                        chars.next();
                    } else {
                        break;
                    }
                }
                tokens.push(Tok::Word(s));
            }
            other => {
                return Err(format!("Carácter no válido en SQL: '{other}'."));
            }
        }
    }
    tokens.push(Tok::Eof);
    Ok(tokens)
}

// ---------- AST ----------

#[derive(Clone, Debug)]
struct SelectStmt {
    distinct: bool,
    items: Vec<SelectItem>,
    from: TableFactor,
    joins: Vec<JoinClause>,
    where_expr: Option<Expr>,
    group_by: Vec<Expr>,
    having: Option<Expr>,
    order_by: Vec<OrderItem>,
    limit: Option<usize>,
    offset: usize,
}

#[derive(Clone, Debug)]
enum SelectItem {
    All,
    TableAll(String),
    Expr { expr: Expr, alias: Option<String> },
}

#[derive(Clone, Debug)]
struct TableFactor {
    name: String,
    alias: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JoinType {
    Inner,
    Left,
    Right,
    Full,
}

#[derive(Clone, Debug)]
struct JoinClause {
    kind: JoinType,
    table: TableFactor,
    on: Expr,
}

#[derive(Clone, Debug)]
struct OrderItem {
    expr: Expr,
    desc: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BinOp {
    Or,
    And,
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
    Concat,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
}

#[derive(Clone, Debug)]
enum Expr {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    ExactInt(String),
    Col { table: Option<String>, name: String },
    ResolvedCol(usize),
    Star,
    Unary { neg: bool, expr: Box<Expr> },
    Not(Box<Expr>),
    Binary { op: BinOp, left: Box<Expr>, right: Box<Expr> },
    IsNull { expr: Box<Expr>, negated: bool },
    Like {
        expr: Box<Expr>,
        pattern: Box<Expr>,
        compiled: Option<CompiledLike>,
        escape: Option<char>,
        negated: bool,
        insensitive: bool,
    },
    InList { expr: Box<Expr>, list: Vec<Expr>, negated: bool },
    Between { expr: Box<Expr>, low: Box<Expr>, high: Box<Expr>, negated: bool },
    Case {
        operand: Option<Box<Expr>>,
        whens: Vec<(Expr, Expr)>,
        else_expr: Option<Box<Expr>>,
    },
    Func { name: String, distinct: bool, args: Vec<Expr> },
}

// ---------- Parser ----------

struct Parser {
    tokens: Vec<Tok>,
    pos: usize,
    depth: usize,
    nodes: usize,
}

const SQL_WRITE_KEYWORDS: &[&str] = &[
    "INSERT", "UPDATE", "DELETE", "DROP", "ALTER", "CREATE", "REPLACE", "TRUNCATE", "ATTACH",
    "PRAGMA", "MERGE", "GRANT", "REVOKE",
];

const RESERVED_CLAUSE_WORDS: &[&str] = &[
    "FROM", "WHERE", "GROUP", "HAVING", "ORDER", "LIMIT", "OFFSET", "JOIN", "INNER", "LEFT",
    "RIGHT", "FULL", "OUTER", "CROSS", "ON", "UNION", "INTERSECT", "EXCEPT", "WHEN", "THEN",
    "ELSE", "END", "AND", "OR", "ASC", "DESC",
];

impl Parser {
    fn new(tokens: Vec<Tok>) -> Self {
        Self {
            tokens,
            pos: 0,
            depth: 0,
            nodes: 0,
        }
    }

    fn peek(&self) -> &Tok {
        self.tokens.get(self.pos).unwrap_or(&Tok::Eof)
    }

    fn advance(&mut self) -> Tok {
        let tok = self.peek().clone();
        if self.pos < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Tok::Word(w) if w.eq_ignore_ascii_case(kw))
    }

    fn eat_kw(&mut self, kw: &str) -> bool {
        if self.is_kw(kw) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect_kw(&mut self, kw: &str) -> Result<()> {
        if self.eat_kw(kw) {
            Ok(())
        } else {
            Err(format!("Se esperaba la palabra clave {kw}."))
        }
    }

    fn eat_tok(&mut self, expected: &Tok) -> bool {
        if self.peek() == expected {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect_tok(&mut self, expected: &Tok, msg: &str) -> Result<()> {
        if self.eat_tok(expected) {
            Ok(())
        } else {
            Err(msg.into())
        }
    }

    fn enter(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > MAX_SQL_DEPTH {
            return Err("La consulta SQL supera la profundidad máxima de anidamiento (64).".into());
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    fn add_node(&mut self) -> Result<()> {
        self.nodes += 1;
        if self.nodes > MAX_SQL_NODES {
            return Err(format!(
                "La consulta SQL supera el máximo de {MAX_SQL_NODES} nodos de expresión."
            ));
        }
        Ok(())
    }

    fn parse_ident(&mut self, msg: &str) -> Result<String> {
        match self.advance() {
            Tok::Word(w) | Tok::Quoted(w) => Ok(w),
            _ => Err(msg.into()),
        }
    }

    fn parse_opt_alias(&mut self) -> Result<Option<String>> {
        if self.eat_kw("AS") {
            return Ok(Some(self.parse_ident("Se esperaba un alias tras AS.")?));
        }
        match self.peek() {
            Tok::Quoted(q) => {
                let s = q.clone();
                self.advance();
                Ok(Some(s))
            }
            Tok::Word(w) if !RESERVED_CLAUSE_WORDS.iter().any(|k| w.eq_ignore_ascii_case(k)) => {
                let s = w.clone();
                self.advance();
                Ok(Some(s))
            }
            _ => Ok(None),
        }
    }

    fn parse_nonneg_int(&mut self, label: &str) -> Result<usize> {
        match self.advance() {
            Tok::Num(s) => s
                .parse::<usize>()
                .map_err(|_| format!("Valor entero no válido para {label}: {s}.")),
            _ => Err(format!("Se esperaba un entero no negativo tras {label}.")),
        }
    }

    fn parse_stmt(&mut self) -> Result<SelectStmt> {
        if let Tok::Word(w) = self.peek() {
            let up = w.to_ascii_uppercase();
            if SQL_WRITE_KEYWORDS.contains(&up.as_str()) {
                return Err(format!(
                    "El motor SQL es de solo lectura: no se permite {up}."
                ));
            }
            if up != "SELECT" {
                return Err(format!(
                    "Solo se admiten consultas SELECT (se encontró {up})."
                ));
            }
        } else {
            return Err("La consulta debe comenzar con SELECT.".into());
        }
        self.advance();
        let distinct = self.eat_kw("DISTINCT");
        let items = self.parse_select_items()?;
        self.expect_kw("FROM")?;
        let from = self.parse_table_factor()?;
        let mut joins = Vec::new();
        loop {
            let kind = if self.eat_kw("INNER") {
                self.expect_kw("JOIN")?;
                Some(JoinType::Inner)
            } else if self.eat_kw("LEFT") {
                self.eat_kw("OUTER");
                self.expect_kw("JOIN")?;
                Some(JoinType::Left)
            } else if self.eat_kw("RIGHT") {
                self.eat_kw("OUTER");
                self.expect_kw("JOIN")?;
                Some(JoinType::Right)
            } else if self.eat_kw("FULL") {
                self.eat_kw("OUTER");
                self.expect_kw("JOIN")?;
                Some(JoinType::Full)
            } else if self.eat_kw("JOIN") {
                Some(JoinType::Inner)
            } else {
                None
            };
            let Some(kind) = kind else { break };
            let table = self.parse_table_factor()?;
            self.expect_kw("ON")?;
            let on = self.parse_expr()?;
            joins.push(JoinClause { kind, table, on });
        }
        let where_expr = if self.eat_kw("WHERE") {
            Some(self.parse_expr()?)
        } else {
            None
        };
        let mut group_by = Vec::new();
        if self.eat_kw("GROUP") {
            self.expect_kw("BY")?;
            loop {
                group_by.push(self.parse_expr()?);
                if !self.eat_tok(&Tok::Comma) {
                    break;
                }
            }
        }
        let having = if self.eat_kw("HAVING") {
            Some(self.parse_expr()?)
        } else {
            None
        };
        let mut order_by = Vec::new();
        if self.eat_kw("ORDER") {
            self.expect_kw("BY")?;
            loop {
                let expr = self.parse_expr()?;
                let desc = if self.eat_kw("DESC") {
                    true
                } else {
                    self.eat_kw("ASC");
                    false
                };
                order_by.push(OrderItem { expr, desc });
                if !self.eat_tok(&Tok::Comma) {
                    break;
                }
            }
        }
        let mut limit = None;
        let mut offset = 0usize;
        if self.eat_kw("LIMIT") {
            limit = Some(self.parse_nonneg_int("LIMIT")?);
            if self.eat_kw("OFFSET") {
                offset = self.parse_nonneg_int("OFFSET")?;
            }
        } else if self.eat_kw("OFFSET") {
            offset = self.parse_nonneg_int("OFFSET")?;
            if self.eat_kw("LIMIT") {
                limit = Some(self.parse_nonneg_int("LIMIT")?);
            }
        }
        if self.eat_tok(&Tok::Semi) && *self.peek() != Tok::Eof {
            return Err("Solo se permite una consulta SELECT por ejecución.".into());
        }
        if *self.peek() != Tok::Eof {
            return Err(format!(
                "Token inesperado al final de la consulta: {:?}.",
                self.peek()
            ));
        }
        Ok(SelectStmt {
            distinct,
            items,
            from,
            joins,
            where_expr,
            group_by,
            having,
            order_by,
            limit,
            offset,
        })
    }

    fn parse_table_factor(&mut self) -> Result<TableFactor> {
        let name = self.parse_ident("Se esperaba el nombre o alias de una tabla.")?;
        let alias = self.parse_opt_alias()?;
        Ok(TableFactor { name, alias })
    }

    fn parse_select_items(&mut self) -> Result<Vec<SelectItem>> {
        let mut items = Vec::new();
        loop {
            if self.eat_tok(&Tok::Star) {
                items.push(SelectItem::All);
            } else if matches!(self.peek(), Tok::Word(_) | Tok::Quoted(_))
                && self.tokens.get(self.pos + 1) == Some(&Tok::Dot)
                && self.tokens.get(self.pos + 2) == Some(&Tok::Star)
            {
                let tbl = self.parse_ident("Alias no válido.")?;
                self.advance();
                self.advance();
                items.push(SelectItem::TableAll(tbl));
            } else {
                let expr = self.parse_expr()?;
                let alias = self.parse_opt_alias()?;
                items.push(SelectItem::Expr { expr, alias });
            }
            if !self.eat_tok(&Tok::Comma) {
                break;
            }
        }
        Ok(items)
    }

    fn parse_expr(&mut self) -> Result<Expr> {
        self.enter()?;
        let res = self.parse_or();
        self.leave();
        res
    }

    fn parse_or(&mut self) -> Result<Expr> {
        let mut left = self.parse_and()?;
        while self.eat_kw("OR") {
            self.add_node()?;
            let right = self.parse_and()?;
            left = Expr::Binary {
                op: BinOp::Or,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr> {
        let mut left = self.parse_not()?;
        while self.eat_kw("AND") {
            self.add_node()?;
            let right = self.parse_not()?;
            left = Expr::Binary {
                op: BinOp::And,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_not(&mut self) -> Result<Expr> {
        if self.eat_kw("NOT") {
            self.enter()?;
            self.add_node()?;
            let res = self.parse_not();
            self.leave();
            return Ok(Expr::Not(Box::new(res?)));
        }
        self.parse_cmp()
    }

    fn parse_cmp(&mut self) -> Result<Expr> {
        let expr = self.parse_concat()?;
        if self.eat_kw("IS") {
            self.add_node()?;
            let negated = self.eat_kw("NOT");
            self.expect_kw("NULL")?;
            return Ok(Expr::IsNull {
                expr: Box::new(expr),
                negated,
            });
        }
        let negated = self.eat_kw("NOT");
        if self.is_kw("LIKE") || self.is_kw("ILIKE") {
            self.add_node()?;
            let insensitive = self.eat_kw("ILIKE");
            if !insensitive {
                self.advance();
            }
            let pattern = self.parse_concat()?;
            let escape = if self.eat_kw("ESCAPE") {
                match self.advance() {
                    Tok::Str(s) if s.chars().count() == 1 => Some(s.chars().next().unwrap()),
                    _ => {
                        return Err(
                            "ESCAPE requiere un único carácter entre comillas simples.".into()
                        );
                    }
                }
            } else {
                None
            };
            let compiled = if let Expr::Str(p) = &pattern {
                Some(CompiledLike::compile(p, escape, insensitive)?)
            } else {
                None
            };
            return Ok(Expr::Like {
                expr: Box::new(expr),
                pattern: Box::new(pattern),
                compiled,
                escape,
                negated,
                insensitive,
            });
        }
        if self.eat_kw("IN") {
            self.add_node()?;
            self.expect_tok(&Tok::LParen, "Se esperaba '(' tras IN.")?;
            let mut list = Vec::new();
            if !self.eat_tok(&Tok::RParen) {
                loop {
                    list.push(self.parse_expr()?);
                    if !self.eat_tok(&Tok::Comma) {
                        break;
                    }
                }
                self.expect_tok(&Tok::RParen, "Se esperaba ')' al cerrar la lista IN.")?;
            }
            return Ok(Expr::InList {
                expr: Box::new(expr),
                list,
                negated,
            });
        }
        if self.eat_kw("BETWEEN") {
            self.add_node()?;
            let low = self.parse_concat()?;
            self.expect_kw("AND")?;
            let high = self.parse_concat()?;
            return Ok(Expr::Between {
                expr: Box::new(expr),
                low: Box::new(low),
                high: Box::new(high),
                negated,
            });
        }
        if negated {
            return Err("Palabra clave NOT inesperada.".into());
        }
        let op = match self.peek() {
            Tok::Eq => Some(BinOp::Eq),
            Tok::Neq => Some(BinOp::Neq),
            Tok::Lt => Some(BinOp::Lt),
            Tok::Lte => Some(BinOp::Lte),
            Tok::Gt => Some(BinOp::Gt),
            Tok::Gte => Some(BinOp::Gte),
            _ => None,
        };
        if let Some(op) = op {
            self.add_node()?;
            self.advance();
            let right = self.parse_concat()?;
            return Ok(Expr::Binary {
                op,
                left: Box::new(expr),
                right: Box::new(right),
            });
        }
        Ok(expr)
    }

    fn parse_concat(&mut self) -> Result<Expr> {
        let mut left = self.parse_add()?;
        while self.eat_tok(&Tok::Concat) {
            self.add_node()?;
            let right = self.parse_add()?;
            left = Expr::Binary {
                op: BinOp::Concat,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<Expr> {
        let mut left = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => break,
            };
            self.add_node()?;
            self.advance();
            let right = self.parse_mul()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<Expr> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Mod,
                _ => break,
            };
            self.add_node()?;
            self.advance();
            let right = self.parse_unary()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr> {
        if self.eat_tok(&Tok::Minus) {
            self.enter()?;
            self.add_node()?;
            let res = self.parse_unary();
            self.leave();
            let inner = res?;
            if let Expr::ExactInt(s) = inner {
                return Ok(Expr::ExactInt(match s.strip_prefix('-') {
                    Some(unsigned) => unsigned.to_owned(),
                    None => format!("-{s}"),
                }));
            }
            return Ok(Expr::Unary {
                neg: true,
                expr: Box::new(inner),
            });
        }
        if self.eat_tok(&Tok::Plus) {
            self.enter()?;
            self.add_node()?;
            let res = self.parse_unary();
            self.leave();
            let inner = res?;
            if matches!(inner, Expr::ExactInt(_)) {
                return Ok(inner);
            }
            return Ok(Expr::Unary {
                neg: false,
                expr: Box::new(inner),
            });
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Expr> {
        self.add_node()?;
        match self.advance() {
            Tok::LParen => {
                let expr = self.parse_expr()?;
                self.expect_tok(&Tok::RParen, "Paréntesis sin cerrar.")?;
                Ok(expr)
            }
            Tok::Num(s) => {
                let n = s
                    .parse::<f64>()
                    .map_err(|_| format!("Número no válido: {s}."))?;
                if !n.is_finite() {
                    return Err(format!("Número fuera de rango: {s}."));
                }
                if s.len() > 15 && s.bytes().all(|b| b.is_ascii_digit()) {
                    return Ok(Expr::ExactInt(s));
                }
                Ok(Expr::Num(n))
            }
            Tok::Str(s) => Ok(Expr::Str(s)),
            Tok::Star => Ok(Expr::Star),
            Tok::Quoted(name) => {
                if self.eat_tok(&Tok::Dot) {
                    let col = self.parse_ident("Se esperaba un nombre de columna tras '.'.")?;
                    Ok(Expr::Col {
                        table: Some(name),
                        name: col,
                    })
                } else {
                    Ok(Expr::Col { table: None, name })
                }
            }
            Tok::Word(w) => {
                let up = w.to_ascii_uppercase();
                match up.as_str() {
                    "NULL" => Ok(Expr::Null),
                    "TRUE" => Ok(Expr::Bool(true)),
                    "FALSE" => Ok(Expr::Bool(false)),
                    "CASE" => self.parse_case(),
                    _ => {
                        if self.eat_tok(&Tok::LParen) {
                            let distinct = self.eat_kw("DISTINCT");
                            let mut args = Vec::new();
                            if !self.eat_tok(&Tok::RParen) {
                                loop {
                                    if self.eat_tok(&Tok::Star) {
                                        args.push(Expr::Star);
                                    } else {
                                        args.push(self.parse_expr()?);
                                    }
                                    if !self.eat_tok(&Tok::Comma) {
                                        break;
                                    }
                                }
                                self.expect_tok(
                                    &Tok::RParen,
                                    "Se esperaba ')' tras los argumentos.",
                                )?;
                            }
                            Ok(Expr::Func {
                                name: up,
                                distinct,
                                args,
                            })
                        } else if self.eat_tok(&Tok::Dot) {
                            let col =
                                self.parse_ident("Se esperaba un nombre de columna tras '.'.")?;
                            Ok(Expr::Col {
                                table: Some(w),
                                name: col,
                            })
                        } else {
                            Ok(Expr::Col { table: None, name: w })
                        }
                    }
                }
            }
            other => Err(format!("Expresión inesperada en SQL: {other:?}.")),
        }
    }

    fn parse_case(&mut self) -> Result<Expr> {
        self.enter()?;
        let res = (|| {
            let operand = if !self.is_kw("WHEN") {
                Some(Box::new(self.parse_expr()?))
            } else {
                None
            };
            let mut whens = Vec::new();
            while self.eat_kw("WHEN") {
                self.add_node()?;
                let cond = self.parse_expr()?;
                self.expect_kw("THEN")?;
                let then_expr = self.parse_expr()?;
                whens.push((cond, then_expr));
            }
            if whens.is_empty() {
                return Err("CASE requiere al menos una rama WHEN ... THEN ...".into());
            }
            let else_expr = if self.eat_kw("ELSE") {
                Some(Box::new(self.parse_expr()?))
            } else {
                None
            };
            self.expect_kw("END")?;
            Ok(Expr::Case {
                operand,
                whens,
                else_expr,
            })
        })();
        self.leave();
        res
    }
}

// ---------- Resolution, Binding & Execution ----------

const AGG_FUNCS: &[&str] = &["COUNT", "SUM", "AVG", "MIN", "MAX"];

#[derive(Clone)]
struct TableSpan {
    aliases: Vec<String>,
    display_alias: String,
    start: usize,
    names: Vec<String>,
    lower_names: Vec<String>,
}

#[derive(Clone)]
struct Schema {
    tables: Vec<TableSpan>,
    width: usize,
}

impl Schema {
    fn find_table(&self, alias: &str) -> Option<&TableSpan> {
        let low = alias.to_lowercase();
        self.tables
            .iter()
            .find(|t| t.display_alias == low)
            .or_else(|| self.tables.iter().find(|t| t.aliases.iter().any(|a| a == &low)))
    }

    fn resolve_col(&self, table: Option<&str>, name: &str) -> Result<usize> {
        let target = name.to_lowercase();
        if let Some(tbl) = table {
            let span = self
                .find_table(tbl)
                .ok_or_else(|| format!("Tabla o alias desconocido: '{tbl}'."))?;
            let pos = span
                .lower_names
                .iter()
                .position(|c| c == &target)
                .ok_or_else(|| format!("La columna '{name}' no existe en la tabla '{tbl}'."))?;
            return Ok(span.start + pos);
        }
        let mut found: Option<usize> = None;
        let mut hits = Vec::new();
        for span in &self.tables {
            for (i, c) in span.lower_names.iter().enumerate() {
                if c == &target {
                    found = Some(span.start + i);
                    hits.push(span.display_alias.as_str());
                }
            }
        }
        match hits.len() {
            0 => Err(format!("Columna no encontrada: '{name}'.")),
            1 => Ok(found.unwrap()),
            _ => Err(format!(
                "Columna ambigua '{name}'; califícala con su tabla ({}).",
                hits.join(", ")
            )),
        }
    }
}

// Only explicit aliases participate. None marks a duplicate name.
type Aliases = HashMap<String, Option<(usize, Expr)>>;

fn resolve_alias<'a>(aliases: &'a Aliases, name: &str) -> Result<Option<&'a (usize, Expr)>> {
    match aliases.get(&name.to_lowercase()) {
        Some(None) => Err(format!("Alias ambiguo '{name}'.")),
        Some(Some(entry)) => Ok(Some(entry)),
        None => Ok(None),
    }
}

// Bind every call before row evaluation, including empty inputs and lazy branches.
fn validate_scalar(name: &str, argc: usize) -> Result<()> {
    let (arity, expected) = match name {
        "LOWER" | "UPPER" | "TRIM" | "LEN" | "LENGTH" | "ABS" | "FLOOR" | "CEIL"
        | "CEILING" | "YEAR" | "MONTH" | "DAY" => (1..=1, "1 argumento"),
        "COALESCE" => (1..=usize::MAX, "al menos 1 argumento"),
        "IF" => (3..=3, "3 argumentos: IF(condición, si_verdadero, si_falso)"),
        "REPLACE" => (3..=3, "3 argumentos"),
        "ROUND" => (1..=2, "1 o 2 argumentos"),
        "SUBSTR" | "SUBSTRING" => (2..=3, "2 o 3 argumentos"),
        "CONCAT" => return Ok(()),
        _ => return Err(format!("Función desconocida: {name}.")),
    };
    if !arity.contains(&argc) {
        return Err(format!("{name} requiere {expected}."));
    }
    Ok(())
}

fn bind_expr(
    expr: &Expr,
    schema: &Schema,
    allow_agg: bool,
    aliases: Option<&Aliases>,
) -> Result<Expr> {
    match expr {
        Expr::Null | Expr::Bool(_) | Expr::Num(_) | Expr::ExactInt(_) | Expr::Str(_) | Expr::ResolvedCol(_) => {
            Ok(expr.clone())
        }
        Expr::Star => Err("'*' solo se puede usar en SELECT o COUNT(*).".into()),
        Expr::Col { table, name } => {
            if let (None, Some(map)) = (table, aliases) {
                let lower = name.to_lowercase();
                if !schema.tables.iter().any(|t| t.lower_names.contains(&lower)) {
                    if let Some((_, bound)) = resolve_alias(map, name)? {
                        return Ok(bound.clone());
                    }
                }
            }
            let idx = schema.resolve_col(table.as_deref(), name)?;
            Ok(Expr::ResolvedCol(idx))
        }
        Expr::Unary { neg, expr } => Ok(Expr::Unary {
            neg: *neg,
            expr: Box::new(bind_expr(expr, schema, allow_agg, aliases)?),
        }),
        Expr::Not(inner) => Ok(Expr::Not(Box::new(bind_expr(
            inner, schema, allow_agg, aliases,
        )?))),
        Expr::IsNull { expr, negated } => Ok(Expr::IsNull {
            expr: Box::new(bind_expr(expr, schema, allow_agg, aliases)?),
            negated: *negated,
        }),
        Expr::Binary { op, left, right } => Ok(Expr::Binary {
            op: *op,
            left: Box::new(bind_expr(left, schema, allow_agg, aliases)?),
            right: Box::new(bind_expr(right, schema, allow_agg, aliases)?),
        }),
        Expr::Like {
            expr,
            pattern,
            compiled,
            escape,
            negated,
            insensitive,
        } => Ok(Expr::Like {
            expr: Box::new(bind_expr(expr, schema, allow_agg, aliases)?),
            pattern: Box::new(bind_expr(pattern, schema, allow_agg, aliases)?),
            compiled: compiled.clone(),
            escape: *escape,
            negated: *negated,
            insensitive: *insensitive,
        }),
        Expr::InList {
            expr,
            list,
            negated,
        } => {
            let b_expr = bind_expr(expr, schema, allow_agg, aliases)?;
            let mut b_list = Vec::with_capacity(list.len());
            for item in list {
                b_list.push(bind_expr(item, schema, allow_agg, aliases)?);
            }
            Ok(Expr::InList {
                expr: Box::new(b_expr),
                list: b_list,
                negated: *negated,
            })
        }
        Expr::Between {
            expr,
            low,
            high,
            negated,
        } => Ok(Expr::Between {
            expr: Box::new(bind_expr(expr, schema, allow_agg, aliases)?),
            low: Box::new(bind_expr(low, schema, allow_agg, aliases)?),
            high: Box::new(bind_expr(high, schema, allow_agg, aliases)?),
            negated: *negated,
        }),
        Expr::Case {
            operand,
            whens,
            else_expr,
        } => {
            let b_op = operand
                .as_deref()
                .map(|e| bind_expr(e, schema, allow_agg, aliases))
                .transpose()?
                .map(Box::new);
            let mut b_whens = Vec::with_capacity(whens.len());
            for (c, t) in whens {
                b_whens.push((
                    bind_expr(c, schema, allow_agg, aliases)?,
                    bind_expr(t, schema, allow_agg, aliases)?,
                ));
            }
            let b_else = else_expr
                .as_deref()
                .map(|e| bind_expr(e, schema, allow_agg, aliases))
                .transpose()?
                .map(Box::new);
            Ok(Expr::Case {
                operand: b_op,
                whens: b_whens,
                else_expr: b_else,
            })
        }
        Expr::Func {
            name,
            distinct,
            args,
        } => {
            let is_agg = AGG_FUNCS.contains(&name.as_str());
            if is_agg {
                if !allow_agg {
                    return Err(format!(
                        "Función agregada {name} no permitida en esta cláusula."
                    ));
                }
                if args.len() != 1 {
                    return Err(format!("{name} requiere exactamente 1 argumento."));
                }
                if matches!(args[0], Expr::Star) {
                    if name != "COUNT" || *distinct {
                        return Err(format!(
                            "Uso no válido de '*' en {name}{}().",
                            if *distinct { " DISTINCT" } else { "" }
                        ));
                    }
                    return Ok(Expr::Func {
                        name: name.clone(),
                        distinct: false,
                        args: vec![Expr::Star],
                    });
                }
                let inner = bind_expr(&args[0], schema, false, None)?;
                return Ok(Expr::Func {
                    name: name.clone(),
                    distinct: *distinct,
                    args: vec![inner],
                });
            }
            if *distinct {
                return Err(format!(
                    "DISTINCT solo se admite en funciones agregadas (no en {name})."
                ));
            }
            validate_scalar(name, args.len())?;
            let mut b_args = Vec::with_capacity(args.len());
            for a in args {
                b_args.push(bind_expr(a, schema, allow_agg, aliases)?);
            }
            Ok(Expr::Func {
                name: name.clone(),
                distinct: false,
                args: b_args,
            })
        }
    }
}

fn load_source(
    src: &SqlSource,
    guard: &CancelGuard<'_>,
) -> Result<(Vec<String>, Vec<Vec<Val>>)> {
    let h = src.doc.history.lock().unwrap();
    let (total, width) = src.doc.ready(&h)?;
    if total > SQL_MAX_ROWS as u64 {
        return Err(format!(
            "La tabla '{}' supera el límite de {} filas del motor SQL.",
            src.name, SQL_MAX_ROWS
        ));
    }
    let cols = if h.layout.live() {
        h.layout.metadata()
    } else {
        src.doc.base_columns(width)
    };
    let names: Vec<String> = cols.into_iter().map(|c| c.name).collect();
    let layout = h.layout.clone();
    let edits = h.edits.clone();
    drop(h);

    src.doc.check_source()?;
    let mut reader = src.doc.new_reader()?;
    let mut next = None;
    let mut rec = ByteRecord::new();
    let mut rows = Vec::with_capacity(total as usize);
    for id in 0..total {
        if id.is_multiple_of(4096) {
            guard.check()?;
        }
        src.doc
            .read_logical(&mut reader, &mut next, id, &mut rec, &layout, &edits)?;
        let mut vals = Vec::with_capacity(names.len());
        for c in 0..names.len() {
            vals.push(Val::from_cell(text(&rec, c)));
        }
        rows.push(vals);
    }
    Ok((names, rows))
}

fn find_source(sources: &[SqlSource], aliases: &[String], requested: &str) -> Result<usize> {
    let low = requested.trim().to_lowercase();
    for (i, a) in aliases.iter().enumerate() {
        if a == &low {
            return Ok(i);
        }
    }
    for (i, s) in sources.iter().enumerate() {
        if s.name.to_lowercase() == low {
            return Ok(i);
        }
    }
    if let Some(rest) = low.strip_prefix('t') {
        if let Ok(idx) = rest.parse::<usize>() {
            if idx >= 1 && idx <= sources.len() {
                return Ok(idx - 1);
            }
        }
    }
    if !sources.is_empty() && matches!(low.as_str(), "actual" | "active") {
        return Ok(0);
    }
    Err(format!(
        "Tabla '{requested}' no encontrada. Tablas disponibles: {}.",
        aliases.join(", ")
    ))
}

fn has_agg(expr: &Expr) -> bool {
    match expr {
        Expr::Func { name, args, .. } => {
            AGG_FUNCS.contains(&name.as_str()) || args.iter().any(has_agg)
        }
        Expr::Unary { expr, .. } | Expr::Not(expr) | Expr::IsNull { expr, .. } => has_agg(expr),
        Expr::Binary { left, right, .. } => has_agg(left) || has_agg(right),
        Expr::Like { expr, pattern, .. } => has_agg(expr) || has_agg(pattern),
        Expr::InList { expr, list, .. } => has_agg(expr) || list.iter().any(has_agg),
        Expr::Between { expr, low, high, .. } => has_agg(expr) || has_agg(low) || has_agg(high),
        Expr::Case {
            operand,
            whens,
            else_expr,
        } => {
            operand.as_deref().is_some_and(has_agg)
                || whens.iter().any(|(c, t)| has_agg(c) || has_agg(t))
                || else_expr.as_deref().is_some_and(has_agg)
        }
        _ => false,
    }
}

fn expr_refs_side(expr: &Expr, left_width: usize) -> (bool, bool) {
    match expr {
        Expr::ResolvedCol(idx) => (*idx < left_width, *idx >= left_width),
        Expr::Unary { expr, .. } | Expr::Not(expr) | Expr::IsNull { expr, .. } => {
            expr_refs_side(expr, left_width)
        }
        Expr::Binary { left, right, .. } => {
            let (l1, r1) = expr_refs_side(left, left_width);
            let (l2, r2) = expr_refs_side(right, left_width);
            (l1 || l2, r1 || r2)
        }
        Expr::Like { expr, pattern, .. } => {
            let (l1, r1) = expr_refs_side(expr, left_width);
            let (l2, r2) = expr_refs_side(pattern, left_width);
            (l1 || l2, r1 || r2)
        }
        Expr::InList { expr, list, .. } => {
            let mut res = expr_refs_side(expr, left_width);
            for item in list {
                let (l, r) = expr_refs_side(item, left_width);
                res.0 |= l;
                res.1 |= r;
            }
            res
        }
        Expr::Between { expr, low, high, .. } => {
            let (l1, r1) = expr_refs_side(expr, left_width);
            let (l2, r2) = expr_refs_side(low, left_width);
            let (l3, r3) = expr_refs_side(high, left_width);
            (l1 || l2 || l3, r1 || r2 || r3)
        }
        Expr::Case {
            operand,
            whens,
            else_expr,
        } => {
            let mut res = operand
                .as_deref()
                .map_or((false, false), |op| expr_refs_side(op, left_width));
            for (c, t) in whens {
                let (lc, rc) = expr_refs_side(c, left_width);
                let (lt, rt) = expr_refs_side(t, left_width);
                res.0 |= lc || lt;
                res.1 |= rc || rt;
            }
            if let Some(el) = else_expr {
                let (l, r) = expr_refs_side(el, left_width);
                res.0 |= l;
                res.1 |= r;
            }
            res
        }
        Expr::Func { args, .. } => {
            let mut res = (false, false);
            for a in args {
                let (l, r) = expr_refs_side(a, left_width);
                res.0 |= l;
                res.1 |= r;
            }
            res
        }
        _ => (false, false),
    }
}

fn split_and(expr: &Expr, out: &mut Vec<Expr>) {
    if let Expr::Binary {
        op: BinOp::And,
        left,
        right,
    } = expr
    {
        split_and(left, out);
        split_and(right, out);
    } else {
        out.push(expr.clone());
    }
}

fn eval_expr(expr: &Expr, row: &[Val], group: Option<&[&[Val]]>) -> Result<Val> {
    match expr {
        Expr::Null => Ok(Val::Null),
        Expr::Bool(b) => Ok(Val::Bool(*b)),
        Expr::Num(n) => Ok(Val::Num(*n)),
        Expr::ExactInt(s) | Expr::Str(s) => Ok(Val::Text(s.clone())),
        Expr::Star => Err("'*' solo se puede usar en SELECT o COUNT(*).".into()),
        Expr::ResolvedCol(idx) => Ok(row.get(*idx).cloned().unwrap_or(Val::Null)),
        Expr::Col { name, .. } => Err(format!("Columna sin enlazar: '{name}'.")),
        Expr::Unary { neg, expr } => {
            let v = eval_expr(expr, row, group)?;
            if v.is_null() {
                return Ok(Val::Null);
            }
            let Some(n) = v.as_num() else {
                return Ok(Val::Null);
            };
            let out = if *neg { -n } else { n };
            Ok(if out.is_finite() {
                Val::Num(if out == 0.0 { 0.0 } else { out })
            } else {
                Val::Null
            })
        }
        Expr::Not(inner) => {
            let v = eval_expr(inner, row, group)?;
            if v.is_null() {
                Ok(Val::Null)
            } else {
                Ok(Val::Bool(!v.is_truthy()))
            }
        }
        Expr::IsNull { expr, negated } => {
            let v = eval_expr(expr, row, group)?;
            Ok(Val::Bool(if *negated { !v.is_null() } else { v.is_null() }))
        }
        Expr::Binary {
            op: BinOp::And,
            left,
            right,
        } => {
            let lv = eval_expr(left, row, group)?;
            if !lv.is_null() && !lv.is_truthy() {
                return Ok(Val::Bool(false));
            }
            let rv = eval_expr(right, row, group)?;
            if !rv.is_null() && !rv.is_truthy() {
                Ok(Val::Bool(false))
            } else if lv.is_null() || rv.is_null() {
                Ok(Val::Null)
            } else {
                Ok(Val::Bool(true))
            }
        }
        Expr::Binary {
            op: BinOp::Or,
            left,
            right,
        } => {
            let lv = eval_expr(left, row, group)?;
            if lv.is_truthy() {
                return Ok(Val::Bool(true));
            }
            let rv = eval_expr(right, row, group)?;
            if rv.is_truthy() {
                Ok(Val::Bool(true))
            } else if lv.is_null() || rv.is_null() {
                Ok(Val::Null)
            } else {
                Ok(Val::Bool(false))
            }
        }
        Expr::Binary { op, left, right } => {
            let lv = eval_expr(left, row, group)?;
            let rv = eval_expr(right, row, group)?;
            match op {
                BinOp::Concat if lv.is_null() || rv.is_null() => Ok(Val::Null),
                BinOp::Concat => Ok(Val::Text(format!("{}{}", lv.as_text(), rv.as_text()))),
                BinOp::Eq | BinOp::Neq | BinOp::Lt | BinOp::Lte | BinOp::Gt | BinOp::Gte => {
                    let Some(ord) = cmp_vals(&lv, &rv) else {
                        return Ok(Val::Null);
                    };
                    let b = match op {
                        BinOp::Eq => ord == Ordering::Equal,
                        BinOp::Neq => ord != Ordering::Equal,
                        BinOp::Lt => ord == Ordering::Less,
                        BinOp::Lte => ord != Ordering::Greater,
                        BinOp::Gt => ord == Ordering::Greater,
                        BinOp::Gte => ord != Ordering::Less,
                        _ => unreachable!(),
                    };
                    Ok(Val::Bool(b))
                }
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                    if lv.is_null() || rv.is_null() {
                        return Ok(Val::Null);
                    }
                    let (Some(a), Some(b)) = (lv.as_num(), rv.as_num()) else {
                        return Ok(Val::Null);
                    };
                    let out = match op {
                        BinOp::Add => a + b,
                        BinOp::Sub => a - b,
                        BinOp::Mul => a * b,
                        BinOp::Div => {
                            if b == 0.0 {
                                return Ok(Val::Null);
                            }
                            a / b
                        }
                        BinOp::Mod => {
                            if b == 0.0 {
                                return Ok(Val::Null);
                            }
                            a % b
                        }
                        _ => unreachable!(),
                    };
                    if out.is_finite() {
                        Ok(Val::Num(if out == 0.0 { 0.0 } else { out }))
                    } else {
                        Ok(Val::Null)
                    }
                }
                BinOp::And | BinOp::Or => unreachable!(),
            }
        }
        Expr::Like {
            expr,
            pattern,
            compiled,
            escape,
            negated,
            insensitive,
        } => {
            let v = eval_expr(expr, row, group)?;
            if v.is_null() {
                return Ok(Val::Null);
            }
            let m = if let Some(c) = compiled {
                c.matches(&v.as_text())?
            } else {
                let p = eval_expr(pattern, row, group)?;
                if p.is_null() {
                    return Ok(Val::Null);
                }
                let dyn_c = CompiledLike::compile(&p.as_text(), *escape, *insensitive)?;
                dyn_c.matches(&v.as_text())?
            };
            Ok(Val::Bool(if *negated { !m } else { m }))
        }
        Expr::InList {
            expr,
            list,
            negated,
        } => {
            if list.is_empty() {
                return Ok(Val::Bool(*negated));
            }
            let v = eval_expr(expr, row, group)?;
            if v.is_null() {
                return Ok(Val::Null);
            }
            let mut saw_unknown = false;
            for item in list {
                let iv = eval_expr(item, row, group)?;
                match cmp_vals(&v, &iv) {
                    None => saw_unknown = true,
                    Some(Ordering::Equal) => return Ok(Val::Bool(!*negated)),
                    Some(_) => {}
                }
            }
            if saw_unknown {
                Ok(Val::Null)
            } else {
                Ok(Val::Bool(*negated))
            }
        }
        Expr::Between {
            expr,
            low,
            high,
            negated,
        } => {
            let v = eval_expr(expr, row, group)?;
            let lo = eval_expr(low, row, group)?;
            let hi = eval_expr(high, row, group)?;
            let ge = cmp_vals(&v, &lo).map(|o| o != Ordering::Less);
            let le = cmp_vals(&v, &hi).map(|o| o != Ordering::Greater);
            let inside = match (ge, le) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            };
            Ok(match inside {
                Some(b) => Val::Bool(if *negated { !b } else { b }),
                None => Val::Null,
            })
        }
        Expr::Case {
            operand,
            whens,
            else_expr,
        } => {
            let target = match operand {
                Some(op) => Some(eval_expr(op, row, group)?),
                None => None,
            };
            for (cond, then_expr) in whens {
                let hit = match &target {
                    Some(t) => {
                        let cv = eval_expr(cond, row, group)?;
                        cmp_vals(t, &cv) == Some(Ordering::Equal)
                    }
                    None => eval_expr(cond, row, group)?.is_truthy(),
                };
                if hit {
                    return eval_expr(then_expr, row, group);
                }
            }
            match else_expr {
                Some(el) => eval_expr(el, row, group),
                None => Ok(Val::Null),
            }
        }
        Expr::Func {
            name,
            distinct,
            args,
        } => {
            if AGG_FUNCS.contains(&name.as_str()) {
                let Some(rows) = group else {
                    return Err(format!("Función agregada {name} no válida en este contexto."));
                };
                return eval_agg(name, *distinct, args, rows);
            }
            eval_scalar(name, args, row, group)
        }
    }
}

fn eval_agg(name: &str, distinct: bool, args: &[Expr], rows: &[&[Val]]) -> Result<Val> {
    if name == "COUNT" {
        if matches!(args[0], Expr::Star) {
            return Ok(Val::Num(rows.len() as f64));
        }
        let mut seen = HashSet::new();
        let mut count = 0u64;
        for r in rows {
            let v = eval_expr(&args[0], r, None)?;
            if v.is_null() {
                continue;
            }
            if distinct {
                let mut key = String::new();
                v.frame_distinct(&mut key);
                if seen.insert(key) {
                    count += 1;
                }
            } else {
                count += 1;
            }
        }
        return Ok(Val::Num(count as f64));
    }
    let mut seen_bits: HashSet<u64> = HashSet::new();
    match name {
        "SUM" | "AVG" => {
            let mut sum = AggregateSum::default();
            let mut cnt = 0u64;
            for r in rows {
                let v = eval_expr(&args[0], r, None)?;
                if let Some(n) = v.as_num() {
                    let norm = if n == 0.0 { 0.0 } else { n };
                    if !distinct || seen_bits.insert(norm.to_bits()) {
                        sum.add(norm);
                        cnt += 1;
                    }
                }
            }
            Ok(sum.result(cnt, name == "AVG").map_or(Val::Null, Val::Num))
        }
        "MIN" | "MAX" => {
            let mut best: Option<Val> = None;
            for r in rows {
                let v = eval_expr(&args[0], r, None)?;
                if v.is_null() {
                    continue;
                }
                let replace = match &best {
                    None => true,
                    Some(cur) => {
                        let ord = cmp_vals_order(&v, cur, false);
                        if name == "MIN" {
                            ord == Ordering::Less
                        } else {
                            ord == Ordering::Greater
                        }
                    }
                };
                if replace {
                    best = Some(v);
                }
            }
            Ok(best.unwrap_or(Val::Null))
        }
        _ => Err(format!("Función agregada desconocida: {name}.")),
    }
}

fn eval_scalar(name: &str, args: &[Expr], row: &[Val], group: Option<&[&[Val]]>) -> Result<Val> {
    let eval = |i: usize| eval_expr(&args[i], row, group);
    match name {
        "LOWER" => {
            let v = eval(0)?;
            Ok(if v.is_null() {
                Val::Null
            } else {
                Val::Text(v.as_text().to_lowercase())
            })
        }
        "UPPER" => {
            let v = eval(0)?;
            Ok(if v.is_null() {
                Val::Null
            } else {
                Val::Text(v.as_text().to_uppercase())
            })
        }
        "TRIM" => {
            let v = eval(0)?;
            Ok(if v.is_null() {
                Val::Null
            } else {
                Val::Text(v.as_text().trim().to_owned())
            })
        }
        "LEN" | "LENGTH" => {
            let v = eval(0)?;
            Ok(if v.is_null() {
                Val::Null
            } else {
                Val::Num(v.as_text().chars().count() as f64)
            })
        }
        "COALESCE" => {
            for i in 0..args.len() {
                let v = eval(i)?;
                if !v.is_null() {
                    return Ok(v);
                }
            }
            Ok(Val::Null)
        }
        "IF" => {
            if eval(0)?.is_truthy() {
                eval(1)
            } else {
                eval(2)
            }
        }
        "ROUND" => {
            let v = eval(0)?;
            let Some(n) = v.as_num() else {
                return Ok(Val::Null);
            };
            let decimals = if args.len() == 2 {
                let dv = eval(1)?;
                let Some(dn) = dv.as_num() else {
                    return Ok(Val::Null);
                };
                dn.clamp(-12.0, 12.0) as i32
            } else {
                0
            };
            let factor = 10f64.powi(decimals);
            let scaled = n * factor;
            if !scaled.is_finite() {
                return Ok(Val::Num(n));
            }
            let out = scaled.round() / factor;
            Ok(if out.is_finite() {
                Val::Num(if out == 0.0 { 0.0 } else { out })
            } else {
                Val::Null
            })
        }
        "ABS" => {
            Ok(eval(0)?.as_num().map_or(Val::Null, |n| Val::Num(n.abs())))
        }
        "FLOOR" => {
            Ok(eval(0)?.as_num().map_or(Val::Null, |n| Val::Num(n.floor())))
        }
        "CEIL" | "CEILING" => {
            Ok(eval(0)?.as_num().map_or(Val::Null, |n| Val::Num(n.ceil())))
        }
        "CONCAT" => {
            let mut out = String::new();
            for i in 0..args.len() {
                out.push_str(&eval(i)?.as_text());
            }
            Ok(Val::Text(out))
        }
        "SUBSTR" | "SUBSTRING" => {
            let v = eval(0)?;
            if v.is_null() {
                return Ok(Val::Null);
            }
            let Some(start_raw) = eval(1)?.as_num() else {
                return Ok(Val::Null);
            };
            let len_opt = if args.len() == 3 {
                let Some(lv) = eval(2)?.as_num() else {
                    return Ok(Val::Null);
                };
                Some(lv)
            } else {
                None
            };
            let s = v.as_text();
            let chars: Vec<char> = s.chars().collect();
            let n = chars.len() as i64;
            let pos = start_raw.trunc() as i64;
            let mut start_idx = if pos > 0 {
                pos - 1
            } else if pos < 0 {
                n + pos
            } else {
                -1
            };
            let mut take_len = len_opt.map(|l| l.trunc() as i64).unwrap_or(n);
            if take_len <= 0 {
                return Ok(Val::Text(String::new()));
            }
            if start_idx < 0 {
                if len_opt.is_some() {
                    take_len += start_idx;
                }
                start_idx = 0;
            }
            if take_len <= 0 || start_idx >= n {
                return Ok(Val::Text(String::new()));
            }
            let s_u = start_idx as usize;
            let e_u = (start_idx.saturating_add(take_len)).min(n) as usize;
            Ok(Val::Text(chars[s_u..e_u].iter().collect()))
        }
        "REPLACE" => {
            let v = eval(0)?;
            let from = eval(1)?;
            let to = eval(2)?;
            if v.is_null() || from.is_null() || to.is_null() {
                return Ok(Val::Null);
            }
            let pattern = from.as_text();
            if pattern.is_empty() {
                return Ok(Val::Text(v.as_text()));
            }
            Ok(Val::Text(v.as_text().replace(&pattern, &to.as_text())))
        }
        "YEAR" | "MONTH" | "DAY" => {
            let v = eval(0)?;
            let Some((y, m, d)) = extract_date_parts(&v.as_text()) else {
                return Ok(Val::Null);
            };
            Ok(Val::Num(match name {
                "YEAR" => y as f64,
                "MONTH" => m as f64,
                _ => d as f64,
            }))
        }
        _ => Err(format!("Función desconocida: {name}.")),
    }
}

fn expr_label(expr: &Expr) -> String {
    match expr {
        Expr::Col { name, .. } => name.clone(),
        Expr::Func { name, distinct, args } => {
            let d = if *distinct { "DISTINCT " } else { "" };
            let a: Vec<String> = args
                .iter()
                .map(|e| if matches!(e, Expr::Star) { "*".into() } else { expr_label(e) })
                .collect();
            format!("{}({d}{})", name.to_lowercase(), a.join(", "))
        }
        Expr::Num(n) => format_num(*n),
        Expr::ExactInt(s) | Expr::Str(s) => s.clone(),
        _ => "expr".into(),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_join(
    schema: &mut Schema,
    left_rows: Vec<Vec<Val>>,
    right_span: TableSpan,
    right_rows: Vec<Vec<Val>>,
    kind: JoinType,
    raw_on: &Expr,
    guard: &CancelGuard<'_>,
) -> Result<Vec<Vec<Val>>> {
    let left_width = schema.width;
    let right_width = right_span.names.len();
    schema.tables.push(right_span);
    schema.width = left_width + right_width;

    let on = bind_expr(raw_on, schema, false, None)?;

    let mut parts = Vec::new();
    split_and(&on, &mut parts);
    let mut keys = Vec::new();
    for p in &parts {
        if let Expr::Binary { op: BinOp::Eq, left, right } = p {
            let pair = match (expr_refs_side(left, left_width), expr_refs_side(right, left_width)) {
                ((true, false), (false, true)) => (left.as_ref(), right.as_ref()),
                ((false, true), (true, false)) => (right.as_ref(), left.as_ref()),
                _ => continue,
            };
            keys.push(pair);
        }
    }

    let join_key = |row: &[Val], left_side: bool| -> Result<Option<String>> {
        let mut key = String::new();
        for &(left, right) in &keys {
            let v = eval_expr(if left_side { left } else { right }, row, None)?;
            if v.is_null() {
                return Ok(None);
            }
            // The final ON predicate resolves collisions such as 001 vs 1.
            v.frame_join_candidate(&mut key);
        }
        Ok(Some(key))
    };

    let left_nulls = vec![Val::Null; left_width];
    let right_nulls = vec![Val::Null; right_width];
    let mut out = Vec::new();
    let mut right_matched = vec![false; right_rows.len()];
    let mut scratch = Vec::with_capacity(left_width + right_width);
    let mut probes = 0usize;

    let check_cap = |len: usize| -> Result<()> {
        if len >= SQL_MAX_ROWS {
            return Err(format!(
                "El resultado del JOIN supera el límite de {} filas.",
                SQL_MAX_ROWS
            ));
        }
        Ok(())
    };

    if !keys.is_empty() {
        let mut index: HashMap<String, Vec<usize>> = HashMap::new();
        for (ri, rrow) in right_rows.iter().enumerate() {
            if ri.is_multiple_of(4096) {
                guard.check()?;
            }
            scratch.clear();
            scratch.extend_from_slice(&left_nulls);
            scratch.extend_from_slice(rrow);
            if let Some(key) = join_key(&scratch, false)? {
                index.entry(key).or_default().push(ri);
            }
        }
        for (li, lrow) in left_rows.iter().enumerate() {
            if li.is_multiple_of(2048) {
                guard.check()?;
            }
            scratch.clear();
            scratch.extend_from_slice(lrow);
            scratch.extend_from_slice(&right_nulls);
            let mut matched = false;
            if let Some(key) = join_key(&scratch, true)? {
                if let Some(cands) = index.get(&key) {
                    for &ri in cands {
                        probes += 1;
                        if probes.is_multiple_of(4096) {
                            guard.check()?;
                        }
                        if probes > MAX_JOIN_PROBES {
                            return Err(format!(
                                "El JOIN supera el máximo de {MAX_JOIN_PROBES} evaluaciones de pares."
                            ));
                        }
                        scratch.clear();
                        scratch.extend_from_slice(lrow);
                        scratch.extend_from_slice(&right_rows[ri]);
                        if eval_expr(&on, &scratch, None)?.is_truthy() {
                            check_cap(out.len())?;
                            out.push(scratch.clone());
                            right_matched[ri] = true;
                            matched = true;
                        }
                    }
                }
            }
            if !matched && matches!(kind, JoinType::Left | JoinType::Full) {
                check_cap(out.len())?;
                scratch.clear();
                scratch.extend_from_slice(lrow);
                scratch.extend_from_slice(&right_nulls);
                out.push(scratch.clone());
            }
        }
    } else {
        for lrow in &left_rows {
            let mut matched = false;
            for (ri, rrow) in right_rows.iter().enumerate() {
                probes += 1;
                if probes.is_multiple_of(4096) {
                    guard.check()?;
                }
                if probes > MAX_JOIN_PROBES {
                    return Err(format!(
                        "El JOIN no-equi supera el máximo de {MAX_JOIN_PROBES} evaluaciones de pares. Añade una condición de igualdad (ON a.col = b.col)."
                    ));
                }
                scratch.clear();
                scratch.extend_from_slice(lrow);
                scratch.extend_from_slice(rrow);
                if eval_expr(&on, &scratch, None)?.is_truthy() {
                    check_cap(out.len())?;
                    out.push(scratch.clone());
                    right_matched[ri] = true;
                    matched = true;
                }
            }
            if !matched && matches!(kind, JoinType::Left | JoinType::Full) {
                check_cap(out.len())?;
                scratch.clear();
                scratch.extend_from_slice(lrow);
                scratch.extend_from_slice(&right_nulls);
                out.push(scratch.clone());
            }
        }
    }

    if matches!(kind, JoinType::Right | JoinType::Full) {
        for (ri, rrow) in right_rows.iter().enumerate() {
            if !right_matched[ri] {
                check_cap(out.len())?;
                scratch.clear();
                scratch.extend_from_slice(&left_nulls);
                scratch.extend_from_slice(rrow);
                out.push(scratch.clone());
            }
        }
    }
    Ok(out)
}

fn execute_raw(sources: &[SqlSource], sql: &str) -> Result<(Vec<String>, Vec<Vec<Val>>)> {
    if sources.is_empty() {
        return Err("No hay ningún archivo abierto para consultar con SQL.".into());
    }
    let guard = CancelGuard::start(sources);
    let tokens = lex(sql)?;
    let stmt = Parser::new(tokens).parse_stmt()?;
    let source_aliases = assign_aliases(sources);

    let mut used_aliases: HashSet<String> = HashSet::new();
    let make_span = |src_idx: usize,
                     explicit_alias: Option<&str>,
                     start: usize,
                     names: Vec<String>,
                     used: &mut HashSet<String>|
     -> Result<TableSpan> {
        let base_alias = source_aliases[src_idx].clone();
        let display_alias = explicit_alias
            .map(|a| a.to_lowercase())
            .unwrap_or_else(|| base_alias.clone());
        if !used.insert(display_alias.clone()) {
            return Err(format!(
                "Alias de tabla duplicado '{display_alias}'. Asigna alias distintos con AS."
            ));
        }
        let mut aliases = vec![display_alias.clone()];
        if explicit_alias.is_none() {
            let full = sources[src_idx].name.to_lowercase();
            if !aliases.contains(&full) {
                aliases.push(full);
            }
            let tnum = format!("t{}", src_idx + 1);
            if !aliases.contains(&tnum) {
                aliases.push(tnum);
            }
            if src_idx == 0 {
                for extra in ["actual", "active"] {
                    if !aliases.iter().any(|a| a == extra) {
                        aliases.push(extra.into());
                    }
                }
            }
        }
        let lower_names = names.iter().map(|n| n.to_lowercase()).collect();
        Ok(TableSpan {
            aliases,
            display_alias,
            start,
            names,
            lower_names,
        })
    };

    // FROM
    let from_idx = find_source(sources, &source_aliases, &stmt.from.name)?;
    let (from_names, mut rows) = load_source(&sources[from_idx], &guard)?;
    let first_span = make_span(
        from_idx,
        stmt.from.alias.as_deref(),
        0,
        from_names,
        &mut used_aliases,
    )?;
    let mut schema = Schema {
        width: first_span.names.len(),
        tables: vec![first_span],
    };

    // JOINs
    for join in &stmt.joins {
        let r_idx = find_source(sources, &source_aliases, &join.table.name)?;
        let (r_names, r_rows) = load_source(&sources[r_idx], &guard)?;
        let r_span = make_span(
            r_idx,
            join.table.alias.as_deref(),
            schema.width,
            r_names,
            &mut used_aliases,
        )?;
        rows = run_join(
            &mut schema,
            rows,
            r_span,
            r_rows,
            join.kind,
            &join.on,
            &guard,
        )?;
    }

    let bound_where = stmt
        .where_expr
        .as_ref()
        .map(|w| bind_expr(w, &schema, false, None))
        .transpose()?;

    let mut projections: Vec<(String, Expr)> = Vec::new();
    let mut aliases = Aliases::new();
    for item in &stmt.items {
        match item {
            SelectItem::All => {
                for span in &schema.tables {
                    for (i, c) in span.names.iter().enumerate() {
                        projections.push((c.clone(), Expr::ResolvedCol(span.start + i)));
                    }
                }
            }
            SelectItem::TableAll(alias) => {
                let span = schema
                    .find_table(alias)
                    .ok_or_else(|| format!("Tabla o alias desconocido: '{alias}'."))?;
                for (i, c) in span.names.iter().enumerate() {
                    projections.push((c.clone(), Expr::ResolvedCol(span.start + i)));
                }
            }
            SelectItem::Expr { expr, alias } => {
                let name = alias.clone().unwrap_or_else(|| expr_label(expr));
                let bound = bind_expr(expr, &schema, true, None)?;
                if alias.is_some() {
                    aliases.entry(name.to_lowercase())
                        .and_modify(|entry| *entry = None)
                        .or_insert_with(|| Some((projections.len(), bound.clone())));
                }
                projections.push((name, bound));
            }
        }
    }
    let out_cols: Vec<String> = projections.iter().map(|(n, _)| n.clone()).collect();
    let mut bound_group_by = Vec::with_capacity(stmt.group_by.len());
    for ge in &stmt.group_by {
        if let Expr::Num(n) = ge {
            if n.fract() == 0.0 {
                let idx = *n as isize;
                if idx < 1 || (idx as usize) > projections.len() {
                    return Err(format!(
                        "Posición GROUP BY {idx} fuera de rango (1..={}).",
                        projections.len()
                    ));
                }
                let target = &projections[idx as usize - 1].1;
                if has_agg(target) {
                    return Err("No se permiten funciones agregadas en GROUP BY.".into());
                }
                bound_group_by.push(target.clone());
                continue;
            }
        }
        let b = bind_expr(ge, &schema, false, Some(&aliases))?;
        if has_agg(&b) {
            return Err("No se permiten funciones agregadas en GROUP BY.".into());
        }
        bound_group_by.push(b);
    }

    let bound_having = stmt
        .having
        .as_ref()
        .map(|h| bind_expr(h, &schema, true, Some(&aliases)))
        .transpose()?;

    enum BoundOrder {
        Proj(usize, bool),
        Expr(Expr, bool),
    }
    let mut bound_order = Vec::with_capacity(stmt.order_by.len());
    for oe in &stmt.order_by {
        if let Expr::Num(n) = oe.expr {
            if n.fract() == 0.0 {
                let idx = n as isize;
                if idx < 1 || (idx as usize) > projections.len() {
                    return Err(format!(
                        "Posición ORDER BY {idx} fuera de rango (1..={}).",
                        projections.len()
                    ));
                }
                bound_order.push(BoundOrder::Proj(idx as usize - 1, oe.desc));
                continue;
            }
        }
        if let Expr::Col { table: None, name } = &oe.expr {
            if let Some(&(idx, _)) = resolve_alias(&aliases, name)? {
                bound_order.push(BoundOrder::Proj(idx, oe.desc));
                continue;
            }
        }
        let b = bind_expr(&oe.expr, &schema, true, Some(&aliases))?;
        bound_order.push(BoundOrder::Expr(b, oe.desc));
    }

    let select_has_agg = projections.iter().any(|(_, e)| has_agg(e));
    let order_has_agg = bound_order.iter().any(|o| match o {
        BoundOrder::Expr(e, _) => has_agg(e),
        BoundOrder::Proj(_, _) => false,
    });
    let is_grouped = !bound_group_by.is_empty()
        || select_has_agg
        || bound_having.as_ref().is_some_and(has_agg)
        || order_has_agg;

    if let Some(where_expr) = &bound_where {
        let mut filtered = Vec::with_capacity(rows.len());
        for (i, r) in rows.into_iter().enumerate() {
            if i.is_multiple_of(4096) {
                guard.check()?;
            }
            if eval_expr(where_expr, &r, None)?.is_truthy() {
                filtered.push(r);
            }
        }
        rows = filtered;
    }

    if !is_grouped && bound_having.is_none() && !stmt.distinct && bound_order.is_empty() {
        let start = stmt.offset.min(rows.len());
        let end = stmt
            .limit
            .map_or(rows.len(), |l| start.saturating_add(l).min(rows.len()));
        let mut final_rows = Vec::with_capacity(end.saturating_sub(start));
        for (i, r) in rows[start..end].iter().enumerate() {
            if i.is_multiple_of(4096) {
                guard.check()?;
            }
            let mut proj_vals = Vec::with_capacity(projections.len());
            for (_, expr) in &projections {
                proj_vals.push(eval_expr(expr, r, None)?);
            }
            final_rows.push(proj_vals);
        }
        return Ok((out_cols, final_rows));
    }

    let mut out_rows: Vec<(Vec<Val>, Vec<Val>)> = Vec::new();
    let eval_order =
        |proj_vals: &[Val], base_row: &[Val], grp: Option<&[&[Val]]>| -> Result<Vec<Val>> {
            let mut ov = Vec::with_capacity(bound_order.len());
            for bo in &bound_order {
                match bo {
                    BoundOrder::Proj(idx, _) => ov.push(proj_vals[*idx].clone()),
                    BoundOrder::Expr(e, _) => ov.push(eval_expr(e, base_row, grp)?),
                }
            }
            Ok(ov)
        };

    if is_grouped {
        let mut groups: Vec<Vec<usize>> = Vec::new();
        if bound_group_by.is_empty() {
            groups.push((0..rows.len()).collect());
        } else {
            let mut map: HashMap<String, usize> = HashMap::new();
            for (ri, r) in rows.iter().enumerate() {
                if ri.is_multiple_of(4096) {
                    guard.check()?;
                }
                let mut key = String::new();
                for ge in &bound_group_by {
                    eval_expr(ge, r, None)?.frame_into(&mut key);
                }
                if let Some(&gi) = map.get(&key) {
                    groups[gi].push(ri);
                } else {
                    map.insert(key, groups.len());
                    groups.push(vec![ri]);
                }
            }
        }
        let empty_row = vec![Val::Null; schema.width];
        for (gi, indices) in groups.into_iter().enumerate() {
            if gi.is_multiple_of(1024) {
                guard.check()?;
            }
            let slice_refs: Vec<&[Val]> = indices.iter().map(|&i| rows[i].as_slice()).collect();
            let rep = slice_refs.first().copied().unwrap_or(empty_row.as_slice());
            if let Some(having) = &bound_having {
                if !eval_expr(having, rep, Some(&slice_refs))?.is_truthy() {
                    continue;
                }
            }
            let mut proj_vals = Vec::with_capacity(projections.len());
            for (_, expr) in &projections {
                proj_vals.push(eval_expr(expr, rep, Some(&slice_refs))?);
            }
            let order_vals = eval_order(&proj_vals, rep, Some(&slice_refs))?;
            out_rows.push((proj_vals, order_vals));
        }
    } else {
        for (i, r) in rows.iter().enumerate() {
            if i.is_multiple_of(4096) {
                guard.check()?;
            }
            if let Some(having) = &bound_having {
                if !eval_expr(having, r, None)?.is_truthy() {
                    continue;
                }
            }
            let mut proj_vals = Vec::with_capacity(projections.len());
            for (_, expr) in &projections {
                proj_vals.push(eval_expr(expr, r, None)?);
            }
            let order_vals = eval_order(&proj_vals, r, None)?;
            out_rows.push((proj_vals, order_vals));
        }
    }
    drop(rows);

    if stmt.distinct {
        let mut seen = HashSet::new();
        out_rows.retain(|(proj, _)| {
            let mut key = String::new();
            for v in proj {
                v.frame_distinct(&mut key);
            }
            seen.insert(key)
        });
    }

    if !bound_order.is_empty() {
        let descs: Vec<bool> = bound_order
            .iter()
            .map(|o| match o {
                BoundOrder::Proj(_, d) | BoundOrder::Expr(_, d) => *d,
            })
            .collect();
        out_rows.sort_by(|a, b| {
            for (i, &desc) in descs.iter().enumerate() {
                let ord = cmp_vals_order(&a.1[i], &b.1[i], desc);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            Ordering::Equal
        });
    }

    let start = stmt.offset.min(out_rows.len());
    let mut final_rows: Vec<Vec<Val>> = out_rows
        .into_iter()
        .skip(start)
        .map(|(p, _)| p)
        .collect();
    if let Some(lim) = stmt.limit {
        final_rows.truncate(lim);
    }
    guard.check()?;
    Ok((out_cols, final_rows))
}

pub fn execute_sql(sources: &[SqlSource], sql: &str) -> Result<SqlResult> {
    let t0 = Instant::now();
    let (columns, raw_rows) = execute_raw(sources, sql)?;
    let total_rows = raw_rows.len() as u64;
    let truncated = total_rows > SQL_UI_ROW_CAP as u64;
    let rows = raw_rows
        .into_iter()
        .take(SQL_UI_ROW_CAP)
        .map(|r| r.into_iter().map(|v| v.as_text()).collect())
        .collect();
    Ok(SqlResult {
        columns,
        rows,
        total_rows,
        truncated,
        elapsed_ms: t0.elapsed().as_millis() as u64,
    })
}

fn unique_json_keys(headers: &[String]) -> Vec<String> {
    let mut reserved: HashSet<String> = headers.iter().cloned().collect();
    let mut next: HashMap<&str, usize> = HashMap::new();
    headers
        .iter()
        .map(|h| {
            let entry = next.entry(h.as_str()).or_insert(1);
            let mut key = h.clone();
            if *entry > 1 {
                loop {
                    let cand = format!("{h} ({})", *entry);
                    *entry += 1;
                    if reserved.insert(cand.clone()) {
                        key = cand;
                        break;
                    }
                }
            } else {
                *entry = 2;
            }
            key
        })
        .collect()
}

fn val_to_json(v: &Val) -> serde_json::Value {
    match v {
        Val::Null => serde_json::Value::Null,
        Val::Bool(b) => serde_json::Value::Bool(*b),
        Val::Num(n) => {
            let clean = if *n == 0.0 { 0.0 } else { *n };
            serde_json::Number::from_f64(clean)
                .map(serde_json::Value::Number)
                .unwrap_or(serde_json::Value::Null)
        }
        Val::Text(s) => serde_json::Value::String(s.clone()),
    }
}

fn write_sql_result<W: Write>(
    columns: &[String],
    rows: &[Vec<Val>],
    format: &str,
    mut writer: W,
) -> Result<()> {
    match format {
        "csv" | "tsv" => {
            let delim = if format == "tsv" { b'\t' } else { b',' };
            let mut wtr = csv::WriterBuilder::new()
                .delimiter(delim)
                .from_writer(&mut writer);
            wtr.write_record(columns).map_err(err)?;
            for r in rows {
                let fields: Vec<String> = r.iter().map(Val::as_text).collect();
                wtr.write_record(&fields).map_err(err)?;
            }
            wtr.flush().map_err(err)?;
        }
        "json" => {
            let keys = unique_json_keys(columns);
            writer.write_all(b"[\n").map_err(err)?;
            for (idx, r) in rows.iter().enumerate() {
                if idx > 0 {
                    writer.write_all(b",\n").map_err(err)?;
                }
                let mut obj = serde_json::Map::with_capacity(keys.len());
                for (i, k) in keys.iter().enumerate() {
                    obj.insert(
                        k.clone(),
                        r.get(i).map_or(serde_json::Value::Null, val_to_json),
                    );
                }
                serde_json::to_writer(&mut writer, &serde_json::Value::Object(obj))
                    .map_err(err)?;
            }
            writer.write_all(b"\n]\n").map_err(err)?;
        }
        "jsonl" => {
            let keys = unique_json_keys(columns);
            for r in rows {
                let mut obj = serde_json::Map::with_capacity(keys.len());
                for (i, k) in keys.iter().enumerate() {
                    obj.insert(
                        k.clone(),
                        r.get(i).map_or(serde_json::Value::Null, val_to_json),
                    );
                }
                serde_json::to_writer(&mut writer, &serde_json::Value::Object(obj))
                    .map_err(err)?;
                writer.write_all(b"\n").map_err(err)?;
            }
        }
        _ => return Err("Formato de exportación SQL no válido (usa csv, tsv, json o jsonl).".into()),
    }
    Ok(())
}

pub fn export_sql(sources: &[SqlSource], sql: &str, format: &str, path: &Path) -> Result<u64> {
    let destination =
        crate::engine::recovery::export_stamp(path, sources.iter().filter_map(|s| s.doc.path()))?;
    if !matches!(format, "csv" | "tsv" | "json" | "jsonl") {
        return Err("Formato de exportación SQL no válido (usa csv, tsv, json o jsonl).".into());
    }
    if path.file_name().is_none() {
        return Err("Ruta de destino no válida.".into());
    }
    let parent = output_parent(path)?;
    let (columns, rows) = execute_raw(sources, sql)?;
    for s in sources {
        s.doc.check_source()?;
    }
    let tmp = NamedTempFile::new_in(parent).map_err(err)?;
    {
        let mut bw = BufWriter::new(tmp.as_file());
        write_sql_result(&columns, &rows, format, &mut bw)?;
        bw.flush().map_err(err)?;
    }
    tmp.as_file().sync_all().map_err(err)?;
    recovery::publish(tmp, path, destination)?;
    Ok(rows.len() as u64)
}

/// Convenience helper for CLI stdout streaming without duplicating value conversion.
pub fn execute_sql_to_writer<W: Write>(
    sources: &[SqlSource],
    sql: &str,
    format: &str,
    writer: W,
) -> Result<u64> {
    let (columns, rows) = execute_raw(sources, sql)?;
    write_sql_result(&columns, &rows, format, writer)?;
    Ok(rows.len() as u64)
}
