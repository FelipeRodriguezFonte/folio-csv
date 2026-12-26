// Block 2 analytics and cleanup: parallel group-by summaries, duplicate detection/cleanup,
// and single-pass atomic column transformations.
use super::replace::REPLACE_CELL_CAP;
use super::*;
use std::collections::{BTreeSet, HashSet};

const MAX_THREADS: usize = 12;
pub(super) const GROUP_CAP: usize = 50_000;
pub(super) const DUP_KEY_CAP: usize = 500_000;
pub(super) const REMOVE_CAP: usize = 200_000;
pub(super) const DIFF_KEY_CAP: usize = 200_000;
pub(super) const DIFF_SAMPLE_CAP: usize = 500;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DiffRequest {
    pub key_column: Option<String>,
    pub case_sensitive: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffCell {
    pub column: String,
    pub before: String,
    pub after: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffRow {
    pub kind: String,
    pub key: String,
    pub changes: Vec<DiffCell>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffResult {
    pub common_columns: Vec<String>,
    pub only_in_a: Vec<String>,
    pub only_in_b: Vec<String>,
    pub rows_a: u64,
    pub rows_b: u64,
    pub added: u64,
    pub removed: u64,
    pub modified: u64,
    pub unchanged: u64,
    pub samples: Vec<DiffRow>,
    pub samples_capped: bool,
    pub key_capped: bool,
}

fn cell_eq(a: &str, b: &str, case_sensitive: bool) -> bool {
    if case_sensitive {
        a == b
    } else {
        a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
    }
}

fn norm_key(s: &str, case_sensitive: bool) -> String {
    if case_sensitive {
        s.to_owned()
    } else {
        s.to_lowercase()
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GroupRequest {
    pub column: usize,
    pub value_column: Option<usize>,
    pub filtered_only: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupRow {
    pub value: String,
    pub count: u64,
    pub numeric_count: u64,
    pub sum: Option<f64>,
    pub avg: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupResult {
    pub column: usize,
    pub value_column: Option<usize>,
    pub total: u64,
    pub filtered: bool,
    pub groups: Vec<GroupRow>,
    pub capped: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DuplicateRequest {
    pub columns: Vec<usize>,
    pub case_sensitive: bool,
    pub filtered_only: bool,
    pub mode: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateResult {
    pub total_rows: u64,
    pub duplicate_rows: u64,
    pub redundant_rows: u64,
    pub duplicate_groups: u64,
    pub capped: bool,
    pub status: Option<Status>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TransformRequest {
    pub column: usize,
    pub op: String,
    pub filtered_only: bool,
    pub dry_run: bool,
}

#[derive(Default)]
struct GroupAcc {
    count: u64,
    numeric_count: u64,
    sum: f64,
    min: Option<f64>,
    max: Option<f64>,
}

impl GroupAcc {
    fn observe(&mut self, value: Option<f64>) {
        self.count += 1;
        if let Some(n) = value {
            self.numeric_count += 1;
            self.sum += n;
            self.min = Some(self.min.map_or(n, |m| m.min(n)));
            self.max = Some(self.max.map_or(n, |m| m.max(n)));
        }
    }

    fn merge(&mut self, other: GroupAcc) {
        self.count += other.count;
        self.numeric_count += other.numeric_count;
        self.sum += other.sum;
        if let Some(n) = other.min {
            self.min = Some(self.min.map_or(n, |m| m.min(n)));
        }
        if let Some(n) = other.max {
            self.max = Some(self.max.map_or(n, |m| m.max(n)));
        }
    }
}

#[derive(Default)]
struct GroupMap {
    entries: HashMap<String, GroupAcc>,
    capped: bool,
}

impl GroupMap {
    fn observe(&mut self, key: &str, value: Option<f64>) {
        if let Some(acc) = self.entries.get_mut(key) {
            acc.observe(value);
        } else if self.entries.len() < GROUP_CAP {
            let mut acc = GroupAcc::default();
            acc.observe(value);
            self.entries.insert(key.to_owned(), acc);
        } else {
            self.capped = true;
        }
    }

    fn merge(&mut self, other: GroupMap) {
        if other.capped {
            self.capped = true;
        }
        for (key, acc) in other.entries {
            if let Some(existing) = self.entries.get_mut(&key) {
                existing.merge(acc);
            } else if self.entries.len() < GROUP_CAP {
                self.entries.insert(key, acc);
            } else {
                self.capped = true;
            }
        }
    }
}

/// Single-pass column transformation. Never chains multiple passes that could double-decode.
pub(super) fn apply_transform(value: &str, op: &str) -> Result<String> {
    Ok(match op {
        "trim" => value.trim().to_owned(),
        "collapse_spaces" => value.split_whitespace().collect::<Vec<_>>().join(" "),
        "upper" => value.to_uppercase(),
        "lower" => value.to_lowercase(),
        "title" => {
            let mut out = String::with_capacity(value.len());
            let mut start_word = true;
            for c in value.chars() {
                if !c.is_alphanumeric() {
                    out.push(c);
                    start_word = true;
                } else if start_word {
                    for uc in c.to_uppercase() {
                        out.push(uc);
                    }
                    start_word = false;
                } else {
                    for lc in c.to_lowercase() {
                        out.push(lc);
                    }
                }
            }
            out
        }
        "comma_to_dot" => {
            let t = value.trim();
            if t.contains(',') && !t.contains('.') && filter::decimal(t).is_some() {
                t.replace(',', ".")
            } else {
                value.to_owned()
            }
        }
        "dot_to_comma" => {
            let t = value.trim();
            if t.contains('.') && !t.contains(',') && filter::decimal(t).is_some() {
                t.replace('.', ",")
            } else {
                value.to_owned()
            }
        }
        _ => return Err("Transformación no válida.".into()),
    })
}

impl Document {
    pub fn group_by(&self, req: GroupRequest) -> Result<GroupResult> {
        let token = self.start();
        let (total, width, layout, edits, ids) = {
            let h = self.history.lock().unwrap();
            let (total, width) = self.ready(&h)?;
            let v = self.view.read().unwrap();
            (total, width, h.layout.clone(), h.edits.clone(), v.ids.clone())
        };
        if req.column >= width || req.value_column.is_some_and(|c| c >= width) {
            return Err("Columna no válida.".into());
        }
        self.check_source()?;
        let scoped_ids = if req.filtered_only { ids } else { None };
        let filtered = scoped_ids.is_some();
        let len = scoped_ids.as_ref().map_or(total, |v| v.len() as u64);
        if len == 0 {
            self.work.store(total, Relaxed);
            return Ok(GroupResult {
                column: req.column,
                value_column: req.value_column,
                total: 0,
                filtered,
                groups: Vec::new(),
                capped: false,
            });
        }

        let chunk: u64 = if scoped_ids.is_some() { 4096 } else { 65536 };
        let workers = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(MAX_THREADS)
            .min(len.div_ceil(chunk).max(1) as usize);
        let cursor = AtomicU64::default();
        let completed = AtomicU64::default();

        let run_worker = || -> Result<GroupMap> {
            let mut map = GroupMap::default();
            let mut r = Reader::new(
                source(&self.path, &self.sample, &self.backing)?,
                &self.delimiter,
                128 * 1024,
            );
            let mut row = ByteRecord::new();
            let mut next = None;
            let mut pending = 0u64;
            loop {
                let start = cursor.fetch_add(chunk, Relaxed);
                if start >= len {
                    break;
                }
                self.active(token)?;
                let end = (start + chunk).min(len);
                if scoped_ids.is_none() && !layout.live() {
                    let offset = self.index.read().unwrap().offsets[(start / STEP) as usize];
                    seek_record(&mut r, offset)?;
                    next = Some(start);
                }
                for k in start..end {
                    if pending == 4096 {
                        self.active(token)?;
                        let done = completed.fetch_add(pending, Relaxed) + pending;
                        let scaled =
                            (u128::from(done) * u128::from(total) / u128::from(len)) as u64;
                        self.work.fetch_max(scaled, Relaxed);
                        pending = 0;
                    }
                    pending += 1;
                    let id = scoped_ids.as_ref().map_or(k, |v| v[k as usize]);
                    self.read_logical(&mut r, &mut next, id, &mut row, &layout, &edits)?;
                    let key = text(&row, req.column);
                    let val = req.value_column.and_then(|vc| number(text(&row, vc)));
                    map.observe(key, val);
                }
            }
            if pending > 0 {
                self.active(token)?;
                let done = completed.fetch_add(pending, Relaxed) + pending;
                let scaled = (u128::from(done) * u128::from(total) / u128::from(len)) as u64;
                self.work.fetch_max(scaled, Relaxed);
            }
            Ok(map)
        };

        let outputs = if workers == 1 {
            vec![run_worker()?]
        } else {
            std::thread::scope(|scope| {
                let handles = (0..workers)
                    .map(|_| {
                        std::thread::Builder::new()
                            .spawn_scoped(scope, run_worker)
                            .map_err(err)
                    })
                    .collect::<Result<Vec<_>>>()?;
                handles
                    .into_iter()
                    .map(|h| {
                        h.join()
                            .map_err(|_| "Error en el hilo de agrupación.".to_owned())?
                    })
                    .collect::<Result<Vec<_>>>()
            })?
        };
        self.active(token)?;
        self.check_source()?;

        let mut merged = GroupMap::default();
        for out in outputs {
            merged.merge(out);
        }
        let mut groups: Vec<GroupRow> = merged
            .entries
            .into_iter()
            .map(|(value, acc)| GroupRow {
                value,
                count: acc.count,
                numeric_count: acc.numeric_count,
                sum: (acc.numeric_count > 0).then_some(acc.sum),
                avg: (acc.numeric_count > 0).then_some(acc.sum / acc.numeric_count as f64),
                min: acc.min,
                max: acc.max,
            })
            .collect();
        groups.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
        self.work.store(total, Relaxed);
        Ok(GroupResult {
            column: req.column,
            value_column: req.value_column,
            total: len,
            filtered,
            groups,
            capped: merged.capped,
        })
    }

    pub fn duplicates(&self, req: DuplicateRequest) -> Result<DuplicateResult> {
        if req.columns.is_empty() {
            return Err("Selecciona al menos una columna clave.".into());
        }
        if !matches!(req.mode.as_str(), "preview" | "filter" | "remove") {
            return Err("Modo de duplicados no válido.".into());
        }
        let token = self.start();
        let (total, width, layout, edits, ids, start_rev) = {
            let h = self.history.lock().unwrap();
            let (total, width) = self.ready(&h)?;
            let v = self.view.read().unwrap();
            (
                total,
                width,
                h.layout.clone(),
                h.edits.clone(),
                v.ids.clone(),
                v.revision,
            )
        };
        if req.columns.iter().any(|&c| c >= width) {
            return Err("Columna no válida.".into());
        }
        self.check_source()?;
        let scoped_ids = if req.filtered_only { ids } else { None };
        let len = scoped_ids.as_ref().map_or(total, |v| v.len() as u64);

        let mut reader = self.new_reader()?;
        let mut row = ByteRecord::new();
        let mut next = None;

        // Deduplication invariant: preserve the first occurrence encountered in logical order
        // (file order, or active view order when filtered_only is set) before any cap checks.
        let mut seen: HashMap<Vec<String>, (u64, u64)> = HashMap::new();
        let mut capped = false;
        let mut duplicate_groups = 0u64;
        let mut redundant_rows = 0u64;
        let mut dup_row_ids: Vec<u64> = Vec::new();
        let mut first_ids_to_include: HashSet<u64> = HashSet::new();
        let mut redundant: Vec<(u64, u64)> = Vec::new();

        for k in 0..len {
            if k.is_multiple_of(4096) {
                self.active(token)?;
                self.work.store(
                    (u128::from(k) * u128::from(total) / u128::from(len.max(1))) as u64,
                    Relaxed,
                );
            }
            let id = scoped_ids.as_ref().map_or(k, |v| v[k as usize]);
            self.read_logical(&mut reader, &mut next, id, &mut row, &layout, &edits)?;
            let key: Vec<String> = req
                .columns
                .iter()
                .map(|&c| {
                    let s = text(&row, c);
                    if req.case_sensitive {
                        s.to_owned()
                    } else {
                        s.to_lowercase()
                    }
                })
                .collect();
            if let Some((first_id, count)) = seen.get_mut(&key) {
                *count += 1;
                redundant_rows += 1;
                if *count == 2 {
                    duplicate_groups += 1;
                    if req.mode == "filter" {
                        first_ids_to_include.insert(*first_id);
                    }
                }
                if req.mode == "filter" {
                    dup_row_ids.push(id);
                } else if req.mode == "remove" {
                    if redundant.len() < REMOVE_CAP {
                        redundant.push((id, layout.source(id)));
                    } else {
                        capped = true;
                    }
                }
            } else if seen.len() < DUP_KEY_CAP {
                seen.insert(key, (id, 1));
            } else {
                capped = true;
            }
        }
        self.active(token)?;
        self.work.store(total, Relaxed);

        let duplicate_rows = duplicate_groups + redundant_rows;
        match req.mode.as_str() {
            "preview" => Ok(DuplicateResult {
                total_rows: len,
                duplicate_rows,
                redundant_rows,
                duplicate_groups,
                capped,
                status: None,
            }),
            "filter" => {
                if !first_ids_to_include.is_empty() {
                    let mut combined: Vec<u64> = first_ids_to_include
                        .into_iter()
                        .chain(dup_row_ids)
                        .collect();
                    combined.sort_unstable();
                    combined.dedup();
                    dup_row_ids = combined;
                }
                let mut v = self.view.write().unwrap();
                if v.revision != start_rev {
                    return Err(
                        "El archivo o la vista cambió durante la búsqueda de duplicados. Vuelve a intentarlo."
                            .into(),
                    );
                }
                v.ids = Some(Arc::new(dup_row_ids));
                v.execution = None;
                v.revision += 1;
                drop(v);
                Ok(DuplicateResult {
                    total_rows: len,
                    duplicate_rows,
                    redundant_rows,
                    duplicate_groups,
                    capped,
                    status: Some(self.status()),
                })
            }
            "remove" => {
                if capped {
                    return Err(format!(
                        "La detección de duplicados supera el límite en memoria ({} claves o {} filas a eliminar). Filtra primero la tabla para acotarlo.",
                        DUP_KEY_CAP, REMOVE_CAP
                    ));
                }
                if redundant.is_empty() {
                    return Ok(DuplicateResult {
                        total_rows: len,
                        duplicate_rows: 0,
                        redundant_rows: 0,
                        duplicate_groups: 0,
                        capped: false,
                        status: Some(self.status()),
                    });
                }
                let mut h = self.history.lock().unwrap();
                if self.view.read().unwrap().revision != start_rev {
                    return Err(
                        "El archivo o la vista cambió durante la eliminación de duplicados. Vuelve a intentarlo."
                            .into(),
                    );
                }
                let ix = self.index.read().unwrap();
                if !ix.ready || ix.error.is_some() {
                    return Err("Espera a que termine la lectura del archivo.".into());
                }
                self.ensure_live_layout(&mut h, &ix);
                drop(ix);
                redundant.sort_unstable_by_key(|&(id, _)| id);
                redundant.dedup_by_key(|x| x.0);
                let mutation = Mutation::RemoveRows(redundant);
                self.apply_change(&mut h, &mutation, true)?;
                h.undo.push(mutation);
                h.redo.clear();
                drop(h);
                Ok(DuplicateResult {
                    total_rows: len,
                    duplicate_rows,
                    redundant_rows,
                    duplicate_groups,
                    capped: false,
                    status: Some(self.status()),
                })
            }
            _ => unreachable!(),
        }
    }

    pub fn transform_column(&self, req: TransformRequest) -> Result<ReplaceResult> {
        // Validate operation upfront before scanning.
        let _ = apply_transform("", &req.op)?;
        let token = self.start();
        let (total, width, layout, edits, ids, start_rev) = {
            let h = self.history.lock().unwrap();
            let (total, width) = self.ready(&h)?;
            let v = self.view.read().unwrap();
            (
                total,
                width,
                h.layout.clone(),
                h.edits.clone(),
                v.ids.clone(),
                v.revision,
            )
        };
        if req.column >= width {
            return Err("Columna no válida.".into());
        }
        self.check_source()?;
        let scoped_ids = if req.filtered_only { ids } else { None };
        let len = scoped_ids.as_ref().map_or(total, |v| v.len() as u64);

        let mut reader = self.new_reader()?;
        let mut row = ByteRecord::new();
        let mut next = None;
        let mut cells = 0u64;
        let mut touched_rows = BTreeSet::new();
        let mut changes = Vec::new();
        let mut capped = false;
        let key = layout.key(req.column);

        for k in 0..len {
            if k.is_multiple_of(4096) {
                self.active(token)?;
                self.work.store(
                    (u128::from(k) * u128::from(total) / u128::from(len.max(1))) as u64,
                    Relaxed,
                );
            }
            let id = scoped_ids.as_ref().map_or(k, |v| v[k as usize]);
            self.read_logical(&mut reader, &mut next, id, &mut row, &layout, &edits)?;
            let current = text(&row, req.column);
            let next_val = apply_transform(current, &req.op)?;
            if next_val == current {
                continue;
            }
            cells += 1;
            touched_rows.insert(id);
            if cells > REPLACE_CELL_CAP as u64 {
                capped = true;
                break;
            }
            if !req.dry_run {
                let source = layout.source(id);
                let before = edits.get(&source).and_then(|m| m.get(&key)).cloned();
                let base = layout.base_value(&row, req.column, source);
                let after = if before.is_none() && next_val.as_bytes() == base {
                    None
                } else {
                    Some(next_val)
                };
                if before != after {
                    changes.push(Change {
                        id,
                        source,
                        column: key,
                        before,
                        after,
                    });
                }
            }
        }
        self.active(token)?;
        self.work.store(total, Relaxed);

        if req.dry_run {
            return Ok(ReplaceResult {
                matches: cells.min(REPLACE_CELL_CAP as u64),
                cells: cells.min(REPLACE_CELL_CAP as u64),
                rows: touched_rows.len() as u64,
                capped,
                status: None,
            });
        }
        if capped {
            return Err(format!(
                "La transformación supera el límite de {} celdas en memoria. Filtra primero la tabla para acotarla.",
                REPLACE_CELL_CAP
            ));
        }
        if changes.is_empty() {
            return Ok(ReplaceResult {
                matches: 0,
                cells: 0,
                rows: 0,
                capped: false,
                status: Some(self.status()),
            });
        }

        let mut h = self.history.lock().unwrap();
        if self.view.read().unwrap().revision != start_rev {
            return Err(
                "El archivo o la vista cambió durante la transformación. Vuelve a intentarlo."
                    .into(),
            );
        }
        // Check against raw unmaterialized base for previously edited cells so reverting
        // back to the original disk value clears the change marker cleanly.
        let mut raw_reader = self.new_reader()?;
        let mut raw_row = ByteRecord::new();
        let mut raw_next = None;
        for c in &mut changes {
            if c.before.is_some() {
                let col_pos = (0..width).find(|&i| h.layout.key(i) == c.column);
                if let Some(col_pos) = col_pos {
                    let is_virtual = h.layout.live() && c.source >= h.layout.original;
                    if is_virtual {
                        raw_row.clear();
                    } else {
                        self.record(&mut raw_reader, &mut raw_next, c.source, &mut raw_row)?;
                    }
                    let base = h.layout.base_value(&raw_row, col_pos, c.source);
                    if c.after.as_deref().map(str::as_bytes) == Some(base) {
                        c.after = None;
                    }
                }
            }
        }
        changes.retain(|c| c.before != c.after);
        if changes.is_empty() {
            drop(h);
            return Ok(ReplaceResult {
                matches: 0,
                cells: 0,
                rows: 0,
                capped: false,
                status: Some(self.status()),
            });
        }
        let final_cells = changes.len() as u64;
        let final_rows = changes
            .iter()
            .map(|c| c.id)
            .collect::<BTreeSet<_>>()
            .len() as u64;
        let mutation = Mutation::Cells(changes);
        self.apply_change(&mut h, &mutation, true)?;
        h.undo.push(mutation);
        h.redo.clear();
        drop(h);
        Ok(ReplaceResult {
            matches: final_cells,
            cells: final_cells,
            rows: final_rows,
            capped: false,
            status: Some(self.status()),
        })
    }

    pub fn diff(&self, other: &Document, req: DiffRequest) -> Result<DiffResult> {
        self.check_source()?;
        other.check_source()?;
        let (total_a, width_a, layout_a, edits_a, cols_a) = {
            let h = self.history.lock().unwrap();
            let (total, width) = self.ready(&h)?;
            let cols: Vec<String> = if h.layout.live() {
                h.layout.metadata()
            } else {
                self.base_columns(width)
            }
            .into_iter()
            .map(|c| c.name)
            .collect();
            (total, width, h.layout.clone(), h.edits.clone(), cols)
        };
        let (total_b, width_b, layout_b, edits_b, cols_b) = {
            let h = other.history.lock().unwrap();
            let (total, width) = other.ready(&h)?;
            let cols: Vec<String> = if h.layout.live() {
                h.layout.metadata()
            } else {
                other.base_columns(width)
            }
            .into_iter()
            .map(|c| c.name)
            .collect();
            (total, width, h.layout.clone(), h.edits.clone(), cols)
        };

        let mut common_pairs: Vec<(usize, usize, String)> = Vec::new();
        let mut only_in_a = Vec::new();
        let mut used_b = HashSet::new();
        for (ia, name) in cols_a.iter().enumerate() {
            if let Some(ib) = cols_b.iter().position(|nb| {
                !used_b.contains(&nb.as_str())
                    && (nb == name || (!req.case_sensitive && nb.to_lowercase() == name.to_lowercase()))
            }) {
                used_b.insert(cols_b[ib].as_str());
                common_pairs.push((ia, ib, name.clone()));
            } else {
                only_in_a.push(name.clone());
            }
        }
        let only_in_b: Vec<String> = cols_b
            .iter()
            .filter(|nb| !used_b.contains(nb.as_str()))
            .cloned()
            .collect();
        let common_columns: Vec<String> = common_pairs.iter().map(|(_, _, n)| n.clone()).collect();

        if common_pairs.is_empty() {
            return Err("Los dos archivos no comparten columnas con el mismo nombre.".into());
        }

        let mut reader_a = self.new_reader()?;
        let mut row_a = ByteRecord::new();
        let mut next_a = None;
        let mut reader_b = other.new_reader()?;
        let mut row_b = ByteRecord::new();
        let mut next_b = None;

        let mut added = 0u64;
        let mut removed = 0u64;
        let mut modified = 0u64;
        let mut unchanged = 0u64;
        let mut samples = Vec::new();
        let mut samples_capped = false;
        let mut key_capped = false;

        let mut push_sample = |kind: &str, key: String, changes: Vec<DiffCell>| {
            if samples.len() < DIFF_SAMPLE_CAP {
                samples.push(DiffRow {
                    kind: kind.to_owned(),
                    key,
                    changes,
                });
            } else {
                samples_capped = true;
            }
        };

        if let Some(key_name) = req.key_column.as_deref().filter(|s| !s.is_empty()) {
            let key_idx_a = cols_a
                .iter()
                .position(|n| cell_eq(n, key_name, req.case_sensitive));
            let key_idx_b = cols_b
                .iter()
                .position(|n| cell_eq(n, key_name, req.case_sensitive));
            let (Some(ka), Some(kb)) = (key_idx_a, key_idx_b) else {
                return Err("La columna clave no existe en ambos archivos.".into());
            };
            if ka >= width_a || kb >= width_b {
                return Err("La columna clave no es válida.".into());
            }

            // Pair duplicate keys deterministically by occurrence index (key, occ)
            // so duplicate rows are never silently overwritten or lost.
            let mut occ_a: HashMap<String, u32> = HashMap::new();
            let mut map_a: HashMap<(String, u32), (String, Vec<String>)> = HashMap::new();
            for id in 0..total_a {
                self.read_logical(&mut reader_a, &mut next_a, id, &mut row_a, &layout_a, &edits_a)?;
                let raw_key = text(&row_a, ka);
                let nk = norm_key(raw_key, req.case_sensitive);
                let occ = occ_a.entry(nk.clone()).or_insert(0);
                let idx = *occ;
                *occ += 1;
                if map_a.len() < DIFF_KEY_CAP {
                    let vals = common_pairs
                        .iter()
                        .map(|&(ia, _, _)| text(&row_a, ia).to_owned())
                        .collect();
                    map_a.insert((nk, idx), (raw_key.to_owned(), vals));
                } else {
                    key_capped = true;
                }
            }

            let mut occ_b: HashMap<String, u32> = HashMap::new();
            for id in 0..total_b {
                other.read_logical(
                    &mut reader_b,
                    &mut next_b,
                    id,
                    &mut row_b,
                    &layout_b,
                    &edits_b,
                )?;
                let raw_key = text(&row_b, kb);
                let nk = norm_key(raw_key, req.case_sensitive);
                let occ = occ_b.entry(nk.clone()).or_insert(0);
                let idx = *occ;
                *occ += 1;
                let vals_b: Vec<&str> = common_pairs
                    .iter()
                    .map(|&(_, ib, _)| text(&row_b, ib))
                    .collect();
                if let Some((_, vals_a)) = map_a.remove(&(nk, idx)) {
                    let mut changes = Vec::new();
                    for (ci, (_, _, name)) in common_pairs.iter().enumerate() {
                        if !cell_eq(&vals_a[ci], vals_b[ci], req.case_sensitive) {
                            changes.push(DiffCell {
                                column: name.clone(),
                                before: vals_a[ci].clone(),
                                after: vals_b[ci].to_owned(),
                            });
                        }
                    }
                    if changes.is_empty() {
                        unchanged += 1;
                    } else {
                        modified += 1;
                        let label = if idx == 0 {
                            raw_key.to_owned()
                        } else {
                            format!("{raw_key} (#{})", idx + 1)
                        };
                        push_sample("modified", label, changes);
                    }
                } else {
                    added += 1;
                    let changes = common_pairs
                        .iter()
                        .enumerate()
                        .filter(|&(ci, _)| !vals_b[ci].is_empty())
                        .map(|(ci, (_, _, name))| DiffCell {
                            column: name.clone(),
                            before: String::new(),
                            after: vals_b[ci].to_owned(),
                        })
                        .collect();
                    let label = if idx == 0 {
                        raw_key.to_owned()
                    } else {
                        format!("{raw_key} (#{})", idx + 1)
                    };
                    push_sample("added", label, changes);
                }
            }

            let mut leftover: Vec<_> = map_a.into_iter().collect();
            leftover.sort_by(|a, b| a.0.cmp(&b.0));
            removed += leftover.len() as u64;
            for ((_, idx), (raw_key, vals_a)) in leftover {
                let changes = common_pairs
                    .iter()
                    .enumerate()
                    .filter(|&(ci, _)| !vals_a[ci].is_empty())
                    .map(|(ci, (_, _, name))| DiffCell {
                        column: name.clone(),
                        before: vals_a[ci].clone(),
                        after: String::new(),
                    })
                    .collect();
                let label = if idx == 0 {
                    raw_key
                } else {
                    format!("{raw_key} (#{})", idx + 1)
                };
                push_sample("removed", label, changes);
            }
        } else {
            let max_rows = total_a.max(total_b);
            for id in 0..max_rows {
                let has_a = id < total_a;
                let has_b = id < total_b;
                if has_a {
                    self.read_logical(
                        &mut reader_a,
                        &mut next_a,
                        id,
                        &mut row_a,
                        &layout_a,
                        &edits_a,
                    )?;
                }
                if has_b {
                    other.read_logical(
                        &mut reader_b,
                        &mut next_b,
                        id,
                        &mut row_b,
                        &layout_b,
                        &edits_b,
                    )?;
                }
                let key = format!("Fila {}", id + 1);
                match (has_a, has_b) {
                    (false, true) => {
                        added += 1;
                        let changes = common_pairs
                            .iter()
                            .filter_map(|&(_, ib, ref name)| {
                                let after = text(&row_b, ib);
                                (!after.is_empty()).then(|| DiffCell {
                                    column: name.clone(),
                                    before: String::new(),
                                    after: after.to_owned(),
                                })
                            })
                            .collect();
                        push_sample("added", key, changes);
                    }
                    (true, false) => {
                        removed += 1;
                        let changes = common_pairs
                            .iter()
                            .filter_map(|&(ia, _, ref name)| {
                                let before = text(&row_a, ia);
                                (!before.is_empty()).then(|| DiffCell {
                                    column: name.clone(),
                                    before: before.to_owned(),
                                    after: String::new(),
                                })
                            })
                            .collect();
                        push_sample("removed", key, changes);
                    }
                    (true, true) => {
                        let mut changes = Vec::new();
                        for &(ia, ib, ref name) in &common_pairs {
                            let va = text(&row_a, ia);
                            let vb = text(&row_b, ib);
                            if !cell_eq(va, vb, req.case_sensitive) {
                                changes.push(DiffCell {
                                    column: name.clone(),
                                    before: va.to_owned(),
                                    after: vb.to_owned(),
                                });
                            }
                        }
                        if changes.is_empty() {
                            unchanged += 1;
                        } else {
                            modified += 1;
                            push_sample("modified", key, changes);
                        }
                    }
                    (false, false) => unreachable!(),
                }
            }
        }

        Ok(DiffResult {
            common_columns,
            only_in_a,
            only_in_b,
            rows_a: total_a,
            rows_b: total_b,
            added,
            removed,
            modified,
            unchanged,
            samples,
            samples_capped,
            key_capped,
        })
    }
}
