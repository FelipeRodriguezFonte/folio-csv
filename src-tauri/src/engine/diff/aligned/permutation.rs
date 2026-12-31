//! Exact join for shuffled snapshots. Sort complete short keys once, then
//! retain only the original row and sort rank for each row in the second file.
use super::*;
use rayon::prelude::*;
use std::sync::atomic::AtomicU8;
use std::sync::Weak;

const ROWS: usize = BATCH as usize;
const MAX_CHANGES: usize = 100_000;
static MEMORY_JOB: Mutex<()> = Mutex::new(());

// Single bounded cache. Neither endpoint is kept alive by the correspondence.
static CACHE: Mutex<Option<Arc<Mapping>>> = Mutex::new(None);

pub(in crate::engine) fn invalidate(doc: &Document) {
    let index = Arc::downgrade(&doc.index);
    let removed = CACHE
        .lock()
        .unwrap()
        .take_if(|m| m.owner.ptr_eq(&index) || m.other.ptr_eq(&index));
    #[cfg(target_os = "macos")]
    let large = removed
        .as_ref()
        .is_some_and(|m| m.positions.len() >= 1_000_000);
    drop(removed);
    #[cfg(target_os = "macos")]
    if large {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut libc::c_void, goal: usize) -> usize;
        }
        // SAFETY: macOS defines NULL and zero as releasing unused pages in all zones.
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
}

struct Mapping {
    owner: Weak<RwLock<Index>>,
    other: Weak<RwLock<Index>>,
    columns: (usize, usize),
    sensitive: bool,
    case_folded_exact: bool,
    positions: Vec<(u32, u32)>,
}

