//! JOIN, vertical concatenation, and file splitting with bounded memory.
//! All disk outputs are staged atomically on the destination volume.
use super::*;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::fs::OpenOptions;
use tempfile::{NamedTempFile, TempDir, TempPath};

const RUN_BYTES: usize = 24 * 1024 * 1024;
const FAN_IN: usize = 12;
const HASH_RIGHT_LIMIT: u64 = 100_000;
const MAX_RIGHT_GROUP: usize = 50_000;
const PREVIEW_ROWS: usize = 25;
const PREVIEW_COUNT_CAP: u64 = 500_000;
const CONCAT_DEDUP_CAP: usize = 500_000;
const MAX_SPLIT_FILES: u64 = 1_000;
const MAX_COLUMN_SPLIT_FILES: usize = 500;
const MAX_OPEN_SPLIT_WRITERS: usize = 64;
const MAX_SPLIT_LIST: usize = 50;

fn check_csv_format(format: &str) -> Result<u8> {
    match format {
        "" | "csv" => Ok(b','),
        "tsv" => Ok(b'\t'),
        _ => Err("Formato no válido. Elige CSV o TSV.".into()),
    }
}

fn extension(format: &str) -> &'static str {
    if format == "tsv" {
        "tsv"
    } else {
        "csv"
    }
}

fn norm_component<'a>(raw: &'a str, case_sensitive: bool, trim_keys: bool) -> std::borrow::Cow<'a, str> {
    let trimmed = if trim_keys { raw.trim() } else { raw };
    if case_sensitive {
        std::borrow::Cow::Borrowed(trimmed)
    } else if trimmed.is_ascii() {
        if trimmed.bytes().any(|b| b.is_ascii_uppercase()) {
            std::borrow::Cow::Owned(trimmed.to_ascii_lowercase())
        } else {
            std::borrow::Cow::Borrowed(trimmed)
        }
    } else {
        std::borrow::Cow::Owned(trimmed.to_lowercase())
    }
}

fn frame_key(
    row: &ByteRecord,
    keys: &[usize],
    case_sensitive: bool,
    trim_keys: bool,
    side: char,
    index: u64,
) -> String {
    let mut out = String::new();
    for &col in keys {
        let value = norm_component(text(row, col), case_sensitive, trim_keys);
        if value.is_empty() {
            return format!("!{side}{index}");
        }
        // Length framing prevents collisions between ("a:b", "c") and ("a", "b:c").
        write!(out, "{}:{value}", value.len()).unwrap();
    }
    out
}

struct Snapshot {
    doc: Arc<Document>,
    total: u64,
    ids: Option<Arc<Vec<u64>>>,
    names: Vec<String>,

    layout: Arc<Layout>,
    edits: Arc<Edits>,
    reader: Reader,
    next: Option<u64>,
    row: ByteRecord,
}

impl Snapshot {
    fn open(doc: &Arc<Document>, filtered: bool) -> Result<Self> {
        doc.check_source()?;
        let (total, names, layout, edits, ids) = {
            let h = doc.history.lock().unwrap();
            let (full_total, width) = doc.ready(&h)?;
            let columns = if h.layout.live() {
                h.layout.metadata()
            } else {
                doc.base_columns(width)
            };
            let ids = if filtered {
                doc.view.read().unwrap().visible_ids().cloned()
            } else {
                None
            };
            let total = ids.as_ref().map_or(full_total, |v| v.len() as u64);
            (
                total,
                columns.into_iter().map(|c| c.name).collect(),
                h.layout.clone(),
                h.edits.clone(),
                ids,
            )
        };
        Ok(Self {
            doc: doc.clone(),
            total,
            ids,
            names,

            layout,
            edits,
            reader: doc.new_reader()?,
            next: None,
            row: ByteRecord::new(),
        })
    }

    fn read(&mut self, pos: u64) -> Result<&ByteRecord> {
        let id = self.ids.as_ref().map_or(pos, |v| v[pos as usize]);
        self.doc.read_logical(
            &mut self.reader,
            &mut self.next,
            id,
            &mut self.row,
            &self.layout,
            &self.edits,
        )?;
        Ok(&self.row)
    }
}

struct PairJob<'a> {
    a: &'a Document,
    b: &'a Document,
    token_a: u64,
    token_b: u64,
}

impl PairJob<'_> {
    fn check(&self) -> Result<()> {
        self.a.active(self.token_a)?;
        self.b.active(self.token_b)
    }
    fn progress(&self, processed: u64) -> Result<()> {
        self.check()?;
        self.a.work.store(processed, Relaxed);
        Ok(())
    }
}

// ---------- External stable sort run helpers ----------

struct SortHead {
    row: ByteRecord,
    run: usize,
}

impl Ord for SortHead {
    fn cmp(&self, other: &Self) -> Ordering {
        // BinaryHeap is a max heap; smallest key and earliest run come out first.
        other
            .row
            .get(0)
            .cmp(&self.row.get(0))
            .then_with(|| other.run.cmp(&self.run))
    }
}
impl PartialOrd for SortHead {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for SortHead {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for SortHead {}

struct RunMerge {
    heap: BinaryHeap<SortHead>,
    readers: Vec<csv::Reader<File>>,
    _paths: Vec<TempPath>,
}

impl RunMerge {
    fn open(paths: Vec<TempPath>) -> Result<Self> {
        let mut readers = Vec::new();
        let mut heap = BinaryHeap::new();
        for (run, path) in paths.iter().enumerate() {
            let mut reader = ReaderBuilder::new()
                .has_headers(false)
                .buffer_capacity(128 * 1024)
                .from_path(path)
                .map_err(err)?;
            let mut row = ByteRecord::new();
            if reader.read_byte_record(&mut row).map_err(err)? {
                heap.push(SortHead { row, run });
            }
            readers.push(reader);
        }
        Ok(Self {
            heap,
            readers,
            _paths: paths,
        })
    }

    fn peek(&self) -> Option<&ByteRecord> {
        self.heap.peek().map(|h| &h.row)
    }

