//! Both engines use the same schema, row projection and cell comparison.
//! The fast path keeps a bounded key index. The disk path streams sorted runs.
use super::*;
use std::collections::VecDeque;
mod aligned;
use aligned::permutation;
pub(super) use permutation::invalidate;
mod archive;
mod rules;
mod runs;
use archive::ArchiveWriter;
pub use archive::{DiffArchive, DIFF_PAGE_SIZE};
pub use rules::{DiffRules, Normalization};

pub(super) const DIFF_KEY_CAP: usize = 200_000;
pub(super) const DIFF_SAMPLE_CAP: usize = 500;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DiffRequest {
    pub key_column: Option<String>,
    pub case_sensitive: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffCell {
    pub column: String,
    pub column_a: usize,
    pub column_b: usize,
    pub before: String,
    pub after: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffRow {
    pub kind: String,
    pub key: String,
    pub row_a: Option<u64>,
    pub row_b: Option<u64>,
    pub changes: Vec<DiffCell>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffResult {
    pub common_columns: Vec<String>,
    pub column_pairs: Vec<[usize; 2]>,
    pub only_in_a: Vec<String>,
    pub only_in_b: Vec<String>,
    pub ignored_columns: Vec<String>,
    pub rows_a: u64,
    pub rows_b: u64,
    pub added: u64,
    pub removed: u64,
    pub modified: u64,
    pub unchanged: u64,
    pub samples: Vec<DiffRow>,
    pub samples_capped: bool,
    pub key_capped: bool,
    pub repeated_key: bool,
    pub suggested_key: Option<usize>,
}

pub(super) fn column_labels(names: &[String]) -> Vec<String> {
    let mut counts = HashMap::new();
    for name in names {
        *counts.entry(name.as_str()).or_insert(0usize) += 1;
    }
    let mut labels: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            if counts[name.as_str()] > 1 {
                format!("{name} (columna {})", i + 1)
            } else {
                name.clone()
            }
        })
        .collect();
    // Resolve collisions between literal headers (e.g. "Valor (columna 2)") and generated labels.
    loop {
        let mut label_counts = HashMap::new();
        for label in &labels {
            *label_counts.entry(label.as_str()).or_insert(0usize) += 1;
        }
        let collisions: Vec<usize> = labels
            .iter()
            .enumerate()
            .filter(|(i, label)| {
                label_counts[label.as_str()] > 1
                    && label.as_str() != format!("{} (columna {})", names[*i], i + 1)
            })
            .map(|(i, _)| i)
            .collect();
        if collisions.is_empty() {
            break;
        }
        for i in collisions {
            labels[i] = format!("{} (columna {})", labels[i], i + 1);
        }
    }
    // Safety net for contrived multi-collision names that already end in their own "(columna N)".
    loop {
        let mut label_counts = HashMap::new();
        for label in &labels {
            *label_counts.entry(label.as_str()).or_insert(0usize) += 1;
        }
        let extra: Vec<usize> = labels
            .iter()
            .enumerate()
            .filter(|(_, label)| label_counts[label.as_str()] > 1)
            .map(|(i, _)| i)
            .collect();
        if extra.is_empty() {
            break;
        }
        for i in extra {
            labels[i] = format!("{} (columna {})", labels[i], i + 1);
        }
    }
    labels
}

pub(super) fn resolve_cell_labels(
    a_names: &[String],
    b_names: &[String],
    labels_a: &[String],
    labels_b: &[String],
    pairs: &[[usize; 2]],
) -> Vec<String> {
    let mut is_arrow = Vec::with_capacity(pairs.len());
    let mut labels: Vec<String> = pairs
        .iter()
        .map(|&[i, j]| {
            let dup_a = labels_a[i] != a_names[i];
            let dup_b = labels_b[j] != b_names[j];
            let arrow = dup_b && (!dup_a || i != j || a_names[i] != b_names[j]);
            is_arrow.push(arrow);
            if arrow {
                format!("{} → {}", labels_a[i], labels_b[j])
            } else {
                labels_a[i].clone()
            }
        })
        .collect();

    // Pass 1: if a composed arrow label whose A-side had no "(columna N)" collides,
    // qualify its A-side first (e.g. "Valor (columna 2) → Valor (columna 2)") so literal headers stay untouched.
    {
        let mut counts = HashMap::<&str, usize>::new();
        for label in &labels {
            *counts.entry(label.as_str()).or_insert(0) += 1;
        }
        let upgrades: Vec<usize> = labels
            .iter()
            .enumerate()
            .filter(|(idx, label)| {
                let [i, _] = pairs[*idx];
                counts[label.as_str()] > 1 && is_arrow[*idx] && labels_a[i] == a_names[i]
            })
            .map(|(idx, _)| idx)
            .collect();
        for idx in upgrades {
            let [i, j] = pairs[idx];
            labels[idx] = format!("{} (columna {}) → {}", labels_a[i], i + 1, labels_b[j]);
        }
    }

    // Pass 2: iteratively disambiguate any remaining colliding composed labels with
    // explicit 1-based source and target positions, preserving literal headers.
    loop {
        let mut counts = HashMap::<&str, usize>::new();
        for label in &labels {
            *counts.entry(label.as_str()).or_insert(0) += 1;
        }
        let collisions: Vec<usize> = labels
            .iter()
            .enumerate()
            .filter(|(idx, label)| counts[label.as_str()] > 1 && is_arrow[*idx])
            .map(|(idx, _)| idx)
            .collect();
        if collisions.is_empty() {
            break;
        }
        for idx in collisions {
            let [i, j] = pairs[idx];
            labels[idx] = format!("{} (columna {} → columna {})", labels[idx], i + 1, j + 1);
        }
    }

    // Pass 3: unconditional safety net guaranteeing pairwise uniqueness of all final labels.
    loop {
        let mut counts = HashMap::<&str, usize>::new();
        for label in &labels {
            *counts.entry(label.as_str()).or_insert(0) += 1;
        }
        let extra: Vec<usize> = labels
            .iter()
            .enumerate()
            .filter(|(_, label)| counts[label.as_str()] > 1)
            .map(|(idx, _)| idx)
            .collect();
        if extra.is_empty() {
            break;
        }
        for idx in extra {
            let [i, j] = pairs[idx];
            labels[idx] = format!("{} (columna {} → columna {})", labels[idx], i + 1, j + 1);
        }
    }

    labels
}

// Reserve exact matches globally before using case-insensitive fallbacks.
// Repeated headers consume distinct targets in source order in each pass.
// Keep this in sync with automatic() in ComparisonOptions.tsx.
fn header_pairs(left: &[String], right: &[String]) -> Vec<[usize; 2]> {
    let mut matched = vec![None; left.len()];
    let mut used = vec![false; right.len()];
    for fold in [false, true] {
        let key = |name: &String| {
            if fold {
                name.to_lowercase()
            } else {
                name.clone()
            }
        };
        let mut available = HashMap::<String, VecDeque<usize>>::new();
        for (j, name) in right.iter().enumerate() {
            if !used[j] {
                available.entry(key(name)).or_default().push_back(j);
            }
        }
        for (i, name) in left.iter().enumerate() {
            if matched[i].is_none() {
                if let Some(j) = available.get_mut(&key(name)).and_then(VecDeque::pop_front) {
                    matched[i] = Some(j);
                    used[j] = true;
                }
            }
        }
    }
    matched
        .into_iter()
        .enumerate()
        .filter_map(|(i, j)| j.map(|j| [i, j]))
        .collect()
}

// Read logical rows, including unsaved edits, in original document order.
// Project the common fields into the same order on both sides. Field zero
// holds the matching key, separately from its original spelling.
struct Input<'a> {
    doc: &'a Document,
    total: u64,
    names: Vec<String>,
    columns: Vec<usize>,
    keys: Vec<usize>,
    normalization: Normalization,
    layout: Arc<Layout>,
    edits: Arc<Edits>,
    reader: Reader,
    next: Option<u64>,
    row: ByteRecord,
}

