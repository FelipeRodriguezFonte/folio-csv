//! Exact join for shuffled snapshots. Sort complete short keys once, then
//! retain only the original row and sort rank for each row in the second file.
use super::*;
use rayon::prelude::*;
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

fn sorted(view: &FileView, n: usize, job: &Job) -> Result<Option<Vec<Entry>>> {
    let mut entries = Vec::new();
    if entries.try_reserve_exact(n).is_err() {
        return Ok(None);
    }
    entries.resize(n, Entry::default());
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
            for (i, (entry, len)) in chunk.iter_mut().zip(lengths).enumerate() {
                let end = at + len as usize;
                let Some(key) = view.key(&bytes[at..end]) else {
                    return Ok(false);
                };
                // No truncation or fingerprints. Exclude NUL to make padding injective.
                if key.len() > entry.key.len() || key.contains(&0) {
                    return Ok(false);
                }
                entry.key[..key.len()].copy_from_slice(key);
                entry.row = (start + i) as u32;
                at = end;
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
    Ok(Some(entries))
}

pub(in crate::engine::diff) fn detect(a: &Input, b: &Input, job: &Job) -> Result<bool> {
    if !eligible(a, b) || a.total * 48 > budget() {
        return Ok(false);
    }
    let Ok(_guard) = MEMORY_JOB.try_lock() else {
        return Ok(false);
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
            )
        },
    );
    let (Some(left), Some(right)) = (left?, right?) else {
        return Ok(false);
    };
    if !left.par_iter().zip(&right).all(|(x, y)| x.key == y.key)
        || !left.par_windows(2).all(|p| p[0].key != p[1].key)
    {
        return Ok(false);
    }
    let mut positions = Vec::new();
    if positions.try_reserve_exact(n).is_err() {
        return Ok(false);
    }
    positions.resize(n, (0, 0));
    for (rank, (x, y)) in left.iter().zip(&right).enumerate() {
        if rank.is_multiple_of(ROWS) {
            job.check()?;
        }
        positions[y.row as usize] = (x.row, rank as u32);
    }
    let mut slot = CACHE.lock().unwrap();
    job.check()?;
    *slot = Some(Arc::new(Mapping {
        owner: Arc::downgrade(&a.doc.index),
        other,
        columns,
        positions,
    }));
    Ok(true)
}

struct Records {
    data: Vec<u8>,
    ends: Vec<u32>,
}

pub(in crate::engine::diff) fn compare(
    a: &Input,
    b: &Input,
    job: &Job,
) -> Result<Option<Vec<Pair>>> {
    if !eligible(a, b) || a.columns != b.columns {
        return Ok(None);
    }
    let other = Arc::downgrade(&b.doc.index);
    let cache = CACHE.lock().unwrap();
    if !cache.as_ref().is_some_and(|m| {
        m.owner.ptr_eq(&Arc::downgrade(&a.doc.index))
            && m.other.ptr_eq(&other)
            && m.columns == (a.keys[0], b.keys[0])
    }) {
        return Ok(None);
    }
    let mapping = cache.as_ref().unwrap().clone();
    drop(cache);

    let Ok(_guard) = MEMORY_JOB.try_lock() else {
        return Ok(None);
    };
    let total = a.total;
    let blocks = total.div_ceil(BATCH) as usize;
    // Keep only a window of A resident. Re-scan B once per window. The
    // sorted correspondence ensures each pair is checked in exactly one pass.
    let available = budget()
        .saturating_sub(total * 8 + (64 << 20))
        .min(1536 << 20);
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
        changed.extend(compare_window(job, &mapping, first..last, &count)?);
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
}
