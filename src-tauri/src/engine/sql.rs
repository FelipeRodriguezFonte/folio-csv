//! Read-only SQL query engine over open Folio CSV documents.
//! Supports SELECT [DISTINCT], FROM, INNER/LEFT/RIGHT/FULL JOIN (hash join for
//! equi-predicates, bounded nested-loop otherwise), WHERE, GROUP BY, HAVING,
//! ORDER BY (alias, ordinal, or expression), LIMIT/OFFSET, CASE WHEN, scalar &
//! aggregate functions, O(n·m) iterative LIKE/ILIKE, and atomic CSV/TSV/JSON/JSONL export.
use super::*;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::time::Instant;
use tempfile::NamedTempFile;

pub const MAX_SQL_DEPTH: usize = 64;
pub const SQL_UI_ROW_CAP: usize = 5_000;
pub const SQL_MAX_ROWS: usize = 500_000;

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

// ---------- Alias normalization & public table listing ----------

fn normalize_alias(name: &str) -> String {
    let trimmed = name.trim();
    let no_gz = if trimmed.len() >= 3 && trimmed[trimmed.len() - 3..].eq_ignore_ascii_case(".gz") {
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
            }
        })
        .collect()
}

// ---------- Value representation ----------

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
                if let Some(n) = parse_canonical_number_for_key(s) {
                    let _ = write!(out, "D{}:{n};", n.len());
                } else {
                    let _ = write!(out, "S{}:{s};", s.len());
                }
            }
        }
    }

    fn key(&self) -> String {
        let mut out = String::new();
        self.frame_into(&mut out);
        out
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
        let s = format!("{v}");
        s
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

/// Only treats plain numbers (without leading-zero IDs like `"001"`) as numeric keys.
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
    let n = filter::decimal(s)?;
    Some(format_num(n))
}

fn is_plain_numeric_text(raw: &str) -> bool {
    parse_canonical_number_for_key(raw).is_some()
}

fn cmp_vals(a: &Val, b: &Val) -> Option<Ordering> {
    match (a, b) {
        (Val::Null, _) | (_, Val::Null) => None,
        (Val::Num(x), y) => y.as_num().and_then(|yv| x.partial_cmp(&yv)),
        (x, Val::Num(y)) => x.as_num().and_then(|xv| xv.partial_cmp(y)),
        (Val::Bool(x), Val::Bool(y)) => Some(x.cmp(y)),
        (Val::Text(x), Val::Text(y)) => {
            if let (Some(dx), Some(dy)) = (filter::parse_date(x), filter::parse_date(y)) {
                return Some(dx.cmp(&dy));
            }
            if is_plain_numeric_text(x) && is_plain_numeric_text(y) {
                if let (Some(nx), Some(ny)) = (parse_sql_number(x), parse_sql_number(y)) {
                    return nx.partial_cmp(&ny);
                }
            }
            Some(x.cmp(y))
        }
        _ => Some(a.as_text().cmp(&b.as_text())),
    }
}

fn cmp_vals_order(a: &Val, b: &Val, desc: bool) -> Ordering {
    match (a.is_null(), b.is_null()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return if desc { Ordering::Less } else { Ordering::Greater },
        (false, true) => return if desc { Ordering::Greater } else { Ordering::Less },
        (false, false) => {}
    }
    let ord = cmp_vals(a, b).unwrap_or_else(|| a.as_text().cmp(&b.as_text()));
    if desc { ord.reverse() } else { ord }
}

