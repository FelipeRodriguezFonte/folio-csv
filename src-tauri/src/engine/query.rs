// Each worker seeks to a record boundary captured by the CSV parser. Newlines in
// quoted fields, sparse records and CRLF therefore use the same semantics as paging.
use super::*;
use std::collections::{BinaryHeap, VecDeque};
use std::io::BufReader;
use std::sync::atomic::AtomicUsize;

const CACHE_BYTES: usize = 96 * 1024 * 1024;
const CACHE_ENTRIES: usize = 8;
const SORT_BYTES: usize = 64 * 1024 * 1024;
const MAX_THREADS: usize = 12;

#[derive(Clone, Copy, Serialize, Debug)]
pub struct Execution {
    pub mode: &'static str,
    pub workers: usize,
    pub candidates: u64,
}

#[derive(Clone)]
struct Matches {
    ids: Arc<Vec<u64>>,
    // Physical positions in file order let a refinement read just the matches.
    positions: Option<Arc<Vec<u64>>>,
}
impl Matches {
    fn bytes(&self) -> usize {
        (self.ids.capacity() + self.positions.as_ref().map_or(0, |v| v.capacity()))
            * size_of::<u64>()
    }
}

struct Entry {
    query: Query,
    sort: Option<Sort>,
    rows: Matches,
}
#[derive(Default)]
pub(super) struct Cache(VecDeque<Entry>);
impl Cache {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
    fn put(&mut self, entry: Entry) {
        let size = entry.rows.bytes();
        if size > CACHE_BYTES {
            return;
        }
        self.0
            .retain(|e| e.query != entry.query || e.sort != entry.sort);
        let mut used = size + self.0.iter().map(|e| e.rows.bytes()).sum::<usize>();
        while self.0.len() >= CACHE_ENTRIES || used > CACHE_BYTES {
            let removed = self.0.pop_back().unwrap();
            used -= removed.rows.bytes();
        }
        self.0.push_front(entry);
    }
}

enum Plan {
    Full,
    Reuse(Matches),
    Refine { rows: Matches, sorted: bool },
}

// A conservative implication check. Extra AND conditions can only remove rows.
// Adding alternatives to an OR group, changing a comparison or relaxing the
// case setting must not silently exclude rows that failed the previous filter.
fn refines(new: &Query, old: &Query) -> bool {
    if new.case_sensitive != old.case_sensitive || !new.search.contains(&old.search) {
        return false;
    }
    if old.groups.is_empty() {
        return true;
    }
    if new.groups.is_empty() {
        return false;
    }
    let implies = |a: &filter::Group, b: &filter::Group| {
        if a == b {
            return true;
        }
        if a.mode == "any" || b.mode == "any" {
            return false;
        }
        b.rules.iter().all(|rule| a.rules.contains(rule))
    };
    if new.mode == "any" && new.groups.len() > 1 {
        return new.groups.iter().all(|a| {
            if old.mode == "any" {
                old.groups.iter().any(|b| implies(a, b))
            } else {
                old.groups.iter().all(|b| implies(a, b))
            }
        });
    }
    let covered = |b: &filter::Group| new.groups.iter().any(|a| implies(a, b));
    if old.mode == "any" {
        old.groups.iter().any(covered)
    } else {
        old.groups.iter().all(covered)
    }
}

impl View {
    fn plan(&self, query: &Query, sort: &Option<Sort>, total: u64) -> Plan {
        let mut best = Plan::Full;
        let mut count = total;
        // The current view is reusable even if too large for the LRU.
        let current = self.query.as_ref().zip(self.ids.as_ref()).map(|(q, ids)| {
            (
                q,
                &self.sort,
                Matches {
                    ids: ids.clone(),
                    positions: None,
                },
            )
        });
        for (prev, order, rows) in self
            .cache
            .0
            .iter()
            .map(|e| (&e.query, &e.sort, e.rows.clone()))
            .chain(current)
        {
            if query == prev && order == sort {
                return Plan::Reuse(rows);
            }
            if (rows.ids.len() as u64) < count && refines(query, prev) {
                count = rows.ids.len() as u64;
                best = Plan::Refine {
                    rows,
                    sorted: order.is_some(),
                };
            }
        }
        best
    }
}

// csv::Reader uses absolute seeks. Convert those to buffered relative seeks so
// nearby candidates share a single disk read even when separated by other rows.
struct Window {
    inner: BufReader<Box<dyn Source>>,
    pos: u64,
}
impl Read for Window {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}
impl Seek for Window {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        if let SeekFrom::Start(pos) = to {
            if let Ok(delta) = i64::try_from(i128::from(pos) - i128::from(self.pos)) {
                self.inner.seek_relative(delta)?;
                self.pos = pos;
                return Ok(pos);
            }
        }
        self.pos = self.inner.seek(to)?;
        Ok(self.pos)
    }
}