impl<'a> Input<'a> {
    fn open(doc: &'a Document) -> Result<Self> {
        doc.check_source()?;
        let (total, names, layout, edits) = {
            let h = doc.history.lock().unwrap();
            let (total, width) = doc.ready(&h)?;
            let columns = if h.layout.live() {
                h.layout.metadata()
            } else {
                doc.base_columns(width)
            };
            (
                total,
                columns.into_iter().map(|c| c.name).collect(),
                h.layout.clone(),
                h.edits.clone(),
            )
        };
        Ok(Self {
            doc,
            total,
            names,
            layout,
            edits,
            columns: Vec::new(),
            keys: Vec::new(),
            normalization: Normalization::default(),
            reader: doc.new_reader()?,
            next: None,
            row: ByteRecord::new(),
        })
    }

    fn read(&mut self, id: u64, sensitive: bool, out: &mut ByteRecord) -> Result<()> {
        self.doc.read_logical(
            &mut self.reader,
            &mut self.next,
            id,
            &mut self.row,
            &self.layout,
            &self.edits,
        )?;
        out.clear();
        let k = self.normalization.key(&self.row, &self.keys, sensitive);
        out.push_field(k.as_bytes());
        for &i in &self.columns {
            out.push_field(self.row.get(i).unwrap_or_default());
        }
        // Keep the original one-based row number through the external sort.
        out.push_field(&(id + 1).to_le_bytes());
        Ok(())
    }
}

