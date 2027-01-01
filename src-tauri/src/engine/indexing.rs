// Split only on verified record boundaries. Workers decode with the same CSV
// parser as paging. Each worker has at most one block queued and one in flight.
use super::*;
use memchr::{memchr_iter, memrchr2};
use std::sync::mpsc::{sync_channel, Receiver};

const BLOCK: usize = 2 * 1024 * 1024;
struct Block {
    start: u64,
    bytes: Vec<u8>,
}
struct Parsed {
    possible_groups: bool,
    bytes: Vec<u8>,
    start: u64,
    ends: Vec<u32>,
    width: usize,
}

// An unusual quote or a record longer than the block asks the caller to resume
// with the streaming reader. Embedded line breaks never become split points.
fn boundary(data: &[u8], sep: &[u8]) -> Option<usize> {
    let mut quoted = false;
    let mut outside = 0;
    let mut cut = None;
    let newline =
        |start: usize, end: usize| memrchr2(b'\r', b'\n', &data[start..end]).map(|k| start + k + 1);
    let valid = |b: u8| matches!(b, b'\r' | b'\n' | b'"');
    for at in memchr_iter(b'"', data) {
        if quoted {
            if data.get(at + 1).is_some_and(|&b| !valid(b)) && !data[at + 1..].starts_with(sep) {
                return None;
            }
            outside = at + 1;
        } else {
            if at > 0 && !valid(data[at - 1]) && !data[..at].ends_with(sep) {
                return None;
            }
            cut = newline(outside, at).or(cut);
        }
        quoted = !quoted;
    }
    if !quoted {
        cut = newline(outside, data.len()).or(cut);
    }
    cut
}
impl Document {
    fn parse_block(&self, block: Block) -> Result<Parsed> {
        // The extra LF guards against csv-core stripping an in-field U+FEFF.
        // A block ends between complete records. Validate the entire byte slice
        // once, before parsing, instead of rechecking every decoded field.
        if self.source_kind.is_none() && self.json_kind.is_none() && block.bytes.contains(&0) {
            return Err("El archivo contiene bytes nulos.".into());
        }
        if !self.latin && std::str::from_utf8(&block.bytes).is_err() {
            return Err("Hay texto que no es UTF-8. Reabre el archivo con Windows-1252.".into());
        }
        // A grouped field must contain at least two commas four bytes apart.
        // Blocks never split a record. With comma delimiters it must also be quoted.
        let possible_groups = (self.delimiter.raw != b"," || memchr::memchr(b'"', &block.bytes).is_some())
            && memchr_iter(b',', &block.bytes).any(|i| {
                block.bytes.get(i + 4) == Some(&b',')
                    && block.bytes[i + 1..i + 4].iter().all(u8::is_ascii_digit)
            });
        let (ends, width) = if self.delimiter.simple() {
            let mut row = ByteRecord::new();
            let mut ends = Vec::with_capacity(block.bytes.len() / 100);
            let mut width = 0;
            let DataReader::Csv(mut reader) = DataReader::new(&block.bytes[..], &self.delimiter, 65536)
            else {
                unreachable!();
            };
            while reader.read_byte_record(&mut row).map_err(err)? {
                width = width.max(row.len());
                ends.push((reader.position().byte() - 1) as u32);
            }
            (ends, width)
        } else {
            delimited::index_sequence_block(&block.bytes, &self.delimiter)
        };
        Ok(Parsed {
            possible_groups,
            bytes: block.bytes,
            start: block.start,
            ends,
            width,
        })
    }
    fn publish_block(&self, rx: &Receiver<Result<Parsed>>) -> Result<Vec<u8>> {
        let block = rx.recv().map_err(err)??;
        let mut ix = self.index.write().unwrap();
        ix.has_blocks = true;
        ix.possible_groups |= block.possible_groups;
        ix.width = ix.width.max(block.width);
        let mut previous = ix.bytes;
        let mut total = ix.total;
        for end in block.ends {
            let end = block.start + u64::from(end);
            if total.is_multiple_of(STEP) {
                ix.offsets.push(previous);
            }
            if ix.lengths.len() < MAX_LENGTH_BYTES {
                ix.lengths.push(u8::try_from(end - previous).unwrap_or(0));
            }
            previous = end;
            total += 1;
        }
        ix.bytes = previous;
        ix.total = total;
        Ok(block.bytes)
    }

