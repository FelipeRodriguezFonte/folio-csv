//! Exact shortcut for snapshots whose keys occupy the same indexed blocks.
//! No report is changed until every block and boundary has been verified.
use super::*;
use std::borrow::Cow;

const BATCH: u64 = 8192;
const MAX_REPLAY: usize = 8192;
type Pair = (u64, u64);
/// Folded key, position within the block and raw record.
type KeyedRow<'a> = (Cow<'a, [u8]>, usize, &'a [u8]);
struct Block {
    start: u64,
    first: Vec<u8>,
    last: Vec<u8>,
    changed: Vec<Pair>,
}

struct FileView<'a> {
    doc: &'a Document,
    column: usize,
}

fn fold_key<'a>(raw: &'a [u8], sensitive: bool) -> Option<Cow<'a, [u8]>> {
    if sensitive {
        return Some(Cow::Borrowed(raw));
    }
    if raw.is_ascii() {
        return if raw.iter().any(|b| b.is_ascii_uppercase()) {
            Some(Cow::Owned(raw.to_ascii_lowercase()))
        } else {
            Some(Cow::Borrowed(raw))
        };
    }
    Some(Cow::Owned(
        std::str::from_utf8(raw).ok()?.to_lowercase().into_bytes(),
    ))
}

impl FileView<'_> {
    fn open(&self) -> Result<Box<dyn Source>> {
        source(&self.doc.path, &self.doc.sample, &self.doc.backing)
    }

    fn load(
        &self,
        file: &mut dyn Source,
        start: u64,
        end: u64,
        buf: &mut Vec<u8>,
    ) -> Result<Option<Vec<u8>>> {
        let (offset, lengths) = {
            let ix = self.doc.index.read().unwrap();
            let Some(lengths) = ix.lengths.get(start as usize..end as usize) else {
                return Ok(None);
            };
            if lengths.contains(&0) {
                return Ok(None);
            }
            (ix.offsets[(start / STEP) as usize], lengths.to_vec())
        };
        buf.resize(lengths.iter().map(|&x| x as usize).sum(), 0);
        file.seek(SeekFrom::Start(offset)).map_err(err)?;
        file.read_exact(buf).map_err(err)?;
        if offset == 0 && buf.starts_with(b"\xef\xbb\xbf") {
            return Ok(None);
        }
        Ok(Some(lengths))
    }

    fn key<'a>(&self, raw: &'a [u8]) -> Option<&'a [u8]> {
        let mut fields = raw;
        while matches!(fields.first(), Some(b'\r' | b'\n')) {
            fields = &fields[1..];
        }
        let sep = self.doc.delimiter.raw[0];
        for _ in 0..self.column {
            if fields.first() == Some(&b'"') {
                return None;
            }
            fields = &fields[memchr::memchr(sep, fields)? + 1..];
        }
        if fields.first() == Some(&b'"') {
            return None;
        }
        let key = &fields[..memchr::memchr(sep, fields).unwrap_or(fields.len())];
        let key = key.strip_suffix(b"\n").unwrap_or(key);
        let key = key.strip_suffix(b"\r").unwrap_or(key);
        if key.is_empty()
            || (key[0] <= b' ' || !key[0].is_ascii())
                && std::str::from_utf8(key).ok()?.trim().is_empty()
        {
            return None;
        }
        Some(key)
    }

    fn rows<'a>(
        &self,
        buf: &'a [u8],
        lengths: &[u8],
        sensitive: bool,
    ) -> Option<Vec<KeyedRow<'a>>> {
        let mut rows = Vec::with_capacity(lengths.len());
        let mut offset = 0;
        for (i, &len) in lengths.iter().enumerate() {
            let end = offset + len as usize;
            let raw = &buf[offset..end];
            offset = end;
            let key = fold_key(self.key(raw)?, sensitive)?;
            rows.push((key, i, raw));
        }
        if !rows.windows(2).all(|p| p[0].0 < p[1].0) {
            rows.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            if rows.windows(2).any(|p| p[0].0 == p[1].0) {
                return None;
            }
        }
        Some(rows)
    }
}

