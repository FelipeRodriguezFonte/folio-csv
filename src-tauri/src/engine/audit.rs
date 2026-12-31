//! Data quality profiling, rule-based validation, and atomic report export.
use super::*;
use regex::{Regex, RegexBuilder};
use std::collections::HashSet;
use tempfile::NamedTempFile;

const MAX_COLUMN_SAMPLES: usize = 10;
const VALIDATION_SAMPLE_CAP: usize = 500;
const VALIDATION_UNIQUE_CAP: usize = 500_000;
const MIN_OUTLIER_SAMPLES: u64 = 10;

// ---------- Single-pass type & hygiene classifiers ----------

fn is_integer(s: &str) -> bool {
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    !unsigned.is_empty()
        && !(unsigned.len() > 1 && unsigned.starts_with('0'))
        && unsigned.bytes().all(|b| b.is_ascii_digit())
}

fn parse_decimal(s: &str) -> Option<f64> {
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (whole, frac) = match unsigned.split_once([',', '.']) {
        Some((_, "")) => return None,
        Some(parts) => parts,
        None => (unsigned, ""),
    };
    if whole.is_empty()
        || (whole.len() > 1 && whole.starts_with('0'))
        || !whole
            .bytes()
            .chain(frac.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    if let Some(idx) = s.find(',') {
        if s.len() <= 64 {
            let mut buf = [0u8; 64];
            buf[..s.len()].copy_from_slice(s.as_bytes());
            buf[idx] = b'.';
            return std::str::from_utf8(&buf[..s.len()])
                .ok()?
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite());
        }
        return s.replace(',', ".").parse::<f64>().ok().filter(|n| n.is_finite());
    }
    s.parse::<f64>().ok().filter(|n| n.is_finite())
}

fn is_number(s: &str) -> bool {
    parse_decimal(s).is_some()
}

fn is_date(s: &str) -> bool {
    filter::parse_date(s).is_some()
}

fn is_boolean(s: &str) -> bool {
    if s.len() > 6 {
        return false;
    }
    s.eq_ignore_ascii_case("true")
        || s.eq_ignore_ascii_case("false")
        || s.eq_ignore_ascii_case("si")
        || s.eq_ignore_ascii_case("no")
        || s.eq_ignore_ascii_case("yes")
        || matches!(s, "sí" | "Sí" | "sÍ" | "SÍ")
}

fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (i, &ch) in b.iter().enumerate() {
        let is_dash = matches!(i, 8 | 13 | 18 | 23);
        if is_dash {
            if ch != b'-' {
                return false;
            }
        } else if !ch.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn is_email(s: &str) -> bool {
    if s.len() > 254 || s.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return false;
    }
    domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
}

fn is_url(s: &str) -> bool {
    let bytes = s.as_bytes();
    let rest = if bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://") {
        &s[7..]
    } else if bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://") {
        &s[8..]
    } else {
        return false;
    };
    if rest.is_empty() || s.chars().any(char::is_whitespace) {
        return false;
    }
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty()
}

