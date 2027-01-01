// Parallel, bounded-memory column statistics over the active view.
use super::*;

const MAX_THREADS: usize = 12;
pub(super) const UNIQUE_CAP: usize = 100_000;
const TOP_LIMIT: usize = 5;

#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ColumnStats {
    pub column: usize,
    pub total: u64,
    pub filtered: bool,
    pub non_empty: u64,
    pub empty: u64,
    pub unique: u64,
    pub unique_capped: bool,
    pub numeric_count: u64,
    pub sum: Option<f64>,
    pub avg: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub top: Vec<(String, u64)>,
}

#[derive(Default)]
struct Acc {
    non_empty: u64,
    empty: u64,
    grouped: bool,
    numeric_count: u64,
    sum: AggregateSum,
    min: Option<f64>,
    max: Option<f64>,
    counts: HashMap<String, u64>,
    capped: bool,
}

impl Acc {
    fn observe(&mut self, value: &str) {
        if value.is_empty() {
            self.empty += 1;
            return;
        }
        self.non_empty += 1;
        let n = if self.grouped {
            filter::grouped_number(value).or_else(|| number(value))
        } else {
            number(value)
        };
        self.observe_number(n);
        if !self.capped {
            if let Some(c) = self.counts.get_mut(value) {
                *c += 1;
            } else if self.counts.len() < UNIQUE_CAP {
                self.counts.insert(value.to_owned(), 1);
            } else {
                self.capped = true;
                self.counts.clear();
                self.counts.shrink_to_fit();
            }
        }
    }

    fn observe_number(&mut self, n: Option<f64>) {
        if let Some(n) = n {
            self.numeric_count += 1;
            self.sum.add(n);
            self.min = Some(self.min.map_or(n, |m| m.min(n)));
            self.max = Some(self.max.map_or(n, |m| m.max(n)));
        }
    }

    fn merge(&mut self, other: Acc) {
        self.non_empty += other.non_empty;
        self.empty += other.empty;
        self.numeric_count += other.numeric_count;
        self.sum.merge(other.sum);
        if let Some(n) = other.min {
            self.min = Some(self.min.map_or(n, |m| m.min(n)));
        }
        if let Some(n) = other.max {
            self.max = Some(self.max.map_or(n, |m| m.max(n)));
        }
        if other.capped {
            self.capped = true;
            self.counts.clear();
        } else if !self.capped {
            for (k, v) in other.counts {
                if let Some(c) = self.counts.get_mut(&k) {
                    *c += v;
                } else if self.counts.len() < UNIQUE_CAP {
                    self.counts.insert(k, v);
                } else {
                    self.capped = true;
                    self.counts.clear();
                    break;
                }
            }
        }
    }
}