fn budget() -> u64 {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        // SAFETY: sysconf reads scalar system properties without any pointers.
        let (pages, size) = unsafe {
            (
                libc::sysconf(libc::_SC_PHYS_PAGES),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        if pages > 0 && size > 0 {
            return ((pages as u64).saturating_mul(size as u64) / 8).min(3 << 30);
        }
    }
    512 << 20
}

#[derive(Clone, Copy, Default)]
struct Entry {
    key: [u8; 16],
    row: u32,
}

// Bit 0: ASCII uppercase A..=Z. Bit 1: ASCII lowercase a..=z or gap '['..='`'.
// Non-ASCII bytes set both bits so exact-case order is never assumed invariant.
const KEY_CASE_CLASS: [u8; 256] = {
    let mut table = [0u8; 256];
    let mut b = 0usize;
    while b < 256 {
        table[b] = if b >= b'A' as usize && b <= b'Z' as usize {
            1
        } else if b >= 91 && b <= b'z' as usize {
            2
        } else if b >= 128 {
            3
        } else {
            0
        };
        b += 1;
    }
    table
};

#[inline]
fn key_case_flags(key: &[u8]) -> u8 {
    let mut flags = 0u8;
    for &b in key {
        flags |= KEY_CASE_CLASS[b as usize];
    }
    flags
}

// Exact-case sort order equals case-folded sort order when every non-zero key byte is ASCII
// and either no byte is in a..=z or '['..='`', or no byte is in A..=Z.
#[inline]
fn case_flags_order_invariant(flags: u8) -> bool {
    (flags & 3) != 3
}

fn sorted(
    view: &FileView,
    n: usize,
    job: &Job,
    sensitive: bool,
    track_case: bool,
) -> Result<Option<(Vec<Entry>, bool)>> {
    let mut entries = Vec::new();
    if entries.try_reserve_exact(n).is_err() {
        return Ok(None);
    }
    entries.resize(n, Entry::default());
    let case_flags = AtomicU8::new(0);
    let valid = entries
        .par_chunks_mut(ROWS)
        .enumerate()
        .map(|(block, chunk)| -> Result<bool> {
            job.check()?;
            let start = block * ROWS;
            let mut bytes = Vec::new();
            let Some(lengths) = view.load(
                &mut *view.open()?,
                start as u64,
                (start + chunk.len()) as u64,
                &mut bytes,
            )?
            else {
                return Ok(false);
            };
            let mut at = 0;
            let mut chunk_flags = 0u8;
            for (i, (entry, len)) in chunk.iter_mut().zip(lengths).enumerate() {
                let end = at + len as usize;
                let Some(key) = view.key(&bytes[at..end]) else {
                    return Ok(false);
                };
                // No truncation or fingerprints. Exclude NUL to make padding injective.
                if sensitive || key.is_ascii() {
                    if key.len() > entry.key.len() || key.contains(&0) {
                        return Ok(false);
                    }
                    entry.key[..key.len()].copy_from_slice(key);
                    if track_case && chunk_flags != 3 {
                        chunk_flags |= key_case_flags(key);
                    } else if !sensitive {
                        entry.key[..key.len()].make_ascii_lowercase();
                    }
                } else {
                    let Ok(text) = std::str::from_utf8(key) else {
                        return Ok(false);
                    };
                    let folded = text.to_lowercase();
                    let raw = folded.as_bytes();
                    if raw.len() > entry.key.len() || raw.contains(&0) {
                        return Ok(false);
                    }
                    entry.key[..raw.len()].copy_from_slice(raw);
                }
                entry.row = (start + i) as u32;
                at = end;
            }
            if track_case && chunk_flags != 0 {
                case_flags.fetch_or(chunk_flags, Relaxed);
            }
            Ok(true)
        })
        .try_reduce(|| true, |x, y| Ok(x && y))?;
    if !valid {
        return Ok(None);
    }
    job.check()?;
    if !entries.par_windows(2).all(|p| p[0].key < p[1].key) {
        entries.par_sort_unstable_by(|x, y| x.key.cmp(&y.key));
    }
    job.check()?;
    let case_folded_exact = !sensitive || (track_case && case_flags_order_invariant(case_flags.load(Relaxed)));
    Ok(Some((entries, case_folded_exact)))
}

fn build(a: &Input, b: &Input, job: &Job, sensitive: bool) -> Result<Option<Arc<Mapping>>> {
    if !eligible(a, b) || a.total * 48 > budget() {
        return Ok(None);
    }
    let Ok(_guard) = MEMORY_JOB.try_lock() else {
        return Ok(None);
    };
    let n = a.total as usize;
    let columns = (a.keys[0], b.keys[0]);
    let other = Arc::downgrade(&b.doc.index);
    let (left, right) = rayon::join(
        || {
            sorted(
                &FileView {
                    doc: job.a,
                    column: columns.0,
                },
                n,
                job,
                sensitive,
                sensitive,
            )
        },
        || {
            sorted(
                &FileView {
                    doc: job.b,
                    column: columns.1,
                },
                n,
                job,
                sensitive,
                false,
            )
        },
    );
    let (Some((left, case_folded_exact)), Some((right, _))) = (left?, right?) else {
        return Ok(None);
    };
    if !left.par_iter().zip(&right).all(|(x, y)| x.key == y.key)
        || !left.par_windows(2).all(|p| p[0].key != p[1].key)
    {
        return Ok(None);
    }
    let mut positions = Vec::new();
    if positions.try_reserve_exact(n).is_err() {
        return Ok(None);
    }
    positions.resize(n, (0, 0));
    for (rank, (x, y)) in left.iter().zip(&right).enumerate() {
        if rank.is_multiple_of(ROWS) {
            job.check()?;
        }
        positions[y.row as usize] = (x.row, rank as u32);
    }
    let mapping = Arc::new(Mapping {
        owner: Arc::downgrade(&a.doc.index),
        other,
        columns,
        sensitive,
        case_folded_exact,
        positions,
    });
    let mut slot = CACHE.lock().unwrap();
    job.check()?;
    *slot = Some(mapping.clone());
    Ok(Some(mapping))
}

pub(in crate::engine::diff) fn detect(a: &Input, b: &Input, job: &Job) -> Result<bool> {
    Ok(build(a, b, job, true)?.is_some())
}

struct Records {
    data: Vec<u8>,
    ends: Vec<u32>,
}

pub(in crate::engine::diff) fn compare(
    a: &Input,
    b: &Input,
    job: &Job,
    sensitive: bool,
) -> Result<Option<Vec<Pair>>> {
    if !eligible(a, b) || a.columns != b.columns {
        return Ok(None);
    }
    let owner = Arc::downgrade(&a.doc.index);
    let other = Arc::downgrade(&b.doc.index);
    let cached = {
        let cache = CACHE.lock().unwrap();
        cache
            .as_ref()
            .filter(|m| {
                m.owner.ptr_eq(&owner)
                    && m.other.ptr_eq(&other)
                    && m.columns == (a.keys[0], b.keys[0])
                    && (m.sensitive == sensitive || (!sensitive && m.case_folded_exact))
            })
            .cloned()
    };
    let mapping = match cached {
        Some(m) => m,
        None => match build(a, b, job, sensitive)? {
            Some(m) => m,
            None => return Ok(None),
        },
    };

    let Ok(_guard) = MEMORY_JOB.try_lock() else {
        return Ok(None);
    };
    let total = a.total;
    let blocks = total.div_ceil(BATCH) as usize;
    // Keep only a window of A resident. Re-scan B once per window. The
    // sorted correspondence ensures each pair is checked in exactly one pass.
    let available = budget()
        .saturating_sub(total * 8 + (64 << 20))
        // Keep four passes for typical 5 GB inputs while limiting the resident window.
        .min(1280 << 20);
    if available < BATCH * 260 {
        return Ok(None);
    }
    let mut changed = Vec::new();
    let mut first = 0;
    let count = AtomicU64::new(0);
    while first < blocks {
        let last = {
            let ix = job.a.index.read().unwrap();
            let offset = |i: usize| {
                if i == blocks {
                    ix.bytes
                } else {
                    ix.offsets[i * ROWS / STEP as usize]
                }
            };
            let mut last = first + 1;
            while last < blocks
                && offset(last + 1) - offset(first) + ((last + 1 - first) as u64 * BATCH * 4)
                    <= available
            {
                last += 1;
            }
            last
        };
        changed.extend(compare_window(job, &mapping, first..last, &count, sensitive)?);
        if count.load(Relaxed) > MAX_CHANGES as u64 {
            return Ok(None);
        }
        first = last;
    }
    changed.sort_unstable_by_key(|x| x.0);
    Ok(Some(changed.into_iter().map(|x| x.1).collect()))
}

fn compare_window(
    job: &Job,
    mapping: &Mapping,
    window: std::ops::Range<usize>,
    count: &AtomicU64,
    sensitive: bool,
) -> Result<Vec<(u32, Pair)>> {
    let total = mapping.positions.len() as u64;
    let left = FileView {
        doc: job.a,
        column: mapping.columns.0,
    };
    let right = FileView {
        doc: job.b,
        column: mapping.columns.1,
    };
    // An ASCII alphabetic delimiter changes meaning when folded (e.g. 'X' vs 'x').
    let ascii_fold_safe = !left.doc.delimiter.raw[0].is_ascii_alphabetic();
    let fold_ascii = !sensitive && ascii_fold_safe;
    // Read one side into memory. Stream the other in indexed blocks, comparing
    // raw bytes exactly. Replay only mismatches through the normal CSV reader.
    let records = window
        .clone()
        .into_par_iter()
        .map(|i| -> Result<Records> {
            job.check()?;
            let start = i as u64 * BATCH;
            let mut data = Vec::new();
            let lengths = left
                .load(
                    &mut *left.open()?,
                    start,
                    (start + BATCH).min(total),
                    &mut data,
                )?
                .ok_or("El índice de filas ha cambiado.")?;
            let mut ends = Vec::with_capacity(lengths.len() + 1);
            let mut end = 0;
            ends.push(end);
            for len in lengths {
                end += u32::from(len);
                ends.push(end);
            }
            job.a.work.fetch_add(2 * (ends.len() - 1) as u64, Relaxed);
            Ok(Records { data, ends })
        })
        .collect::<Result<Vec<_>>>()?;
    mapping
        .positions
        .par_chunks(ROWS)
        .enumerate()
        .map(|(block, chunk)| -> Result<Vec<(u32, Pair)>> {
            job.check()?;
            let start = block * ROWS;
            let mut data = Vec::new();
            let mut changes = Vec::new();
            if count.load(Relaxed) > MAX_CHANGES as u64 {
                return Ok(changes);
            }
            let lengths = right
                .load(
                    &mut *right.open()?,
                    start as u64,
                    (start + chunk.len()) as u64,
                    &mut data,
                )?
                .ok_or("El índice de filas ha cambiado.")?;
            let mut at = 0;
            let mut checked = 0;
            if fold_ascii {
                for (j, (&(row, rank), len)) in chunk.iter().zip(lengths).enumerate() {
                    let end = at + len as usize;
                    let block = row as usize / ROWS;
                    if !window.contains(&block) {
                        at = end;
                        continue;
                    }
                    checked += 1;
                    let record = &records[block - window.start];
                    let i = row as usize % ROWS;
                    let raw = &record.data[record.ends[i] as usize..record.ends[i + 1] as usize];
                    let other = &data[at..end];
                    if raw != other && !raw.eq_ignore_ascii_case(other) {
                        if count.fetch_add(1, Relaxed) >= MAX_CHANGES as u64 {
                            break;
                        }
                        changes.push((rank, (row as u64, (start + j) as u64)));
                    }
                    at = end;
                }
            } else {
                for (j, (&(row, rank), len)) in chunk.iter().zip(lengths).enumerate() {
                    let end = at + len as usize;
                    let block = row as usize / ROWS;
                    if !window.contains(&block) {
                        at = end;
                        continue;
                    }
                    checked += 1;
                    let record = &records[block - window.start];
                    let i = row as usize % ROWS;
                    let raw = &record.data[record.ends[i] as usize..record.ends[i + 1] as usize];
                    if raw != &data[at..end] {
                        if count.fetch_add(1, Relaxed) >= MAX_CHANGES as u64 {
                            break;
                        }
                        changes.push((rank, (row as u64, (start + j) as u64)));
                    }
                    at = end;
                }
            }
            job.a.work.fetch_add(2 * checked, Relaxed);
            Ok(changes)
        })
        .try_reduce(Vec::new, |mut x, mut y| {
            x.append(&mut y);
            Ok(x)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closing_either_side_or_switching_to_an_ineligible_file_releases_mapping() {
        let open = || Document::open(None, Default::default()).unwrap();
        let a = open();
        let b = open();
        let c = open();
        let seed = || {
            let entry = Arc::new(Mapping {
                owner: Arc::downgrade(&a.index),
                other: Arc::downgrade(&b.index),
                columns: (0, 0),
                sensitive: true,
                case_folded_exact: false,
                positions: vec![(0, 0)],
            });
            let probe = Arc::downgrade(&entry);
            *CACHE.lock().unwrap() = Some(entry);
            probe
        };
        let probe = seed();
        let _ = a.detect_diff_key(&c);
        assert!(probe.upgrade().is_none());
        let probe = seed();
        let _ = c.detect_diff_key(&b);
        assert!(probe.upgrade().is_none());
        let probe = seed();
        b.close();
        assert!(probe.upgrade().is_none());
        let probe = seed();
        a.close();
        assert!(probe.upgrade().is_none());
    }

    #[test]
    fn case_folded_order_invariance_rejects_mixed_case_and_ascii_gap() {
        let is_invariant = |keys: &[&str]| {
            let flags = keys.iter().fold(0u8, |acc, k| acc | key_case_flags(k.as_bytes()));
            case_flags_order_invariant(flags)
        };
        assert!(is_invariant(&["PED-0001", "PED-0002"]));
        assert!(is_invariant(&["ped-0001", "ped-0002"]));
        assert!(is_invariant(&["ped_0001", "ped_0002"]));
        assert!(is_invariant(&["PED@0001", "PED@0002"]));
        assert!(is_invariant(&["ped{0001", "ped{0002"]));
        assert!(!is_invariant(&["PED[0001", "PED`0002"]));
        assert!(!is_invariant(&["PED_0001", "PED_0002"]));
        assert!(!is_invariant(&["ABC", "abc"]));
        assert!(!is_invariant(&["CÁDIZ", "MADRID"]));
        assert!(!is_invariant(&["[", "A"]));
        assert!(!is_invariant(&["`", "Z"]));
        assert!(is_invariant(&["@", "A", "Z"]));
        assert!(is_invariant(&["{", "a", "z"]));
    }
}