#[derive(Default)]
struct Part {
    start: u64,
    ids: Vec<u64>,
    positions: Vec<u64>,
}
#[derive(Default)]
struct Output {
    parts: Vec<Part>,
    keys: Vec<Key>,
    runs: Vec<Run>,
    used: usize,
}
struct Scan<'a> {
    doc: &'a Document,
    filter: &'a filter::Filter,
    prefix: Option<usize>,
    sort: Option<&'a Sort>,
    edits: &'a Edits,
    candidates: Option<&'a Matches>,
    token: u64,
    total: u64,
    len: u64,
    workers: usize,
    chunk: u64,
    cursor: AtomicU64,
    completed: AtomicU64,
    offset_budget: AtomicUsize,
}

// On UTF-8 data with an unquoted prefix, the index already tells us exactly
// where the next record begins. Skip all remaining fields, including multiline
// notes. Returning false retries the entire chunk with the normal CSV reader.
struct Projection {
    columns: usize,
    bytes: Vec<u8>,
    row: ByteRecord,
}
impl Projection {
    fn scan(
        &mut self,
        doc: &Document,
        filter: &filter::Filter,
        input: &mut dyn Source,
        part: &mut Part,
        end: u64,
        keep_offsets: bool,
    ) -> Result<bool> {
        let ix = doc.index.read().unwrap();
        let Some(lengths) = ix.lengths.get(part.start as usize..end as usize) else {
            return Ok(false);
        };
        if lengths.contains(&0) {
            return Ok(false);
        }
        let start = ix.offsets[(part.start / STEP) as usize];
        let size = lengths.iter().map(|&len| usize::from(len)).sum::<usize>();
        self.bytes.resize(size, 0);
        input.seek(SeekFrom::Start(start)).map_err(err)?;
        input.read_exact(&mut self.bytes).map_err(err)?;
        if start == 0 && self.bytes.starts_with(b"\xef\xbb\xbf") {
            return Ok(false);
        }
        let mut pos = 0;
        for (i, &length) in lengths.iter().enumerate() {
            let offset = pos;
            pos += usize::from(length);
            let mut record = &self.bytes[offset..pos];
            // The CSV parser may leave the LF of a CRLF on the next record.
            while matches!(record.first(), Some(b'\r' | b'\n')) {
                record = &record[1..];
            }
            while matches!(record.last(), Some(b'\r' | b'\n')) {
                record = &record[..record.len() - 1];
            }
            self.row.clear();
            for field in record.split(|&v| v == doc.sep).take(self.columns) {
                if field.first() == Some(&b'"') {
                    part.ids.clear();
                    part.positions.clear();
                    return Ok(false);
                }
                self.row.push_field(field);
            }
            if filter.matches(&self.row) {
                part.ids.push(part.start + i as u64);
                if keep_offsets {
                    part.positions.push(start + offset as u64);
                }
            }
        }
        Ok(true)
    }
}

