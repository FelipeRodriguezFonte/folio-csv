use super::*;
use icu_normalizer::DecomposingNormalizerBorrowed;
use icu_properties::{props::GeneralCategory, CodePointMapData};
use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt::Write as _;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Normalization {
    pub ignore_spaces: bool,
    pub ignore_accents: bool,
    pub formats: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DiffRules {
    /// Explicit pairs of zero-based source indices. Omitted columns are ignored.
    pub pairs: Option<Vec<[usize; 2]>>,
    pub keys: Vec<usize>,
    pub normalization: Normalization,
    pub absolute: f64,
    pub percent: f64,
}

impl Normalization {
    fn normalized<'a>(&self, raw: &'a str, sensitive: bool) -> Cow<'a, str> {
        let mut s = Cow::Borrowed(raw);
        if self.ignore_spaces && raw.chars().any(char::is_whitespace) {
            s = Cow::Owned(raw.chars().filter(|c| !c.is_whitespace()).collect());
        }
        if !sensitive && !s.is_ascii() {
            s = Cow::Owned(s.to_lowercase());
        } else if !sensitive && s.bytes().any(|b| b.is_ascii_uppercase()) {
            s = Cow::Owned(s.to_ascii_lowercase());
        }
        if self.ignore_accents && !s.is_ascii() {
            let category = CodePointMapData::<GeneralCategory>::new();
            let nfd = DecomposingNormalizerBorrowed::new_nfd();
            s = Cow::Owned(
                nfd.normalize_iter(s.chars())
                    .filter(|&c| category.get(c) != GeneralCategory::NonspacingMark)
                    .collect(),
            );
        }
        if self.formats {
            if let Some(date) = filter::parse_date(&s) {
                return Cow::Owned(format!("D{date}"));
            }
            if let Some(num) = canonical_decimal(&s) {
                return Cow::Owned(format!("N{num}"));
            }
            // Type tags prevent e.g. a literal "N1" from colliding with 1.
            return Cow::Owned(format!("S{s}"));
        }
        s
    }

    pub(super) fn key<'a>(
        &self,
        row: &'a ByteRecord,
        keys: &[usize],
        sensitive: bool,
    ) -> Cow<'a, str> {
        if keys.len() == 1 {
            return self.normalized(text(row, keys[0]), sensitive);
        }
        let mut out = String::new();
        for &i in keys {
            let value = self.normalized(text(row, i), sensitive);
            // Length framing also works for empty values and any literal separator.
            write!(out, "{}:{value}", value.len()).unwrap();
        }
        Cow::Owned(out)
    }
}

// Compare plain decimal strings exactly, without rounding long integers.
// Leading zero identifiers are intentionally kept as text.
fn canonical_decimal(s: &str) -> Option<String> {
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

impl DiffRules {
    pub(super) fn equal(&self, before: &str, after: &str, sensitive: bool, is_key: bool) -> bool {
        if before == after || (!sensitive && before.eq_ignore_ascii_case(after)) {
            return true;
        }
        let norm = &self.normalization;
        if (norm.ignore_accents || norm.ignore_spaces || norm.formats || !sensitive)
            && norm.normalized(before, sensitive) == norm.normalized(after, sensitive)
        {
            return true;
        }
        if is_key || (self.absolute == 0.0 && self.percent == 0.0) {
            return false;
        }
        let parse = |v: &str| {
            let cleaned = if norm.ignore_spaces {
                v.chars().filter(|c| !c.is_whitespace()).collect::<String>()
            } else {
                v.trim().to_owned()
            };
            let canonical = canonical_decimal(&cleaned)?;
            // A rounded f64 must never hide a change to an identifier.
            if canonical
                .chars()
                .filter(char::is_ascii_digit)
                .skip_while(|c| *c == '0')
                .count()
                > 15
            {
                return None;
            }
            filter::decimal(&canonical)
        };
        let (Some(a), Some(b)) = (parse(before), parse(after)) else {
            return false;
        };
        let tolerance = self.absolute.max(a.abs() * (self.percent / 100.0));
        let delta = (a - b).abs();
        delta <= tolerance
            || (tolerance > 0.0
                && (delta - tolerance).abs() <= 2.0 * f64::EPSILON * a.abs().max(b.abs()))
    }

    pub(super) fn configure(
        &self,
        a: &mut Input,
        b: &mut Input,
        req: &DiffRequest,
        summary: &mut DiffResult,
    ) -> Result<Vec<usize>> {
        if ![self.absolute, self.percent]
            .iter()
            .all(|v| v.is_finite() && *v >= 0.0)
        {
            return Err("Escribe tolerancias positivas o cero.".into());
        }
        let mut by_name: HashMap<String, VecDeque<usize>> = HashMap::new();
        for (i, name) in b.names.iter().enumerate() {
            by_name
                .entry(norm_key(name, req.case_sensitive))
                .or_default()
                .push_back(i);
        }
        let automatic: Vec<_> = a
            .names
            .iter()
            .enumerate()
            .filter_map(|(i, name)| {
                let j = by_name
                    .get_mut(&norm_key(name, req.case_sensitive))?
                    .pop_front()?;
                Some([i, j])
            })
            .collect();
        let pairs = self.pairs.as_ref().unwrap_or(&automatic);
        if pairs.is_empty() {
            return Err("Selecciona al menos una pareja de columnas para comparar.".into());
        }
        let (mut used_a, mut used_b) = (HashSet::new(), HashSet::new());
        for &[i, j] in pairs {
            if i >= a.names.len() || j >= b.names.len() || !used_a.insert(i) || !used_b.insert(j) {
                return Err("Cada columna debe existir y emparejarse una sola vez.".into());
            }
            a.columns.push(i);
            b.columns.push(j);
            summary.common_columns.push(a.names[i].clone());
            summary.column_pairs.push([i, j]);
        }
        let ignored: Vec<_> = automatic
            .into_iter()
            .filter(|[i, j]| !used_a.contains(i) && !used_b.contains(j))
            .collect();
        for [i, j] in ignored {
            summary.ignored_columns.push(a.names[i].clone());
            used_a.insert(i);
            used_b.insert(j);
        }
        summary.only_in_a = a
            .names
            .iter()
            .enumerate()
            .filter(|(i, _)| !used_a.contains(i))
            .map(|(_, n)| n.clone())
            .collect();
        summary.only_in_b = b
            .names
            .iter()
            .enumerate()
            .filter(|(i, _)| !used_b.contains(i))
            .map(|(_, n)| n.clone())
            .collect();
        let mut keys = Vec::new();
        if self.keys.is_empty() {
            if let Some(name) = req.key_column.as_deref().filter(|s| !s.is_empty()) {
                keys.push(
                    summary
                        .common_columns
                        .iter()
                        .position(|c| cell_eq(c, name, req.case_sensitive))
                        .ok_or("La columna clave debe existir en ambos archivos.")?,
                );
            }
        } else {
            for id in &self.keys {
                let position = a
                    .columns
                    .iter()
                    .position(|i| i == id)
                    .ok_or("La clave debe estar emparejada y activa.")?;
                if keys.contains(&position) {
                    return Err("La clave contiene una columna repetida.".into());
                }
                keys.push(position);
            }
        }
        a.keys = keys.iter().map(|&i| a.columns[i]).collect();
        b.keys = keys.iter().map(|&i| b.columns[i]).collect();
        a.normalization = self.normalization.clone();
        b.normalization = self.normalization.clone();
        Ok(keys)
    }
}