fn has_control_or_invisible(s: &str) -> bool {
    s.chars().any(|c| {
        ((c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r'))
            || c == '\x7f'
            || matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}')
    })
}

fn has_edge_whitespace(s: &str) -> bool {
    !s.is_empty() && s.trim() != s
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CellType {
    Uuid,
    Email,
    Url,
    Boolean,
    Date,
    Integer,
    Number,
    Text,
}

impl CellType {
    fn as_str(self) -> &'static str {
        match self {
            Self::Uuid => "uuid",
            Self::Email => "email",
            Self::Url => "url",
            Self::Boolean => "boolean",
            Self::Date => "date",
            Self::Integer => "integer",
            Self::Number => "number",
            Self::Text => "text",
        }
    }

    fn classify(raw: &str) -> Self {
        let s = raw.trim();
        if is_uuid(s) {
            Self::Uuid
        } else if is_email(s) {
            Self::Email
        } else if is_url(s) {
            Self::Url
        } else if is_boolean(s) {
            Self::Boolean
        } else if is_date(s) {
            Self::Date
        } else if is_integer(s) {
            Self::Integer
        } else if is_number(s) {
            Self::Number
        } else {
            Self::Text
        }
    }

    fn matches_inferred(self, target: Self) -> bool {
        match target {
            Self::Number => matches!(self, Self::Integer | Self::Number),
            other => self == other,
        }
    }
}

fn matches_type_name(raw: &str, name: &str) -> bool {
    let s = raw.trim();
    match name {
        "integer" => is_integer(s),
        "number" => is_number(s),
        "date" => is_date(s),
        "boolean" => is_boolean(s),
        "email" => is_email(s),
        "url" => is_url(s),
        "uuid" => is_uuid(s),
        _ => false,
    }
}

/// Single-pass parser for `|`-delimited value lists with `\|` and `\\` escapes.
pub fn parse_allowed_list(input: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for ch in input.chars() {
        if escaped {
            if matches!(ch, '|' | '\\') {
                current.push(ch);
            } else {
                current.push('\\');
                current.push(ch);
            }
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '|' {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                items.push(trimmed.to_owned());
            }
            current.clear();
        } else {
            current.push(ch);
        }
    }
    if escaped {
        current.push('\\');
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        items.push(trimmed.to_owned());
    }
    items
}

// ---------- A. Quality Profiling ----------

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AuditRequest {
    pub filtered: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnomalySample {
    pub row: u64,
    pub logical_row: u64,
    pub kind: String,
    pub value: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnAudit {
    pub column: usize,
    pub name: String,
    pub inferred_type: String,
    pub non_empty: u64,
    pub empty: u64,
    pub empty_pct: f64,
    pub unique: u64,
    pub unique_capped: bool,
    pub is_unique_key: bool,
    pub min_len: usize,
    pub max_len: usize,
    pub whitespace_issues: u64,
    pub control_char_issues: u64,
    pub mixed_type_issues: u64,
    pub inconsistent_case_groups: u64,
    pub outlier_count: u64,
    pub sample_issue_rows: Vec<AnomalySample>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditReport {
    pub structure: Option<StructureReport>,
    pub total_rows: u64,
    pub total_columns: usize,
    pub filtered: bool,
    pub health_score: u8,
    pub empty_rows: u64,
    pub total_issues: u64,
    pub columns: Vec<ColumnAudit>,
}

enum CaseState {
    Single(String),
    Mixed,
}

struct ColAcc {
    name: String,
    non_empty: u64,
    empty: u64,
    min_len: Option<usize>,
    max_len: usize,
    whitespace_issues: u64,
    control_char_issues: u64,
    // Counts ordered as: uuid, email, url, boolean, date, integer, number, text
    type_counts: [u64; 8],
    unique_values: HashSet<String>,
    case_groups: HashMap<String, CaseState>,
    mixed_groups: u64,
    capped: bool,
    // Welford online variance accumulator
    num_n: u64,
    num_mean: f64,
    num_m2: f64,
    samples: Vec<AnomalySample>,
}

impl ColAcc {
    fn new(name: String) -> Self {
        Self {
            name,
            non_empty: 0,
            empty: 0,
            min_len: None,
            max_len: 0,
            whitespace_issues: 0,
            control_char_issues: 0,
            type_counts: [0; 8],
            unique_values: HashSet::new(),
            case_groups: HashMap::new(),
            mixed_groups: 0,
            capped: false,
            num_n: 0,
            num_mean: 0.0,
            num_m2: 0.0,
            samples: Vec::new(),
        }
    }

    fn push_sample(&mut self, row: u64, logical_row: u64, kind: &str, value: &str) {
        if self.samples.len() >= MAX_COLUMN_SAMPLES {
            return;
        }
        // Cap per kind so e.g. whitespace issues don't starve outlier/mixed_type samples.
        let kind_count = self.samples.iter().filter(|s| s.kind == kind).count();
        if kind_count >= 4 {
            return;
        }
        let preview = if value.len() > 80 && value.chars().count() > 80 {
            let s: String = value.chars().take(80).collect();
            format!("{s}…")
        } else {
            value.to_owned()
        };
        self.samples.push(AnomalySample {
            row,
            logical_row,
            kind: kind.into(),
            value: preview,
        });
    }

    fn observe(&mut self, value: &str, row: u64, logical_row: u64, cap: usize) {
        if value.is_empty() {
            self.empty += 1;
            return;
        }
        self.non_empty += 1;
        let len = if value.is_ascii() {
            value.len()
        } else {
            value.chars().count()
        };
        self.min_len = Some(self.min_len.map_or(len, |m| m.min(len)));
        if len > self.max_len {
            self.max_len = len;
        }
        if has_control_or_invisible(value) {
            self.control_char_issues += 1;
            self.push_sample(row, logical_row, "control_char", value);
        }
        if has_edge_whitespace(value) {
            self.whitespace_issues += 1;
            self.push_sample(row, logical_row, "whitespace", value);
        }
        let kind = CellType::classify(value);
        self.type_counts[kind as usize] += 1;
        if matches!(kind, CellType::Integer | CellType::Number) {
            if let Some(num) = parse_decimal(value.trim()) {
                self.num_n += 1;
                let delta = num - self.num_mean;
                self.num_mean += delta / (self.num_n as f64);
                let delta2 = num - self.num_mean;
                self.num_m2 += delta * delta2;
            }
        }
        if !self.capped && !self.unique_values.contains(value) {
            if self.unique_values.len() < cap {
                self.unique_values.insert(value.to_owned());
                let folded = value.trim().to_lowercase();
                self.case_groups
                    .entry(folded)
                    .and_modify(|state| {
                        if let CaseState::Single(first) = state {
                            if first != value.trim() {
                                *state = CaseState::Mixed;
                                self.mixed_groups += 1;
                            }
                        }
                    })
                    .or_insert_with(|| CaseState::Single(value.trim().to_owned()));
            } else {
                self.capped = true;
                self.unique_values.clear();
                self.unique_values.shrink_to_fit();
                self.case_groups.clear();
                self.case_groups.shrink_to_fit();
            }
        }
    }

    fn infer(&self) -> (String, Option<CellType>, u64) {
        if self.non_empty == 0 {
            return ("empty".into(), None, 0);
        }
        let threshold = (self.non_empty as f64) * 0.80;
        let ordered = [
            CellType::Uuid,
            CellType::Email,
            CellType::Url,
            CellType::Boolean,
            CellType::Date,
        ];
        for candidate in ordered {
            let count = self.type_counts[candidate as usize];
            if (count as f64) >= threshold {
                return (
                    candidate.as_str().into(),
                    Some(candidate),
                    self.non_empty - count,
                );
            }
        }
        let int_count = self.type_counts[CellType::Integer as usize];
        let dec_count = self.type_counts[CellType::Number as usize];
        let numeric_total = int_count + dec_count;
        if (numeric_total as f64) >= threshold {
            // Only classify as pure integer when there are no valid decimal cells.
            if dec_count == 0 && (int_count as f64) >= threshold {
                return (
                    CellType::Integer.as_str().into(),
                    Some(CellType::Integer),
                    self.non_empty - int_count,
                );
            }
            return (
                CellType::Number.as_str().into(),
                Some(CellType::Number),
                self.non_empty - numeric_total,
            );
        }
        let non_text = self.non_empty - self.type_counts[CellType::Text as usize];
        let distinct_kinds = self.type_counts.iter().filter(|&&c| c > 0).count();
        if distinct_kinds >= 2 && (non_text as f64) >= (self.non_empty as f64) * 0.20 {
            return ("mixed".into(), None, 0);
        }
        ("text".into(), None, 0)
    }

    fn stddev(&self) -> Option<f64> {
        if self.num_n < MIN_OUTLIER_SAMPLES {
            return None;
        }
        let var = self.num_m2 / ((self.num_n - 1) as f64);
        if var.is_finite() && var > 0.0 {
            Some(var.sqrt())
        } else {
            None
        }
    }
}

pub fn audit_document(doc: &Arc<Document>, req: &AuditRequest) -> Result<AuditReport> {
    let token = doc.start();
    let (total, width, names, layout, edits, ids) = {
        let h = doc.history.lock().unwrap();
        let (full_total, width) = doc.ready(&h)?;
        let cols = if h.layout.live() {
            h.layout.metadata()
        } else {
            doc.base_columns(width)
        };
        let ids = if req.filtered {
            doc.view.read().unwrap().visible_ids().cloned()
        } else {
            None
        };
        let total = ids.as_ref().map_or(full_total, |v| v.len() as u64);
        (
            total,
            width,
            cols.into_iter().map(|c| c.name).collect::<Vec<_>>(),
            h.layout.clone(),
            h.edits.clone(),
            ids,
        )
    };
    doc.check_source()?;
    let filtered = ids.is_some();
    let structure = if filtered { None } else { structure_audit::scan(doc, token, |_, _| Ok(()))? };
    if width == 0 {
        return Ok(AuditReport {
            structure,
            total_rows: total,
            total_columns: 0,
            filtered,
            health_score: 100,
            empty_rows: 0,
            total_issues: 0,
            columns: Vec::new(),
        });
    }
    let cap = (500_000 / width.max(1)).clamp(2_000, 50_000);
    let mut accs: Vec<ColAcc> = names.into_iter().map(ColAcc::new).collect();
    let mut empty_rows = 0u64;
    let mut reader = doc.new_reader()?;
    let mut next = None;
    let mut row = ByteRecord::new();

    for pos in 0..total {
        if pos.is_multiple_of(2048) {
            doc.active(token)?;
            doc.work.store(pos, Relaxed);
        }
        let id = ids.as_ref().map_or(pos, |v| v[pos as usize]);
        doc.read_logical(&mut reader, &mut next, id, &mut row, &layout, &edits)?;
        let mut all_empty = true;
        for (c, acc) in accs.iter_mut().enumerate() {
            let val = text(&row, c);
            if !val.is_empty() {
                all_empty = false;
            }
            acc.observe(val, pos + 1, id + 1, cap);
        }
        if all_empty {
            empty_rows += 1;
        }
    }

    let inferred: Vec<(String, Option<CellType>, u64)> = accs.iter().map(ColAcc::infer).collect();
    let stddevs: Vec<Option<f64>> = accs
        .iter()
        .enumerate()
        .map(|(i, acc)| {
            if matches!(inferred[i].1, Some(CellType::Integer | CellType::Number)) {
                acc.stddev()
            } else {
                None
            }
        })
        .collect();
    let mut outlier_counts = vec![0u64; width];
    let need_pass2 = accs.iter().enumerate().any(|(i, acc)| {
        stddevs[i].is_some()
            || (inferred[i].2 > 0
                && acc.samples.iter().filter(|s| s.kind == "mixed_type").count() == 0
                && acc.samples.len() < MAX_COLUMN_SAMPLES)
    });

    if need_pass2 && total > 0 {
        let mut reader2 = doc.new_reader()?;
        let mut next2 = None;
        for pos in 0..total {
            if pos.is_multiple_of(2048) {
                doc.active(token)?;
            }
            let id = ids.as_ref().map_or(pos, |v| v[pos as usize]);
            doc.read_logical(&mut reader2, &mut next2, id, &mut row, &layout, &edits)?;
            for c in 0..width {
                let val = text(&row, c);
                if val.is_empty() {
                    continue;
                }
                if let Some(sd) = stddevs[c] {
                    if let Some(num) = parse_decimal(val.trim()) {
                        if (num - accs[c].num_mean).abs() > 3.0 * sd {
                            outlier_counts[c] += 1;
                            accs[c].push_sample(pos + 1, id + 1, "outlier", val);
                        }
                    }
                }
                if let Some(target) = inferred[c].1 {
                    if inferred[c].2 > 0
                        && accs[c].samples.len() < MAX_COLUMN_SAMPLES
                        && !CellType::classify(val).matches_inferred(target)
                    {
                        accs[c].push_sample(pos + 1, id + 1, "mixed_type", val);
                    }
                }
            }
        }
    }

    let mut total_cells = 0u64;
    let mut total_non_empty = 0u64;
    let mut total_severe = 0u64;
    let mut total_whitespace = 0u64;
    let mut total_case_groups = 0u64;
    let mut total_issues = 0u64;
    let mut columns = Vec::with_capacity(width);

    for (c, acc) in accs.into_iter().enumerate() {
        let (inferred_type, _, mixed_type_issues) = inferred[c].clone();
        // A lower bound survives even when the per-value maps have been released.
        let inconsistent_case_groups = acc.mixed_groups;
        let unique = if acc.capped {
            cap as u64
        } else {
            acc.unique_values.len() as u64
        };
        let empty_pct = if total == 0 {
            0.0
        } else {
            (acc.empty as f64 / total as f64) * 100.0
        };
        let is_unique_key = total > 0 && !acc.capped && acc.empty == 0 && unique == total;
        let outlier_count = outlier_counts[c];
        total_cells += total;
        total_non_empty += acc.non_empty;
        total_severe += acc.control_char_issues + mixed_type_issues + outlier_count;
        total_whitespace += acc.whitespace_issues;
        total_case_groups += inconsistent_case_groups;
        total_issues += acc.whitespace_issues
            + acc.control_char_issues
            + mixed_type_issues
            + inconsistent_case_groups
            + outlier_count;

        columns.push(ColumnAudit {
            column: c,
            name: acc.name,
            inferred_type,
            non_empty: acc.non_empty,
            empty: acc.empty,
            empty_pct,
            unique,
            unique_capped: acc.capped,
            is_unique_key,
            min_len: acc.min_len.unwrap_or(0),
            max_len: acc.max_len,
            whitespace_issues: acc.whitespace_issues,
            control_char_issues: acc.control_char_issues,
            mixed_type_issues,
            inconsistent_case_groups,
            outlier_count,
            sample_issue_rows: acc.samples,
        });
    }

    let health_score = if total_cells == 0 {
        100
    } else if total_non_empty == 0 {
        0
    } else {
        let completeness = 30.0 * (total_non_empty as f64 / total_cells as f64);
        let severe_ratio = if total_non_empty == 0 {
            0.0
        } else {
            (total_severe as f64 / total_non_empty as f64).min(1.0)
        };
        let anomaly_pts = 40.0 * (1.0 - (severe_ratio * 2.5).min(1.0));
        let ws_ratio = if total_non_empty == 0 {
            0.0
        } else {
            (total_whitespace as f64 / total_non_empty as f64).min(1.0)
        };
        let ws_pts = 20.0 * (1.0 - (ws_ratio * 2.0).min(1.0));
        let empty_row_ratio = if total == 0 {
            0.0
        } else {
            empty_rows as f64 / total as f64
        };
        let case_penalty = ((total_case_groups as f64) * 0.5).min(5.0);
        let hygiene_pts = (10.0 * (1.0 - empty_row_ratio) - case_penalty).max(0.0);
        (completeness + anomaly_pts + ws_pts + hygiene_pts)
            .round()
            .clamp(0.0, 100.0) as u8
    };

    doc.active(token)?;
    doc.check_source()?;
    doc.work.store(total, Relaxed);
    Ok(AuditReport {
        structure,
        total_rows: total,
        total_columns: width,
        filtered,
        health_score,
        empty_rows,
        total_issues,
        columns,
    })
}

// ---------- B. Rule-based Validation ----------

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ValidationRule {
    pub column: usize,
    pub kind: String,
    pub param: String,
    pub param2: String,
    pub case_sensitive: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ValidationRequest {
    pub filtered: bool,
    pub rules: Vec<ValidationRule>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleSummary {
    pub rule_index: usize,
    pub column: usize,
    pub column_name: String,
    pub kind: String,
    pub label: String,
    pub violations: u64,
    pub unique_capped: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViolationSample {
    pub row: u64,
    pub logical_row: u64,
    pub column: usize,
    pub column_name: String,
    pub rule_label: String,
    pub value: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationReport {
    pub total_rows: u64,
    pub valid_rows: u64,
    pub invalid_rows: u64,
    pub total_violations: u64,
    pub filtered: bool,
    pub per_rule: Vec<RuleSummary>,
    pub samples: Vec<ViolationSample>,
    pub samples_capped: bool,
}

enum CompiledRule {
    NotEmpty,
    Unique {
        case_sensitive: bool,
        seen: HashSet<String>,
        capped: bool,
    },
    Type(String),
    NumberRange {
        min: Option<f64>,
        max: Option<f64>,
    },
    DateRange {
        min: Option<i128>,
        max: Option<i128>,
    },
    Length {
        min: Option<usize>,
        max: Option<usize>,
    },
    Regex(Regex),
    AllowedValues {
        case_sensitive: bool,
        values: HashSet<String>,
    },
}

struct ActiveRule {
    column: usize,
    column_name: String,
    kind: String,
    label: String,
    compiled: CompiledRule,
    violations: u64,
}

fn compile_rules(rules: &[ValidationRule], names: &[String]) -> Result<Vec<ActiveRule>> {
    if rules.is_empty() {
        return Err("Añade al menos una regla de validación.".into());
    }
    let mut out = Vec::with_capacity(rules.len());
    for (idx, r) in rules.iter().enumerate() {
        if r.column >= names.len() {
            return Err(format!("Regla {}: columna no válida.", idx + 1));
        }
        let col_name = names[r.column].clone();
        let (compiled, label) = match r.kind.as_str() {
            "not_empty" => (CompiledRule::NotEmpty, "No vacío".into()),
            "unique" => (
                CompiledRule::Unique {
                    case_sensitive: r.case_sensitive,
                    seen: HashSet::new(),
                    capped: false,
                },
                "Valor único".into(),
            ),
            "type" => {
                let target = r.param.trim().to_lowercase();
                if !matches!(
                    target.as_str(),
                    "integer" | "number" | "date" | "boolean" | "email" | "url" | "uuid"
                ) {
                    return Err(format!("Regla {}: tipo de dato no válido.", idx + 1));
                }
                let lbl = format!("Tipo: {target}");
                (CompiledRule::Type(target), lbl)
            }
            "range" => {
                let p1 = r.param.trim();
                let p2 = r.param2.trim();
                if p1.is_empty() && p2.is_empty() {
                    return Err(format!(
                        "Regla {}: indica al menos un mínimo o máximo.",
                        idx + 1
                    ));
                }
                let is_date_range = (!p1.is_empty() && filter::parse_date(p1).is_some())
                    || (!p2.is_empty() && filter::parse_date(p2).is_some());
                if is_date_range {
                    let min = if p1.is_empty() {
                        None
                    } else {
                        Some(filter::parse_date(p1).ok_or_else(|| {
                            format!("Regla {}: fecha mínima no válida.", idx + 1)
                        })?)
                    };
                    let max = if p2.is_empty() {
                        None
                    } else {
                        Some(filter::parse_date(p2).ok_or_else(|| {
                            format!("Regla {}: fecha máxima no válida.", idx + 1)
                        })?)
                    };
                    if let (Some(a), Some(b)) = (min, max) {
                        if a > b {
                            return Err(format!(
                                "Regla {}: la fecha mínima supera a la máxima.",
                                idx + 1
                            ));
                        }
                    }
                    let lbl = format!("Rango fecha: {p1}..{p2}");
                    (CompiledRule::DateRange { min, max }, lbl)
                } else {
                    let min = if p1.is_empty() {
                        None
                    } else {
                        Some(filter::decimal(p1).ok_or_else(|| {
                            format!("Regla {}: valor mínimo no válido.", idx + 1)
                        })?)
                    };
                    let max = if p2.is_empty() {
                        None
                    } else {
                        Some(filter::decimal(p2).ok_or_else(|| {
                            format!("Regla {}: valor máximo no válido.", idx + 1)
                        })?)
                    };
                    if let (Some(a), Some(b)) = (min, max) {
                        if a > b {
                            return Err(format!(
                                "Regla {}: el mínimo supera al máximo.",
                                idx + 1
                            ));
                        }
                    }
                    let lbl = format!("Rango: {p1}..{p2}");
                    (CompiledRule::NumberRange { min, max }, lbl)
                }
            }
            "length" => {
                let p1 = r.param.trim();
                let p2 = r.param2.trim();
                if p1.is_empty() && p2.is_empty() {
                    return Err(format!(
                        "Regla {}: indica al menos una longitud mínima o máxima.",
                        idx + 1
                    ));
                }
                let min = if p1.is_empty() {
                    None
                } else {
                    Some(p1.parse::<usize>().map_err(|_| {
                        format!("Regla {}: longitud mínima no válida.", idx + 1)
                    })?)
                };
                let max = if p2.is_empty() {
                    None
                } else {
                    Some(p2.parse::<usize>().map_err(|_| {
                        format!("Regla {}: longitud máxima no válida.", idx + 1)
                    })?)
                };
                if let (Some(a), Some(b)) = (min, max) {
                    if a > b {
                        return Err(format!(
                            "Regla {}: la longitud mínima supera a la máxima.",
                            idx + 1
                        ));
                    }
                }
                let lbl = format!("Longitud: {p1}..{p2}");
                (CompiledRule::Length { min, max }, lbl)
            }
            "regex" => {
                if r.param.is_empty() {
                    return Err(format!(
                        "Regla {}: escribe una expresión regular.",
                        idx + 1
                    ));
                }
                let re = RegexBuilder::new(&r.param)
                    .case_insensitive(!r.case_sensitive)
                    .size_limit(2 * 1024 * 1024)
                    .dfa_size_limit(2 * 1024 * 1024)
                    .build()
                    .map_err(|e| format!("Regla {}: regex no válido ({e}).", idx + 1))?;
                let lbl = format!("Regex: {}", r.param);
                (CompiledRule::Regex(re), lbl)
            }
            "allowed_values" => {
                let parsed = parse_allowed_list(&r.param);
                if parsed.is_empty() {
                    return Err(format!(
                        "Regla {}: indica al menos un valor permitido separado por |.",
                        idx + 1
                    ));
                }
                let values: HashSet<String> = parsed
                    .into_iter()
                    .map(|v| if r.case_sensitive { v } else { v.to_lowercase() })
                    .collect();
                let lbl = "Valores permitidos".into();
                (
                    CompiledRule::AllowedValues {
                        case_sensitive: r.case_sensitive,
                        values,
                    },
                    lbl,
                )
            }
            _ => return Err(format!("Regla {}: tipo de regla no válido.", idx + 1)),
        };
        out.push(ActiveRule {
            column: r.column,
            column_name: col_name,
            kind: r.kind.clone(),
            label,
            compiled,
            violations: 0,
        });
    }
    Ok(out)
}

impl ActiveRule {
    fn check(&mut self, value: &str) -> bool {
        match &mut self.compiled {
            CompiledRule::NotEmpty => !value.trim().is_empty(),
            CompiledRule::Unique {
                case_sensitive,
                seen,
                capped,
            } => {
                if value.is_empty() || *capped {
                    return true;
                }
                if *case_sensitive {
                    if seen.contains(value) {
                        false
                    } else if seen.len() < VALIDATION_UNIQUE_CAP {
                        seen.insert(value.to_owned());
                        true
                    } else {
                        *capped = true;
                        seen.clear();
                        true
                    }
                } else {
                    let key = value.to_lowercase();
                    if seen.contains(&key) {
                        false
                    } else if seen.len() < VALIDATION_UNIQUE_CAP {
                        seen.insert(key);
                        true
                    } else {
                        *capped = true;
                        seen.clear();
                        true
                    }
                }
            }
            CompiledRule::Type(target) => value.is_empty() || matches_type_name(value, target),
            CompiledRule::NumberRange { min, max } => {
                if value.is_empty() {
                    return true;
                }
                let Some(num) = filter::decimal(value.trim()) else {
                    return false;
                };
                min.is_none_or(|m| num >= m) && max.is_none_or(|m| num <= m)
            }
            CompiledRule::DateRange { min, max } => {
                if value.is_empty() {
                    return true;
                }
                let Some(dt) = filter::parse_date(value.trim()) else {
                    return false;
                };
                min.is_none_or(|m| dt >= m) && max.is_none_or(|m| dt <= m)
            }
            CompiledRule::Length { min, max } => {
                if value.is_empty() {
                    return true;
                }
                let len = value.chars().count();
                min.is_none_or(|m| len >= m) && max.is_none_or(|m| len <= m)
            }
            CompiledRule::Regex(re) => value.is_empty() || re.is_match(value),
            CompiledRule::AllowedValues {
                case_sensitive,
                values,
            } => {
                if value.is_empty() {
                    return true;
                }
                if *case_sensitive {
                    values.contains(value)
                } else {
                    values.contains(&value.to_lowercase())
                }
            }
        }
    }

    fn is_unique_capped(&self) -> bool {
        matches!(self.compiled, CompiledRule::Unique { capped: true, .. })
    }
}

fn run_validation(
    doc: &Arc<Document>,
    req: &ValidationRequest,
    collect_samples: bool,
    mut sink: impl FnMut(&ViolationSample) -> Result<()>,
) -> Result<ValidationReport> {
    let token = doc.start();
    let (total, names, layout, edits, ids) = {
        let h = doc.history.lock().unwrap();
        let (full_total, width) = doc.ready(&h)?;
        let cols = if h.layout.live() {
            h.layout.metadata()
        } else {
            doc.base_columns(width)
        };
        let ids = if req.filtered {
            doc.view.read().unwrap().visible_ids().cloned()
        } else {
            None
        };
        let total = ids.as_ref().map_or(full_total, |v| v.len() as u64);
        (
            total,
            cols.into_iter().map(|c| c.name).collect::<Vec<_>>(),
            h.layout.clone(),
            h.edits.clone(),
            ids,
        )
    };
    let mut active = compile_rules(&req.rules, &names)?;
    doc.check_source()?;
    let filtered = ids.is_some();
    let mut reader = doc.new_reader()?;
    let mut next = None;
    let mut row = ByteRecord::new();
    let mut invalid_rows = 0u64;
    let mut total_violations = 0u64;
    let mut samples = Vec::new();
    let mut samples_capped = false;

    for pos in 0..total {
        if pos.is_multiple_of(2048) {
            doc.active(token)?;
            doc.work.store(pos, Relaxed);
        }
        let id = ids.as_ref().map_or(pos, |v| v[pos as usize]);
        doc.read_logical(&mut reader, &mut next, id, &mut row, &layout, &edits)?;
        let mut row_bad = false;
        for rule in &mut active {
            let val = text(&row, rule.column);
            if !rule.check(val) {
                row_bad = true;
                rule.violations += 1;
                total_violations += 1;
                if collect_samples {
                    if samples.len() < VALIDATION_SAMPLE_CAP {
                        samples.push(ViolationSample {
                            row: pos + 1,
                            logical_row: id + 1,
                            column: rule.column,
                            column_name: rule.column_name.clone(),
                            rule_label: rule.label.clone(),
                            value: val.to_owned(),
                        });
                    } else {
                        samples_capped = true;
                    }
                } else {
                    let sample = ViolationSample {
                        row: pos + 1,
                        logical_row: id + 1,
                        column: rule.column,
                        column_name: rule.column_name.clone(),
                        rule_label: rule.label.clone(),
                        value: val.to_owned(),
                    };
                    sink(&sample)?;
                }
            }
        }
        if row_bad {
            invalid_rows += 1;
        }
    }

    doc.active(token)?;
    doc.check_source()?;
    doc.work.store(total, Relaxed);
    let per_rule = active
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let unique_capped = r.is_unique_capped();
            RuleSummary {
                rule_index: i,
                column: r.column,
                column_name: r.column_name,
                kind: r.kind,
                label: r.label,
                violations: r.violations,
                unique_capped,
            }
        })
        .collect();
    Ok(ValidationReport {
        total_rows: total,
        valid_rows: total.saturating_sub(invalid_rows),
        invalid_rows,
        total_violations,
        filtered,
        per_rule,
        samples,
        samples_capped,
    })
}

pub fn validate_data(doc: &Arc<Document>, req: &ValidationRequest) -> Result<ValidationReport> {
    run_validation(doc, req, true, |_| Ok(()))
}

// ---------- C. Atomic Exports ----------

fn check_report_format(format: &str) -> Result<&str> {
    match format {
        "csv" | "tsv" | "json" => Ok(format),
        _ => Err("Formato de informe no válido. Elige CSV, TSV o JSON.".into()),
    }
}

pub fn export_audit_report(report: &AuditReport, format: &str, path: &Path) -> Result<u64> {
    let fmt = check_report_format(format)?;
    let parent = output_parent(path)?;
    let mut tmp = NamedTempFile::new_in(parent).map_err(err)?;
    if fmt == "json" {
        let mut out = BufWriter::new(tmp.as_file_mut());
        serde_json::to_writer_pretty(&mut out, report).map_err(err)?;
        out.write_all(b"\n").map_err(err)?;
        out.flush().map_err(err)?;
    } else {
        let delim = if fmt == "tsv" { b'\t' } else { b',' };
        let mut w = csv::WriterBuilder::new()
            .delimiter(delim)
            .from_writer(tmp.as_file_mut());
        w.write_record([
            "Columna",
            "Tipo",
            "Rellenas",
            "Vacías",
            "% Vacías",
            "Únicas",
            "Clave única",
            "Long. mín",
            "Long. máx",
            "Espacios",
            "Control/invisibles",
            "Tipo mixto",
            "Mayúsculas mixtas",
            "Atípicos",
            "Únicas acotadas",
            "Original: campos esperados",
            "Original: registros cortos",
            "Original: registros largos",
            "Original: registros con comillas incorrectas",
        ])
        .map_err(err)?;
        for col in &report.columns {
            w.write_record([
                col.name.as_str(),
                col.inferred_type.as_str(),
                &col.non_empty.to_string(),
                &col.empty.to_string(),
                &format!("{:.2}", col.empty_pct),
                &col.unique.to_string(),
                if col.is_unique_key { "Sí" } else { "No" },
                &col.min_len.to_string(),
                &col.max_len.to_string(),
                &col.whitespace_issues.to_string(),
                &col.control_char_issues.to_string(),
                &col.mixed_type_issues.to_string(),
                &col.inconsistent_case_groups.to_string(),
                &col.outlier_count.to_string(),
                if col.unique_capped { "Sí" } else { "No" },
                &report.structure.as_ref().map(|r| r.expected_fields.to_string()).unwrap_or_default(),
                &report.structure.as_ref().map(|r| r.short_rows.to_string()).unwrap_or_default(),
                &report.structure.as_ref().map(|r| r.long_rows.to_string()).unwrap_or_default(),
                &report.structure.as_ref().map(|r| r.malformed_quotes.to_string()).unwrap_or_default(),
            ])
            .map_err(err)?;
        }
        w.flush().map_err(err)?;
    }
    tmp.as_file().sync_all().map_err(err)?;
    tmp.persist(path).map_err(err)?;
    Ok(report.columns.len() as u64)
}

pub fn export_audit(
    doc: &Arc<Document>,
    req: &AuditRequest,
    format: &str,
    path: &Path,
) -> Result<u64> {
    if format == "structure-csv" {
        if req.filtered {
            return Err("Selecciona el archivo completo para exportar la estructura.".into());
        }
        return structure_audit::export_csv(doc, path, doc.start());
    }
    let _ = check_report_format(format)?;
    let report = audit_document(doc, req)?;
    export_audit_report(&report, format, path)
}

pub fn export_validation(
    doc: &Arc<Document>,
    req: &ValidationRequest,
    format: &str,
    path: &Path,
) -> Result<u64> {
    let fmt = check_report_format(format)?;
    let parent = output_parent(path)?;
    let mut tmp = NamedTempFile::new_in(parent).map_err(err)?;
    let count = if fmt == "json" {
        let mut out = BufWriter::with_capacity(128 * 1024, tmp.as_file_mut());
        out.write_all(b"[\n").map_err(err)?;
        let mut first = true;
        let report = run_validation(doc, req, false, |sample| {
            if !first {
                out.write_all(b",\n").map_err(err)?;
            }
            first = false;
            serde_json::to_writer(&mut out, sample).map_err(err)
        })?;
        out.write_all(if first { b"]\n" } else { b"\n]\n" })
            .map_err(err)?;
        out.flush().map_err(err)?;
        report.total_violations
    } else {
        let delim = if fmt == "tsv" { b'\t' } else { b',' };
        let mut w = csv::WriterBuilder::new()
            .delimiter(delim)
            .buffer_capacity(128 * 1024)
            .from_writer(tmp.as_file_mut());
        w.write_record(["Fila", "Fila original", "Columna", "Regla", "Valor"])
            .map_err(err)?;
        let report = run_validation(doc, req, false, |sample| {
            w.write_record([
                &sample.row.to_string(),
                &sample.logical_row.to_string(),
                &sample.column_name,
                &sample.rule_label,
                &sample.value,
            ])
            .map_err(err)
        })?;
        w.flush().map_err(err)?;
        report.total_violations
    };
    tmp.as_file().sync_all().map_err(err)?;
    doc.check_source()?;
    tmp.persist(path).map_err(err)?;
    Ok(count)
}