impl Scan<'_> {
    fn reader(&self) -> Result<Reader> {
        let raw = source(&self.doc.path, &self.doc.sample)?;
        let (input, capacity): (Box<dyn Source>, usize) =
            if self.candidates.is_some_and(|c| c.positions.is_some()) {
                (
                    Box::new(Window {
                        inner: BufReader::with_capacity(128 * 1024, raw),
                        pos: 0,
                    }),
                    512,
                )
            } else {
                (raw, 128 * 1024)
            };
        Ok(ReaderBuilder::new()
            .delimiter(self.doc.sep)
            .has_headers(false)
            .flexible(true)
            .buffer_capacity(capacity)
            .from_reader(input))
    }

    fn progress(&self, n: u64) -> Result<()> {
        self.doc.active(self.token)?;
        let done = self.completed.fetch_add(n, Relaxed) + n;
        let scaled = (u128::from(done) * u128::from(self.total) / u128::from(self.len)) as u64;
        self.doc.work.fetch_max(scaled, Relaxed);
        Ok(())
    }

    fn worker(&self) -> Result<Output> {
        let mut out = Output::default();
        let mut r = self.reader()?;
        let mut row = ByteRecord::new();
        // Keep regex runtime scratch space local to this worker.
        let filter = self.filter.clone();
        let mut projection = self.prefix.map(|columns| Projection {
            columns,
            bytes: Vec::new(),
            row: ByteRecord::new(),
        });
        let mut next = None;
        let mut pending = 0;
        loop {
            let start = self.cursor.fetch_add(self.chunk, Relaxed);
            if start >= self.len {
                break;
            }
            self.doc.active(self.token)?;
            let end = (start + self.chunk).min(self.len);
            let mut part = Part {
                start,
                ..Default::default()
            };
            let keep_offsets = self.sort.is_none() && self.offset_budget.load(Relaxed) > 0;
            if let Some(p) = &mut projection {
                if p.scan(
                    self.doc,
                    &filter,
                    r.get_mut().as_mut(),
                    &mut part,
                    end,
                    keep_offsets,
                )? {
                    self.progress(end - start)?;
                    self.append(&mut out, part);
                    continue;
                }
            }
            let mut first_offset = 0;
            if self.candidates.is_none() {
                first_offset = self.doc.index.read().unwrap().offsets[(start / STEP) as usize];
                seek_record(&mut r, first_offset)?;
            }
            for k in start..end {
                if pending == 4096 {
                    self.progress(pending)?;
                    pending = 0;
                }
                pending += 1;
                let id;
                let offset;
                if let Some(base) = self.candidates {
                    id = base.ids[k as usize];
                    if let Some(positions) = &base.positions {
                        offset = positions[k as usize];
                        if next != Some(id) {
                            seek_record(&mut r, offset)?;
                        }
                        next = Some(id + 1);
                    } else {
                        self.doc.record(&mut r, &mut next, id, &mut row)?;
                        offset = row.position().map_or(0, |p| p.byte());
                    }
                } else {
                    id = k;
                    offset = if k == start {
                        first_offset
                    } else {
                        r.position().byte()
                    };
                }
                if self.candidates.is_none_or(|c| c.positions.is_some()) {
                    if !r.read_byte_record(&mut row).map_err(err)? {
                        return Err("El archivo ha cambiado mientras se leía.".into());
                    }
                    if self.doc.latin {
                        decode(&mut row, true)?;
                    }
                }
                if !self.edits.is_empty() {
                    Document::patch(&mut row, self.edits, id);
                }
                if !filter.matches(&row) {
                    continue;
                }
                if let Some(sort) = self.sort {
                    let key = self.doc.sort_key(&row, id, sort);
                    out.used += size_of::<Key>() + key.text.len();
                    out.keys.push(key);
                    if out.used >= SORT_BYTES / self.workers {
                        out.runs.push(spill(&mut out.keys)?);
                        out.used = 0;
                    }
                } else {
                    part.ids.push(id);
                    if keep_offsets {
                        part.positions.push(offset);
                    }
                }
            }
            self.append(&mut out, part);
        }
        if pending > 0 {
            self.progress(pending)?;
        }
        Ok(out)
    }

    fn append(&self, out: &mut Output, mut part: Part) {
        if !part.ids.is_empty() {
            let cost = part.positions.len() * size_of::<u64>();
            if cost > 0
                && self
                    .offset_budget
                    .try_update(Relaxed, Relaxed, |v| v.checked_sub(cost))
                    .is_err()
            {
                part.positions = Vec::new();
                self.offset_budget.store(0, Relaxed);
            }
            out.parts.push(part);
        }
    }

    fn run(&self) -> Result<Matches> {
        let mut outputs = if self.workers == 1 {
            vec![self.worker()?]
        } else {
            std::thread::scope(|scope| {
                let handles = (0..self.workers)
                    .map(|_| {
                        std::thread::Builder::new()
                            .spawn_scoped(scope, || self.worker())
                            .map_err(err)
                    })
                    .collect::<Result<Vec<_>>>()?;
                handles
                    .into_iter()
                    .map(|h| {
                        h.join()
                            .map_err(|_| "Error en el hilo de filtrado.".to_owned())?
                    })
                    .collect::<Result<Vec<_>>>()
            })?
        };
        self.doc.active(self.token)?;
        if self.sort.is_some() {
            return self.merge_sorted(&mut outputs);
        }
        let mut parts: Vec<_> = outputs.into_iter().flat_map(|out| out.parts).collect();
        parts.sort_unstable_by_key(|part| part.start);
        let count = parts.iter().map(|p| p.ids.len()).sum::<usize>();
        let keep_positions = parts.iter().all(|p| p.positions.len() == p.ids.len());
        let mut ids = Vec::with_capacity(count);
        let mut positions = keep_positions.then(|| Vec::with_capacity(count));
        for part in parts {
            self.doc.active(self.token)?;
            ids.extend(part.ids);
            if let Some(v) = &mut positions {
                v.extend(part.positions);
            }
        }
        Ok(Matches {
            ids: Arc::new(ids),
            positions: positions.map(Arc::new),
        })
    }

    fn merge_sorted(&self, outputs: &mut [Output]) -> Result<Matches> {
        let mut ids = Vec::new();
        if outputs.iter().all(|o| o.runs.is_empty()) {
            let mut keys: Vec<_> = outputs
                .iter_mut()
                .flat_map(|o| std::mem::take(&mut o.keys))
                .collect();
            keys.sort_unstable();
            ids.extend(keys.into_iter().map(|k| k.id));
        } else {
            let mut runs = Vec::new();
            for out in outputs {
                runs.append(&mut out.runs);
                if !out.keys.is_empty() {
                    runs.push(spill(&mut out.keys)?);
                }
                out.keys = Vec::new();
            }
            let mut heap = BinaryHeap::new();
            for (i, run) in runs.iter_mut().enumerate() {
                if let Some(key) = run.read()? {
                    heap.push(std::cmp::Reverse((key, i)));
                }
            }
            while let Some(std::cmp::Reverse((key, i))) = heap.pop() {
                if ids.len().is_multiple_of(8192) {
                    self.doc.active(self.token)?;
                }
                ids.push(key.id);
                if let Some(next) = runs[i].read()? {
                    heap.push(std::cmp::Reverse((next, i)));
                }
            }
        }
        Ok(Matches {
            ids: Arc::new(ids),
            positions: None,
        })
    }
}