/// Iterative O(n·m) LIKE matcher with O(m) space. No regex or exponential backtracking.
fn like_match(text: &str, pattern: &str, escape: Option<char>, case_insensitive: bool) -> bool {
    let t: Vec<char> = if case_insensitive {
        text.to_lowercase().chars().collect()
    } else {
        text.chars().collect()
    };
    let raw_p: Vec<char> = if case_insensitive {
        pattern.to_lowercase().chars().collect()
    } else {
        pattern.chars().collect()
    };
    #[derive(Clone, Copy)]
    enum Pat {
        Any,
        One,
        Lit(char),
    }
    let mut pat = Vec::with_capacity(raw_p.len());
    let mut i = 0;
    while i < raw_p.len() {
        let c = raw_p[i];
        if escape == Some(c) && i + 1 < raw_p.len() {
            pat.push(Pat::Lit(raw_p[i + 1]));
            i += 2;
        } else if c == '%' {
            if !matches!(pat.last(), Some(Pat::Any)) {
                pat.push(Pat::Any);
            }
            i += 1;
        } else if c == '_' {
            pat.push(Pat::One);
            i += 1;
        } else {
            pat.push(Pat::Lit(c));
            i += 1;
        }
    }
    let m = pat.len();
    let mut prev = vec![false; m + 1];
    let mut curr = vec![false; m + 1];
    prev[0] = true;
    for j in 1..=m {
        prev[j] = matches!(pat[j - 1], Pat::Any) && prev[j - 1];
    }
    for &tc in &t {
        curr[0] = false;
        for j in 1..=m {
            curr[j] = match pat[j - 1] {
                Pat::Any => prev[j] || curr[j - 1],
                Pat::One => prev[j - 1],
                Pat::Lit(pc) => prev[j - 1] && tc == pc,
            };
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[m]
}

fn extract_date_parts(s: &str) -> Option<(i32, i32, i32)> {
    let t = s.trim();
    filter::parse_date(t)?;
    let b = t.as_bytes();
    if b.len() >= 10 && b[4] == b'-' && b[7] == b'-' {
        let y = std::str::from_utf8(&b[0..4]).ok()?.parse().ok()?;
        let m = std::str::from_utf8(&b[5..7]).ok()?.parse().ok()?;
        let d = std::str::from_utf8(&b[8..10]).ok()?.parse().ok()?;
        return Some((y, m, d));
    }
    if b.len() == 10 && b[2] == b'/' && b[5] == b'/' {
        let d = std::str::from_utf8(&b[0..2]).ok()?.parse().ok()?;
        let m = std::str::from_utf8(&b[3..5]).ok()?.parse().ok()?;
        let y = std::str::from_utf8(&b[6..10]).ok()?.parse().ok()?;
        return Some((y, m, d));
    }
    None
}

// ---------- Lexer ----------

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Word(String),
    Quoted(String), // "ident", `ident`, [ident]
    Str(String),    // 'literal'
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
    Concat, // ||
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
        // Single-line comment --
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
        // Block comment /* ... */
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
    Col { table: Option<String>, name: String },
    Star,
    Unary { neg: bool, expr: Box<Expr> },
    Not(Box<Expr>),
    Binary { op: BinOp, left: Box<Expr>, right: Box<Expr> },
    IsNull { expr: Box<Expr>, negated: bool },
    Like {
        expr: Box<Expr>,
        pattern: Box<Expr>,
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
        Self { tokens, pos: 0, depth: 0 }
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
            return Err(format!("Token inesperado al final de la consulta: {:?}.", self.peek()));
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
            } else {
                // Check alias.*
                if matches!(self.peek(), Tok::Word(_) | Tok::Quoted(_))
                    && self.tokens.get(self.pos + 1) == Some(&Tok::Dot)
                    && self.tokens.get(self.pos + 2) == Some(&Tok::Star)
                {
                    let tbl = self.parse_ident("Alias no válido.")?;
                    self.advance(); // .
                    self.advance(); // *
                    items.push(SelectItem::TableAll(tbl));
                } else {
                    let expr = self.parse_expr()?;
                    let alias = self.parse_opt_alias()?;
                    items.push(SelectItem::Expr { expr, alias });
                }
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
            let res = self.parse_not();
            self.leave();
            return Ok(Expr::Not(Box::new(res?)));
        }
        self.parse_cmp()
    }

    fn parse_cmp(&mut self) -> Result<Expr> {
        let expr = self.parse_concat()?;
        if self.eat_kw("IS") {
            let negated = self.eat_kw("NOT");
            self.expect_kw("NULL")?;
            return Ok(Expr::IsNull {
                expr: Box::new(expr),
                negated,
            });
        }
        let negated = self.eat_kw("NOT");
        if self.is_kw("LIKE") || self.is_kw("ILIKE") {
            let insensitive = self.eat_kw("ILIKE");
            if !insensitive {
                self.advance();
            }
            let pattern = self.parse_concat()?;
            let escape = if self.eat_kw("ESCAPE") {
                match self.advance() {
                    Tok::Str(s) if s.chars().count() == 1 => Some(s.chars().next().unwrap()),
                    _ => return Err("ESCAPE requiere un único carácter entre comillas simples.".into()),
                }
            } else {
                None
            };
            return Ok(Expr::Like {
                expr: Box::new(expr),
                pattern: Box::new(pattern),
                escape,
                negated,
                insensitive,
            });
        }
        if self.eat_kw("IN") {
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
            let res = self.parse_unary();
            self.leave();
            return Ok(Expr::Unary {
                neg: true,
                expr: Box::new(res?),
            });
        }
        if self.eat_tok(&Tok::Plus) {
            self.enter()?;
            let res = self.parse_unary();
            self.leave();
            return Ok(Expr::Unary {
                neg: false,
                expr: Box::new(res?),
            });
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Expr> {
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
                                self.expect_tok(&Tok::RParen, "Se esperaba ')' tras los argumentos.")?;
                            }
                            Ok(Expr::Func {
                                name: up,
                                distinct,
                                args,
                            })
                        } else if self.eat_tok(&Tok::Dot) {
                            let col = self.parse_ident("Se esperaba un nombre de columna tras '.'.")?;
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

// ---------- Resolution & Execution ----------

const AGG_FUNCS: &[&str] = &["COUNT", "SUM", "AVG", "MIN", "MAX"];

#[derive(Clone)]
struct TableSpan {
    aliases: Vec<String>, // lowercase alias + stem name
    display_alias: String,
    start: usize,
    names: Vec<String>,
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
            .find(|t| t.aliases.iter().any(|a| a == &low))
    }

    fn resolve_col(&self, table: Option<&str>, name: &str) -> Result<usize> {
        let target = name.to_lowercase();
        if let Some(tbl) = table {
            let span = self
                .find_table(tbl)
                .ok_or_else(|| format!("Tabla o alias desconocido: '{tbl}'."))?;
            let pos = span
                .names
                .iter()
                .position(|c| c.to_lowercase() == target)
                .ok_or_else(|| format!("La columna '{name}' no existe en la tabla '{tbl}'."))?;
            return Ok(span.start + pos);
        }
        let mut found: Option<usize> = None;
        let mut hits = Vec::new();
        for span in &self.tables {
            for (i, c) in span.names.iter().enumerate() {
                if c.to_lowercase() == target {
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

fn load_source(src: &SqlSource) -> Result<(Vec<String>, Vec<Vec<Val>>)> {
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
        src.doc.read_logical(&mut reader, &mut next, id, &mut rec, &layout, &edits)?;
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

fn expr_refs_side(expr: &Expr, schema: &Schema, left_width: usize) -> Result<(bool, bool)> {
    match expr {
        Expr::Col { table, name } => {
            let idx = schema.resolve_col(table.as_deref(), name)?;
            Ok((idx < left_width, idx >= left_width))
        }
        Expr::Unary { expr, .. } | Expr::Not(expr) | Expr::IsNull { expr, .. } => {
            expr_refs_side(expr, schema, left_width)
        }
        Expr::Binary { left, right, .. } => {
            let (l1, r1) = expr_refs_side(left, schema, left_width)?;
            let (l2, r2) = expr_refs_side(right, schema, left_width)?;
            Ok((l1 || l2, r1 || r2))
        }
        Expr::Like { expr, pattern, .. } => {
            let (l1, r1) = expr_refs_side(expr, schema, left_width)?;
            let (l2, r2) = expr_refs_side(pattern, schema, left_width)?;
            Ok((l1 || l2, r1 || r2))
        }
        Expr::InList { expr, list, .. } => {
            let mut res = expr_refs_side(expr, schema, left_width)?;
            for item in list {
                let (l, r) = expr_refs_side(item, schema, left_width)?;
                res.0 |= l;
                res.1 |= r;
            }
            Ok(res)
        }
        Expr::Between { expr, low, high, .. } => {
            let (l1, r1) = expr_refs_side(expr, schema, left_width)?;
            let (l2, r2) = expr_refs_side(low, schema, left_width)?;
            let (l3, r3) = expr_refs_side(high, schema, left_width)?;
            Ok((l1 || l2 || l3, r1 || r2 || r3))
        }
        Expr::Case {
            operand,
            whens,
            else_expr,
        } => {
            let mut res = (false, false);
            if let Some(op) = operand {
                res = expr_refs_side(op, schema, left_width)?;
            }
            for (c, t) in whens {
                let (lc, rc) = expr_refs_side(c, schema, left_width)?;
                let (lt, rt) = expr_refs_side(t, schema, left_width)?;
                res.0 |= lc || lt;
                res.1 |= rc || rt;
            }
            if let Some(el) = else_expr {
                let (l, r) = expr_refs_side(el, schema, left_width)?;
                res.0 |= l;
                res.1 |= r;
            }
            Ok(res)
        }
        Expr::Func { args, .. } => {
            let mut res = (false, false);
            for a in args {
                let (l, r) = expr_refs_side(a, schema, left_width)?;
                res.0 |= l;
                res.1 |= r;
            }
            Ok(res)
        }
        _ => Ok((false, false)),
    }
}

fn split_and(expr: &Expr, out: &mut Vec<Expr>) {
    if let Expr::Binary { op: BinOp::And, left, right } = expr {
        split_and(left, out);
        split_and(right, out);
    } else {
        out.push(expr.clone());
    }
}

fn eval_expr(expr: &Expr, schema: &Schema, row: &[Val], group: Option<&[&[Val]]>) -> Result<Val> {
    match expr {
        Expr::Null => Ok(Val::Null),
        Expr::Bool(b) => Ok(Val::Bool(*b)),
        Expr::Num(n) => Ok(Val::Num(*n)),
        Expr::Str(s) => Ok(Val::Text(s.clone())),
        Expr::Star => Err("'*' solo se puede usar en SELECT o COUNT(*).".into()),
        Expr::Col { table, name } => {
            let idx = schema.resolve_col(table.as_deref(), name)?;
            Ok(row.get(idx).cloned().unwrap_or(Val::Null))
        }
        Expr::Unary { neg, expr } => {
            let v = eval_expr(expr, schema, row, group)?;
            if v.is_null() {
                return Ok(Val::Null);
            }
            let n = v.as_num().ok_or("Operador unario requiere un valor numérico.")?;
            Ok(Val::Num(if *neg { -n } else { n }))
        }
        Expr::Not(inner) => {
            let v = eval_expr(inner, schema, row, group)?;
            if v.is_null() {
                Ok(Val::Null)
            } else {
                Ok(Val::Bool(!v.is_truthy()))
            }
        }
        Expr::IsNull { expr, negated } => {
            let v = eval_expr(expr, schema, row, group)?;
            Ok(Val::Bool(if *negated { !v.is_null() } else { v.is_null() }))
        }
        Expr::Binary { op: BinOp::And, left, right } => {
            let lv = eval_expr(left, schema, row, group)?;
            if matches!(lv, Val::Bool(false)) {
                return Ok(Val::Bool(false));
            }
            let rv = eval_expr(right, schema, row, group)?;
            if matches!(rv, Val::Bool(false)) {
                Ok(Val::Bool(false))
            } else if lv.is_null() || rv.is_null() {
                Ok(Val::Null)
            } else {
                Ok(Val::Bool(lv.is_truthy() && rv.is_truthy()))
            }
        }
        Expr::Binary { op: BinOp::Or, left, right } => {
            let lv = eval_expr(left, schema, row, group)?;
            if matches!(lv, Val::Bool(true)) {
                return Ok(Val::Bool(true));
            }
            let rv = eval_expr(right, schema, row, group)?;
            if matches!(rv, Val::Bool(true)) {
                Ok(Val::Bool(true))
            } else if lv.is_null() || rv.is_null() {
                Ok(Val::Null)
            } else {
                Ok(Val::Bool(lv.is_truthy() || rv.is_truthy()))
            }
        }
        Expr::Binary { op, left, right } => {
            let lv = eval_expr(left, schema, row, group)?;
            let rv = eval_expr(right, schema, row, group)?;
            match op {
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
                        Ok(Val::Num(out))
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
            escape,
            negated,
            insensitive,
        } => {
            let v = eval_expr(expr, schema, row, group)?;
            let p = eval_expr(pattern, schema, row, group)?;
            if v.is_null() || p.is_null() {
                return Ok(Val::Null);
            }
            let m = like_match(&v.as_text(), &p.as_text(), *escape, *insensitive);
            Ok(Val::Bool(if *negated { !m } else { m }))
        }
        Expr::InList { expr, list, negated } => {
            let v = eval_expr(expr, schema, row, group)?;
            if v.is_null() {
                return Ok(Val::Null);
            }
            let mut saw_null = false;
            for item in list {
                let iv = eval_expr(item, schema, row, group)?;
                if iv.is_null() {
                    saw_null = true;
                } else if cmp_vals(&v, &iv) == Some(Ordering::Equal) {
                    return Ok(Val::Bool(!*negated));
                }
            }
            if saw_null {
                Ok(Val::Null)
            } else {
                Ok(Val::Bool(*negated))
            }
        }
        Expr::Between { expr, low, high, negated } => {
            let v = eval_expr(expr, schema, row, group)?;
            let lo = eval_expr(low, schema, row, group)?;
            let hi = eval_expr(high, schema, row, group)?;
            if v.is_null() || lo.is_null() || hi.is_null() {
                return Ok(Val::Null);
            }
            let (Some(o1), Some(o2)) = (cmp_vals(&v, &lo), cmp_vals(&v, &hi)) else {
                return Ok(Val::Null);
            };
            let inside = o1 != Ordering::Less && o2 != Ordering::Greater;
            Ok(Val::Bool(if *negated { !inside } else { inside }))
        }
        Expr::Case {
            operand,
            whens,
            else_expr,
        } => {
            let target = match operand {
                Some(op) => Some(eval_expr(op, schema, row, group)?),
                None => None,
            };
            for (cond, then_expr) in whens {
                let hit = match &target {
                    Some(t) => {
                        let cv = eval_expr(cond, schema, row, group)?;
                        cmp_vals(t, &cv) == Some(Ordering::Equal)
                    }
                    None => eval_expr(cond, schema, row, group)?.is_truthy(),
                };
                if hit {
                    return eval_expr(then_expr, schema, row, group);
                }
            }
            match else_expr {
                Some(el) => eval_expr(el, schema, row, group),
                None => Ok(Val::Null),
            }
        }
        Expr::Func { name, distinct, args } => {
            if AGG_FUNCS.contains(&name.as_str()) {
                let Some(rows) = group else {
                    return Err(format!("Función agregada {name} no válida en este contexto."));
                };
                return eval_agg(name, *distinct, args, schema, rows);
            }
            eval_scalar(name, args, schema, row, group)
        }
    }
}

fn eval_agg(
    name: &str,
    distinct: bool,
    args: &[Expr],
    schema: &Schema,
    rows: &[&[Val]],
) -> Result<Val> {
    if name == "COUNT" {
        if args.len() != 1 {
            return Err("COUNT requiere exactamente 1 argumento.".into());
        }
        if matches!(args[0], Expr::Star) {
            return Ok(Val::Num(rows.len() as f64));
        }
        if has_agg(&args[0]) {
            return Err("No se permiten agregaciones anidadas.".into());
        }
        let mut seen = HashSet::new();
        let mut count = 0u64;
        for r in rows {
            let v = eval_expr(&args[0], schema, r, None)?;
            if v.is_null() {
                continue;
            }
            if distinct {
                if seen.insert(v.key()) {
                    count += 1;
                }
            } else {
                count += 1;
            }
        }
        return Ok(Val::Num(count as f64));
    }
    if args.len() != 1 {
        return Err(format!("{name} requiere exactamente 1 argumento."));
    }
    if has_agg(&args[0]) {
        return Err("No se permiten agregaciones anidadas.".into());
    }
    let mut seen = HashSet::new();
    match name {
        "SUM" | "AVG" => {
            let mut sum = 0.0f64;
            let mut cnt = 0u64;
            for r in rows {
                let v = eval_expr(&args[0], schema, r, None)?;
                if let Some(n) = v.as_num() {
                    if !distinct || seen.insert(v.key()) {
                        sum += n;
                        cnt += 1;
                    }
                }
            }
            if cnt == 0 {
                Ok(Val::Null)
            } else if name == "SUM" {
                Ok(Val::Num(sum))
            } else {
                Ok(Val::Num(sum / cnt as f64))
            }
        }
        "MIN" | "MAX" => {
            let mut best: Option<Val> = None;
            for r in rows {
                let v = eval_expr(&args[0], schema, r, None)?;
                if v.is_null() {
                    continue;
                }
                let replace = match &best {
                    None => true,
                    Some(cur) => {
                        let ord = cmp_vals(&v, cur).unwrap_or_else(|| v.as_text().cmp(&cur.as_text()));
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

fn eval_scalar(
    name: &str,
    args: &[Expr],
    schema: &Schema,
    row: &[Val],
    group: Option<&[&[Val]]>,
) -> Result<Val> {
    let eval = |i: usize| eval_expr(&args[i], schema, row, group);
    match name {
        "LOWER" => {
            if args.len() != 1 {
                return Err("LOWER requiere 1 argumento.".into());
            }
            let v = eval(0)?;
            Ok(if v.is_null() { Val::Null } else { Val::Text(v.as_text().to_lowercase()) })
        }
        "UPPER" => {
            if args.len() != 1 {
                return Err("UPPER requiere 1 argumento.".into());
            }
            let v = eval(0)?;
            Ok(if v.is_null() { Val::Null } else { Val::Text(v.as_text().to_uppercase()) })
        }
        "TRIM" => {
            if args.len() != 1 {
                return Err("TRIM requiere 1 argumento.".into());
            }
            let v = eval(0)?;
            Ok(if v.is_null() { Val::Null } else { Val::Text(v.as_text().trim().to_owned()) })
        }
        "LEN" | "LENGTH" => {
            if args.len() != 1 {
                return Err(format!("{name} requiere 1 argumento."));
            }
            let v = eval(0)?;
            Ok(if v.is_null() { Val::Null } else { Val::Num(v.as_text().chars().count() as f64) })
        }
        "COALESCE" => {
            if args.is_empty() {
                return Err("COALESCE requiere al menos 1 argumento.".into());
            }
            for i in 0..args.len() {
                let v = eval(i)?;
                if !v.is_null() {
                    return Ok(v);
                }
            }
            Ok(Val::Null)
        }
        "IF" => {
            if args.len() != 3 {
                return Err("IF requiere 3 argumentos: IF(condición, si_verdadero, si_falso).".into());
            }
            if eval(0)?.is_truthy() {
                eval(1)
            } else {
                eval(2)
            }
        }
        "ROUND" => {
            if !(1..=2).contains(&args.len()) {
                return Err("ROUND requiere 1 o 2 argumentos.".into());
            }
            let v = eval(0)?;
            let Some(n) = v.as_num() else { return Ok(Val::Null); };
            let decimals = if args.len() == 2 {
                eval(1)?.as_num().unwrap_or(0.0).clamp(0.0, 12.0) as i32
            } else {
                0
            };
            let factor = 10f64.powi(decimals);
            Ok(Val::Num((n * factor).round() / factor))
        }
        "ABS" => {
            if args.len() != 1 {
                return Err("ABS requiere 1 argumento.".into());
            }
            Ok(eval(0)?.as_num().map_or(Val::Null, |n| Val::Num(n.abs())))
        }
        "FLOOR" => {
            if args.len() != 1 {
                return Err("FLOOR requiere 1 argumento.".into());
            }
            Ok(eval(0)?.as_num().map_or(Val::Null, |n| Val::Num(n.floor())))
        }
        "CEIL" | "CEILING" => {
            if args.len() != 1 {
                return Err(format!("{name} requiere 1 argumento."));
            }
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
            if !(2..=3).contains(&args.len()) {
                return Err(format!("{name} requiere 2 o 3 argumentos."));
            }
            let v = eval(0)?;
            if v.is_null() {
                return Ok(Val::Null);
            }
            let s = v.as_text();
            let chars: Vec<char> = s.chars().collect();
            let Some(start_raw) = eval(1)?.as_num() else { return Ok(Val::Null); };
            let start = if start_raw >= 1.0 {
                (start_raw as usize).saturating_sub(1)
            } else {
                0
            };
            if start >= chars.len() {
                return Ok(Val::Text(String::new()));
            }
            let end = if args.len() == 3 {
                let len = eval(2)?.as_num().unwrap_or(0.0).max(0.0) as usize;
                start.saturating_add(len).min(chars.len())
            } else {
                chars.len()
            };
            Ok(Val::Text(chars[start..end].iter().collect()))
        }
        "REPLACE" => {
            if args.len() != 3 {
                return Err("REPLACE requiere 3 argumentos.".into());
            }
            let v = eval(0)?;
            if v.is_null() {
                return Ok(Val::Null);
            }
            let from = eval(1)?.as_text();
            let to = eval(2)?.as_text();
            Ok(Val::Text(v.as_text().replace(&from, &to)))
        }
        "YEAR" | "MONTH" | "DAY" => {
            if args.len() != 1 {
                return Err(format!("{name} requiere 1 argumento."));
            }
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
        Expr::Str(s) => s.clone(),
        _ => "expr".into(),
    }
}

fn run_join(
    schema: &mut Schema,
    left_rows: Vec<Vec<Val>>,
    right_span: TableSpan,
    right_rows: Vec<Vec<Val>>,
    kind: JoinType,
    on: &Expr,
) -> Result<Vec<Vec<Val>>> {
    let left_width = schema.width;
    let right_width = right_span.names.len();
    schema.tables.push(right_span);
    schema.width = left_width + right_width;

    // Split ON into hashable equi-join pairs vs residual predicate.
    let mut parts = Vec::new();
    split_and(on, &mut parts);
    let mut left_keys = Vec::new();
    let mut right_keys = Vec::new();
    let mut residual = Vec::new();
    for p in parts {
        if let Expr::Binary { op: BinOp::Eq, left, right } = &p {
            let (ll, lr) = expr_refs_side(left, schema, left_width)?;
            let (rl, rr) = expr_refs_side(right, schema, left_width)?;
            if ll && !lr && !rl && rr {
                left_keys.push((**left).clone());
                right_keys.push((**right).clone());
                continue;
            }
            if !ll && lr && rl && !rr {
                left_keys.push((**right).clone());
                right_keys.push((**left).clone());
                continue;
            }
        }
        residual.push(p);
    }

    let left_nulls = vec![Val::Null; left_width];
    let right_nulls = vec![Val::Null; right_width];
    let mut out = Vec::new();
    let mut right_matched = vec![false; right_rows.len()];

    let combine = |l: &[Val], r: &[Val]| {
        let mut v = Vec::with_capacity(left_width + right_width);
        v.extend_from_slice(l);
        v.extend_from_slice(r);
        v
    };

    let check_residual = |row: &[Val]| -> Result<bool> {
        for pred in &residual {
            if !eval_expr(pred, schema, row, None)?.is_truthy() {
                return Ok(false);
            }
        }
        Ok(true)
    };

    let check_cap = |len: usize| -> Result<()> {
        if len >= SQL_MAX_ROWS {
            return Err(format!(
                "El resultado del JOIN supera el límite de {} filas.",
                SQL_MAX_ROWS
            ));
        }
        Ok(())
    };

    if !left_keys.is_empty() {
        // Build hash map on right rows.
        let mut index: HashMap<String, Vec<usize>> = HashMap::new();
        let mut probe_buf = Vec::with_capacity(left_width + right_width);
        for (ri, rrow) in right_rows.iter().enumerate() {
            probe_buf.clear();
            probe_buf.extend_from_slice(&left_nulls);
            probe_buf.extend_from_slice(rrow);
            let mut key = String::new();
            let mut has_null = false;
            for rk in &right_keys {
                let v = eval_expr(rk, schema, &probe_buf, None)?;
                if v.is_null() {
                    has_null = true;
                    break;
                }
                v.frame_into(&mut key);
            }
            if !has_null {
                index.entry(key).or_default().push(ri);
            }
        }
        for lrow in &left_rows {
            probe_buf.clear();
            probe_buf.extend_from_slice(lrow);
            probe_buf.extend_from_slice(&right_nulls);
            let mut key = String::new();
            let mut has_null = false;
            for lk in &left_keys {
                let v = eval_expr(lk, schema, &probe_buf, None)?;
                if v.is_null() {
                    has_null = true;
                    break;
                }
                v.frame_into(&mut key);
            }
            let mut matched = false;
            if !has_null {
                if let Some(cands) = index.get(&key) {
                    for &ri in cands {
                        let merged = combine(lrow, &right_rows[ri]);
                        if check_residual(&merged)? {
                            check_cap(out.len())?;
                            out.push(merged);
                            right_matched[ri] = true;
                            matched = true;
                        }
                    }
                }
            }
            if !matched && matches!(kind, JoinType::Left | JoinType::Full) {
                check_cap(out.len())?;
                out.push(combine(lrow, &right_nulls));
            }
        }
    } else {
        // Bounded nested loop for non-equi joins.
        for lrow in &left_rows {
            let mut matched = false;
            for (ri, rrow) in right_rows.iter().enumerate() {
                let merged = combine(lrow, rrow);
                if eval_expr(on, schema, &merged, None)?.is_truthy() {
                    check_cap(out.len())?;
                    out.push(merged);
                    right_matched[ri] = true;
                    matched = true;
                }
            }
            if !matched && matches!(kind, JoinType::Left | JoinType::Full) {
                check_cap(out.len())?;
                out.push(combine(lrow, &right_nulls));
            }
        }
    }

    if matches!(kind, JoinType::Right | JoinType::Full) {
        for (ri, rrow) in right_rows.iter().enumerate() {
            if !right_matched[ri] {
                check_cap(out.len())?;
                out.push(combine(&left_nulls, rrow));
            }
        }
    }
    Ok(out)
}

fn execute_raw(sources: &[SqlSource], sql: &str) -> Result<(Vec<String>, Vec<Vec<Val>>)> {
    if sources.is_empty() {
        return Err("No hay ningún archivo abierto para consultar con SQL.".into());
    }
    let tokens = lex(sql)?;
    let stmt = Parser::new(tokens).parse_stmt()?;
    let source_aliases = assign_aliases(sources);

    // Track used runtime table aliases to detect duplicates.
    let mut used_aliases: HashSet<String> = HashSet::new();
    let make_span = |src_idx: usize, explicit_alias: Option<&str>, start: usize, names: Vec<String>, used: &mut HashSet<String>| -> Result<TableSpan> {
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
        Ok(TableSpan {
            aliases,
            display_alias,
            start,
            names,
        })
    };

    // FROM
    let from_idx = find_source(sources, &source_aliases, &stmt.from.name)?;
    let (from_names, mut rows) = load_source(&sources[from_idx])?;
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
        let (r_names, r_rows) = load_source(&sources[r_idx])?;
        let r_span = make_span(
            r_idx,
            join.table.alias.as_deref(),
            schema.width,
            r_names,
            &mut used_aliases,
        )?;
        rows = run_join(&mut schema, rows, r_span, r_rows, join.kind, &join.on)?;
    }

    // WHERE
    if let Some(where_expr) = &stmt.where_expr {
        if has_agg(where_expr) {
            return Err("No se permiten funciones agregadas en WHERE; usa HAVING.".into());
        }
        let mut filtered = Vec::with_capacity(rows.len());
        for r in rows {
            if eval_expr(where_expr, &schema, &r, None)?.is_truthy() {
                filtered.push(r);
            }
        }
        rows = filtered;
    }

    // Determine whether grouping / aggregation is active.
    let select_has_agg = stmt.items.iter().any(|item| match item {
        SelectItem::Expr { expr, .. } => has_agg(expr),
        _ => false,
    });
    let order_has_agg = stmt.order_by.iter().any(|o| has_agg(&o.expr));
    let is_grouped = !stmt.group_by.is_empty()
        || select_has_agg
        || stmt.having.as_ref().is_some_and(has_agg)
        || order_has_agg;

    // Expand SELECT items into concrete (name, expr) pairs.
    let mut projections: Vec<(String, Expr)> = Vec::new();
    for item in &stmt.items {
        match item {
            SelectItem::All => {
                for span in &schema.tables {
                    for c in &span.names {
                        projections.push((
                            c.clone(),
                            Expr::Col {
                                table: Some(span.display_alias.clone()),
                                name: c.clone(),
                            },
                        ));
                    }
                }
            }
            SelectItem::TableAll(alias) => {
                let span = schema
                    .find_table(alias)
                    .ok_or_else(|| format!("Tabla o alias desconocido: '{alias}'."))?;
                for c in &span.names {
                    projections.push((
                        c.clone(),
                        Expr::Col {
                            table: Some(span.display_alias.clone()),
                            name: c.clone(),
                        },
                    ));
                }
            }
            SelectItem::Expr { expr, alias } => {
                let name = alias.clone().unwrap_or_else(|| expr_label(expr));
                projections.push((name, expr.clone()));
            }
        }
    }
    let out_cols: Vec<String> = projections.iter().map(|(n, _)| n.clone()).collect();
    let alias_map: HashMap<String, usize> = out_cols
        .iter()
        .enumerate()
        .map(|(i, n)| (n.to_lowercase(), i))
        .collect();

    // Build rows paired with optional order sort keys BEFORE DISTINCT/OFFSET/LIMIT.
    let mut out_rows: Vec<(Vec<Val>, Vec<Val>)> = Vec::new();
    let resolve_order_expr = |oe: &OrderItem,
                              proj_vals: &[Val],
                              base_row: &[Val],
                              grp: Option<&[&[Val]]>|
     -> Result<Val> {
        if let Expr::Num(n) = oe.expr {
            if n.fract() == 0.0 && n >= 1.0 && (n as usize) <= proj_vals.len() {
                return Ok(proj_vals[n as usize - 1].clone());
            }
        }
        if let Expr::Col { table: None, name } = &oe.expr {
            if let Some(&idx) = alias_map.get(&name.to_lowercase()) {
                return Ok(proj_vals[idx].clone());
            }
        }
        eval_expr(&oe.expr, &schema, base_row, grp)
    };

    if is_grouped {
        let mut groups: Vec<(Vec<Val>, Vec<usize>)> = Vec::new();
        if stmt.group_by.is_empty() {
            // Always emit 1 group even when input is empty (COUNT(*) = 0).
            groups.push((Vec::new(), (0..rows.len()).collect()));
        } else {
            let mut map: HashMap<String, usize> = HashMap::new();
            for (ri, r) in rows.iter().enumerate() {
                let mut key = String::new();
                let mut gvals = Vec::with_capacity(stmt.group_by.len());
                for ge in &stmt.group_by {
                    if has_agg(ge) {
                        return Err("No se permiten funciones agregadas en GROUP BY.".into());
                    }
                    let v = eval_expr(ge, &schema, r, None)?;
                    v.frame_into(&mut key);
                    gvals.push(v);
                }
                if let Some(&gi) = map.get(&key) {
                    groups[gi].1.push(ri);
                } else {
                    map.insert(key, groups.len());
                    groups.push((gvals, vec![ri]));
                }
            }
        }
        let empty_row = vec![Val::Null; schema.width];
        for (_, indices) in groups {
            let slice_refs: Vec<&[Val]> = indices.iter().map(|&i| rows[i].as_slice()).collect();
            let rep = slice_refs.first().copied().unwrap_or(empty_row.as_slice());
            if let Some(having) = &stmt.having {
                if !eval_expr(having, &schema, rep, Some(&slice_refs))?.is_truthy() {
                    continue;
                }
            }
            let mut proj_vals = Vec::with_capacity(projections.len());
            for (_, expr) in &projections {
                proj_vals.push(eval_expr(expr, &schema, rep, Some(&slice_refs))?);
            }
            let mut order_vals = Vec::with_capacity(stmt.order_by.len());
            for oe in &stmt.order_by {
                order_vals.push(resolve_order_expr(oe, &proj_vals, rep, Some(&slice_refs))?);
            }
            out_rows.push((proj_vals, order_vals));
        }
    } else {
        for r in &rows {
            if let Some(having) = &stmt.having {
                if !eval_expr(having, &schema, r, None)?.is_truthy() {
                    continue;
                }
            }
            let mut proj_vals = Vec::with_capacity(projections.len());
            for (_, expr) in &projections {
                proj_vals.push(eval_expr(expr, &schema, r, None)?);
            }
            let mut order_vals = Vec::with_capacity(stmt.order_by.len());
            for oe in &stmt.order_by {
                order_vals.push(resolve_order_expr(oe, &proj_vals, r, None)?);
            }
            out_rows.push((proj_vals, order_vals));
        }
    }

    // DISTINCT (preserving first occurrence order)
    if stmt.distinct {
        let mut seen = HashSet::new();
        out_rows.retain(|(proj, _)| {
            let mut key = String::new();
            for v in proj {
                v.frame_into(&mut key);
            }
            seen.insert(key)
        });
    }

    // ORDER BY
    if !stmt.order_by.is_empty() {
        out_rows.sort_by(|a, b| {
            for (i, oe) in stmt.order_by.iter().enumerate() {
                let ord = cmp_vals_order(&a.1[i], &b.1[i], oe.desc);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            Ordering::Equal
        });
    }

    // OFFSET & LIMIT
    let start = stmt.offset.min(out_rows.len());
    let mut final_rows: Vec<Vec<Val>> = out_rows
        .into_iter()
        .skip(start)
        .map(|(p, _)| p)
        .collect();
    if let Some(lim) = stmt.limit {
        final_rows.truncate(lim);
    }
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
        Val::Num(n) => serde_json::Number::from_f64(*n)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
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
            let items: Vec<serde_json::Value> = rows
                .iter()
                .map(|r| {
                    let mut obj = serde_json::Map::with_capacity(keys.len());
                    for (i, k) in keys.iter().enumerate() {
                        obj.insert(k.clone(), r.get(i).map_or(serde_json::Value::Null, val_to_json));
                    }
                    serde_json::Value::Object(obj)
                })
                .collect();
            serde_json::to_writer_pretty(&mut writer, &items).map_err(err)?;
            writer.write_all(b"\n").map_err(err)?;
        }
        "jsonl" => {
            let keys = unique_json_keys(columns);
            for r in rows {
                let mut obj = serde_json::Map::with_capacity(keys.len());
                for (i, k) in keys.iter().enumerate() {
                    obj.insert(k.clone(), r.get(i).map_or(serde_json::Value::Null, val_to_json));
                }
                serde_json::to_writer(&mut writer, &serde_json::Value::Object(obj)).map_err(err)?;
                writer.write_all(b"\n").map_err(err)?;
            }
        }
        _ => return Err("Formato de exportación SQL no válido (usa csv, tsv, json o jsonl).".into()),
    }
    Ok(())
}

pub fn export_sql(sources: &[SqlSource], sql: &str, format: &str, path: &Path) -> Result<u64> {
    if !matches!(format, "csv" | "tsv" | "json" | "jsonl") {
        return Err("Formato de exportación SQL no válido (usa csv, tsv, json o jsonl).".into());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or("Ruta de destino no válida.")?;
    let (columns, rows) = execute_raw(sources, sql)?;
    // Re-check all sources before persisting.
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
    #[cfg(windows)]
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    tmp.persist(path).map_err(|e| err(e.error))?;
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
