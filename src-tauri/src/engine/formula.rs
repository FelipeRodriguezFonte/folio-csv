//! Formula expression engine and atomic multi-column transformations.
use super::structure::Slot;
use super::*;
use regex::Regex;
use std::collections::HashSet;

const MAX_FORMULA_DEPTH: usize = 64;
const MAX_FORMULA_TOKENS: usize = 4_096;
const MAX_FORMULA_NODES: usize = 1_024;
const MAX_REGEX_CACHE: usize = 256;
const FORMULA_CELL_CAP: usize = 200_000;
const FORMULA_PREVIEW_ROWS: usize = 20;
const MAX_FORMULA_ERRORS: usize = 10;
const MAX_SPLIT_PARTS: usize = 20;

// ---------- Value representation ----------

#[derive(Clone, Debug)]
enum Value {
    Empty,
    Bool(bool),
    Number(f64),
    Text(String),
}

fn parse_num_flex(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    let unsigned = t.strip_prefix(['+', '-']).unwrap_or(t);
    if unsigned.contains('.') && unsigned.contains(',') {
        return None;
    }
    let (whole, frac) = match unsigned.split_once([',', '.']) {
        Some((_, "")) => return None,
        Some(parts) => parts,
        None => (unsigned, ""),
    };
    if (whole.is_empty() && frac.is_empty())
        || !whole
            .bytes()
            .chain(frac.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let normalized = if t.contains(',') {
        t.replace(',', ".")
    } else {
        t.to_owned()
    };
    normalized.parse::<f64>().ok().filter(|n| n.is_finite())
}

fn format_number(n: f64) -> String {
    if !n.is_finite() {
        return String::new();
    }
    if n == 0.0 { "0".into() } else { n.to_string() }
}

impl Value {
    fn from_cell(raw: &str) -> Self {
        if raw.is_empty() {
            Self::Empty
        } else {
            Self::Text(raw.to_owned())
        }
    }

    fn as_text(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Bool(b) => if *b { "true" } else { "false" }.into(),
            Self::Number(n) => format_number(*n),
            Self::Text(s) => s.clone(),
        }
    }

    fn as_number(&self) -> Result<f64> {
        match self {
            Self::Number(n) => Ok(*n),
            Self::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
            Self::Empty => Ok(0.0),
            Self::Text(s) => {
                parse_num_flex(s).ok_or_else(|| format!("No es un número válido: «{s}»."))
            }
        }
    }

    fn as_bool(&self) -> bool {
        match self {
            Self::Empty => false,
            Self::Bool(b) => *b,
            Self::Number(n) => *n != 0.0 && !n.is_nan(),
            Self::Text(s) => {
                let t = s.trim();
                !t.is_empty() && !t.eq_ignore_ascii_case("false") && t != "0" && !t.eq_ignore_ascii_case("no")
            }
        }
    }

    fn is_blank(&self) -> bool {
        match self {
            Self::Empty => true,
            Self::Text(s) => s.trim().is_empty(),
            _ => false,
        }
    }
}

// ---------- Lexer ----------

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Number(f64),
    Text(String),
    Bool(bool),
    Col(String),
    Ident(String),
    LParen,
    RParen,
    Comma,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Amp,
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
    And,
    Or,
    Not,
}

fn tokenize(input: &str) -> Result<Vec<Token>> {
    let mut chars = input.chars().peekable();
    let mut tokens = Vec::new();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        match ch {
            '(' => {
                chars.next();
                tokens.push(Token::LParen);
            }
            ')' => {
                chars.next();
                tokens.push(Token::RParen);
            }
            ',' => {
                chars.next();
                tokens.push(Token::Comma);
            }
            '+' => {
                chars.next();
                tokens.push(Token::Plus);
            }
            '-' => {
                chars.next();
                tokens.push(Token::Minus);
            }
            '*' => {
                chars.next();
                tokens.push(Token::Star);
            }
            '/' => {
                chars.next();
                tokens.push(Token::Slash);
            }
            '%' => {
                chars.next();
                tokens.push(Token::Percent);
            }
            '&' => {
                chars.next();
                if chars.peek() == Some(&'&') {
                    chars.next();
                    tokens.push(Token::And);
                } else {
                    tokens.push(Token::Amp);
                }
            }
            '|' => {
                chars.next();
                if chars.peek() == Some(&'|') {
                    chars.next();
                    tokens.push(Token::Or);
                } else {
                    return Err("Operador «|» no válido (usa «||» para OR).".into());
                }
            }
            '=' => {
                chars.next();
                if chars.peek() == Some(&'=') {
                    chars.next();
                }
                tokens.push(Token::Eq);
            }
            '!' => {
                chars.next();
                if chars.peek() == Some(&'=') {
                    chars.next();
                    tokens.push(Token::Neq);
                } else {
                    tokens.push(Token::Not);
                }
            }
            '<' => {
                chars.next();
                if chars.peek() == Some(&'=') {
                    chars.next();
                    tokens.push(Token::Lte);
                } else if chars.peek() == Some(&'>') {
                    chars.next();
                    tokens.push(Token::Neq);
                } else {
                    tokens.push(Token::Lt);
                }
            }
            '>' => {
                chars.next();
                if chars.peek() == Some(&'=') {
                    chars.next();
                    tokens.push(Token::Gte);
                } else {
                    tokens.push(Token::Gt);
                }
            }
            '"' | '\'' => {
                let quote = chars.next().unwrap();
                let mut s = String::new();
                let mut closed = false;
                while let Some(c) = chars.next() {
                    if c == '\\' {
                        let Some(esc) = chars.next() else {
                            return Err("Escape incompleto en cadena de texto.".into());
                        };
                        match esc {
                            'n' => s.push('\n'),
                            't' => s.push('\t'),
                            'r' => s.push('\r'),
                            '\\' => s.push('\\'),
                            '"' => s.push('"'),
                            '\'' => s.push('\''),
                            other => {
                                s.push('\\');
                                s.push(other);
                            }
                        }
                    } else if c == quote {
                        closed = true;
                        break;
                    } else {
                        s.push(c);
                    }
                }
                if !closed {
                    return Err("Cadena de texto sin cerrar.".into());
                }
                tokens.push(Token::Text(s));
            }
            '[' => {
                chars.next();
                let mut name = String::new();
                let mut closed = false;
                while let Some(c) = chars.next() {
                    if c == '\\' {
                        let Some(esc) = chars.next() else {
                            return Err("Escape incompleto en referencia de columna.".into());
                        };
                        if matches!(esc, ']' | '\\') {
                            name.push(esc);
                        } else {
                            name.push('\\');
                            name.push(esc);
                        }
                    } else if c == ']' {
                        closed = true;
                        break;
                    } else {
                        name.push(c);
                    }
                }
                if !closed || name.is_empty() {
                    return Err("Referencia de columna [nombre] no válida.".into());
                }
                tokens.push(Token::Col(name));
            }
            '0'..='9' | '.' => {
                let mut num = String::new();
                let mut has_dot = false;
                while let Some(&c) = chars.peek() {
                    if c.is_ascii_digit() {
                        num.push(c);
                        chars.next();
                    } else if c == '.' && !has_dot {
                        has_dot = true;
                        num.push(c);
                        chars.next();
                    } else {
                        break;
                    }
                }
                let val = num
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .ok_or_else(|| format!("Número no válido: «{num}»."))?;
                tokens.push(Token::Number(val));
            }
            c if c.is_alphabetic() || c == '_' => {
                let mut ident = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_alphanumeric() || c == '_' {
                        ident.push(c);
                        chars.next();
                    } else {
                        break;
                    }
                }
                match ident.to_ascii_uppercase().as_str() {
                    "TRUE" => tokens.push(Token::Bool(true)),
                    "FALSE" => tokens.push(Token::Bool(false)),
                    "AND" => tokens.push(Token::And),
                    "OR" => tokens.push(Token::Or),
                    "NOT" => tokens.push(Token::Not),
                    _ => tokens.push(Token::Ident(ident)),
                }
            }
            other => return Err(format!("Carácter no reconocido en la fórmula: «{other}».")),
        }
    }
    Ok(tokens)
}

// ---------- AST & recursive-descent parser ----------

#[derive(Clone, Debug)]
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
    Comparisons(Box<Expr>, Vec<(BinOp, Expr)>),
    Lit(Value),
    Col(usize),
    Unary {
        op: char,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Call {
        name: String,
        args: Vec<Expr>,
        compiled_regex: Option<Regex>,
    },
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    names: &'a [String],
    nodes: usize,
}