struct Job<'a> {
    a: &'a Document,
    b: &'a Document,
    token: u64,
    other_token: u64,
}

impl Job<'_> {
    fn check(&self) -> Result<()> {
        self.a.active(self.token)?;
        self.b.active(self.other_token)
    }
    fn progress(&self, processed: u64) -> Result<()> {
        self.check()?;
        self.a.work.store(processed, Relaxed);
        Ok(())
    }
}

struct Comparison {
    cell_labels: Vec<String>,
    summary: DiffResult,
    archive: Option<ArchiveWriter>,
    keys: Vec<usize>,
    rules: DiffRules,
    sensitive: bool,
}

impl Comparison {
    fn prepare(
        a: &mut Input,
        b: &mut Input,
        req: &DiffRequest,
        rules: DiffRules,
        disk: bool,
    ) -> Result<Self> {
        let mut summary = DiffResult {
            rows_a: a.total,
            rows_b: b.total,
            ..Default::default()
        };
        let keys = rules.configure(a, b, req, &mut summary)?;
        if !keys.is_empty() && !disk && a.total > DIFF_KEY_CAP as u64 {
            return Err("El primer archivo supera las 200.000 filas del modo rápido. Elige «En disco» para comparar todas las filas por clave.".into());
        }
        let archive = if disk {
            Some(ArchiveWriter::new()?)
        } else {
            None
        };
        // Count the full source and target schemas even if only one duplicate is selected.
        let labels_a = column_labels(&a.names);
        let labels_b = column_labels(&b.names);
        let cell_labels = resolve_cell_labels(
            &a.names,
            &b.names,
            &labels_a,
            &labels_b,
            &summary.column_pairs,
        );
        Ok(Self {
            cell_labels,
            summary,
            archive,
            keys,
            rules,
            sensitive: req.case_sensitive,
        })
    }

    fn compare(
        &mut self,
        left: Option<&ByteRecord>,
        right: Option<&ByteRecord>,
        ordinal: u64,
    ) -> Result<()> {
        self.summary.repeated_key |= !self.keys.is_empty() && ordinal > 1;
        let mut changes = Vec::new();
        let mut different = false;
        let collect = self.archive.is_some() || self.summary.samples.len() < DIFF_SAMPLE_CAP;
        for (i, column) in self.cell_labels.iter().enumerate() {
            let before = left.map_or("", |r| text(r, i + 1));
            let after = right.map_or("", |r| text(r, i + 1));
            let changed = if left.is_none() || right.is_none() {
                before != after
            } else {
                !self
                    .rules
                    .equal(before, after, self.sensitive, self.keys.contains(&i))
            };
            if changed {
                different = true;
                if !collect {
                    break;
                }
                changes.push(DiffCell {
                    column: column.clone(),
                    column_a: self.summary.column_pairs[i][0] + 1,
                    column_b: self.summary.column_pairs[i][1] + 1,
                    before: before.into(),
                    after: after.into(),
                });
            }
        }
        let kind = if left.is_none() {
            self.summary.added += 1;
            "added"
        } else if right.is_none() {
            self.summary.removed += 1;
            "removed"
        } else if different {
            self.summary.modified += 1;
            "modified"
        } else {
            self.summary.unchanged += 1;
            return Ok(());
        };
        if !collect {
            self.summary.samples_capped = true;
            return Ok(());
        }
        let key = if self.keys.is_empty() {
            format!("Fila {ordinal}")
        } else {
            let record = right.or(left).unwrap();
            let raw = if self.keys.len() == 1 {
                text(record, self.keys[0] + 1).to_owned()
            } else {
                serde_json::to_string(
                    &self
                        .keys
                        .iter()
                        .map(|i| text(record, i + 1))
                        .collect::<Vec<_>>(),
                )
                .map_err(err)?
            };
            if ordinal == 1 {
                raw
            } else {
                format!("{raw} (#{ordinal})")
            }
        };
        let row_id = |r: &ByteRecord| -> Result<u64> {
            let raw = r
                .get(self.summary.common_columns.len() + 1)
                .ok_or("Falta la posición de la fila.")?;
            Ok(u64::from_le_bytes(
                raw.try_into().map_err(|_| "Posición de fila no válida.")?,
            ))
        };
        let row = DiffRow {
            kind: kind.into(),
            key,
            changes,
            row_a: left.map(row_id).transpose()?,
            row_b: right.map(row_id).transpose()?,
        };
        if let Some(writer) = &mut self.archive {
            writer.push(&row)?;
        } else {
            self.summary.samples.push(row);
        }
        Ok(())
    }