fn eligible(a: &Input, b: &Input) -> bool {
    a.total == b.total
        && a.total >= BATCH
        && a.total <= MAX_LENGTH_BYTES as u64
        && a.keys.len() == 1
        && b.keys.len() == 1
        && !a.layout.live()
        && !b.layout.live()
        && a.edits.is_empty()
        && b.edits.is_empty()
        && !a.doc.latin
        && !b.doc.latin
        && a.doc.delimiter.simple()
        && b.doc.delimiter.simple()
        && a.doc.delimiter.raw == b.doc.delimiter.raw
}

pub(super) mod permutation;

pub(super) fn verify(
    a: &Input,
    b: &Input,
    job: &Job,
    compare: bool,
    sensitive: bool,
) -> Result<Option<Vec<Pair>>> {
    if !eligible(a, b) || (compare && a.columns != b.columns) {
        return Ok(None);
    }
    let total = a.total;
    let left = FileView {
        doc: a.doc,
        column: a.keys[0],
    };
    let right = FileView {
        doc: b.doc,
        column: b.keys[0],
    };
    // An ASCII alphabetic delimiter changes meaning when folded (e.g. 'X' vs 'x').
    let ascii_fold_safe = !left.doc.delimiter.raw[0].is_ascii_alphabetic();
    let cursor = AtomicU64::new(0);
    let stopped = AtomicBool::new(false);
    let replay = AtomicU64::new(0);
    let worker = || -> Result<Vec<Block>> {
        let (mut f, mut g) = (left.open()?, right.open()?);
        let (mut x, mut y) = (Vec::new(), Vec::new());
        let mut blocks = Vec::new();
        while !stopped.load(Relaxed) {
            job.check()?;
            let start = cursor.fetch_add(BATCH, Relaxed);
            if start >= total {
                break;
            }
            let end = (start + BATCH).min(total);
            let mut block = || -> Result<Option<Block>> {
                let Some(l) = left.load(&mut *f, start, end, &mut x)? else {
                    return Ok(None);
                };
                let Some(r) = right.load(&mut *g, start, end, &mut y)? else {
                    return Ok(None);
                };
                let Some(rows) = left.rows(&x, &l, sensitive) else {
                    return Ok(None);
                };
                let mut changed = Vec::new();
                if left.column != right.column || l != r || x != y {
                    let Some(other) = right.rows(&y, &r, sensitive) else {
                        return Ok(None);
                    };
                    for ((ka, i, ra), (kb, j, rb)) in rows.iter().zip(other) {
                        if ka != &kb {
                            return Ok(None);
                        }
                        if compare
                            && *ra != rb
                            && (sensitive || !ascii_fold_safe || !ra.eq_ignore_ascii_case(rb))
                        {
                            if replay.fetch_add(1, Relaxed) >= MAX_REPLAY as u64 {
                                return Ok(None);
                            }
                            changed.push((start + *i as u64, start + j as u64));
                        }
                    }
                }
                Ok(Some(Block {
                    start,
                    first: rows[0].0.as_ref().to_vec(),
                    last: rows.last().unwrap().0.as_ref().to_vec(),
                    changed,
                }))
            };
            let Some(block) = block()? else {
                stopped.store(true, Relaxed);
                break;
            };
            blocks.push(block);
            if compare {
                job.a.work.fetch_add(2 * (end - start), Relaxed);
            }
        }
        Ok(blocks)
    };
    let mut blocks = std::thread::scope(|s| -> Result<Vec<Block>> {
        let n = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(8)
            .min(total.div_ceil(BATCH) as usize);
        let mut handles = Vec::new();
        for _ in 0..n {
            handles.push(
                std::thread::Builder::new()
                    .spawn_scoped(s, worker)
                    .map_err(err)?,
            );
        }
        let mut blocks = Vec::new();
        for h in handles {
            blocks.extend(h.join().map_err(|_| "Error al verificar las claves.")??);
        }
        Ok(blocks)
    })?;
    job.check()?;
    if stopped.load(Relaxed) {
        return Ok(None);
    }
    blocks.sort_unstable_by_key(|b| b.start);
    if blocks.windows(2).any(|p| p[0].last >= p[1].first) {
        return Ok(None);
    }
    Ok(Some(blocks.into_iter().flat_map(|b| b.changed).collect()))
}