fn known_formula_fn(name: &str) -> Option<(usize, usize)> {
    Some(match name {
        "IF" => (3, 3),
        "IFERROR" => (2, 2),
        "COALESCE" => (1, 32),
        "ISBLANK" | "ISNUMBER" | "ABS" | "FLOOR" | "CEIL" | "SQRT" | "NUM" | "TEXT" | "LEN"
        | "UPPER" | "LOWER" | "TITLE" | "TRIM" | "YEAR" | "MONTH" | "DAY" => (1, 1),
        "ROW" => (0, 0),
        "ROUND" => (1, 2),
        "POW" | "LEFT" | "RIGHT" | "CONTAINS" | "STARTSWITH" | "ENDSWITH" | "DATE_DIFF"
        | "FORMAT_DATE" => (2, 2),
        "MIN" | "MAX" => (1, 64),
        "CONCAT" => (0, 64),
        "MID" | "REPLACE" | "SPLIT_PART" => (3, 3),
        "REGEX_EXTRACT" => (2, 3),
        _ => return None,
    })
}

impl<'a> Parser<'a> {
    fn add_node(&mut self) -> Result<()> {
        self.nodes += 1;
        if self.nodes > MAX_FORMULA_NODES {
            return Err(format!(
                "La fórmula supera el límite de {MAX_FORMULA_NODES} nodos de expresión."
            ));
        }
        Ok(())
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let tok = self.tokens.get(self.pos).cloned();
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn resolve_col(&self, raw: &str) -> Result<usize> {
        let exact: Vec<usize> = self
            .names
            .iter()
            .enumerate()
            .filter(|(_, n)| n.as_str() == raw)
            .map(|(i, _)| i)
            .collect();
        if exact.len() == 1 {
            return Ok(exact[0]);
        }
        if exact.len() > 1 {
            return Err(format!("La columna [{raw}] está repetida y es ambigua."));
        }
        let low = raw.to_lowercase();
        let folded: Vec<usize> = self
            .names
            .iter()
            .enumerate()
            .filter(|(_, n)| n.to_lowercase() == low)
            .map(|(i, _)| i)
            .collect();
        match folded.as_slice() {
            [idx] => Ok(*idx),
            [] => Err(format!("No existe la columna [{raw}].")),
            _ => Err(format!("La columna [{raw}] es ambigua.")),
        }
    }

    fn parse_or(&mut self, depth: usize) -> Result<Expr> {
        if depth > MAX_FORMULA_DEPTH {
            return Err("Expresión demasiado anidada.".into());
        }
        let mut left = self.parse_and(depth + 1)?;
        while self.peek() == Some(&Token::Or) {
            self.add_node()?;
            self.next();
            let right = self.parse_and(depth + 1)?;
            left = Expr::Binary {
                op: BinOp::Or,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self, depth: usize) -> Result<Expr> {
        let mut left = self.parse_not(depth)?;
        while self.peek() == Some(&Token::And) {
            self.add_node()?;
            self.next();
            let right = self.parse_not(depth)?;
            left = Expr::Binary {
                op: BinOp::And,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_not(&mut self, depth: usize) -> Result<Expr> {
        if depth > MAX_FORMULA_DEPTH {
            return Err("Expresión demasiado anidada.".into());
        }
        if self.peek() == Some(&Token::Not) {
            self.next();
            return Ok(Expr::Unary {
                op: '!',
                expr: Box::new(self.parse_not(depth + 1)?),
            });
        }
        self.parse_cmp(depth)
    }

    fn parse_cmp(&mut self, depth: usize) -> Result<Expr> {
        let left = self.parse_concat(depth)?;
        let mut comparisons = Vec::new();
        loop {
            let op = match self.peek() {
                Some(Token::Eq) => BinOp::Eq,
                Some(Token::Neq) => BinOp::Neq,
                Some(Token::Lt) => BinOp::Lt,
                Some(Token::Lte) => BinOp::Lte,
                Some(Token::Gt) => BinOp::Gt,
                Some(Token::Gte) => BinOp::Gte,
                _ => break,
            };
            self.add_node()?;
            self.next();
            comparisons.push((op, self.parse_concat(depth)?));
        }
        Ok(if comparisons.is_empty() { left } else { Expr::Comparisons(Box::new(left), comparisons) })
    }

    fn parse_concat(&mut self, depth: usize) -> Result<Expr> {
        let mut left = self.parse_add(depth)?;
        while self.peek() == Some(&Token::Amp) {
            self.add_node()?;
            self.next();
            let right = self.parse_add(depth)?;
            left = Expr::Binary {
                op: BinOp::Concat,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_add(&mut self, depth: usize) -> Result<Expr> {
        let mut left = self.parse_mul(depth)?;
        loop {
            let op = match self.peek() {
                Some(Token::Plus) => BinOp::Add,
                Some(Token::Minus) => BinOp::Sub,
                _ => break,
            };
            self.add_node()?;
            self.next();
            let right = self.parse_mul(depth)?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_mul(&mut self, depth: usize) -> Result<Expr> {
        let mut left = self.parse_unary(depth)?;
        loop {
            let op = match self.peek() {
                Some(Token::Star) => BinOp::Mul,
                Some(Token::Slash) => BinOp::Div,
                Some(Token::Percent) => BinOp::Mod,
                _ => break,
            };
            self.add_node()?;
            self.next();
            let right = self.parse_unary(depth)?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self, depth: usize) -> Result<Expr> {
        if depth > MAX_FORMULA_DEPTH {
            return Err("Expresión demasiado anidada.".into());
        }
        match self.peek() {
            Some(Token::Plus) => {
                self.next();
                Ok(Expr::Unary {
                    op: '+',
                    expr: Box::new(self.parse_unary(depth + 1)?),
                })
            }
            Some(Token::Minus) => {
                self.next();
                Ok(Expr::Unary {
                    op: '-',
                    expr: Box::new(self.parse_unary(depth + 1)?),
                })
            }
            _ => self.parse_primary(depth),
        }
    }

    fn parse_primary(&mut self, depth: usize) -> Result<Expr> {
        if depth > MAX_FORMULA_DEPTH {
            return Err("Expresión demasiado anidada.".into());
        }
        self.add_node()?;
        match self.next() {
            Some(Token::Number(n)) => Ok(Expr::Lit(Value::Number(n))),
            Some(Token::Text(s)) => Ok(Expr::Lit(Value::Text(s))),
            Some(Token::Bool(b)) => Ok(Expr::Lit(Value::Bool(b))),
            Some(Token::Col(name)) => Ok(Expr::Col(self.resolve_col(&name)?)),
            Some(Token::LParen) => {
                let expr = self.parse_or(depth + 1)?;
                if self.next() != Some(Token::RParen) {
                    return Err("Falta el paréntesis de cierre «)».".into());
                }
                Ok(expr)
            }
            Some(Token::Ident(name)) => {
                if self.next() != Some(Token::LParen) {
                    return Err(format!(
                        "Identificador inesperado «{name}». Usa [{name}] para una columna o {name}() para una función."
                    ));
                }
                let mut args = Vec::new();
                if self.peek() != Some(&Token::RParen) {
                    loop {
                        args.push(self.parse_or(depth + 1)?);
                        match self.peek() {
                            Some(Token::Comma) => {
                                self.next();
                            }
                            Some(Token::RParen) => break,
                            _ => return Err("Falta «,» o «)» en la llamada a función.".into()),
                        }
                    }
                }
                self.next(); // consume ')'
                let upper = name.to_ascii_uppercase();
                let Some((min_a, max_a)) = known_formula_fn(&upper) else {
                    return Err(format!("Función desconocida: {upper}()."));
                };
                if args.len() < min_a || args.len() > max_a {
                    return Err(if min_a == max_a {
                        format!("{upper}() requiere exactamente {min_a} argumento(s).")
                    } else {
                        format!("{upper}() requiere entre {min_a} y {max_a} argumentos.")
                    });
                }
                let compiled_regex = if upper == "REGEX_EXTRACT" {
                    if let Some(Expr::Lit(Value::Text(pat))) = args.get(1) {
                        Some(Regex::new(pat).map_err(|e| format!("Regex no válido: {e}"))?)
                    } else {
                        None
                    }
                } else {
                    None
                };
                Ok(Expr::Call {
                    name: upper,
                    args,
                    compiled_regex,
                })
            }
            _ => Err("Expresión incompleta o no válida.".into()),
        }
    }
}

pub(super) fn validate_formula_syntax(expr: &str, names: &[String]) -> Result<()> {
    compile_formula(expr, names).map(|_| ())
}

fn compile_formula(expr: &str, names: &[String]) -> Result<Expr> {
    if expr.trim().is_empty() {
        return Err("Escribe una fórmula.".into());
    }
    let tokens = tokenize(expr)?;
    if tokens.len() > MAX_FORMULA_TOKENS {
        return Err(format!(
            "La fórmula supera el límite de {MAX_FORMULA_TOKENS} tokens."
        ));
    }
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
        names,
        nodes: 0,
    };
    let ast = parser.parse_or(0)?;
    if parser.pos != tokens.len() {
        return Err("Sobran símbolos al final de la fórmula.".into());
    }
    Ok(ast)
}

// ---------- Date helpers ----------

pub(super) fn days_to_ymd(days: i128) -> (i64, u32, u32) {
    // Howard Hinnant's civil_from_days algorithm (inverse of days_from_civil).
    let z = days as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn parse_ymd(raw: &str) -> Result<(i64, u32, u32)> {
    let ts = filter::parse_date(raw.trim())
        .ok_or_else(|| format!("No es una fecha válida: «{raw}»."))?;
    let days = ts.div_euclid(86_400_000_000_000);
    Ok(days_to_ymd(days))
}

/// Single-pass date formatter supporting `%Y`, `%m`, `%d`, and `%%`.
fn format_date_single_pass(fmt: &str, year: i64, month: u32, day: u32) -> String {
    let mut out = String::with_capacity(fmt.len() + 8);
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.next() {
                Some('Y') => out.push_str(&format!("{year:04}")),
                Some('m') => out.push_str(&format!("{month:02}")),
                Some('d') => out.push_str(&format!("{day:02}")),
                Some('%') => out.push('%'),
                Some(other) => {
                    out.push('%');
                    out.push(other);
                }
                None => out.push('%'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn to_title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut cap = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            if cap {
                out.extend(ch.to_uppercase());
            } else {
                out.extend(ch.to_lowercase());
            }
            cap = false;
        } else {
            out.push(ch);
            cap = true;
        }
    }
    out
}

// ---------- Evaluator ----------

struct EvalCtx<'a> {
    row: &'a ByteRecord,
    row_number: u64,
    regex_cache: HashMap<String, Regex>,
}

fn cmp_values(l: &Value, r: &Value) -> std::cmp::Ordering {
    match (l, r) {
        (Value::Number(a), Value::Number(b)) => {
            return a.partial_cmp(b).unwrap_or_else(|| a.total_cmp(b));
        }
        (Value::Bool(b), Value::Text(t)) | (Value::Text(t), Value::Bool(b))
            if t.trim().eq_ignore_ascii_case(if *b { "true" } else { "false" }) =>
        {
            return std::cmp::Ordering::Equal;
        }
        _ => {}
    }
    let lt = l.as_text();
    let rt = r.as_text();
    // Compare normalized plain decimals without rounding either text operand
    // through f64. Leading-zero IDs deliberately fall back to text comparison.
    if let (Some(a), Some(b)) = (
        filter::canonical_decimal(lt.trim()),
        filter::canonical_decimal(rt.trim()),
    ) {
        let magnitude = |s: &str| s.find('.').unwrap_or(s.len());
        let negative = a.starts_with('-');
        if negative != b.starts_with('-') {
            return negative.cmp(&b.starts_with('-')).reverse();
        }
        let ord = magnitude(&a).cmp(&magnitude(&b)).then_with(|| a.cmp(&b));
        return if negative { ord.reverse() } else { ord };
    }
    if let (Some(a), Some(b)) = (filter::parse_date(lt.trim()), filter::parse_date(rt.trim())) {
        return a.cmp(&b);
    }
    lt.cmp(&rt)
}

fn eval_expr(expr: &Expr, ctx: &mut EvalCtx) -> Result<Value> {
    match expr {
        Expr::Lit(v) => Ok(v.clone()),
        Expr::Col(idx) => Ok(Value::from_cell(text(ctx.row, *idx))),
        Expr::Comparisons(first, steps) => {
            // Each middle operand is evaluated once, with short-circuiting.
            let mut left = eval_expr(first, ctx)?;
            for (op, expr) in steps {
                let right = eval_expr(expr, ctx)?;
                if !matches!(op, BinOp::Eq | BinOp::Neq) && (left.is_blank() || right.is_blank()) {
                    return Ok(Value::Bool(false));
                }
                let ord = cmp_values(&left, &right);
                let matched = match op {
                    BinOp::Eq => ord.is_eq(),
                    BinOp::Neq => ord.is_ne(),
                    BinOp::Lt => ord.is_lt(),
                    BinOp::Lte => ord.is_le(),
                    BinOp::Gt => ord.is_gt(),
                    BinOp::Gte => ord.is_ge(),
                    _ => unreachable!(),
                };
                if !matched { return Ok(Value::Bool(false)); }
                left = right;
            }
            Ok(Value::Bool(true))
        }
        Expr::Unary { op, expr } => {
            let v = eval_expr(expr, ctx)?;
            match op {
                '!' => Ok(Value::Bool(!v.as_bool())),
                '+' => Ok(Value::Number(v.as_number()?)),
                '-' => Ok(Value::Number(-v.as_number()?)),
                _ => unreachable!(),
            }
        }
        Expr::Binary { op, left, right } => match op {
            BinOp::Or => {
                let l = eval_expr(left, ctx)?;
                if l.as_bool() {
                    Ok(Value::Bool(true))
                } else {
                    Ok(Value::Bool(eval_expr(right, ctx)?.as_bool()))
                }
            }
            BinOp::And => {
                let l = eval_expr(left, ctx)?;
                if !l.as_bool() {
                    Ok(Value::Bool(false))
                } else {
                    Ok(Value::Bool(eval_expr(right, ctx)?.as_bool()))
                }
            }
            BinOp::Concat => {
                let l = eval_expr(left, ctx)?;
                let r = eval_expr(right, ctx)?;
                Ok(Value::Text(format!("{}{}", l.as_text(), r.as_text())))
            }
            BinOp::Eq | BinOp::Neq | BinOp::Lt | BinOp::Lte | BinOp::Gt | BinOp::Gte => unreachable!("comparison chain"),
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                let a = eval_expr(left, ctx)?.as_number()?;
                let b = eval_expr(right, ctx)?.as_number()?;
                let res = match op {
                    BinOp::Add => a + b,
                    BinOp::Sub => a - b,
                    BinOp::Mul => a * b,
                    BinOp::Div => {
                        if b == 0.0 {
                            return Err("División por cero.".into());
                        }
                        a / b
                    }
                    BinOp::Mod => {
                        if b == 0.0 {
                            return Err("Módulo por cero.".into());
                        }
                        a % b
                    }
                    _ => unreachable!(),
                };
                if !res.is_finite() {
                    return Err("Resultado numérico fuera de rango.".into());
                }
                Ok(Value::Number(res))
            }
        },
        Expr::Call {
            name,
            args,
            compiled_regex,
        } => eval_call(name, args, compiled_regex.as_ref(), ctx),
    }
}

fn require_args(name: &str, args: &[Expr], min: usize, max: usize) -> Result<()> {
    if args.len() < min || args.len() > max {
        if min == max {
            return Err(format!("{name}() requiere {min} argumento(s)."));
        }
        return Err(format!(
            "{name}() requiere entre {min} y {max} argumentos."
        ));
    }
    Ok(())
}

fn eval_call(
    name: &str,
    args: &[Expr],
    compiled_regex: Option<&Regex>,
    ctx: &mut EvalCtx,
) -> Result<Value> {
    match name {
        // Lazy logical helpers
        "IF" => {
            require_args(name, args, 3, 3)?;
            if eval_expr(&args[0], ctx)?.as_bool() {
                eval_expr(&args[1], ctx)
            } else {
                eval_expr(&args[2], ctx)
            }
        }
        "IFERROR" => {
            require_args(name, args, 2, 2)?;
            match eval_expr(&args[0], ctx) {
                Ok(v) => Ok(v),
                Err(_) => eval_expr(&args[1], ctx),
            }
        }
        "COALESCE" => {
            require_args(name, args, 1, 32)?;
            for arg in args {
                let v = eval_expr(arg, ctx)?;
                if !v.is_blank() {
                    return Ok(v);
                }
            }
            Ok(Value::Empty)
        }
        "ISBLANK" => {
            require_args(name, args, 1, 1)?;
            Ok(Value::Bool(eval_expr(&args[0], ctx)?.is_blank()))
        }
        "ISNUMBER" => {
            require_args(name, args, 1, 1)?;
            let v = eval_expr(&args[0], ctx)?;
            Ok(Value::Bool(match v {
                Value::Number(n) => n.is_finite(),
                Value::Text(s) => parse_num_flex(&s).is_some(),
                _ => false,
            }))
        }
        "ROW" => {
            require_args(name, args, 0, 0)?;
            Ok(Value::Number(ctx.row_number as f64))
        }
        // Math
        "ABS" => {
            require_args(name, args, 1, 1)?;
            Ok(Value::Number(eval_expr(&args[0], ctx)?.as_number()?.abs()))
        }
        "ROUND" => {
            require_args(name, args, 1, 2)?;
            let x = eval_expr(&args[0], ctx)?.as_number()?;
            let d = if args.len() == 2 {
                eval_expr(&args[1], ctx)?
                    .as_number()?
                    .round()
                    .clamp(-10.0, 10.0) as i32
            } else {
                0
            };
            let factor = 10f64.powi(d);
            let scaled = x * factor;
            if !scaled.is_finite() {
                return Ok(Value::Number(x));
            }
            let out = scaled.round() / factor;
            if !out.is_finite() {
                return Err("Resultado de ROUND fuera de rango.".into());
            }
            Ok(Value::Number(if out == 0.0 { 0.0 } else { out }))
        }
        "FLOOR" => {
            require_args(name, args, 1, 1)?;
            Ok(Value::Number(eval_expr(&args[0], ctx)?.as_number()?.floor()))
        }
        "CEIL" => {
            require_args(name, args, 1, 1)?;
            Ok(Value::Number(eval_expr(&args[0], ctx)?.as_number()?.ceil()))
        }
        "SQRT" => {
            require_args(name, args, 1, 1)?;
            let x = eval_expr(&args[0], ctx)?.as_number()?;
            if x < 0.0 {
                return Err("Raíz cuadrada de número negativo.".into());
            }
            Ok(Value::Number(x.sqrt()))
        }
        "POW" => {
            require_args(name, args, 2, 2)?;
            let a = eval_expr(&args[0], ctx)?.as_number()?;
            let b = eval_expr(&args[1], ctx)?.as_number()?;
            let res = a.powf(b);
            if !res.is_finite() {
                return Err("Resultado de potencia fuera de rango.".into());
            }
            Ok(Value::Number(res))
        }
        "MIN" | "MAX" => {
            require_args(name, args, 1, 64)?;
            let mut acc: Option<f64> = None;
            for arg in args {
                let value = eval_expr(arg, ctx)?;
                if value.is_blank() {
                    continue;
                }
                let v = value.as_number()?;
                acc = Some(acc.map_or(v, |n| if name == "MIN" { n.min(v) } else { n.max(v) }));
            }
            Ok(acc.map_or(Value::Empty, Value::Number))
        }
        "NUM" => {
            require_args(name, args, 1, 1)?;
            Ok(Value::Number(eval_expr(&args[0], ctx)?.as_number()?))
        }
        // Text
        "TEXT" => {
            require_args(name, args, 1, 1)?;
            Ok(Value::Text(eval_expr(&args[0], ctx)?.as_text()))
        }
        "LEN" => {
            require_args(name, args, 1, 1)?;
            Ok(Value::Number(
                eval_expr(&args[0], ctx)?.as_text().chars().count() as f64,
            ))
        }
        "UPPER" => {
            require_args(name, args, 1, 1)?;
            Ok(Value::Text(eval_expr(&args[0], ctx)?.as_text().to_uppercase()))
        }
        "LOWER" => {
            require_args(name, args, 1, 1)?;
            Ok(Value::Text(eval_expr(&args[0], ctx)?.as_text().to_lowercase()))
        }
        "TITLE" => {
            require_args(name, args, 1, 1)?;
            Ok(Value::Text(to_title_case(&eval_expr(&args[0], ctx)?.as_text())))
        }
        "TRIM" => {
            require_args(name, args, 1, 1)?;
            Ok(Value::Text(eval_expr(&args[0], ctx)?.as_text().trim().to_owned()))
        }
        "CONCAT" => {
            let mut out = String::new();
            for arg in args {
                out.push_str(&eval_expr(arg, ctx)?.as_text());
            }
            Ok(Value::Text(out))
        }
        "LEFT" => {
            require_args(name, args, 2, 2)?;
            let s = eval_expr(&args[0], ctx)?.as_text();
            let n = eval_expr(&args[1], ctx)?.as_number()?.max(0.0) as usize;
            Ok(Value::Text(s.chars().take(n).collect()))
        }
        "RIGHT" => {
            require_args(name, args, 2, 2)?;
            let s = eval_expr(&args[0], ctx)?.as_text();
            let n = eval_expr(&args[1], ctx)?.as_number()?.max(0.0) as usize;
            let len = s.chars().count();
            Ok(Value::Text(s.chars().skip(len.saturating_sub(n)).collect()))
        }
        "MID" => {
            require_args(name, args, 3, 3)?;
            let s = eval_expr(&args[0], ctx)?.as_text();
            let start = eval_expr(&args[1], ctx)?.as_number()?;
            if start < 1.0 || start.fract() != 0.0 {
                return Ok(Value::Empty);
            }
            let start = start as usize - 1;
            let len = eval_expr(&args[2], ctx)?.as_number()?.max(0.0) as usize;
            Ok(Value::Text(s.chars().skip(start).take(len).collect()))
        }
        "REPLACE" => {
            require_args(name, args, 3, 3)?;
            let s = eval_expr(&args[0], ctx)?.as_text();
            let old = eval_expr(&args[1], ctx)?.as_text();
            let new = eval_expr(&args[2], ctx)?.as_text();
            if old.is_empty() {
                return Ok(Value::Text(s));
            }
            Ok(Value::Text(s.replace(&old, &new)))
        }
        "CONTAINS" => {
            require_args(name, args, 2, 2)?;
            let s = eval_expr(&args[0], ctx)?.as_text();
            let sub = eval_expr(&args[1], ctx)?.as_text();
            Ok(Value::Bool(s.contains(&sub)))
        }
        "STARTSWITH" => {
            require_args(name, args, 2, 2)?;
            let s = eval_expr(&args[0], ctx)?.as_text();
            let pre = eval_expr(&args[1], ctx)?.as_text();
            Ok(Value::Bool(s.starts_with(&pre)))
        }
        "ENDSWITH" => {
            require_args(name, args, 2, 2)?;
            let s = eval_expr(&args[0], ctx)?.as_text();
            let suf = eval_expr(&args[1], ctx)?.as_text();
            Ok(Value::Bool(s.ends_with(&suf)))
        }
        "SPLIT_PART" => {
            require_args(name, args, 3, 3)?;
            let s = eval_expr(&args[0], ctx)?.as_text();
            let sep = eval_expr(&args[1], ctx)?.as_text();
            let idx = eval_expr(&args[2], ctx)?.as_number()?;
            if idx < 1.0 || idx.fract() != 0.0 {
                return Ok(Value::Empty);
            }
            let idx = idx as usize - 1;
            Ok(Value::Text(
                s.split(&sep).nth(idx).unwrap_or("").to_owned(),
            ))
        }
        "REGEX_EXTRACT" => {
            require_args(name, args, 2, 3)?;
            let s = eval_expr(&args[0], ctx)?.as_text();
            let group = if args.len() == 3 {
                eval_expr(&args[2], ctx)?.as_number()?.max(0.0) as usize
            } else {
                0
            };
            let dynamic_re;
            let re = if let Some(pre) = compiled_regex {
                pre
            } else {
                let pat = eval_expr(&args[1], ctx)?.as_text();
                if let Some(cached) = ctx.regex_cache.get(&pat) {
                    cached
                } else {
                    let compiled = Regex::new(&pat).map_err(|e| format!("Regex no válido: {e}"))?;
                    if ctx.regex_cache.len() >= MAX_REGEX_CACHE {
                        ctx.regex_cache.clear();
                    }
                    dynamic_re = compiled;
                    ctx.regex_cache.insert(pat.clone(), dynamic_re);
                    ctx.regex_cache.get(&pat).unwrap()
                }
            };
            let extracted = re
                .captures(&s)
                .and_then(|caps| caps.get(group))
                .map(|m| m.as_str().to_owned())
                .unwrap_or_default();
            Ok(Value::Text(extracted))
        }
        // Dates
        "YEAR" | "MONTH" | "DAY" => {
            require_args(name, args, 1, 1)?;
            let (y, m, d) = parse_ymd(&eval_expr(&args[0], ctx)?.as_text())?;
            Ok(Value::Number(match name {
                "YEAR" => y as f64,
                "MONTH" => m as f64,
                _ => d as f64,
            }))
        }
        "DATE_DIFF" => {
            require_args(name, args, 2, 2)?;
            let d1 = filter::parse_date(eval_expr(&args[0], ctx)?.as_text().trim())
                .ok_or("Primera fecha no válida.")?
                .div_euclid(86_400_000_000_000);
            let d2 = filter::parse_date(eval_expr(&args[1], ctx)?.as_text().trim())
                .ok_or("Segunda fecha no válida.")?
                .div_euclid(86_400_000_000_000);
            Ok(Value::Number((d1 - d2) as f64))
        }
        "FORMAT_DATE" => {
            require_args(name, args, 2, 2)?;
            let (y, m, d) = parse_ymd(&eval_expr(&args[0], ctx)?.as_text())?;
            let fmt = eval_expr(&args[1], ctx)?.as_text();
            Ok(Value::Text(format_date_single_pass(&fmt, y, m, d)))
        }
        _ => Err(format!("Función desconocida: {name}().")),
    }
}

// ---------- Public Request / Result types ----------

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FormulaRequest {
    pub expression: String,
    pub target_column: Option<usize>,
    pub new_column_name: Option<String>,
    pub insert_at: Option<usize>,
    pub filtered_only: bool,
    pub dry_run: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormulaPreviewRow {
    pub row: u64,
    pub value: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormulaErrorSample {
    pub row: u64,
    pub message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormulaResult {
    pub columns_created: Vec<String>,
    pub affected_rows: u64,
    pub cells_changed: u64,
    pub error_count: u64,
    pub sample_errors: Vec<FormulaErrorSample>,
    pub preview: Vec<FormulaPreviewRow>,
    pub capped: bool,
    pub info: Option<Info>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AdvancedTransform {
    #[serde(rename_all = "camelCase")]
    SplitColumn {
        column: usize,
        delimiter: String,
        #[serde(default)]
        regex: bool,
        max_parts: usize,
        #[serde(default)]
        prefix: String,
        #[serde(default)]
        trim_parts: bool,
        #[serde(default)]
        keep_original: bool,
    },
    #[serde(rename_all = "camelCase")]
    MergeColumns {
        columns: Vec<usize>,
        #[serde(default)]
        separator: String,
        new_name: String,
        #[serde(default)]
        skip_empty: bool,
        #[serde(default)]
        remove_originals: bool,
    },
    #[serde(rename_all = "camelCase")]
    FillBlanks {
        column: usize,
        mode: String,
        #[serde(default)]
        value: String,
        #[serde(default)]
        filtered_only: bool,
    },
    #[serde(rename_all = "camelCase")]
    RegexExtract {
        column: usize,
        pattern: String,
        #[serde(default)]
        group: usize,
        new_name: String,
        #[serde(default)]
        fallback: String,
    },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdvancedTransformRequest {
    #[serde(default)]
    pub dry_run: bool,
    pub op: AdvancedTransform,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdvancedTransformResult {
    pub columns_created: Vec<String>,
    pub affected_rows: u64,
    pub cells_changed: u64,
    pub overflow_rows: u64,
    pub preview_columns: Vec<String>,
    pub preview_rows: Vec<Vec<String>>,
    pub capped: bool,
    pub info: Option<Info>,
}

fn make_slot(key: usize, name: String) -> Slot {
    let width = (name.chars().count() * 8 + 68).clamp(150, 340);
    Slot {
        key,
        column: Column {
            name,
            kind: "text".into(),
            width,
        },
        initial: String::new(),
    }
}

fn unique_column_name(reserved: &mut HashSet<String>, base: &str) -> String {
    let trimmed = base.trim();
    let base = if trimmed.is_empty() { "Columna" } else { trimmed };
    let mut candidate = base.to_owned();
    if reserved.insert(candidate.to_lowercase()) {
        return candidate;
    }
    let mut n = 2usize;
    loop {
        candidate = format!("{base}_{n}");
        if reserved.insert(candidate.to_lowercase()) {
            return candidate;
        }
        n += 1;
    }
}

struct SnapshotMeta {
    total: u64,
    width: usize,
    names: Vec<String>,
    layout: Arc<Layout>,
    edits: Arc<Edits>,
    ids: Option<Arc<Vec<u64>>>,
    start_rev: u64,
}

impl Document {
    fn snapshot_meta(&self) -> Result<SnapshotMeta> {
        let h = self.history.lock().unwrap();
        let (total, width) = self.ready(&h)?;
        let cols = if h.layout.live() {
            h.layout.metadata()
        } else {
            self.base_columns(width)
        };
        let v = self.view.read().unwrap();
        Ok(SnapshotMeta {
            total,
            width,
            names: cols.into_iter().map(|c| c.name).collect(),
            layout: h.layout.clone(),
            edits: h.edits.clone(),
            ids: v.visible_ids().cloned(),
            start_rev: v.revision,
        })
    }

    pub fn apply_formula(&self, req: FormulaRequest) -> Result<FormulaResult> {
        let token = self.start();
        let SnapshotMeta { total, width, names, layout, edits, ids, start_rev } = self.snapshot_meta()?;
        let ast = compile_formula(&req.expression, &names)?;
        let creating = req.target_column.is_none();
        let new_name = if let Some(target) = req.target_column {
            if target >= width {
                return Err("Columna de destino no válida.".into());
            }
            None
        } else {
            let name = req
                .new_column_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("Indica el nombre de la nueva columna.")?
                .to_owned();
            if names.iter().any(|n| n.to_lowercase() == name.to_lowercase()) {
                return Err("Ya hay una columna con ese nombre.".into());
            }
            Some(name)
        };
        let insert_at = req.insert_at.unwrap_or(width).min(width);
        self.check_source()?;

        let scoped_ids = if !creating && req.filtered_only {
            ids
        } else {
            None
        };
        let len = scoped_ids.as_ref().map_or(total, |v| v.len() as u64);

        let mut reader = self.new_reader()?;
        let mut next = None;
        let mut row = ByteRecord::new();
        let mut preview = Vec::new();
        let mut sample_errors = Vec::new();
        let mut error_count = 0u64;
        let mut cells_changed = 0u64;
        let mut capped = false;
        let mut computed: Vec<(u64, u64, Option<String>, String)> = Vec::new();
        let target_key = req.target_column.map(|c| layout.key(c));

        let mut ctx_cache: HashMap<String, Regex> = HashMap::new();
        for pos in 0..len {
            if pos.is_multiple_of(4096) {
                self.active(token)?;
                self.work.store(
                    (u128::from(pos) * u128::from(total) / u128::from(len.max(1))) as u64,
                    Relaxed,
                );
            }
            let id = scoped_ids.as_ref().map_or(pos, |v| v[pos as usize]);
            self.read_logical(&mut reader, &mut next, id, &mut row, &layout, &edits)?;
            let mut ctx = EvalCtx {
                row: &row,
                row_number: id + 1,
                regex_cache: std::mem::take(&mut ctx_cache),
            };
            let eval = eval_expr(&ast, &mut ctx);
            ctx_cache = ctx.regex_cache;
            let (out_val, err_msg) = match eval {
                Ok(v) => (v.as_text(), None),
                Err(e) => {
                    error_count += 1;
                    if sample_errors.len() < MAX_FORMULA_ERRORS {
                        sample_errors.push(FormulaErrorSample {
                            row: id + 1,
                            message: e.clone(),
                        });
                    }
                    ("#ERROR".into(), Some(e))
                }
            };
            if preview.len() < FORMULA_PREVIEW_ROWS {
                preview.push(FormulaPreviewRow {
                    row: id + 1,
                    value: out_val.clone(),
                    error: err_msg,
                });
            }
            if creating {
                if !out_val.is_empty() {
                    cells_changed += 1;
                    if cells_changed > FORMULA_CELL_CAP as u64 {
                        capped = true;
                        if req.dry_run {
                            break;
                        }
                    } else if !req.dry_run {
                        computed.push((id, layout.source(id), None, out_val));
                    }
                }
            } else {
                let col = req.target_column.unwrap();
                let current = text(&row, col);
                if out_val != current {
                    cells_changed += 1;
                    if cells_changed > FORMULA_CELL_CAP as u64 {
                        capped = true;
                        if req.dry_run {
                            break;
                        }
                    } else if !req.dry_run {
                        let src = layout.source(id);
                        let before = edits.get(&src).and_then(|m| m.get(&target_key.unwrap())).cloned();
                        computed.push((id, src, before, out_val));
                    }
                }
            }
            if capped && !req.dry_run {
                return Err(format!(
                    "La fórmula supera el límite de {FORMULA_CELL_CAP} celdas modificadas en memoria."
                ));
            }
        }
        self.active(token)?;
        self.work.store(total, Relaxed);

        if req.dry_run {
            return Ok(FormulaResult {
                columns_created: new_name.into_iter().collect(),
                affected_rows: cells_changed.min(FORMULA_CELL_CAP as u64),
                cells_changed: cells_changed.min(FORMULA_CELL_CAP as u64),
                error_count,
                sample_errors,
                preview,
                capped,
                info: None,
            });
        }

        let mut h = self.history.lock().unwrap();
        if self.view.read().unwrap().revision != start_rev {
            return Err("El archivo o la vista cambió durante el cálculo. Vuelve a intentarlo.".into());
        }
        let cols_created = new_name.clone().into_iter().collect::<Vec<_>>();
        let mutation = if let Some(name) = new_name {
            let ix = self.index.read().unwrap();
            self.ensure_live_layout(&mut h, &ix);
            drop(ix);
            let l = Arc::make_mut(&mut h.layout);
            let key = l.next_col;
            l.next_col += 1;
            let slot = make_slot(key, name);
            let col_mut = Mutation::Column {
                at: insert_at,
                slot,
                insert: true,
            };
            if computed.is_empty() {
                col_mut
            } else {
                let cells = computed
                    .into_iter()
                    .map(|(id, source, before, after)| Change {
                        id,
                        source,
                        column: key,
                        before,
                        after: Some(after),
                    })
                    .collect();
                Mutation::Batch(vec![col_mut, Mutation::Cells(cells)])
            }
        } else {
            let key = target_key.unwrap();
            let col = req.target_column.unwrap();
            let mut changes: Vec<Change> = computed
                .into_iter()
                .map(|(id, source, before, after)| Change {
                    id,
                    source,
                    column: key,
                    before,
                    after: Some(after),
                })
                .collect();
            self.normalize_reverted_changes(&mut changes, &h, col)?;
            if changes.is_empty() {
                drop(h);
                return Ok(FormulaResult {
                    columns_created: Vec::new(),
                    affected_rows: 0,
                    cells_changed: 0,
                    error_count,
                    sample_errors,
                    preview,
                    capped: false,
                    info: Some(self.info()),
                });
            }
            Mutation::Cells(changes)
        };
        self.apply_change(&mut h, &mutation, true)?;
        h.undo.push(mutation);
        h.redo.clear();
        drop(h);
        Ok(FormulaResult {
            columns_created: cols_created,
            affected_rows: cells_changed,
            cells_changed,
            error_count,
            sample_errors,
            preview,
            capped: false,
            info: Some(self.info()),
        })
    }

    fn normalize_reverted_changes_snapshot(&self, changes: &mut Vec<Change>, layout: &Layout, col_pos: usize) -> Result<()> {
        let mut raw_reader = self.new_reader()?;
        let mut raw_row = ByteRecord::new();
        let mut raw_next = None;
        for c in changes.iter_mut() {
            if c.before.is_some() {
                let is_virtual = layout.live() && c.source >= layout.original;
                if is_virtual {
                    raw_row.clear();
                } else {
                    self.record(&mut raw_reader, &mut raw_next, c.source, &mut raw_row)?;
                }
                let base = layout.base_value(&raw_row, col_pos, c.source);
                if c.after.as_deref().map(str::as_bytes) == Some(base) {
                    c.after = None;
                }
            }
        }
        changes.retain(|c| c.before != c.after);
        Ok(())
    }

    fn normalize_reverted_changes(&self, changes: &mut Vec<Change>, h: &History, col_pos: usize) -> Result<()> {
        self.normalize_reverted_changes_snapshot(changes, &h.layout, col_pos)
    }

    pub fn advanced_transform(&self, req: AdvancedTransformRequest) -> Result<AdvancedTransformResult> {
        match req.op {
            AdvancedTransform::SplitColumn {
                column,
                delimiter,
                regex,
                max_parts,
                prefix,
                trim_parts,
                keep_original,
            } => self.split_column(
                column,
                &delimiter,
                regex,
                max_parts,
                &prefix,
                trim_parts,
                keep_original,
                req.dry_run,
            ),
            AdvancedTransform::MergeColumns {
                columns,
                separator,
                new_name,
                skip_empty,
                remove_originals,
            } => self.merge_columns(
                &columns,
                &separator,
                &new_name,
                skip_empty,
                remove_originals,
                req.dry_run,
            ),
            AdvancedTransform::FillBlanks {
                column,
                mode,
                value,
                filtered_only,
            } => self.fill_blanks(column, &mode, &value, filtered_only, req.dry_run),
            AdvancedTransform::RegexExtract {
                column,
                pattern,
                group,
                new_name,
                fallback,
            } => self.regex_extract(column, &pattern, group, &new_name, &fallback, req.dry_run),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn split_column(
        &self,
        column: usize,
        delimiter: &str,
        is_regex: bool,
        max_parts: usize,
        prefix: &str,
        trim_parts: bool,
        keep_original: bool,
        dry_run: bool,
    ) -> Result<AdvancedTransformResult> {
        let token = self.start();
        let SnapshotMeta { total, width, names, layout, edits, start_rev, .. } = self.snapshot_meta()?;
        if column >= width {
            return Err("Columna no válida.".into());
        }
        if delimiter.is_empty() {
            return Err("Indica un separador para dividir la columna.".into());
        }
        if !(2..=MAX_SPLIT_PARTS).contains(&max_parts) {
            return Err(format!("El número máximo de partes debe estar entre 2 y {MAX_SPLIT_PARTS}."));
        }
        let re = if is_regex {
            Some(Regex::new(delimiter).map_err(|e| format!("Regex no válido: {e}"))?)
        } else {
            None
        };
        self.check_source()?;

        let mut reader = self.new_reader()?;
        let mut next = None;
        let mut row = ByteRecord::new();
        let mut all_parts: Vec<Vec<String>> = Vec::with_capacity(total.min(FORMULA_CELL_CAP as u64) as usize);
        let mut overflow_rows = 0u64;
        let mut max_seen_parts = 1usize;
        let mut total_cells = 0u64;
        let mut capped = false;

        for id in 0..total {
            if id.is_multiple_of(4096) {
                self.active(token)?;
                self.work.store(id, Relaxed);
            }
            self.read_logical(&mut reader, &mut next, id, &mut row, &layout, &edits)?;
            let raw = text(&row, column);
            let mut parts: Vec<String> = if let Some(ref re) = re {
                let mut vec: Vec<String> = Vec::new();
                let mut last_end = 0usize;
                for m in re.find_iter(raw) {
                    if vec.len() + 1 >= max_parts {
                        overflow_rows += 1;
                        break;
                    }
                    vec.push(raw[last_end..m.start()].to_owned());
                    last_end = m.end();
                }
                vec.push(raw[last_end..].to_owned());
                vec
            } else {
                let count_needed = max_parts;
                let mut iter = raw.splitn(count_needed, delimiter);
                let vec: Vec<String> = iter.by_ref().map(str::to_owned).collect();
                if vec.len() == max_parts && vec.last().is_some_and(|l| l.contains(delimiter)) {
                    overflow_rows += 1;
                }
                vec
            };
            if trim_parts {
                for p in &mut parts {
                    *p = p.trim().to_owned();
                }
            }
            if parts.len() > max_seen_parts {
                max_seen_parts = parts.len();
            }
            let non_empty = parts.iter().filter(|p| !p.is_empty()).count() as u64;
            total_cells += non_empty;
            if total_cells > FORMULA_CELL_CAP as u64 {
                capped = true;
                if dry_run {
                    break;
                }
                return Err(format!(
                    "La división supera el límite de {FORMULA_CELL_CAP} celdas en memoria."
                ));
            }
            if !dry_run || all_parts.len() < FORMULA_PREVIEW_ROWS {
                all_parts.push(parts);
            }
        }

        let num_new = max_seen_parts.min(max_parts).max(2);
        let base_prefix = if prefix.trim().is_empty() {
            &names[column]
        } else {
            prefix.trim()
        };
        let mut reserved: HashSet<String> = names
            .iter()
            .enumerate()
            .filter(|(i, _)| keep_original || *i != column)
            .map(|(_, name)| name.to_lowercase())
            .collect();
        let col_names: Vec<String> = (1..=num_new)
            .map(|i| unique_column_name(&mut reserved, &format!("{base_prefix}_{i}")))
            .collect();
        let preview_rows: Vec<Vec<String>> = all_parts
            .iter()
            .take(FORMULA_PREVIEW_ROWS)
            .map(|p| (0..num_new).map(|i| p.get(i).cloned().unwrap_or_default()).collect())
            .collect();
        self.work.store(total, Relaxed);

        if dry_run {
            return Ok(AdvancedTransformResult {
                columns_created: col_names.clone(),
                affected_rows: total,
                cells_changed: total_cells.min(FORMULA_CELL_CAP as u64),
                overflow_rows,
                preview_columns: col_names,
                preview_rows,
                capped,
                info: None,
            });
        }

        let mut h = self.history.lock().unwrap();
        if self.view.read().unwrap().revision != start_rev {
            return Err("El archivo o la vista cambió durante la operación. Vuelve a intentarlo.".into());
        }
        let ix = self.index.read().unwrap();
        self.ensure_live_layout(&mut h, &ix);
        drop(ix);
        let removed_slot = if !keep_original {
            Some(h.layout.metadata().into_iter().nth(column))
        } else {
            None
        };
        let l = Arc::make_mut(&mut h.layout);
        let mut new_keys = Vec::with_capacity(num_new);
        let mut batch = Vec::new();
        for (i, name) in col_names.iter().enumerate() {
            let key = l.next_col;
            l.next_col += 1;
            new_keys.push(key);
            batch.push(Mutation::Column {
                at: column + 1 + i,
                slot: make_slot(key, name.clone()),
                insert: true,
            });
        }
        let mut changes = Vec::new();
        for (id, parts) in all_parts.into_iter().enumerate() {
            let id = id as u64;
            let src = h.layout.source(id);
            for (pi, &key) in new_keys.iter().enumerate() {
                if let Some(val) = parts.get(pi).filter(|s| !s.is_empty()) {
                    changes.push(Change {
                        id,
                        source: src,
                        column: key,
                        before: None,
                        after: Some(val.clone()),
                    });
                }
            }
        }
        if !changes.is_empty() {
            batch.push(Mutation::Cells(changes));
        }
        if !keep_original && removed_slot.is_some() {
            let slot = {
                let col_key = h.layout.key(column);
                let col_meta = h.layout.metadata().into_iter().nth(column).unwrap();
                let initial = h
                    .layout
                    .default_at(column)
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default();
                Slot {
                    key: col_key,
                    column: col_meta,
                    initial,
                }
            };
            batch.push(Mutation::Column {
                at: column,
                slot,
                insert: false,
            });
        }
        let mutation = Mutation::Batch(batch);
        self.apply_change(&mut h, &mutation, true)?;
        h.undo.push(mutation);
        h.redo.clear();
        drop(h);
        Ok(AdvancedTransformResult {
            columns_created: col_names.clone(),
            affected_rows: total,
            cells_changed: total_cells,
            overflow_rows,
            preview_columns: col_names,
            preview_rows,
            capped: false,
            info: Some(self.info()),
        })
    }

    fn merge_columns(
        &self,
        columns: &[usize],
        separator: &str,
        new_name: &str,
        skip_empty: bool,
        remove_originals: bool,
        dry_run: bool,
    ) -> Result<AdvancedTransformResult> {
        let token = self.start();
        let SnapshotMeta { total, width, names, layout, edits, start_rev, .. } = self.snapshot_meta()?;
        if columns.len() < 2 {
            return Err("Selecciona al menos dos columnas para combinar.".into());
        }
        let mut seen = HashSet::new();
        for &c in columns {
            if c >= width || !seen.insert(c) {
                return Err("Las columnas seleccionadas deben existir y no repetirse.".into());
            }
        }
        let name = new_name.trim().to_owned();
        if name.is_empty() {
            return Err("Indica el nombre de la nueva columna combinada.".into());
        }
        let remaining_names: HashSet<String> = names
            .iter()
            .enumerate()
            .filter(|(i, _)| !(remove_originals && seen.contains(i)))
            .map(|(_, n)| n.to_lowercase())
            .collect();
        if remaining_names.contains(&name.to_lowercase()) {
            return Err("Ya existe una columna con ese nombre.".into());
        }
        self.check_source()?;

        let mut reader = self.new_reader()?;
        let mut next = None;
        let mut row = ByteRecord::new();
        let mut values: Vec<String> = Vec::new();
        let mut non_empty = 0u64;
        let mut capped = false;
        let mut preview_rows = Vec::new();

        for id in 0..total {
            if id.is_multiple_of(4096) {
                self.active(token)?;
                self.work.store(id, Relaxed);
            }
            self.read_logical(&mut reader, &mut next, id, &mut row, &layout, &edits)?;
            let parts: Vec<&str> = columns
                .iter()
                .map(|&c| text(&row, c))
                .filter(|s| !skip_empty || !s.is_empty())
                .collect();
            let merged = parts.join(separator);
            if preview_rows.len() < FORMULA_PREVIEW_ROWS {
                preview_rows.push(vec![merged.clone()]);
            }
            if !merged.is_empty() {
                non_empty += 1;
                if non_empty > FORMULA_CELL_CAP as u64 {
                    capped = true;
                    if dry_run {
                        break;
                    }
                    return Err(format!(
                        "La combinación supera el límite de {FORMULA_CELL_CAP} celdas en memoria."
                    ));
                }
            }
            if !dry_run {
                values.push(merged);
            }
        }
        self.work.store(total, Relaxed);
        if dry_run {
            return Ok(AdvancedTransformResult {
                columns_created: vec![name.clone()],
                affected_rows: total,
                cells_changed: non_empty.min(FORMULA_CELL_CAP as u64),
                overflow_rows: 0,
                preview_columns: vec![name],
                preview_rows,
                capped,
                info: None,
            });
        }

        let mut h = self.history.lock().unwrap();
        if self.view.read().unwrap().revision != start_rev {
            return Err("El archivo o la vista cambió durante la operación. Vuelve a intentarlo.".into());
        }
        let ix = self.index.read().unwrap();
        self.ensure_live_layout(&mut h, &ix);
        drop(ix);
        let l = Arc::make_mut(&mut h.layout);
        let key = l.next_col;
        l.next_col += 1;
        let insert_at = width;
        let mut batch = vec![Mutation::Column {
            at: insert_at,
            slot: make_slot(key, name.clone()),
            insert: true,
        }];
        let changes: Vec<Change> = values
            .into_iter()
            .enumerate()
            .filter(|(_, v)| !v.is_empty())
            .map(|(id, v)| Change {
                id: id as u64,
                source: h.layout.source(id as u64),
                column: key,
                before: None,
                after: Some(v),
            })
            .collect();
        if !changes.is_empty() {
            batch.push(Mutation::Cells(changes));
        }
        if remove_originals {
            let mut to_remove: Vec<usize> = columns.to_vec();
            to_remove.sort_unstable_by(|a, b| b.cmp(a));
            let meta = h.layout.metadata();
            for col in to_remove {
                let slot = Slot {
                    key: h.layout.key(col),
                    column: meta[col].clone(),
                    initial: h
                        .layout
                        .default_at(col)
                        .map(|b| String::from_utf8_lossy(b).into_owned())
                        .unwrap_or_default(),
                };
                batch.push(Mutation::Column {
                    at: col,
                    slot,
                    insert: false,
                });
            }
        }
        let mutation = Mutation::Batch(batch);
        self.apply_change(&mut h, &mutation, true)?;
        h.undo.push(mutation);
        h.redo.clear();
        drop(h);
        Ok(AdvancedTransformResult {
            columns_created: vec![name.clone()],
            affected_rows: total,
            cells_changed: non_empty,
            overflow_rows: 0,
            preview_columns: vec![name],
            preview_rows,
            capped: false,
            info: Some(self.info()),
        })
    }

    fn fill_blanks(
        &self,
        column: usize,
        mode: &str,
        value: &str,
        filtered_only: bool,
        dry_run: bool,
    ) -> Result<AdvancedTransformResult> {
        let token = self.start();
        let SnapshotMeta { total, width, names, layout, edits, ids, start_rev } = self.snapshot_meta()?;
        if column >= width {
            return Err("Columna no válida.".into());
        }
        if !matches!(mode, "down" | "up" | "constant") {
            return Err("Modo de relleno no válido.".into());
        }
        self.check_source()?;
        let scoped_ids = if filtered_only { ids } else { None };
        let len = scoped_ids.as_ref().map_or(total, |v| v.len() as u64);
        let key = layout.key(column);
        let mut reader = self.new_reader()?;
        let mut next = None;
        let mut row = ByteRecord::new();
        let mut changes = Vec::new();
        let mut preview_rows = Vec::new();
        let mut cells_changed = 0u64;
        let mut capped = false;
        let mut last = String::new();

        const BLOCK: u64 = 4_096;
        if mode == "up" {
            let mut end = len;
            let mut buf: Vec<(u64, String)> = Vec::with_capacity(BLOCK.min(len) as usize);
            let mut processed = 0u64;
            while end > 0 {
                let start = end.saturating_sub(BLOCK);
                buf.clear();
                for pos in start..end {
                    let id = scoped_ids.as_ref().map_or(pos, |v| v[pos as usize]);
                    self.read_logical(&mut reader, &mut next, id, &mut row, &layout, &edits)?;
                    buf.push((id, text(&row, column).to_owned()));
                }
                for (id, current) in buf.iter().rev() {
                    if processed.is_multiple_of(4096) {
                        self.active(token)?;
                        self.work.store(
                            (u128::from(processed) * u128::from(total) / u128::from(len.max(1))) as u64,
                            Relaxed,
                        );
                    }
                    processed += 1;
                    if current.trim().is_empty() {
                        if !last.is_empty() {
                            cells_changed += 1;
                            if preview_rows.len() < FORMULA_PREVIEW_ROWS {
                                preview_rows.push(vec![(id + 1).to_string(), last.clone()]);
                            }
                            if cells_changed > FORMULA_CELL_CAP as u64 {
                                capped = true;
                                if dry_run {
                                    break;
                                }
                                return Err(format!(
                                    "El relleno supera el límite de {FORMULA_CELL_CAP} celdas en memoria."
                                ));
                            }
                            if !dry_run {
                                let src = layout.source(*id);
                                let before = edits.get(&src).and_then(|m| m.get(&key)).cloned();
                                changes.push(Change {
                                    id: *id,
                                    source: src,
                                    column: key,
                                    before,
                                    after: Some(last.clone()),
                                });
                            }
                        }
                    } else {
                        last = current.clone();
                    }
                }
                if capped {
                    break;
                }
                end = start;
            }
            changes.sort_by_key(|c| c.source);
        } else {
            for pos in 0..len {
                if pos.is_multiple_of(4096) {
                    self.active(token)?;
                    self.work.store(
                        (u128::from(pos) * u128::from(total) / u128::from(len.max(1))) as u64,
                        Relaxed,
                    );
                }
                let id = scoped_ids.as_ref().map_or(pos, |v| v[pos as usize]);
                self.read_logical(&mut reader, &mut next, id, &mut row, &layout, &edits)?;
                let current = text(&row, column);
                let replacement = if mode == "constant" {
                    if current.trim().is_empty() && !value.is_empty() {
                        Some(value.to_owned())
                    } else {
                        None
                    }
                } else if current.trim().is_empty() {
                    if !last.is_empty() {
                        Some(last.clone())
                    } else {
                        None
                    }
                } else {
                    last = current.to_owned();
                    None
                };
                if let Some(next_val) = replacement {
                    cells_changed += 1;
                    if preview_rows.len() < FORMULA_PREVIEW_ROWS {
                        preview_rows.push(vec![(id + 1).to_string(), next_val.clone()]);
                    }
                    if cells_changed > FORMULA_CELL_CAP as u64 {
                        capped = true;
                        if dry_run {
                            break;
                        }
                        return Err(format!(
                            "El relleno supera el límite de {FORMULA_CELL_CAP} celdas en memoria."
                        ));
                    }
                    if !dry_run {
                        let src = layout.source(id);
                        let before = edits.get(&src).and_then(|m| m.get(&key)).cloned();
                        changes.push(Change {
                            id,
                            source: src,
                            column: key,
                            before,
                            after: Some(next_val),
                        });
                    }
                }
            }
        }
        self.work.store(total, Relaxed);
        if dry_run {
            return Ok(AdvancedTransformResult {
                columns_created: Vec::new(),
                affected_rows: cells_changed.min(FORMULA_CELL_CAP as u64),
                cells_changed: cells_changed.min(FORMULA_CELL_CAP as u64),
                overflow_rows: 0,
                preview_columns: vec!["Fila".into(), names[column].clone()],
                preview_rows,
                capped,
                info: None,
            });
        }
        self.normalize_reverted_changes_snapshot(&mut changes, &layout, column)?;
        let mut h = self.history.lock().unwrap();
        if self.view.read().unwrap().revision != start_rev {
            return Err("El archivo o la vista cambió durante la operación. Vuelve a intentarlo.".into());
        }
        let count = changes.len() as u64;
        if !changes.is_empty() {
            let mutation = Mutation::Cells(changes);
            self.apply_change(&mut h, &mutation, true)?;
            h.undo.push(mutation);
            h.redo.clear();
        }
        drop(h);
        Ok(AdvancedTransformResult {
            columns_created: Vec::new(),
            affected_rows: count,
            cells_changed: count,
            overflow_rows: 0,
            preview_columns: vec!["Fila".into(), names[column].clone()],
            preview_rows,
            capped: false,
            info: Some(self.info()),
        })
    }

    fn regex_extract(
        &self,
        column: usize,
        pattern: &str,
        group: usize,
        new_name: &str,
        fallback: &str,
        dry_run: bool,
    ) -> Result<AdvancedTransformResult> {
        let token = self.start();
        let SnapshotMeta { total, width, names, layout, edits, start_rev, .. } = self.snapshot_meta()?;
        if column >= width {
            return Err("Columna no válida.".into());
        }
        let name = new_name.trim().to_owned();
        if name.is_empty() {
            return Err("Indica el nombre de la nueva columna.".into());
        }
        if names.iter().any(|n| n.to_lowercase() == name.to_lowercase()) {
            return Err("Ya existe una columna con ese nombre.".into());
        }
        if pattern.is_empty() {
            return Err("Escribe una expresión regular.".into());
        }
        let re = Regex::new(pattern).map_err(|e| format!("Regex no válido: {e}"))?;
        if group >= re.captures_len() {
            return Err(format!(
                "El grupo {group} no existe en el patrón (grupos disponibles: 0..{}).",
                re.captures_len() - 1
            ));
        }
        self.check_source()?;

        let mut reader = self.new_reader()?;
        let mut next = None;
        let mut row = ByteRecord::new();
        let mut values = Vec::new();
        let mut non_empty = 0u64;
        let mut capped = false;
        let mut preview_rows = Vec::new();

        for id in 0..total {
            if id.is_multiple_of(4096) {
                self.active(token)?;
                self.work.store(id, Relaxed);
            }
            self.read_logical(&mut reader, &mut next, id, &mut row, &layout, &edits)?;
            let raw = text(&row, column);
            let extracted = re
                .captures(raw)
                .and_then(|c| c.get(group))
                .map(|m| m.as_str().to_owned())
                .unwrap_or_else(|| fallback.to_owned());
            if preview_rows.len() < FORMULA_PREVIEW_ROWS {
                preview_rows.push(vec![raw.to_owned(), extracted.clone()]);
            }
            if !extracted.is_empty() {
                non_empty += 1;
                if non_empty > FORMULA_CELL_CAP as u64 {
                    capped = true;
                    if dry_run {
                        break;
                    }
                    return Err(format!(
                        "La extracción supera el límite de {FORMULA_CELL_CAP} celdas en memoria."
                    ));
                }
            }
            if !dry_run {
                values.push(extracted);
            }
        }
        self.work.store(total, Relaxed);
        if dry_run {
            return Ok(AdvancedTransformResult {
                columns_created: vec![name.clone()],
                affected_rows: total,
                cells_changed: non_empty.min(FORMULA_CELL_CAP as u64),
                overflow_rows: 0,
                preview_columns: vec![names[column].clone(), name],
                preview_rows,
                capped,
                info: None,
            });
        }

        let mut h = self.history.lock().unwrap();
        if self.view.read().unwrap().revision != start_rev {
            return Err("El archivo o la vista cambió durante la operación. Vuelve a intentarlo.".into());
        }
        let ix = self.index.read().unwrap();
        self.ensure_live_layout(&mut h, &ix);
        drop(ix);
        let l = Arc::make_mut(&mut h.layout);
        let key = l.next_col;
        l.next_col += 1;
        let mut batch = vec![Mutation::Column {
            at: column + 1,
            slot: make_slot(key, name.clone()),
            insert: true,
        }];
        let changes: Vec<Change> = values
            .into_iter()
            .enumerate()
            .filter(|(_, v)| !v.is_empty())
            .map(|(id, v)| Change {
                id: id as u64,
                source: h.layout.source(id as u64),
                column: key,
                before: None,
                after: Some(v),
            })
            .collect();
        if !changes.is_empty() {
            batch.push(Mutation::Cells(changes));
        }
        let mutation = Mutation::Batch(batch);
        self.apply_change(&mut h, &mutation, true)?;
        h.undo.push(mutation);
        h.redo.clear();
        drop(h);
        Ok(AdvancedTransformResult {
            columns_created: vec![name.clone()],
            affected_rows: total,
            cells_changed: non_empty,
            overflow_rows: 0,
            preview_columns: vec![names[column].clone(), name],
            preview_rows,
            capped: false,
            info: Some(self.info()),
        })
    }
}
