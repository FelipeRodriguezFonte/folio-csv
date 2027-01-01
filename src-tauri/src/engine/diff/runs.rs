//! Stable external merge. Only one batch and a bounded number of open
//! streams are needed, even for an input consisting of one repeated key.
use super::*;
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use tempfile::{NamedTempFile, TempPath};

const RUN_BYTES: usize = 24 * 1024 * 1024;
const FAN_IN: usize = 12;

struct Head {
    row: ByteRecord,
    run: usize,
}

impl Ord for Head {
    fn cmp(&self, other: &Self) -> Ordering {
        // BinaryHeap is a max heap. The earlier run wins ties, including
        // after multiple merge passes over consecutive groups of runs.
        other
            .row
            .get(0)
            .cmp(&self.row.get(0))
            .then_with(|| other.run.cmp(&self.run))
    }
}
impl PartialOrd for Head {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Head {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Head {}

pub(super) struct Merge {
    heap: BinaryHeap<Head>,
    readers: Vec<csv::Reader<File>>,
    // Close readers before deleting their backing files on Windows.
    _paths: Vec<TempPath>,
}

impl Merge {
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
                heap.push(Head { row, run });
            }
            readers.push(reader);
        }
        Ok(Self {
            heap,
            readers,
            _paths: paths,
        })
    }

    pub(super) fn peek(&self) -> Option<&ByteRecord> {
        self.heap.peek().map(|h| &h.row)
    }

    pub(super) fn advance(&mut self) -> Result<()> {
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
        // A blank line is ignored by csv-core and protects a literal leading U+FEFF.
        std::io::Write::write_all(tmp.as_file_mut(), b"\n").map_err(err)?;
        let mut writer = csv::WriterBuilder::new()
            .buffer_capacity(128 * 1024)
            .from_writer(tmp.as_file_mut());
        write(&mut writer)?;
        writer.flush().map_err(err)?;
    }
    Ok(tmp.into_temp_path())
}

fn spill(rows: &mut Vec<ByteRecord>, job: &Job) -> Result<TempPath> {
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

fn consolidate(mut paths: Vec<TempPath>, job: &Job) -> Result<Merge> {
    while paths.len() > FAN_IN {
        let mut next = Vec::new();
        let mut iter = paths.into_iter();
        while iter.len() != 0 {
            let mut group = Merge::open(iter.by_ref().take(FAN_IN).collect())?;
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
    Merge::open(paths)
}

pub(super) fn sorted(input: &mut Input, sensitive: bool, job: &Job, base: u64) -> Result<Merge> {
    let mut batch = Vec::new();
    let mut bytes = 0;
    let mut paths = Vec::new();
    for i in 0..input.total {
        if i.is_multiple_of(2048) {
            job.progress(base + i)?;
        }
        let mut row = ByteRecord::new();
        input.read(i, sensitive, &mut row)?;
        // Allow room for ByteRecord's field offsets and geometric allocation.
        bytes += 128 + 2 * (row.as_slice().len() + row.len() * size_of::<usize>());
        batch.push(row);
        if bytes >= RUN_BYTES {
            paths.push(spill(&mut batch, job)?);
            bytes = 0;
        }
    }
    if !batch.is_empty() {
        paths.push(spill(&mut batch, job)?);
    }
    consolidate(paths, job)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_merge_keeps_equal_keys_in_order_through_multiple_passes() {
        let doc = Document::open(None, Format::default()).unwrap();
        let token = doc.start();
        let job = Job {
            a: &doc,
            b: &doc,
            token,
            other_token: token,
        };
        let mut paths = Vec::new();
        // Force two intermediate merges without generating gigabytes of input.
        let count = FAN_IN * FAN_IN + 1;
        for i in 0..count {
            let mut rows = vec![
                ByteRecord::from(vec!["z", "last"]),
                ByteRecord::from(vec!["same", &i.to_string()]),
                ByteRecord::from(vec!["", "first"]),
            ];
            paths.push(spill(&mut rows, &job).unwrap());
        }
        let mut merged = consolidate(paths, &job).unwrap();
        for i in 0..count * 3 {
            let row = merged.peek().unwrap();
            match i / count {
                0 => assert_eq!(text(row, 1), "first"),
                1 => assert_eq!(text(row, 1), (i - count).to_string()),
                _ => assert_eq!(text(row, 1), "last"),
            }
            merged.advance().unwrap();
        }
        assert!(merged.peek().is_none());
    }
}