    // A changed, non-unique key can shift every following occurrence. Offer an
    // alternative only when it is unique, nonempty and aligned in both inputs.
    // Bound the extra index even when comparing on disk.
    fn aligned_key(&self, a: &mut Input, b: &mut Input, job: &Job) -> Result<Option<usize>> {
        if !self.summary.repeated_key
            || a.total != b.total
            || a.total > DIFF_KEY_CAP as u64
            || self.summary.added == 0
            || self.summary.removed == 0
        {
            return Ok(None);
        }
        'candidate: for i in (0..a.columns.len()).filter(|i| !self.keys.contains(i)) {
            let mut seen = std::collections::HashSet::new();
            let mut bytes = 0;
            let (mut left, mut right) = (ByteRecord::new(), ByteRecord::new());
            for id in 0..a.total {
                if id.is_multiple_of(2048) {
                    job.check()?;
                }
                a.read(id, self.sensitive, &mut left)?;
                b.read(id, self.sensitive, &mut right)?;
                let l = a.normalization.key(&left, &[i + 1], self.sensitive);
                let r = b.normalization.key(&right, &[i + 1], self.sensitive);
                bytes += l.len();
                if bytes > 16 * 1024 * 1024
                    || text(&left, i + 1).trim().is_empty()
                    || l != r
                    || !seen.insert(l.into_owned())
                {
                    continue 'candidate;
                }
            }
            return Ok(Some(a.columns[i]));
        }
        Ok(None)
    }

    fn positional(&mut self, a: &mut Input, b: &mut Input, job: &Job) -> Result<()> {
        let mut left = ByteRecord::new();
        let mut right = ByteRecord::new();
        for i in 0..a.total.max(b.total) {
            if i.is_multiple_of(2048) {
                job.progress(i.min(a.total) + i.min(b.total))?;
            }
            if i < a.total {
                a.read(i, self.sensitive, &mut left)?;
            }
            if i < b.total {
                b.read(i, self.sensitive, &mut right)?;
            }
            self.compare(
                (i < a.total).then_some(&left),
                (i < b.total).then_some(&right),
                i + 1,
            )?;
        }
        Ok(())
    }

    fn fast_keyed(&mut self, a: &mut Input, b: &mut Input, job: &Job) -> Result<()> {
        // Only the left document is indexed. Consume equal keys in arrival order.
        let mut pending = HashMap::<String, (u64, VecDeque<ByteRecord>)>::new();
        for i in 0..a.total {
            if i.is_multiple_of(2048) {
                job.progress(i)?;
            }
            let mut row = ByteRecord::new();
            a.read(i, self.sensitive, &mut row)?;
            pending
                .entry(text(&row, 0).into())
                .or_default()
                .1
                .push_back(row);
        }
        let mut row = ByteRecord::new();
        // B-only keys never need a row queue. After the sample fills, keep
        // only a bounded set for duplicate detection, independent of A.
        let mut extra = std::collections::HashSet::<String>::new();
        let mut extra_bytes = 0usize;
        for i in 0..b.total {
            if i.is_multiple_of(2048) {
                job.progress(a.total + i)?;
            }
            b.read(i, self.sensitive, &mut row)?;
            let key = text(&row, 0);
            let (count, queue) = if let Some(entry) = pending.get_mut(key) {
                entry
            } else if self.summary.samples.len() < DIFF_SAMPLE_CAP {
                pending.entry(key.into()).or_default()
            } else {
                if !self.summary.repeated_key {
                    if extra.contains(key) {
                        self.summary.repeated_key = true;
                    } else if extra.len() < 8192 && extra_bytes + key.len() <= 1024 * 1024 {
                        extra.insert(key.into());
                        extra_bytes += key.len();
                    } else {
                        self.summary.key_capped = true;
                    }
                }
                self.summary.added += 1;
                self.summary.samples_capped = true;
                continue;
            };
            *count += 1;
            let (before, ordinal) = (queue.pop_front(), *count);
            self.compare(before.as_ref(), Some(&row), ordinal)?;
        }
        let mut remaining: Vec<_> = pending
            .into_iter()
            .filter(|(_, (_, q))| !q.is_empty())
            .collect();
        remaining.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (_, (mut ordinal, rows)) in remaining {
            job.check()?;
            for row in rows {
                ordinal += 1;
                self.compare(Some(&row), None, ordinal)?;
            }
        }
        Ok(())
    }

    fn disk_keyed(&mut self, a: &mut Input, b: &mut Input, job: &Job) -> Result<()> {
        let norm = &self.rules.normalization;
        if !norm.ignore_spaces && !norm.ignore_accents && !norm.formats {
            let changes = match permutation::compare(a, b, job, self.sensitive)? {
                Some(pairs) => Some(pairs),
                None => aligned::verify(a, b, job, true, self.sensitive)?,
            };
            if let Some(changed) = changes {
                self.summary.unchanged = a.total - changed.len() as u64;
                let (mut left, mut right) = (ByteRecord::new(), ByteRecord::new());
                for (i, j) in changed {
                    job.check()?;
                    a.read(i, self.sensitive, &mut left)?;
                    b.read(j, self.sensitive, &mut right)?;
                    self.compare(Some(&left), Some(&right), 1)?;
                }
                return Ok(());
            }
        }
        let mut left = runs::sorted(a, self.sensitive, job, 0)?;
        let mut right = runs::sorted(b, self.sensitive, job, a.total)?;
        let mut previous = Vec::new();
        let mut ordinal = 0;
        let mut processed = 0u64;
        let mut next_check = 0;
        while left.peek().is_some() || right.peek().is_some() {
            if processed >= next_check {
                job.progress(a.total + b.total + processed)?;
                next_check = processed + 2048;
            }
            let (use_a, use_b) = match (left.peek(), right.peek()) {
                (Some(l), Some(r)) => (l.get(0) <= r.get(0), r.get(0) <= l.get(0)),
                (a, b) => (a.is_some(), b.is_some()),
            };
            let lhs = left.peek().filter(|_| use_a);
            let rhs = right.peek().filter(|_| use_b);
            let key = lhs.or(rhs).unwrap().get(0).unwrap();
            if previous != key {
                previous.clear();
                previous.extend_from_slice(key);
                ordinal = 0;
            }
            ordinal += 1;
            self.compare(lhs, rhs, ordinal)?;
            if use_a {
                left.advance()?;
            }
            if use_b {
                right.advance()?;
            }
            processed += u64::from(use_a) + u64::from(use_b);
        }
        Ok(())
    }
}

