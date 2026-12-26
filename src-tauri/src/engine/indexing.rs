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
    start: u64,
    ends: Vec<u32>,
    width: usize,
}

// An unusual quote or a record longer than the block asks the caller to resume
// with the streaming reader. Embedded line breaks never become split points.
fn boundary(data: &[u8], sep: u8) -> Option<usize> {
    let mut quoted = false;
    let mut outside = 0;
    let mut cut = None;
    let newline =
        |start: usize, end: usize| memrchr2(b'\r', b'\n', &data[start..end]).map(|k| start + k + 1);
    let valid = |b: u8| b == sep || matches!(b, b'\r' | b'\n' | b'"');
    for at in memchr_iter(b'"', data) {
        if quoted {
            if data.get(at + 1).is_some_and(|&b| !valid(b)) {
                return None;
            }
            outside = at + 1;
        } else {
            if at > 0 && !valid(data[at - 1]) {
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
        let mut reader = ReaderBuilder::new()
            .delimiter(self.sep)
            .has_headers(false)
            .flexible(true)
            .buffer_capacity(65536)
            .from_reader(&block.bytes[..]);
        let mut row = ByteRecord::new();
        let mut ends = Vec::with_capacity(block.bytes.len() / 100);
        let mut width = 0;
        while reader.read_byte_record(&mut row).map_err(err)? {
            if !self.latin && std::str::from_utf8(row.as_slice()).is_err() {
                return Err(
                    "Hay texto que no es UTF-8. Reabre el archivo con Windows-1252.".into(),
                );
            }
            width = width.max(row.len());
            ends.push((reader.position().byte() - 1) as u32);
        }
        Ok(Parsed {
            start: block.start,
            ends,
            width,
        })
    }
    fn publish_block(&self, rx: &Receiver<Result<Parsed>>) -> Result<()> {
        let block = rx.recv().map_err(err)??;
        let mut ix = self.index.write().unwrap();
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
        Ok(())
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
            while pos < self.size && !self.closed.load(Relaxed) {
                if sent - received == workers * 2 {
                    self.publish_block(&work[received % workers].1)?;
                    received += 1;
                }
                let length = (self.size - pos).min(BLOCK as u64) as usize;
                let mut bytes = vec![b'\n'; length + 1];
                reader.get_mut().seek(SeekFrom::Start(pos)).map_err(err)?;
                reader.get_mut().read_exact(&mut bytes[1..]).map_err(err)?;
                let length = if pos + length as u64 == self.size {
                    length
                } else if let Some(n) = boundary(&bytes[1..], self.sep) {
                    n
                } else {
                    break;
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
        assert_eq!(boundary(b"a,b\n1,\"foo\nline", b','), Some(4));
        assert_eq!(boundary(b"a,\"foo\"\"x\ny\"\r\n1,2", b','), Some(14));
        assert_eq!(boundary(b"a,b\n1,un\"usual\n", b','), None);
        assert_eq!(boundary(b"\"multi\nline\"", b','), None);
    }
}