    fn advance(&mut self) -> Result<()> {
        let mut head = self.heap.pop().unwrap();
        if self.readers[head.run]
            .read_byte_record(&mut head.row)
            .map_err(err)?
        {
            self.heap.push(head);
        }
        Ok(())
    }
}

fn write_run(write: impl FnOnce(&mut csv::Writer<&mut File>) -> Result<()>) -> Result<TempPath> {
    let mut tmp = NamedTempFile::new().map_err(err)?;
    {
        let mut writer = csv::WriterBuilder::new()
            .buffer_capacity(128 * 1024)
            .from_writer(tmp.as_file_mut());
        write(&mut writer)?;
        writer.flush().map_err(err)?;
    }
    Ok(tmp.into_temp_path())
}

fn spill_records(rows: &mut Vec<ByteRecord>, job: &PairJob) -> Result<TempPath> {
    rows.sort_by(|l, r| l.get(0).cmp(&r.get(0)));
    write_run(|out| {
        for (i, row) in rows.drain(..).enumerate() {
            if i.is_multiple_of(2048) {
                job.check()?;
            }
            out.write_byte_record(&row).map_err(err)?;
        }
        Ok(())
    })
}

fn sorted_projected(
    snap: &mut Snapshot,
    keys: &[usize],
    cols: &[usize],
    case_sensitive: bool,
    trim_keys: bool,
    job: &PairJob,
    base: u64,
) -> Result<RunMerge> {
    let mut batch = Vec::new();
    let mut bytes = 0usize;
    let mut paths = Vec::new();
    for i in 0..snap.total {
        if i.is_multiple_of(2048) {
            job.progress(base + i)?;
        }
        let src = snap.read(i)?;
        let k = frame_key(
            src,
            keys,
            case_sensitive,
            trim_keys,
            if base == 0 { 'L' } else { 'R' },
            i,
        );
        let mut rec = ByteRecord::new();
        rec.push_field(k.as_bytes());
        for &c in cols {
            rec.push_field(src.get(c).unwrap_or_default());
        }
        bytes += 128 + 2 * (rec.as_slice().len() + rec.len() * size_of::<usize>());
        batch.push(rec);
        if bytes >= RUN_BYTES {
            paths.push(spill_records(&mut batch, job)?);
            bytes = 0;
        }
    }
    if !batch.is_empty() {
        paths.push(spill_records(&mut batch, job)?);
    }
    while paths.len() > FAN_IN {
        let mut next = Vec::new();
        let mut iter = paths.into_iter();
        while iter.len() != 0 {
            let mut group = RunMerge::open(iter.by_ref().take(FAN_IN).collect())?;
            next.push(write_run(|out| {
                let mut i = 0usize;
                while let Some(row) = group.peek() {
                    if i.is_multiple_of(2048) {
                        job.check()?;
                    }
                    out.write_byte_record(row).map_err(err)?;
                    group.advance()?;
                    i += 1;
                }
                Ok(())
            })?);
        }
        paths = next;
    }
    RunMerge::open(paths)
}

// ---------- A. JOIN ----------

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct JoinRequest {
    pub kind: String,
    pub left_keys: Vec<usize>,
    pub right_keys: Vec<usize>,
    pub case_sensitive: bool,
    pub trim_keys: bool,
    pub right_columns: Option<Vec<usize>>,
    pub suffix_b: String,
    pub format: String,
    pub bom: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinPreview {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub matched_rows: u64,
    pub unmatched_a: u64,
    pub unmatched_b: u64,
    pub output_rows: u64,
    pub many_to_many_keys: u64,
    pub counts_estimated: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinResult {
    pub columns: Vec<String>,
    pub matched_rows: u64,
    pub unmatched_a: u64,
    pub unmatched_b: u64,
    pub output_rows: u64,
    pub many_to_many_keys: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JoinKind {
    Inner,
    Left,
    Right,
    Full,
    AntiLeft,
}

impl JoinKind {
    fn parse(raw: &str) -> Result<Self> {
        match raw {
            "inner" => Ok(Self::Inner),
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            "full" => Ok(Self::Full),
            "anti_left" => Ok(Self::AntiLeft),
            _ => Err("Tipo de JOIN no válido.".into()),
        }
    }
}

struct JoinPlan {
    kind: JoinKind,
    right_cols: Vec<usize>,
    columns: Vec<String>,
    left_width: usize,
    delimiter: u8,
}

fn plan_join(a: &Snapshot, b: &Snapshot, req: &JoinRequest) -> Result<JoinPlan> {
    let kind = JoinKind::parse(&req.kind)?;
    let delimiter = check_csv_format(&req.format)?;
    if req.left_keys.is_empty() || req.left_keys.len() != req.right_keys.len() {
        return Err("Selecciona al menos un par de columnas clave (misma cantidad en A y B).".into());
    }
    let mut seen_a = HashSet::new();
    for &k in &req.left_keys {
        if k >= a.names.len() || !seen_a.insert(k) {
            return Err("Las claves del primer archivo deben existir y no repetirse.".into());
        }
    }
    let mut seen_b = HashSet::new();
    for &k in &req.right_keys {
        if k >= b.names.len() || !seen_b.insert(k) {
            return Err("Las claves del segundo archivo deben existir y no repetirse.".into());
        }
    }
    let right_cols = if kind == JoinKind::AntiLeft {
        Vec::new()
    } else if let Some(explicit) = &req.right_columns {
        let mut seen = HashSet::new();
        for &c in explicit {
            if c >= b.names.len() || !seen.insert(c) {
                return Err("Las columnas del segundo archivo deben existir y no repetirse.".into());
            }
        }
        explicit.clone()
    } else {
        (0..b.names.len()).filter(|c| !seen_b.contains(c)).collect()
    };
    let suffix = if req.suffix_b.is_empty() {
        "_B"
    } else {
        req.suffix_b.as_str()
    };
    let mut columns = a.names.clone();
    let mut reserved: HashSet<String> = columns.iter().cloned().collect();
    for &c in &right_cols {
        let base = &b.names[c];
        let mut name = if reserved.contains(base) {
            format!("{base}{suffix}")
        } else {
            base.clone()
        };
        if reserved.contains(&name) {
            let mut n = 2usize;
            loop {
                let candidate = format!("{name}_{n}");
                if !reserved.contains(&candidate) {
                    name = candidate;
                    break;
                }
                n += 1;
            }
        }
        reserved.insert(name.clone());
        columns.push(name);
    }
    Ok(JoinPlan {
        kind,
        right_cols,
        columns,
        left_width: a.names.len(),
        delimiter,
    })
}

fn run_join(
    a: &mut Snapshot,
    b: &mut Snapshot,
    req: &JoinRequest,
    plan: &JoinPlan,
    job: &PairJob,
    preview_only: bool,
    mut sink: impl FnMut(&[String]) -> Result<()>,
) -> Result<(u64, u64, u64, u64, u64, bool)> {
    let mut matched_rows = 0u64;
    let mut unmatched_a = 0u64;
    let mut unmatched_b = 0u64;
    let mut output_rows = 0u64;
    let mut many_to_many_keys = 0u64;
    let mut counts_estimated = false;

    let mut out_buf = Vec::with_capacity(plan.columns.len());
    let empty_a = vec![String::new(); plan.left_width];
    let empty_b = vec![String::new(); plan.right_cols.len()];

    let use_hash = b.total <= HASH_RIGHT_LIMIT
        && matches!(
            plan.kind,
            JoinKind::Inner | JoinKind::Left | JoinKind::AntiLeft
        );

    if use_hash {
        const HASH_BYTE_CAP: usize = 64 * 1024 * 1024;
        let mut right_map: HashMap<String, (u64, u64, Vec<Vec<String>>)> = HashMap::new();
        let mut map_bytes = 0usize;
        let mut spilled = false;
        for i in 0..b.total {
            if i.is_multiple_of(2048) {
                job.progress(i)?;
            }
            let row = b.read(i)?;
            let key = frame_key(
                row,
                &req.right_keys,
                req.case_sensitive,
                req.trim_keys,
                'R',
                i,
            );
            let row_bytes = if plan.kind == JoinKind::AntiLeft {
                0
            } else {
                plan.right_cols.iter().map(|&c| text(row, c).len() + 24).sum::<usize>()
            };
            map_bytes = map_bytes.saturating_add(key.len() + row_bytes + 48);
            if map_bytes > HASH_BYTE_CAP {
                spilled = true;
                break;
            }
            let entry = right_map.entry(key).or_default();
            entry.1 += 1;
            if plan.kind != JoinKind::AntiLeft && entry.1 <= MAX_RIGHT_GROUP as u64 {
                entry.2.push(
                    plan.right_cols
                        .iter()
                        .map(|&c| text(row, c).to_owned())
                        .collect(),
                );
            }
        }
        if !spilled {
            let mut inner_ops = 0u64;
            for i in 0..a.total {
                if i.is_multiple_of(2048) {
                    job.progress(b.total + i)?;
                }
                let row = a.read(i)?;
                let key = frame_key(
                    row,
                    &req.left_keys,
                    req.case_sensitive,
                    req.trim_keys,
                    'L',
                    i,
                );
                if let Some((left_hits, right_count, matches)) = right_map.get_mut(&key) {
                    *left_hits += 1;
                    if *left_hits == 2 && *right_count > 1 {
                        many_to_many_keys += 1;
                    }
                    matched_rows += 1;
                    if plan.kind == JoinKind::AntiLeft {
                        continue;
                    }
                    if *right_count > MAX_RIGHT_GROUP as u64 {
                        return Err(format!(
                            "Una clave del segundo archivo supera el límite de {MAX_RIGHT_GROUP} filas repetidas."
                        ));
                    }
                    for right_vals in matches.iter() {
                        inner_ops += 1;
                        if inner_ops.is_multiple_of(2048) {
                            job.check()?;
                        }
                        if preview_only && output_rows >= PREVIEW_COUNT_CAP {
                            counts_estimated = true;
                            break;
                        }
                        output_rows += 1;
                        if !preview_only || output_rows <= PREVIEW_ROWS as u64 {
                            out_buf.clear();
                            for c in 0..plan.left_width {
                                out_buf.push(text(row, c).to_owned());
                            }
                            out_buf.extend(right_vals.iter().cloned());
                            sink(&out_buf)?;
                        }
                    }
                    if preview_only && counts_estimated {
                        break;
                    }
                } else {
                    unmatched_a += 1;
                    if matches!(plan.kind, JoinKind::Left | JoinKind::AntiLeft) {
                        if preview_only && output_rows >= PREVIEW_COUNT_CAP {
                            counts_estimated = true;
                            break;
                        }
                        output_rows += 1;
                        if !preview_only || output_rows <= PREVIEW_ROWS as u64 {
                            out_buf.clear();
                            for c in 0..plan.left_width {
                                out_buf.push(text(row, c).to_owned());
                            }
                            out_buf.extend(empty_b.iter().cloned());
                            sink(&out_buf)?;
                        }
                    }
                }
            }
            if !counts_estimated {
                unmatched_b = right_map
                    .values()
                    .filter(|(hits, _, _)| *hits == 0)
                    .map(|(_, count, _)| *count)
                    .sum();
            }
        } else {
            drop(right_map);
            let left_cols: Vec<usize> = (0..plan.left_width).collect();
            let mut left = sorted_projected(a, &req.left_keys, &left_cols, req.case_sensitive, req.trim_keys, job, 0)?;
            let right_proj: Vec<usize> = plan.right_cols.iter().chain(req.right_keys.iter()).copied().collect();
            let mut right = sorted_projected(b, &req.right_keys, &right_proj, req.case_sensitive, req.trim_keys, job, a.total)?;
            let mut processed = 0u64;
            let mut next_check = 0u64;
            let mut right_group: Vec<Vec<String>> = Vec::new();
            let mut current_key = Vec::<u8>::new();
            let mut inner_ops = 0u64;
            while left.peek().is_some() || right.peek().is_some() {
                if processed >= next_check {
                    job.progress(a.total + b.total + processed)?;
                    next_check = processed + 2048;
                }
                let cmp = match (left.peek(), right.peek()) {
                    (Some(l), Some(r)) => l.get(0).cmp(&r.get(0)),
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => break,
                };
                match cmp {
                    Ordering::Less => {
                        let l = left.peek().unwrap();
                        unmatched_a += 1;
                        if matches!(plan.kind, JoinKind::Left | JoinKind::Full | JoinKind::AntiLeft) {
                            if preview_only && output_rows >= PREVIEW_COUNT_CAP {
                                counts_estimated = true;
                                break;
                            }
                            output_rows += 1;
                            if !preview_only || output_rows <= PREVIEW_ROWS as u64 {
                                out_buf.clear();
                                for c in 0..plan.left_width {
                                    out_buf.push(text(l, c + 1).to_owned());
                                }
                                out_buf.extend(empty_b.iter().cloned());
                                sink(&out_buf)?;
                            }
                        }
                        left.advance()?;
                        processed += 1;
                    }
                    Ordering::Greater => {
                        let r = right.peek().unwrap();
                        unmatched_b += 1;
                        if matches!(plan.kind, JoinKind::Right | JoinKind::Full) {
                            if preview_only && output_rows >= PREVIEW_COUNT_CAP {
                                counts_estimated = true;
                                break;
                            }
                            output_rows += 1;
                            if !preview_only || output_rows <= PREVIEW_ROWS as u64 {
                                out_buf.clear();
                                out_buf.extend(empty_a.iter().cloned());
                                for (k_idx, &lk) in req.left_keys.iter().enumerate() {
                                    if !plan.right_cols.contains(&req.right_keys[k_idx]) {
                                        out_buf[lk] = text(r, 1 + plan.right_cols.len() + k_idx).to_owned();
                                    }
                                }
                                for c in 0..plan.right_cols.len() {
                                    out_buf.push(text(r, c + 1).to_owned());
                                }
                                sink(&out_buf)?;
                            }
                        }
                        right.advance()?;
                        processed += 1;
                    }
                    Ordering::Equal => {
                        current_key.clear();
                        current_key.extend_from_slice(left.peek().unwrap().get(0).unwrap_or_default());
                        right_group.clear();
                        let mut right_count = 0usize;
                        while let Some(r) = right.peek() {
                            inner_ops += 1;
                            if inner_ops.is_multiple_of(2048) {
                                job.check()?;
                            }
                            if r.get(0).unwrap_or_default() != current_key.as_slice() {
                                break;
                            }
                            right_count += 1;
                            if plan.kind != JoinKind::AntiLeft {
                                if right_group.len() >= MAX_RIGHT_GROUP {
                                    return Err(format!(
                                        "Una clave del segundo archivo supera el límite de {MAX_RIGHT_GROUP} filas repetidas."
                                    ));
                                }
                                right_group.push((0..plan.right_cols.len()).map(|c| text(r, c + 1).to_owned()).collect());
                            }
                            right.advance()?;
                            processed += 1;
                        }
                        let mut left_in_key = 0u64;
                        while let Some(l) = left.peek() {
                            if l.get(0).unwrap_or_default() != current_key.as_slice() {
                                break;
                            }
                            left_in_key += 1;
                            matched_rows += 1;
                            if plan.kind != JoinKind::AntiLeft {
                                for right_vals in &right_group {
                                    inner_ops += 1;
                                    if inner_ops.is_multiple_of(2048) {
                                        job.check()?;
                                    }
                                    if preview_only && output_rows >= PREVIEW_COUNT_CAP {
                                        counts_estimated = true;
                                        break;
                                    }
                                    output_rows += 1;
                                    if !preview_only || output_rows <= PREVIEW_ROWS as u64 {
                                        out_buf.clear();
                                        for c in 0..plan.left_width {
                                            out_buf.push(text(l, c + 1).to_owned());
                                        }
                                        out_buf.extend(right_vals.iter().cloned());
                                        sink(&out_buf)?;
                                    }
                                }
                                if preview_only && counts_estimated {
                                    break;
                                }
                            }
                            left.advance()?;
                            processed += 1;
                        }
                        if left_in_key > 1 && right_count > 1 {
                            many_to_many_keys += 1;
                        }
                        if preview_only && counts_estimated {
                            break;
                        }
                    }
                }
            }
        }
    } else {
        let left_cols: Vec<usize> = (0..plan.left_width).collect();
        let mut left = sorted_projected(
            a,
            &req.left_keys,
            &left_cols,
            req.case_sensitive,
            req.trim_keys,
            job,
            0,
        )?;
        let right_proj: Vec<usize> = plan
            .right_cols
            .iter()
            .chain(req.right_keys.iter())
            .copied()
            .collect();
        let mut right = sorted_projected(
            b,
            &req.right_keys,
            &right_proj,
            req.case_sensitive,
            req.trim_keys,
            job,
            a.total,
        )?;
        let mut processed = 0u64;
        let mut next_check = 0u64;
        let mut right_group: Vec<Vec<String>> = Vec::new();
        let mut current_key = Vec::<u8>::new();
        while left.peek().is_some() || right.peek().is_some() {
            if processed >= next_check {
                job.progress(a.total + b.total + processed)?;
                next_check = processed + 2048;
            }
            let cmp = match (left.peek(), right.peek()) {
                (Some(l), Some(r)) => l.get(0).cmp(&r.get(0)),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => break,
            };
            match cmp {
                Ordering::Less => {
                    // Only in A.
                    let l = left.peek().unwrap();
                    unmatched_a += 1;
                    if matches!(plan.kind, JoinKind::Left | JoinKind::Full | JoinKind::AntiLeft) {
                        if preview_only && output_rows >= PREVIEW_COUNT_CAP {
                            counts_estimated = true;
                            break;
                        }
                        output_rows += 1;
                        if !preview_only || output_rows <= PREVIEW_ROWS as u64 {
                            out_buf.clear();
                            for c in 0..plan.left_width {
                                out_buf.push(text(l, c + 1).to_owned());
                            }
                            out_buf.extend(empty_b.iter().cloned());
                            sink(&out_buf)?;
                        }
                    }
                    left.advance()?;
                    processed += 1;
                }
                Ordering::Greater => {
                    // Only in B.
                    let r = right.peek().unwrap();
                    unmatched_b += 1;
                    if matches!(plan.kind, JoinKind::Right | JoinKind::Full) {
                        if preview_only && output_rows >= PREVIEW_COUNT_CAP {
                            counts_estimated = true;
                            break;
                        }
                        output_rows += 1;
                        if !preview_only || output_rows <= PREVIEW_ROWS as u64 {
                            out_buf.clear();
                            out_buf.extend(empty_a.iter().cloned());
                            for (k_idx, &lk) in req.left_keys.iter().enumerate() {
                                if !plan.right_cols.contains(&req.right_keys[k_idx]) {
                                    out_buf[lk] = text(r, 1 + plan.right_cols.len() + k_idx).to_owned();
                                }
                            }
                            for c in 0..plan.right_cols.len() {
                                out_buf.push(text(r, c + 1).to_owned());
                            }
                            sink(&out_buf)?;
                        }
                    }
                    right.advance()?;
                    processed += 1;
                }
                Ordering::Equal => {
                    current_key.clear();
                    current_key.extend_from_slice(left.peek().unwrap().get(0).unwrap_or_default());
                    right_group.clear();
                    let mut right_count = 0usize;
                    let mut inner_ops = 0u64;
                    while let Some(r) = right.peek() {
                        inner_ops += 1;
                        if inner_ops.is_multiple_of(2048) {
                            job.check()?;
                        }
                        if r.get(0).unwrap_or_default() != current_key.as_slice() {
                            break;
                        }
                        right_count += 1;
                        if plan.kind != JoinKind::AntiLeft {
                            if right_group.len() >= MAX_RIGHT_GROUP {
                                return Err(format!(
                                    "Una clave del segundo archivo supera el límite de {MAX_RIGHT_GROUP} filas repetidas."
                                ));
                            }
                            right_group.push(
                                (0..plan.right_cols.len())
                                    .map(|c| text(r, c + 1).to_owned())
                                    .collect(),
                            );
                        }
                        right.advance()?;
                        processed += 1;
                    }
                    let mut left_in_key = 0u64;
                    while let Some(l) = left.peek() {
                        if l.get(0).unwrap_or_default() != current_key.as_slice() {
                            break;
                        }
                        left_in_key += 1;
                        matched_rows += 1;
                        if plan.kind != JoinKind::AntiLeft {
                            for right_vals in &right_group {
                                inner_ops += 1;
                                if inner_ops.is_multiple_of(2048) {
                                    job.check()?;
                                }
                                if preview_only && output_rows >= PREVIEW_COUNT_CAP {
                                    counts_estimated = true;
                                    break;
                                }
                                output_rows += 1;
                                if !preview_only || output_rows <= PREVIEW_ROWS as u64 {
                                    out_buf.clear();
                                    for c in 0..plan.left_width {
                                        out_buf.push(text(l, c + 1).to_owned());
                                    }
                                    out_buf.extend(right_vals.iter().cloned());
                                    sink(&out_buf)?;
                                }
                            }
                            if preview_only && counts_estimated {
                                break;
                            }
                        }
                        left.advance()?;
                        processed += 1;
                    }
                    if left_in_key > 1 && right_count > 1 {
                        many_to_many_keys += 1;
                    }
                    if preview_only && counts_estimated {
                        break;
                    }
                }
            }
        }
    }

    Ok((
        matched_rows,
        unmatched_a,
        unmatched_b,
        output_rows,
        many_to_many_keys,
        counts_estimated,
    ))
}

pub fn join_preview(a: &Arc<Document>, b: &Arc<Document>, req: &JoinRequest) -> Result<JoinPreview> {
    let token_a = a.start();
    let token_b = b.generation.load(Relaxed);
    let job = PairJob {
        a,
        b,
        token_a,
        token_b,
    };
    let mut snap_a = Snapshot::open(a, false)?;
    let mut snap_b = Snapshot::open(b, false)?;
    let plan = plan_join(&snap_a, &snap_b, req)?;
    let mut rows = Vec::new();
    let (matched_rows, unmatched_a, unmatched_b, output_rows, many_to_many_keys, counts_estimated) =
        run_join(&mut snap_a, &mut snap_b, req, &plan, &job, true, |row| {
            rows.push(row.to_vec());
            Ok(())
        })?;
    a.check_source()?;
    b.check_source()?;
    Ok(JoinPreview {
        columns: plan.columns,
        rows,
        matched_rows,
        unmatched_a,
        unmatched_b,
        output_rows,
        many_to_many_keys,
        counts_estimated,
    })
}

pub fn join_export(
    a: &Arc<Document>,
    b: &Arc<Document>,
    req: &JoinRequest,
    path: &Path,
) -> Result<JoinResult> {
    let destination =
        crate::engine::recovery::export_stamp(path, a.path().into_iter().chain(b.path()))?;
    let token_a = a.start();
    let token_b = b.generation.load(Relaxed);
    let job = PairJob {
        a,
        b,
        token_a,
        token_b,
    };
    let mut snap_a = Snapshot::open(a, false)?;
    let mut snap_b = Snapshot::open(b, false)?;
    let plan = plan_join(&snap_a, &snap_b, req)?;
    let parent = output_parent(path)?;
    let mut tmp = NamedTempFile::new_in(parent).map_err(err)?;
    let stats = {
        if req.bom {
            tmp.as_file_mut().write_all(b"\xef\xbb\xbf").map_err(err)?;
        }
        let mut writer = csv::WriterBuilder::new()
            .delimiter(plan.delimiter)
            .buffer_capacity(128 * 1024)
            .from_writer(tmp.as_file_mut());
        writer.write_record(&plan.columns).map_err(err)?;
        let res = run_join(&mut snap_a, &mut snap_b, req, &plan, &job, false, |row| {
            writer.write_record(row).map_err(err)
        })?;
        writer.flush().map_err(err)?;
        res
    };
    a.check_source()?;
    b.check_source()?;
    tmp.as_file().sync_all().map_err(err)?;
    job.check()?;
    crate::engine::recovery::publish(tmp, path, destination)?;
    let (matched_rows, unmatched_a, unmatched_b, output_rows, many_to_many_keys, _) = stats;
    Ok(JoinResult {
        columns: plan.columns,
        matched_rows,
        unmatched_a,
        unmatched_b,
        output_rows,
        many_to_many_keys,
    })
}

// ---------- B. Vertical concatenation (union / intersection / positional) ----------

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ConcatRequest {
    pub mode: String,
    pub case_sensitive: bool,
    pub source_column: Option<String>,
    pub deduplicate: bool,
    pub filtered_only: bool,
    pub format: String,
    pub bom: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConcatPreview {
    pub columns: Vec<String>,
    pub omitted_columns: Vec<String>,
    pub total_input_rows: u64,
    pub output_rows: u64,
    pub duplicates_removed: u64,
    pub rows: Vec<Vec<String>>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConcatResult {
    pub columns: Vec<String>,
    pub omitted_columns: Vec<String>,
    pub output_rows: u64,
    pub duplicates_removed: u64,
}

struct ConcatPlan {
    columns: Vec<String>,
    omitted_columns: Vec<String>,
    source_name: Option<String>,
    maps: Vec<Vec<Option<usize>>>,
    delimiter: u8,
}

fn header_key(name: &str, occ: usize, case_sensitive: bool) -> (String, usize) {
    let norm = if case_sensitive {
        name.to_owned()
    } else {
        name.to_lowercase()
    };
    (norm, occ)
}

fn plan_concat(snaps: &[Snapshot], req: &ConcatRequest) -> Result<ConcatPlan> {
    if snaps.len() < 2 {
        return Err("Selecciona al menos dos archivos abiertos para unir.".into());
    }
    let delimiter = check_csv_format(&req.format)?;
    let (mut columns, omitted_columns, maps) = match req.mode.as_str() {
        "" | "union" => {
            let mut cols = Vec::new();
            let mut col_keys: Vec<(String, usize)> = Vec::new();
            let mut key_to_idx: HashMap<(String, usize), usize> = HashMap::new();
            for snap in snaps {
                let mut seen: HashMap<String, usize> = HashMap::new();
                for name in &snap.names {
                    let norm = if req.case_sensitive {
                        name.clone()
                    } else {
                        name.to_lowercase()
                    };
                    let occ = seen.entry(norm.clone()).or_insert(0);
                    *occ += 1;
                    let key = (norm, *occ);
                    if let std::collections::hash_map::Entry::Vacant(e) = key_to_idx.entry(key.clone()) {
                        e.insert(cols.len());
                        col_keys.push(key);
                        cols.push(name.clone());
                    }
                }
            }
            let maps = snaps
                .iter()
                .map(|snap| {
                    let mut local: HashMap<(String, usize), usize> = HashMap::new();
                    let mut seen: HashMap<String, usize> = HashMap::new();
                    for (idx, name) in snap.names.iter().enumerate() {
                        let norm = if req.case_sensitive {
                            name.clone()
                        } else {
                            name.to_lowercase()
                        };
                        let occ = seen.entry(norm.clone()).or_insert(0);
                        *occ += 1;
                        local.insert((norm, *occ), idx);
                    }
                    col_keys
                        .iter()
                        .map(|key| local.get(key).copied())
                        .collect()
                })
                .collect();
            (cols, Vec::new(), maps)
        }
        "intersection" => {
            let per_doc_keys: Vec<HashMap<(String, usize), usize>> = snaps
                .iter()
                .map(|snap| {
                    let mut local = HashMap::new();
                    let mut seen: HashMap<String, usize> = HashMap::new();
                    for (idx, name) in snap.names.iter().enumerate() {
                        let norm = if req.case_sensitive {
                            name.clone()
                        } else {
                            name.to_lowercase()
                        };
                        let occ = seen.entry(norm.clone()).or_insert(0);
                        *occ += 1;
                        local.insert((norm, *occ), idx);
                    }
                    local
                })
                .collect();
            let mut cols = Vec::new();
            let mut kept_keys = Vec::new();
            let mut omitted = Vec::new();
            let mut omitted_seen = HashSet::new();
            let mut first_seen: HashMap<String, usize> = HashMap::new();
            for name in &snaps[0].names {
                let norm = if req.case_sensitive {
                    name.clone()
                } else {
                    name.to_lowercase()
                };
                let occ = first_seen.entry(norm.clone()).or_insert(0);
                *occ += 1;
                let key = (norm, *occ);
                if per_doc_keys.iter().all(|m| m.contains_key(&key)) {
                    cols.push(name.clone());
                    kept_keys.push(key);
                } else if omitted_seen.insert(key) {
                    omitted.push(name.clone());
                }
            }
            for (doc_idx, snap) in snaps.iter().enumerate().skip(1) {
                let mut seen: HashMap<String, usize> = HashMap::new();
                for name in &snap.names {
                    let norm = if req.case_sensitive {
                        name.clone()
                    } else {
                        name.to_lowercase()
                    };
                    let occ = seen.entry(norm.clone()).or_insert(0);
                    *occ += 1;
                    let key = header_key(name, *occ, req.case_sensitive);
                    if !per_doc_keys.iter().all(|m| m.contains_key(&key))
                        && omitted_seen.insert(key)
                    {
                        omitted.push(name.clone());
                    }
                }
                let _ = doc_idx;
            }
            if cols.is_empty() {
                return Err("Los archivos seleccionados no tienen columnas comunes.".into());
            }
            let maps = per_doc_keys
                .iter()
                .map(|local| kept_keys.iter().map(|k| local.get(k).copied()).collect())
                .collect();
            (cols, omitted, maps)
        }
        "positional" => {
            let max_width = snaps.iter().map(|s| s.names.len()).max().unwrap_or(0);
            if max_width == 0 {
                return Err("Los archivos seleccionados no tienen columnas.".into());
            }
            let cols: Vec<String> = (0..max_width)
                .map(|i| {
                    snaps[0]
                        .names
                        .get(i)
                        .cloned()
                        .unwrap_or_else(|| format!("Columna {}", i + 1))
                })
                .collect();
            let maps = snaps
                .iter()
                .map(|s| (0..max_width).map(|i| (i < s.names.len()).then_some(i)).collect())
                .collect();
            (cols, Vec::new(), maps)
        }
        _ => return Err("Modo de unión no válido.".into()),
    };

    let source_name = req
        .source_column
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|raw| {
            let reserved: HashSet<&str> = columns.iter().map(String::as_str).collect();
            let mut candidate = raw.to_owned();
            if reserved.contains(candidate.as_str()) {
                let mut n = 2usize;
                loop {
                    let next = format!("{raw}_{n}");
                    if !reserved.contains(next.as_str()) {
                        candidate = next;
                        break;
                    }
                    n += 1;
                }
            }
            columns.insert(0, candidate.clone());
            candidate
        });

    Ok(ConcatPlan {
        columns,
        omitted_columns,
        source_name,
        maps,
        delimiter,
    })
}

fn frame_full_row(row: &[String]) -> String {
    let mut key = String::new();
    for field in row {
        write!(key, "{}:{field}", field.len()).unwrap();
    }
    key
}

fn run_concat(
    snaps: &mut [Snapshot],
    doc_names: &[String],
    plan: &ConcatPlan,
    req: &ConcatRequest,
    token: u64,
    preview_only: bool,
    mut sink: impl FnMut(&[String]) -> Result<()>,
) -> Result<(u64, u64, u64)> {
    let owner = snaps[0].doc.clone();
    let other_tokens: Vec<u64> = snaps[1..]
        .iter()
        .map(|s| s.doc.generation.load(Relaxed))
        .collect();
    let check_all = |tok: u64, snaps: &[Snapshot]| -> Result<()> {
        owner.active(tok)?;
        for (s, &ot) in snaps[1..].iter().zip(&other_tokens) {
            s.doc.active(ot)?;
        }
        Ok(())
    };
    let total_input_rows: u64 = snaps.iter().map(|s| s.total).sum();
    let mut seen: HashSet<String> = HashSet::new();
    let mut output_rows = 0u64;
    let mut duplicates_removed = 0u64;
    let mut processed = 0u64;
    let mut out_row = Vec::with_capacity(plan.columns.len());

    for idx in 0..snaps.len() {
        let map = &plan.maps[idx];
        let src_label = &doc_names[idx];
        let snap_total = snaps[idx].total;
        for pos in 0..snap_total {
            if processed.is_multiple_of(2048) {
                check_all(token, snaps)?;
                owner.work.store(processed, Relaxed);
            }
            let raw = snaps[idx].read(pos)?;
            out_row.clear();
            if plan.source_name.is_some() {
                out_row.push(src_label.clone());
            }
            for &mapped in map {
                out_row.push(match mapped {
                    Some(c) => text(raw, c).to_owned(),
                    None => String::new(),
                });
            }
            processed += 1;
            if req.deduplicate {
                let data_slice = if plan.source_name.is_some() {
                    &out_row[1..]
                } else {
                    &out_row[..]
                };
                let key = frame_full_row(data_slice);
                if !seen.contains(&key) {
                    if seen.len() >= CONCAT_DEDUP_CAP {
                        return Err(format!(
                            "La deduplicación supera el límite de {CONCAT_DEDUP_CAP} filas únicas."
                        ));
                    }
                    seen.insert(key);
                } else {
                    duplicates_removed += 1;
                    continue;
                }
            }
            output_rows += 1;
            if !preview_only || output_rows <= PREVIEW_ROWS as u64 {
                sink(&out_row)?;
            } else if preview_only && !req.deduplicate {
                // Fast preview when deduplication is off: we already know the exact total.
                output_rows = total_input_rows;
                break;
            }
        }
        if preview_only && !req.deduplicate && output_rows == total_input_rows {
            break;
        }
    }
    Ok((total_input_rows, output_rows, duplicates_removed))
}

pub fn concat_preview(
    docs: &[Arc<Document>],
    names: &[String],
    req: &ConcatRequest,
) -> Result<ConcatPreview> {
    if docs.len() < 2 {
        return Err("Selecciona al menos dos archivos abiertos para unir.".into());
    }
    let owner = &docs[0];
    let token = owner.start();
    let mut snaps: Vec<Snapshot> = docs
        .iter()
        .map(|d| Snapshot::open(d, req.filtered_only))
        .collect::<Result<_>>()?;
    let plan = plan_concat(&snaps, req)?;
    let mut rows = Vec::new();
    let (total_input_rows, output_rows, duplicates_removed) =
        run_concat(&mut snaps, names, &plan, req, token, true, |row| {
            rows.push(row.to_vec());
            Ok(())
        })?;
    for d in docs {
        d.check_source()?;
    }
    Ok(ConcatPreview {
        columns: plan.columns,
        omitted_columns: plan.omitted_columns,
        total_input_rows,
        output_rows,
        duplicates_removed,
        rows,
    })
}

pub fn concat_export(
    docs: &[Arc<Document>],
    names: &[String],
    req: &ConcatRequest,
    path: &Path,
) -> Result<ConcatResult> {
    let destination =
        crate::engine::recovery::export_stamp(path, docs.iter().filter_map(|d| d.path()))?;
    if docs.len() < 2 {
        return Err("Selecciona al menos dos archivos abiertos para unir.".into());
    }
    let owner = &docs[0];
    let token = owner.start();
    let mut snaps: Vec<Snapshot> = docs
        .iter()
        .map(|d| Snapshot::open(d, req.filtered_only))
        .collect::<Result<_>>()?;
    let plan = plan_concat(&snaps, req)?;
    let parent = output_parent(path)?;
    let mut tmp = NamedTempFile::new_in(parent).map_err(err)?;
    let (_, output_rows, duplicates_removed) = {
        if req.bom {
            tmp.as_file_mut().write_all(b"\xef\xbb\xbf").map_err(err)?;
        }
        let mut writer = csv::WriterBuilder::new()
            .delimiter(plan.delimiter)
            .buffer_capacity(128 * 1024)
            .from_writer(tmp.as_file_mut());
        writer.write_record(&plan.columns).map_err(err)?;
        let res = run_concat(&mut snaps, names, &plan, req, token, false, |row| {
            writer.write_record(row).map_err(err)
        })?;
        writer.flush().map_err(err)?;
        res
    };
    for d in docs {
        d.check_source()?;
    }
    tmp.as_file().sync_all().map_err(err)?;
    owner.active(token)?;
    crate::engine::recovery::publish(tmp, path, destination)?;
    Ok(ConcatResult {
        columns: plan.columns,
        omitted_columns: plan.omitted_columns,
        output_rows,
        duplicates_removed,
    })
}

// ---------- C. File splitting ----------

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SplitRequest {
    pub mode: String,
    pub rows_per_file: Option<u64>,
    pub parts: Option<u64>,
    pub column: Option<usize>,
    pub filtered: bool,
    pub include_header: bool,
    pub prefix: String,
    pub format: String,
    pub bom: bool,
    pub overwrite: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SplitFileInfo {
    pub name: String,
    pub rows: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SplitPreview {
    pub files_created: usize,
    pub total_rows: u64,
    pub files: Vec<SplitFileInfo>,
    pub list_truncated: bool,
}

pub type SplitResult = SplitPreview;

fn is_windows_reserved(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or(stem).trim_end_matches(' ');
    matches!(
        base.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Single-pass filename segment sanitizer safe across macOS, Linux, and Windows.
/// Caps output to at most 120 UTF-8 bytes on a char boundary to avoid ENAMETOOLONG.
pub fn sanitize_filename_segment(raw: &str) -> String {
    const MAX_BYTES: usize = 120;
    let mut out = String::with_capacity(raw.len().min(MAX_BYTES));
    for (count, ch) in raw.chars().enumerate() {
        if count >= 64 {
            break;
        }
        let safe = match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'..='\x1f' | '\x7f' => '_',
            _ => ch,
        };
        if out.len() + safe.len_utf8() > MAX_BYTES {
            break;
        }
        out.push(safe);
    }
    let trimmed = out.trim_matches(|c: char| c == ' ' || c == '.');
    if trimmed.is_empty() {
        return "vacio".into();
    }
    let mut result = trimmed.to_owned();
    if is_windows_reserved(&result) {
        result.insert(0, '_');
    }
    result
}

fn default_prefix(doc: &Document) -> String {
    let raw = doc
        .path
        .as_deref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("parte");
    let stripped = raw
        .strip_suffix(".gz")
        .or_else(|| raw.strip_suffix(".GZ"))
        .unwrap_or(raw);
    let stem = stripped
        .rsplit_once('.')
        .map(|(base, _)| base)
        .unwrap_or(stripped);
    sanitize_filename_segment(stem)
}

fn effective_prefix(doc: &Document, raw: &str) -> String {
    if raw.trim().is_empty() {
        default_prefix(doc)
    } else {
        sanitize_filename_segment(raw)
    }
}

fn allocate_unique_name(used: &mut HashSet<String>, prefix: &str, segment: &str, ext: &str) -> String {
    let base = format!("{prefix}_{segment}");
    let candidate = format!("{base}.{ext}");
    if used.insert(destination::filename_key(&candidate)) {
        return candidate;
    }
    let mut n = 2usize;
    loop {
        let next = format!("{base}_{n}.{ext}");
        if used.insert(destination::filename_key(&next)) {
            return next;
        }
        n += 1;
    }
}

fn split_summary(entries: Vec<(String, u64)>, total_rows: u64) -> SplitPreview {
    let files_created = entries.len();
    let list_truncated = files_created > MAX_SPLIT_LIST;
    let files = entries
        .into_iter()
        .take(MAX_SPLIT_LIST)
        .map(|(name, rows)| SplitFileInfo { name, rows })
        .collect();
    SplitPreview {
        files_created,
        total_rows,
        files,
        list_truncated,
    }
}

fn validate_split_request(snap: &Snapshot, req: &SplitRequest) -> Result<u8> {
    let delimiter = check_csv_format(&req.format)?;
    if snap.total == 0 {
        return Err("No hay filas para dividir.".into());
    }
    match req.mode.as_str() {
        "by_rows" => {
            let size = req.rows_per_file.unwrap_or(0);
            if size == 0 {
                return Err("Indica un número de filas por archivo mayor que cero.".into());
            }
            let files = snap.total.div_ceil(size);
            if files > MAX_SPLIT_FILES {
                return Err(format!(
                    "Se generarían {files} archivos (máximo {MAX_SPLIT_FILES}). Aumenta las filas por archivo."
                ));
            }
        }
        "by_parts" => {
            let parts = req.parts.unwrap_or(0);
            if !(2..=MAX_SPLIT_FILES).contains(&parts) {
                return Err(format!(
                    "El número de partes debe estar entre 2 y {MAX_SPLIT_FILES}."
                ));
            }
        }
        "by_column" => {
            let col = req.column.ok_or("Selecciona una columna para dividir.")?;
            if col >= snap.names.len() {
                return Err("Columna no válida para dividir.".into());
            }
        }
        _ => return Err("Modo de división no válido.".into()),
    }
    Ok(delimiter)
}

fn part_size(total: u64, parts: u64) -> (u64, u64) {
    // Distribute remainder across the first `rem` parts.
    let base = total / parts;
    let rem = total % parts;
    (base, rem)
}

fn write_split_header(
    file: &mut File,
    delimiter: u8,
    bom: bool,
    header: Option<&[String]>,
) -> Result<csv::Writer<File>> {
    if bom {
        file.write_all(b"\xef\xbb\xbf").map_err(err)?;
    }
    let cloned = file.try_clone().map_err(err)?;
    let mut writer = csv::WriterBuilder::new()
        .delimiter(delimiter)
        .buffer_capacity(64 * 1024)
        .from_writer(cloned);
    if let Some(cols) = header {
        writer.write_record(cols).map_err(err)?;
    }
    Ok(writer)
}

struct WriterPool {
    dir: PathBuf,
    delimiter: u8,
    bom: bool,
    header: Option<Vec<String>>,
    open: HashMap<usize, csv::Writer<File>>,
    order: VecDeque<usize>,
    paths: Vec<PathBuf>,
}

impl WriterPool {
    fn new(dir: &Path, delimiter: u8, bom: bool, header: Option<Vec<String>>) -> Self {
        Self {
            dir: dir.to_path_buf(),
            delimiter,
            bom,
            header,
            open: HashMap::new(),
            order: VecDeque::new(),
            paths: Vec::new(),
        }
    }

    fn create(&mut self, name: &str) -> Result<usize> {
        let idx = self.paths.len();
        let path = self.dir.join(name);
        self.evict_if_full()?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .map_err(err)?;
        let writer = write_split_header(
            &mut file,
            self.delimiter,
            self.bom,
            self.header.as_deref(),
        )?;
        self.paths.push(path);
        self.open.insert(idx, writer);
        self.order.push_back(idx);
        Ok(idx)
    }

    fn evict_if_full(&mut self) -> Result<()> {
        while self.open.len() >= MAX_OPEN_SPLIT_WRITERS {
            if let Some(oldest) = self.order.pop_front() {
                if let Some(mut w) = self.open.remove(&oldest) {
                    w.flush().map_err(err)?;
                    w.get_ref().sync_all().map_err(err)?;
                }
            }
        }
        Ok(())
    }

    fn writer_mut(&mut self, idx: usize) -> Result<&mut csv::Writer<File>> {
        if let Some(pos) = self.order.iter().position(|&x| x == idx) {
            if pos + 1 != self.order.len() {
                self.order.remove(pos);
                self.order.push_back(idx);
            }
        }
        if !self.open.contains_key(&idx) {
            self.evict_if_full()?;
            let file = OpenOptions::new()
                .append(true)
                .open(&self.paths[idx])
                .map_err(err)?;
            let writer = csv::WriterBuilder::new()
                .delimiter(self.delimiter)
                .buffer_capacity(64 * 1024)
                .from_writer(file);
            self.open.insert(idx, writer);
            self.order.push_back(idx);
        }
        Ok(self.open.get_mut(&idx).unwrap())
    }

    fn flush_all(&mut self) -> Result<()> {
        for (_, mut w) in self.open.drain() {
            w.flush().map_err(err)?;
            w.into_inner()
                .map_err(|e| err(e.error()))?
                .sync_all()
                .map_err(err)?;
        }
        self.order.clear();
        Ok(())
    }
}

pub fn split_preview(doc: &Arc<Document>, req: &SplitRequest) -> Result<SplitPreview> {
    let token = doc.start();
    let mut snap = Snapshot::open(doc, req.filtered)?;
    validate_split_request(&snap, req)?;
    let prefix = effective_prefix(doc, &req.prefix);
    let ext = extension(&req.format);
    let mut used = HashSet::new();
    let entries = match req.mode.as_str() {
        "by_rows" => {
            let size = req.rows_per_file.unwrap();
            let count = snap.total.div_ceil(size);
            let digits = count.to_string().len().max(2);
            (0..count)
                .map(|i| {
                    let rows = (snap.total - i * size).min(size);
                    let name = allocate_unique_name(&mut used, &prefix, &format!("{:0digits$}", i + 1), ext);
                    (name, rows)
                })
                .collect()
        }
        "by_parts" => {
            let parts = req.parts.unwrap().min(snap.total);
            let (base, rem) = part_size(snap.total, parts);
            let digits = parts.to_string().len().max(2);
            (0..parts)
                .map(|i| {
                    let rows = base + u64::from(i < rem);
                    let name = allocate_unique_name(&mut used, &prefix, &format!("{:0digits$}", i + 1), ext);
                    (name, rows)
                })
                .collect()
        }
        "by_column" => {
            let col = req.column.unwrap();
            let mut groups: HashMap<String, usize> = HashMap::new();
            let mut list: Vec<(String, u64)> = Vec::new();
            for pos in 0..snap.total {
                if pos.is_multiple_of(2048) {
                    doc.active(token)?;
                    doc.work.store(pos, Relaxed);
                }
                let raw = snap.read(pos)?;
                let value = text(raw, col).to_owned();
                if let Some(&idx) = groups.get(&value) {
                    list[idx].1 += 1;
                } else {
                    if list.len() >= MAX_COLUMN_SPLIT_FILES {
                        return Err(format!(
                            "La columna seleccionada supera el límite de {MAX_COLUMN_SPLIT_FILES} valores distintos."
                        ));
                    }
                    let seg = sanitize_filename_segment(&value);
                    let name = allocate_unique_name(&mut used, &prefix, &seg, ext);
                    let idx = list.len();
                    groups.insert(value, idx);
                    list.push((name, 1));
                }
            }
            list
        }
        _ => unreachable!(),
    };
    doc.check_source()?;
    Ok(split_summary(entries, snap.total))
}

pub fn split_export(
    doc: &Arc<Document>,
    req: &SplitRequest,
    dir: &Path,
    validate_dest: impl Fn(&Path) -> Result<()>,
) -> Result<SplitResult> {
    let dir_clean: PathBuf = dir.components().collect();
    validate_output_dir(&dir_clean)?;
    if !dir_clean.is_dir() {
        return Err("La carpeta de destino no existe o no es un directorio.".into());
    }
    let dir = dir_clean.as_path();
    let token = doc.start();
    let mut snap = Snapshot::open(doc, req.filtered)?;
    let delimiter = validate_split_request(&snap, req)?;
    let prefix = effective_prefix(doc, &req.prefix);
    let ext = extension(&req.format);
    let header = req.include_header.then(|| snap.names.clone());
    let staging: TempDir = tempfile::tempdir_in(dir).map_err(err)?;
    let mut pool = WriterPool::new(staging.path(), delimiter, req.bom, header);
    let mut stamps = Vec::new();
    let mut create_part = |pool: &mut WriterPool, name: &str| {
        stamps.push(recovery::export_stamp(&dir.join(name), doc.path())?);
        pool.create(name)
    };
    let mut used = HashSet::new();
    let mut entries: Vec<(String, u64)> = Vec::new();
    let mut row_buf: Vec<String> = Vec::with_capacity(snap.names.len());
    let width = snap.names.len();

    match req.mode.as_str() {
        "by_rows" => {
            let size = req.rows_per_file.unwrap();
            let count = snap.total.div_ceil(size);
            let digits = count.to_string().len().max(2);
            let mut current_idx = None;
            let mut current_rows = 0u64;
            for pos in 0..snap.total {
                if pos.is_multiple_of(2048) {
                    doc.active(token)?;
                    doc.work.store(pos, Relaxed);
                }
                let part = pos / size;
                if current_idx.is_none() || current_rows == size {
                    let name = allocate_unique_name(
                        &mut used,
                        &prefix,
                        &format!("{:0digits$}", part + 1),
                        ext,
                    );
                    let idx = create_part(&mut pool, &name)?;
                    entries.push((name, 0));
                    current_idx = Some(idx);
                    current_rows = 0;
                }
                let raw = snap.read(pos)?;
                row_buf.clear();
                for c in 0..width {
                    row_buf.push(text(raw, c).to_owned());
                }
                let idx = current_idx.unwrap();
                pool.writer_mut(idx)?.write_record(&row_buf).map_err(err)?;
                entries[idx].1 += 1;
                current_rows += 1;
            }
        }
        "by_parts" => {
            let parts = req.parts.unwrap().min(snap.total);
            let (base, rem) = part_size(snap.total, parts);
            let digits = parts.to_string().len().max(2);
            let mut part = 0u64;
            let mut written_in_part = 0u64;
            let mut part_limit = base + u64::from(0 < rem);
            let name0 =
                allocate_unique_name(&mut used, &prefix, &format!("{:0digits$}", 1), ext);
            let mut current_idx = create_part(&mut pool, &name0)?;
            entries.push((name0, 0));
            for pos in 0..snap.total {
                if pos.is_multiple_of(2048) {
                    doc.active(token)?;
                    doc.work.store(pos, Relaxed);
                }
                if written_in_part >= part_limit && part + 1 < parts {
                    part += 1;
                    written_in_part = 0;
                    part_limit = base + u64::from(part < rem);
                    let name = allocate_unique_name(
                        &mut used,
                        &prefix,
                        &format!("{:0digits$}", part + 1),
                        ext,
                    );
                    current_idx = create_part(&mut pool, &name)?;
                    entries.push((name, 0));
                }
                let raw = snap.read(pos)?;
                row_buf.clear();
                for c in 0..width {
                    row_buf.push(text(raw, c).to_owned());
                }
                pool.writer_mut(current_idx)?
                    .write_record(&row_buf)
                    .map_err(err)?;
                entries[current_idx].1 += 1;
                written_in_part += 1;
            }
        }
        "by_column" => {
            let col = req.column.unwrap();
            let mut groups: HashMap<String, usize> = HashMap::new();
            for pos in 0..snap.total {
                if pos.is_multiple_of(2048) {
                    doc.active(token)?;
                    doc.work.store(pos, Relaxed);
                }
                let raw = snap.read(pos)?;
                let value = text(raw, col);
                row_buf.clear();
                for c in 0..width {
                    row_buf.push(text(raw, c).to_owned());
                }
                let idx = if let Some(&idx) = groups.get(value) {
                    idx
                } else {
                    if entries.len() >= MAX_COLUMN_SPLIT_FILES {
                        return Err(format!(
                            "La columna seleccionada supera el límite de {MAX_COLUMN_SPLIT_FILES} valores distintos."
                        ));
                    }
                    let owned = value.to_owned();
                    let seg = sanitize_filename_segment(&owned);
                    let name = allocate_unique_name(&mut used, &prefix, &seg, ext);
                    let idx = create_part(&mut pool, &name)?;
                    groups.insert(owned, idx);
                    entries.push((name, 0));
                    idx
                };
                pool.writer_mut(idx)?.write_record(&row_buf).map_err(err)?;
                entries[idx].1 += 1;
            }
        }
        _ => unreachable!(),
    }

    pool.flush_all()?;
    doc.check_source()?;
    doc.active(token)?;

    // Validate ALL final destinations before moving any file out of the staging dir.
    let mut moves = Vec::with_capacity(entries.len());
    for (idx, (name, _)) in entries.iter().enumerate() {
        let dest = dir.join(name);
        validate_dest(&dest)?;
        if dest.is_dir() {
            return Err(format!(
                "Existe una carpeta llamada «{name}» en el destino."
            ));
        }
        if !req.overwrite && dest.exists() {
            return Err(format!(
                "Ya existe «{name}» en la carpeta de destino. Activa «Sobrescribir» o elige otra carpeta."
            ));
        }
        if recovery::destination_stamp(&dest)? != stamps[idx] {
            return Err(format!("El destino «{name}» cambió durante la división."));
        }
        moves.push((pool.paths[idx].clone(), dest, stamps[idx].clone()));
    }
    for (src, dest, stamp) in moves {
        let file = File::open(&src).map_err(err)?;
        let tmp = NamedTempFile::from_parts(file, TempPath::try_from_path(src).map_err(err)?);
        recovery::publish(tmp, &dest, stamp)?;
    }
    Ok(split_summary(entries, snap.total))
}