    // Advance past a single un-splittable region (e.g., >2 MiB record or a stray
    // literal quote) using the streaming reader so parallel indexing can resume.
    fn step_sequential(&self, reader: &mut Reader, target: u64) -> Result<u64> {
        let mut row = ByteRecord::new();
        let (mut n, mut previous) = {
            let ix = self.index.read().unwrap();
            (ix.total, ix.bytes)
        };
        seek_record(reader, previous)?;
        let mut width = 0usize;
        let mut offsets = Vec::new();
        let mut grouping = Grouping::default();
        let mut new_lengths = Vec::new();
        let mut eof = false;
        let max_len_slots = MAX_LENGTH_BYTES.saturating_sub(self.index.read().unwrap().lengths.len());
        loop {
            if self.closed.load(Relaxed) {
                return Ok(self.size);
            }
            if !reader.read_byte_record(&mut row).map_err(err)? {
                eof = true;
                break;
            }
            if self.source_kind.is_none() && self.json_kind.is_none() && row.as_slice().contains(&0)
            {
                return Err("El archivo contiene bytes nulos.".into());
            }
            if n.is_multiple_of(STEP) {
                offsets.push(previous);
            }
            let end = reader.position().byte();
            if new_lengths.len() < max_len_slots {
                new_lengths.push(u8::try_from(end - previous).unwrap_or(0));
            }
            previous = end;
            n += 1;
            grouping.observe(&row);
            width = width.max(row.len());
            if !self.latin && std::str::from_utf8(row.as_slice()).is_err() {
                return Err(
                    "Hay texto que no es UTF-8. Reabre el archivo con Windows-1252.".into(),
                );
            }
            if end >= target {
                break;
            }
        }
        let mut ix = self.index.write().unwrap();
        ix.grouping.merge(grouping);
        ix.total = n;
        ix.width = ix.width.max(width);
        ix.offsets.append(&mut offsets);
        ix.lengths.append(&mut new_lengths);
        ix.bytes = if eof { self.size } else { previous };
        Ok(ix.bytes)
    }

    pub(super) fn parallel_index(&self, reader: &mut Reader) -> Result<bool> {
        let workers = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(10)
            .min((self.size / (BLOCK as u64)) as usize);
        if workers < 2 {
            return Ok(false);
        }
        let mut pos = reader.position().byte();
        std::thread::scope(|scope| -> Result<()> {
            let mut work = Vec::with_capacity(workers);
            for _ in 0..workers {
                let (tx, rx) = sync_channel::<Block>(1);
                let (done, out) = std::sync::mpsc::channel();
                std::thread::Builder::new()
                    .spawn_scoped(scope, move || {
                        while let Ok(block) = rx.recv() {
                            if self.closed.load(Relaxed)
                                || done.send(self.parse_block(block)).is_err()
                            {
                                break;
                            }
                        }
                    })
                    .map_err(err)?;
                work.push((tx, out));
            }
            let mut sent = 0;
            let mut received = 0;
            let mut fallbacks = 0usize;
            while pos < self.size && !self.closed.load(Relaxed) {
                // Reuse a completed worker's block. Only the small tail cut off
                // at the preceding record boundary needs to be initialized again.
                let mut bytes = if sent - received == workers * 2 {
                    let bytes = self.publish_block(&work[received % workers].1)?;
                    received += 1;
                    bytes
                } else {
                    Vec::new()
                };
                let length = (self.size - pos).min(BLOCK as u64) as usize;
                bytes.resize(length + 1, b'\n');
                reader.get_mut().seek(SeekFrom::Start(pos)).map_err(err)?;
                reader.get_mut().read_exact(&mut bytes[1..]).map_err(err)?;
                let length = if pos + length as u64 == self.size {
                    length
                } else if let Some(n) = boundary(&bytes[1..], &self.delimiter.raw) {
                    n
                } else {
                    while received < sent && !self.closed.load(Relaxed) {
                        self.publish_block(&work[received % workers].1)?;
                        received += 1;
                    }
                    if self.closed.load(Relaxed) || fallbacks >= 8 {
                        break;
                    }
                    fallbacks += 1;
                    pos = self.step_sequential(reader, pos + BLOCK as u64)?;
                    continue;
                };
                bytes.truncate(length + 1);
                work[sent % workers]
                    .0
                    .send(Block { start: pos, bytes })
                    .map_err(err)?;
                pos += length as u64;
                sent += 1;
            }
            while received < sent && !self.closed.load(Relaxed) {
                self.publish_block(&work[received % workers].1)?;
                received += 1;
            }
            Ok(())
        })?;
        if self.closed.load(Relaxed) {
            return Ok(true);
        }
        self.check_source()?;
        if pos == self.size {
            let mut ix = self.index.write().unwrap();
            ix.ready = true;
            ix.bytes = self.size;
            Ok(true)
        } else {
            let previous = self.index.read().unwrap().bytes;
            seek_record(reader, previous)?;
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_cut_after_complete_unquoted_records() {
        assert_eq!(boundary(b"a,b\n1,\"foo\nline", b","), Some(4));
        assert_eq!(boundary(b"a,\"foo\"\"x\ny\"\r\n1,2", b","), Some(14));
        assert_eq!(boundary(b"a,b\n1,un\"usual\n", b","), None);
        assert_eq!(boundary(b"\"multi\nline\"", b","), None);
    }
}
