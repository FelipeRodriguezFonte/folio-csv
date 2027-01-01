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
    sorts: Vec<Sort>,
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
            .retain(|e| e.query != entry.query || e.sorts != entry.sorts);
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
    fn plan(&self, query: &Query, sorts: &[Sort], total: u64) -> Plan {
        let mut best = Plan::Full;
        let mut count = total;
        // The current view is reusable even if too large for the LRU.
        let current = self
            .query
            .as_ref()
            .filter(|_| self.reusable)
            .zip(self.ids.as_ref())
            .map(|(q, ids)| {
                (
                    q,
                    self.sorts.as_slice(),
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
            .map(|e| (&e.query, e.sorts.as_slice(), e.rows.clone()))
            .chain(current)
        {
            if query == prev && order == sorts {
                return Plan::Reuse(rows);
            }
            if (rows.ids.len() as u64) < count && refines(query, prev) {
                count = rows.ids.len() as u64;
                best = Plan::Refine {
                    rows,
                    sorted: !order.is_empty(),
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
    sorts: &'a [Sort],
    edits: &'a Edits,
    layout: &'a Layout,
    edited_rows: Vec<u64>,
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
}
impl Projection {
    fn scan(
        &mut self,
        scan: &Scan<'_>,
        filter: &filter::Filter,
        input: &mut dyn Source,
        part: &mut Part,
        end: u64,
        keep_offsets: bool,
    ) -> Result<bool> {
        let doc = scan.doc;
        let Some(first) = scan.layout.contiguous(part.start, end) else {
            return Ok(false);
        };
        let last = first + (end - part.start);
        let edited = scan.edited_rows.partition_point(|&id| id < first);
        if scan.edited_rows.get(edited).is_some_and(|&id| id < last) {
            return Ok(false);
        }
        let ix = doc.index.read().unwrap();
        let Some(lengths) = ix.lengths.get(first as usize..last as usize) else {
            return Ok(false);
        };
        if lengths.contains(&0) {
            return Ok(false);
        }
        let Some(start) = ix.offset(first) else {
            return Ok(false);
        };
        let size = lengths.iter().map(|&len| usize::from(len)).sum::<usize>();
        self.bytes.resize(size, 0);
        input.seek(SeekFrom::Start(start)).map_err(err)?;
        input.read_exact(&mut self.bytes).map_err(err)?;
        if start == 0 && self.bytes.starts_with(b"\xef\xbb\xbf") {
            return Ok(false);
        }
        let sep_len = doc.delimiter.raw.len();
        if sep_len == 1 {
            let delimiter = doc.delimiter.raw[0];
            if !self.scan_records(scan, filter, lengths, start, part, keep_offsets, 1, |record| {
                memchr::memchr_iter(delimiter, record)
            }) {
                return Ok(false);
            }
        } else {
            let finder = &doc.delimiter.finder;
            if !self.scan_records(
                scan,
                filter,
                lengths,
                start,
                part,
                keep_offsets,
                sep_len,
                |record| finder.find_iter(record),
            ) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_records<'a, I>(
        &'a self,
        scan: &Scan<'_>,
        filter: &filter::Filter,
        lengths: &[u8],
        start: u64,
        part: &mut Part,
        keep_offsets: bool,
        sep_len: usize,
        mut split_iter: impl FnMut(&'a [u8]) -> I,
    ) -> bool
    where
        I: Iterator<Item = usize>,
    {
        let mut pos = 0;
        for (i, &length) in lengths.iter().enumerate() {
            let offset = pos;
            pos += usize::from(length);
            let mut record = &self.bytes[offset..pos];
            // The parser may leave the LF of a CRLF on the next record.
            while matches!(record.first(), Some(b'\r' | b'\n')) {
                record = &record[1..];
            }
            while matches!(record.last(), Some(b'\r' | b'\n')) {
                record = &record[..record.len() - 1];
            }
            // Resolve fields on demand. A rejected rule can short-circuit the
            // remaining comparisons before we even locate their delimiters.
            // The one-byte length index guarantees all offsets fit in u8.
            let mut ends = [0u8; 16];
            let mut split = split_iter(record);
            let start_of = |index: usize, ends: &[u8; 16]| {
                if index == 0 {
                    0
                } else {
                    usize::from(ends[index - 1]) + sep_len
                }
            };
            let mut parsed = 0;
            let mut quoted = false;
            let matches = filter.matches_fields(|col| {
                if let Some(value) = scan.layout.default_at(col) {
                    return Some(value);
                }
                let index = scan.layout.key(col);
                if index >= self.columns {
                    return None;
                }
                while parsed <= index {
                    if record.get(start_of(parsed, &ends)) == Some(&b'"') {
                        quoted = true;
                        return None;
                    }
                    ends[parsed] = split.next().unwrap_or(record.len()) as u8;
                    parsed += 1;
                }
                record.get(start_of(index, &ends)..usize::from(ends[index]))
            });
            if quoted {
                part.ids.clear();
                part.positions.clear();
                return false;
            }
            if matches {
                part.ids.push(part.start + i as u64);
                if keep_offsets {
                    part.positions.push(start + offset as u64);
                }
            }
        }
        true
    }
}

impl Scan<'_> {
    fn reader(&self) -> Result<Reader> {
        let raw = source(&self.doc.path, &self.doc.sample, &self.doc.backing)?;
        let (input, capacity): (Box<dyn Source>, usize) =
            if self.candidates.is_some_and(|c| c.positions.is_some()) {
                // When matches are spread a few pages apart, group more
                // neighbouring seeks into the same buffered read.
                let spacing = self.doc.size / self.len.max(1);
                let window = if (16 * 1024..128 * 1024).contains(&spacing) {
                    512 * 1024
                } else {
                    128 * 1024
                };
                (
                    Box::new(Window {
                        inner: BufReader::with_capacity(window, raw),
                        pos: 0,
                    }),
                    512,
                )
            } else {
                (raw, 128 * 1024)
            };
        Ok(Reader::new(input, &self.doc.delimiter, capacity))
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
            let keep_offsets = self.sorts.is_empty() && self.offset_budget.load(Relaxed) > 0;
            if let Some(p) = &mut projection {
                if p.scan(
                    self,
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
            if self.candidates.is_none() && !self.layout.live() {
                first_offset = self.doc.index.read().unwrap().offsets[(start / STEP) as usize];
                seek_record(&mut r, first_offset)?;
            }
            for k in start..end {
                if pending == 4096 {
                    self.progress(pending)?;
                    pending = 0;
                }
                pending += 1;
                let id = self.candidates.map_or(k, |base| base.ids[k as usize]);
                let physical = self.layout.source(id);
                let cached = self
                    .candidates
                    .and_then(|c| c.positions.as_ref())
                    .map(|pos| pos[k as usize])
                    .filter(|&o| o != u64::MAX);
                let direct = self.candidates.is_none() && !self.layout.live();
                let offset = if direct || cached.is_some() {
                    let offset = if let Some(offset) = cached {
                        if next != Some(physical) {
                            seek_record(&mut r, offset)?;
                        }
                        next = Some(physical + 1);
                        offset
                    } else if k == start {
                        first_offset
                    } else {
                        r.position().byte()
                    };
                    if !r.read_byte_record(&mut row).map_err(err)? {
                        return Err("El archivo ha cambiado mientras se leía.".into());
                    }
                    if self.doc.latin {
                        decode(&mut row, true)?;
                    }
                    if self.layout.live() || !self.edits.is_empty() {
                        Document::materialize(&mut row, self.edits, self.layout, physical);
                    }
                    offset
                } else {
                    self.doc.read_logical(
                        &mut r,
                        &mut next,
                        id,
                        &mut row,
                        self.layout,
                        self.edits,
                    )?;
                    u64::MAX
                };
                if !filter.matches(&row) {
                    continue;
                }
                if !self.sorts.is_empty() {
                    let key = self.doc.sort_key(&row, id, self.sorts, self.layout);
                    out.used += key.mem_bytes();
                    out.keys.push(key);
                    if out.used >= SORT_BYTES / self.workers {
                        out.runs.push(spill(&mut out.keys)?);
                        out.used = 0;
                    }
                } else {
                    part.ids.push(id);
                    if keep_offsets {
                        let pos = if offset != u64::MAX {
                            offset
                        } else {
                            self.doc
                                .index
                                .read()
                                .unwrap()
                                .offset(physical)
                                .unwrap_or(u64::MAX)
                        };
                        part.positions.push(pos);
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
        if !self.sorts.is_empty() {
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

    fn merge_batch(&self, batch: &[Run], mut emit: impl FnMut(Key) -> Result<()>) -> Result<()> {
        let mut readers = batch.iter().map(Run::open).collect::<Result<Vec<_>>>()?;
        let mut heap = BinaryHeap::new();
        for (i, run) in readers.iter_mut().enumerate() {
            if let Some(key) = run.read()? {
                heap.push(std::cmp::Reverse((key, i)));
            }
        }
        let mut processed = 0usize;
        while let Some(std::cmp::Reverse((key, i))) = heap.pop() {
            if processed.is_multiple_of(8192) {
                self.doc.active(self.token)?;
            }
            emit(key)?;
            processed += 1;
            if let Some(key) = readers[i].read()? {
                heap.push(std::cmp::Reverse((key, i)));
            }
        }
        Ok(())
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
            const FAN_IN: usize = 12;
            while runs.len() > FAN_IN {
                let mut next = Vec::new();
                while !runs.is_empty() {
                    let take = FAN_IN.min(runs.len());
                    if take == 1 {
                        next.push(runs.remove(0));
                        break;
                    }
                    let batch: Vec<_> = runs.drain(..take).collect();
                    let mut tmp = tempfile::NamedTempFile::new().map_err(err)?;
                    {
                        let mut out = BufWriter::with_capacity(128 * 1024, tmp.as_file_mut());
                        self.merge_batch(&batch, |key| write_key(&mut out, key))?;
                        out.flush().map_err(err)?;
                    }
                    next.push(Run {
                        path: tmp.into_temp_path(),
                        descs: batch[0].descs.clone(),
                        remain: batch.iter().map(|run| run.remain).sum(),
                    });
                }
                runs = next;
            }
            self.merge_batch(&runs, |key| {
                ids.push(key.id);
                Ok(())
            })?;
        }
        Ok(Matches {
            ids: Arc::new(ids),
            positions: None,
        })
    }
}

impl Document {
    pub fn query(&self, query: Query, sort: Option<Sort>) -> Result<Status> {
        self.query_multi(query, sort.into_iter().collect())
    }
    pub fn query_multi(&self, query: Query, sorts: Vec<Sort>) -> Result<Status> {
        let token = self.start();
        let (total, width, layout, edits) = {
            let h = self.history.lock().unwrap();
            let (total, width) = self.ready(&h)?;
            (total, width, h.layout.clone(), h.edits.clone())
        };
        self.check_source()?;
        let filter = filter::compile(&query, width)?;
        let mut dedup_sorts: Vec<Sort> = Vec::with_capacity(sorts.len());
        for s in sorts {
            if s.column >= width {
                return Err("Columna de ordenación no válida.".into());
            }
            if !dedup_sorts.iter().any(|existing| existing.column == s.column) {
                dedup_sorts.push(s);
            }
        }
        let sorts = dedup_sorts;
        if sorts.iter().any(|s| layout.is_numeric(s.column, &self.columns)) {
            self.ensure_grouping(|| self.active(token))?;
        }
        let empty = filter.is_empty() && sorts.is_empty();
        let (rows, execution) = if empty {
            (None, None)
        } else {
            let plan = self.view.read().unwrap().plan(&query, &sorts, total);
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
                    self.active(token)?;
                    let prefix = if candidates.is_none()
                        && sorts.is_empty()
                        && query.search.is_empty()
                        && !self.latin
                        && !self.delimiter.spaces
                    {
                        query
                            .groups
                            .iter()
                            .flat_map(|g| &g.rules)
                            .map(|r| {
                                if layout.default_at(r.column).is_some() {
                                    0
                                } else {
                                    layout.key(r.column) + 1
                                }
                            })
                            .max()
                            .filter(|&n| n <= 16)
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
                    let mut edited_rows = if prefix.is_some() {
                        edits.keys().copied().collect::<Vec<_>>()
                    } else {
                        vec![]
                    };
                    edited_rows.sort_unstable();
                    let scan = Scan {
                        layout: &layout,
                        edited_rows,
                        doc: self,
                        filter: &filter,
                        prefix,
                        edits: &edits,
                        sorts: &sorts,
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
                sorts: sorts.clone(),
                rows,
            });
        } else {
            view.ids = None;
        }
        view.duplicates = None;
        view.reusable = true;
        view.query = (!empty).then_some(query);
        view.filter = (!empty).then_some(filter);
        view.sorts = sorts;
        view.execution = execution;
        view.revision += 1;
        self.work.store(total, Relaxed);
        drop(view);
        Ok(self.status())
    }
}

impl Index {
    // At most STEP - 1 additions, even when a row splice shifts every block.
    fn offset(&self, id: u64) -> Option<u64> {
        if id >= self.total {
            return None;
        }
        let block = id / STEP;
        let mut offset = self.offsets[block as usize];
        if !id.is_multiple_of(STEP) {
            for &n in self.lengths.get((block * STEP) as usize..id as usize)? {
                if n == 0 {
                    return None;
                }
                offset += u64::from(n);
            }
        }
        Some(offset)
    }
}

#[test]
fn merge_many_runs_with_duplicate_sort_values() {
    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), "id,n\n1,2\n").unwrap();
    let doc = Document::open(Some(tmp.path().to_owned()), Format::default()).unwrap();
    let filter = filter::compile(&Query::default(), 2).unwrap();
    let scan = Scan {
        doc: &doc,
        filter: &filter,
        prefix: None,
        sorts: &[],
        edits: &Default::default(),
        layout: &Layout::default(),
        edited_rows: vec![],
        candidates: None,
        token: doc.start(),
        total: 150,
        len: 150,
        workers: 1,
        chunk: 1,
        cursor: AtomicU64::default(),
        completed: AtomicU64::default(),
        offset_budget: AtomicUsize::default(),
    };
    let mut out = Output::default();
    for id in (0..150).rev() {
        out.runs.push(
            spill(&mut vec![Key {
                id,
                parts: vec![KeyPart::new("x", false, false)],
            }])
            .unwrap(),
        );
    }
    let merged = scan.merge_sorted(&mut [out]).unwrap();
    assert_eq!(*merged.ids, (0..150).collect::<Vec<_>>());
}