mod detection;

impl Document {
    fn compare_files(
        &self,
        other: &Document,
        req: DiffRequest,
        rules: DiffRules,
        disk: bool,
    ) -> Result<Comparison> {
        let token = self.start();
        let job = Job {
            a: self,
            b: other,
            token,
            other_token: other.generation.load(Relaxed),
        };
        let mut a = Input::open(self)?;
        let mut b = Input::open(other)?;
        let mut cmp = Comparison::prepare(&mut a, &mut b, &req, rules, disk)?;
        match (cmp.keys.is_empty(), disk) {
            (true, _) => cmp.positional(&mut a, &mut b, &job)?,
            (false, true) => cmp.disk_keyed(&mut a, &mut b, &job)?,
            (false, false) => cmp.fast_keyed(&mut a, &mut b, &job)?,
        }
        cmp.summary.suggested_key = cmp.aligned_key(&mut a, &mut b, &job)?;
        self.check_source()?;
        other.check_source()?;
        let steps = if disk && !cmp.keys.is_empty() { 2 } else { 1 };
        job.progress((a.total + b.total) * steps)?;
        Ok(cmp)
    }

    pub fn diff(&self, other: &Document, req: DiffRequest) -> Result<DiffResult> {
        self.diff_with(other, req, DiffRules::default())
    }
    pub fn diff_with(
        &self,
        other: &Document,
        req: DiffRequest,
        rules: DiffRules,
    ) -> Result<DiffResult> {
        Ok(self.compare_files(other, req, rules, false)?.summary)
    }
    pub fn diff_offline(&self, other: &Document, req: DiffRequest) -> Result<DiffArchive> {
        self.diff_offline_with(other, req, DiffRules::default())
    }
    pub fn diff_offline_with(
        &self,
        other: &Document,
        req: DiffRequest,
        rules: DiffRules,
    ) -> Result<DiffArchive> {
        let cmp = self.compare_files(other, req, rules, true)?;
        cmp.archive
            .unwrap()
            .finish(cmp.summary, other.path().map(Path::to_path_buf))
    }
}