impl Document {
    pub fn stats(&self, column: usize) -> Result<ColumnStats> {
        let token = self.start();
        let (total, width, layout, edits, ids) = {
            let h = self.history.lock().unwrap();
            let (total, width) = self.ready(&h)?;
            let v = self.view.read().unwrap();
            (
                total,
                width,
                h.layout.clone(),
                h.edits.clone(),
                v.visible_ids().cloned(),
            )
        };
        if column >= width {
            return Err("Columna no válida.".into());
        }
        self.check_source()?;
        let filtered = ids.is_some();
        let len = ids.as_ref().map_or(total, |v| v.len() as u64);
        if len == 0 {
            self.work.store(total, Relaxed);
            return Ok(ColumnStats {
                column,
                total: 0,
                filtered,
                non_empty: 0,
                empty: 0,
                unique: 0,
                unique_capped: false,
                numeric_count: 0,
                sum: None,
                avg: None,
                min: None,
                max: None,
                top: Vec::new(),
            });
        }
        // Fast path for added columns with a uniform default and no edits.
        let key = layout.key(column);
        if let Some(default_bytes) = layout.default_at(column) {
            let has_override = edits.values().any(|m| m.contains_key(&key))
                || layout.has_inserted_override(key);
            if !has_override {
                let value = std::str::from_utf8(default_bytes).unwrap_or_default();
                let mut acc = Acc::default();
                if value.is_empty() {
                    acc.empty = len;
                } else {
                    acc.non_empty = len;
                    if let Some(n) = number(value) {
                        acc.numeric_count = len;
                        acc.sum.repeat(n, len);
                        acc.min = Some(n);
                        acc.max = Some(n);
                    }
                    acc.counts.insert(value.to_owned(), len);
                }
                self.work.store(total, Relaxed);
                return Ok(finalize_stats(column, len, filtered, acc));
            }
        }

        self.ensure_grouping(|| self.active(token))?;
        let can_project = ids.is_none()
            && !self.latin
            && !self.delimiter.spaces
            && !layout.live()
            && edits.is_empty()
            && column < 16;
        let chunk: u64 = if ids.is_some() {
            4096
        } else if can_project {
            8192
        } else {
            65536
        };
        let workers = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(MAX_THREADS)
            .min(len.div_ceil(chunk).max(1) as usize);
        let cursor = AtomicU64::default();
        let completed = AtomicU64::default();

        let run_worker = || -> Result<Acc> {
            let mut acc = Acc { grouped: self.grouped(key), ..Default::default() };
            let mut r = Reader::new(
                source(&self.path, &self.sample, &self.backing)?,
                &self.delimiter,
                128 * 1024,
            );
            let mut row = ByteRecord::new();
            let mut buf = Vec::new();
            let mut next = None;
            let mut pending = 0u64;
            loop {
                let start = cursor.fetch_add(chunk, Relaxed);
                if start >= len {
                    break;
                }
                self.active(token)?;
                let end = (start + chunk).min(len);
                if can_project
                    && self.project_stats_chunk(
                        r.get_mut().as_mut(),
                        &mut buf,
                        &mut acc,
                        start,
                        end,
                        column,
                    )?
                {
                    let done = completed.fetch_add(end - start, Relaxed) + (end - start);
                    let scaled =
                        (u128::from(done) * u128::from(total) / u128::from(len)) as u64;
                    self.work.fetch_max(scaled, Relaxed);
                    continue;
                }
                if ids.is_none() && !layout.live() {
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
                    let id = ids.as_ref().map_or(k, |v| v[k as usize]);
                    self.read_logical(&mut r, &mut next, id, &mut row, &layout, &edits)?;
                    acc.observe(text(&row, column));
                }
            }
            if pending > 0 {
                self.active(token)?;
                let done = completed.fetch_add(pending, Relaxed) + pending;
                let scaled = (u128::from(done) * u128::from(total) / u128::from(len)) as u64;
                self.work.fetch_max(scaled, Relaxed);
            }
            Ok(acc)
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
                            .map_err(|_| "Error en el hilo de estadísticas.".to_owned())?
                    })
                    .collect::<Result<Vec<_>>>()
            })?
        };
        self.active(token)?;
        self.check_source()?;
        let mut merged = Acc::default();
        for out in outputs {
            merged.merge(out);
        }
        self.work.store(total, Relaxed);
        Ok(finalize_stats(column, len, filtered, merged))
    }

    fn project_stats_chunk(
        &self,
        input: &mut dyn Source,
        buf: &mut Vec<u8>,
        acc: &mut Acc,
        start: u64,
        end: u64,
        column: usize,
    ) -> Result<bool> {
        let (byte_start, size, lengths) = {
            let ix = self.index.read().unwrap();
            let Some(slice) = ix.lengths.get(start as usize..end as usize) else {
                return Ok(false);
            };
            if slice.contains(&0) {
                return Ok(false);
            }
            let Some(&offset) = ix.offsets.get((start / STEP) as usize) else {
                return Ok(false);
            };
            let size = slice.iter().map(|&l| usize::from(l)).sum::<usize>();
            (offset, size, slice.to_vec())
        };
        buf.resize(size, 0);
        input.seek(SeekFrom::Start(byte_start)).map_err(err)?;
        input.read_exact(buf).map_err(err)?;
        if byte_start == 0 && buf.starts_with(b"\xef\xbb\xbf") {
            return Ok(false);
        }
        let mut local = Acc { grouped: acc.grouped, ..Default::default() };
        let sep_len = self.delimiter.raw.len();
        let mut pos = 0usize;
        for &length in &lengths {
            let offset = pos;
            pos += usize::from(length);
            let mut record = &buf[offset..pos];
            while matches!(record.first(), Some(b'\r' | b'\n')) {
                record = &record[1..];
            }
            while matches!(record.last(), Some(b'\r' | b'\n')) {
                record = &record[..record.len() - 1];
            }
            let field = if sep_len == 1 {
                extract_field(record, column, 1, memchr::memchr_iter(self.delimiter.raw[0], record))
            } else {
                extract_field(record, column, sep_len, self.delimiter.finder.find_iter(record))
            };
            let Some(bytes) = field else {
                return Ok(false);
            };
            let Ok(value) = std::str::from_utf8(bytes) else {
                return Ok(false);
            };
            local.observe(value);
        }
        acc.merge(local);
        Ok(true)
    }
}

#[inline(always)]
fn extract_field(
    record: &[u8],
    column: usize,
    sep_len: usize,
    mut split: impl Iterator<Item = usize>,
) -> Option<&[u8]> {
    let mut field_start = 0usize;
    for col in 0..=column {
        if record.get(field_start) == Some(&b'"') {
            return None;
        }
        let field_end = split.next().unwrap_or(record.len());
        if col == column {
            return Some(record.get(field_start..field_end).unwrap_or_default());
        }
        field_start = field_end + sep_len;
        if field_start > record.len() {
            return Some(b"");
        }
    }
    Some(b"")
}

fn finalize_stats(column: usize, total: u64, filtered: bool, acc: Acc) -> ColumnStats {
    let (unique, top) = if acc.capped {
        (UNIQUE_CAP as u64, Vec::new())
    } else {
        let unique = acc.counts.len() as u64;
        let mut pairs: Vec<_> = acc.counts.into_iter().collect();
        pairs.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        pairs.truncate(TOP_LIMIT);
        (unique, pairs)
    };
    let sum = acc.sum.result(acc.numeric_count, false);
    let avg = acc.sum.result(acc.numeric_count, true);
    ColumnStats {
        column,
        total,
        filtered,
        non_empty: acc.non_empty,
        empty: acc.empty,
        unique,
        unique_capped: acc.capped,
        numeric_count: acc.numeric_count,
        sum,
        avg,
        min: acc.min,
        max: acc.max,
        top,
    }
}