impl Document {
    pub fn query(&self, query: Query, sort: Option<Sort>) -> Result<Status> {
        let token = self.start();
        let (total, width) = self.ready()?;
        self.check_source()?;
        let filter = filter::compile(&query, width)?;
        if sort.as_ref().is_some_and(|s| s.column >= width) {
            return Err("Columna de ordenación no válida.".into());
        }
        let empty = filter.is_empty() && sort.is_none();
        let (rows, execution) = if empty {
            (None, None)
        } else {
            let plan = self.view.read().unwrap().plan(&query, &sort, total);
            let (rows, execution) = match plan {
                Plan::Reuse(rows) => (
                    rows,
                    Execution {
                        mode: "cache",
                        workers: 0,
                        candidates: 0,
                    },
                ),
                plan => {
                    let candidates = match plan {
                        Plan::Refine { mut rows, sorted } => {
                            if sorted {
                                Arc::make_mut(&mut rows.ids).sort_unstable();
                            }
                            Some(rows)
                        }
                        _ => None,
                    };
                    let len = candidates.as_ref().map_or(total, |c| c.ids.len() as u64);
                    let edits = self.history.lock().unwrap().edits.clone();
                    let prefix = if candidates.is_none()
                        && sort.is_none()
                        && query.search.is_empty()
                        && !self.latin
                        && edits.is_empty()
                    {
                        query
                            .groups
                            .iter()
                            .flat_map(|g| &g.rules)
                            .map(|r| r.column + 1)
                            .max()
                            .filter(|&n| n < width && n <= 16)
                    } else {
                        None
                    };
                    let chunk = match (candidates.is_some(), prefix.is_some()) {
                        (true, _) => 4096,
                        (_, true) => 8192,
                        _ => 65536,
                    };
                    let workers = std::thread::available_parallelism()
                        .map_or(1, usize::from)
                        .min(MAX_THREADS)
                        .min(len.div_ceil(chunk).max(1) as usize);
                    let scan = Scan {
                        doc: self,
                        filter: &filter,
                        prefix,
                        edits: &edits,
                        sort: sort.as_ref(),
                        token,
                        total,
                        len,
                        workers,
                        chunk,
                        candidates: candidates.as_ref(),
                        cursor: AtomicU64::default(),
                        completed: AtomicU64::default(),
                        offset_budget: AtomicUsize::new(
                            if candidates.as_ref().is_some_and(|c| c.positions.is_none()) {
                                0
                            } else {
                                CACHE_BYTES / 2
                            },
                        ),
                    };
                    let rows = scan.run()?;
                    let mode = if candidates.is_some() {
                        "incremental"
                    } else if workers > 1 {
                        "parallel"
                    } else {
                        "sequential"
                    };
                    (
                        rows,
                        Execution {
                            mode,
                            workers,
                            candidates: len,
                        },
                    )
                }
            };
            (Some(rows), Some(execution))
        };
        self.check_source()?;
        let mut view = self.view.write().unwrap();
        self.active(token)?;
        if let Some(rows) = rows {
            view.ids = Some(rows.ids.clone());
            view.cache.put(Entry {
                query: query.clone(),
                sort: sort.clone(),
                rows,
            });
        } else {
            view.ids = None;
        }
        view.query = (!empty).then_some(query);
        view.filter = (!empty).then_some(filter);
        view.sort = sort;
        view.execution = execution;
        view.revision += 1;
        self.work.store(total, Relaxed);
        drop(view);
        Ok(self.status())
    }
}
