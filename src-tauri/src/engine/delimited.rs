// Single-byte delimiters use csv-core throughout. Sequences and runs of spaces
// need a separate parser that also reports offsets in the original file.
use super::*;
use memchr::{memchr, memchr2, memmem};
use std::io::{BufRead, BufReader};

pub(super) const SAMPLE_BYTES: usize = 128 * 1024;
#[derive(Clone)]
pub(super) struct Delimiter {
    pub(super) text: String,
    pub(super) raw: Vec<u8>,
    pub(super) spaces: bool,
}
impl Delimiter {
    pub(super) fn simple(&self) -> bool {
        !self.spaces && self.raw.len() == 1
    }
    pub(super) fn resolve(bytes: &[u8], format: &Format) -> Result<(Self, bool)> {
        if bytes.contains(&0) {
            return Err(
                "El archivo parece binario o UTF-16. Usa CSV en UTF-8 o Windows-1252.".into(),
            );
        }
        let latin = match format.encoding.as_deref() {
            Some("Windows-1252") => true,
            Some("UTF-8") => false,
            _ => std::str::from_utf8(bytes).is_err_and(|e| e.error_len().is_some()),
        };
        let (text, spaces) = match format.separator.as_deref() {
            None => detect(bytes),
            Some(s) => (s.to_string(), format.collapse_spaces),
        };
        if text.is_empty() || text.contains(['"', '\r', '\n', '\0']) {
            return Err("Escribe un separador sin comillas dobles ni saltos de línea.".into());
        }
        if spaces && text != " " {
            return Err("Solo se pueden agrupar espacios con el separador de espacio.".into());
        }
        let raw = if latin {
            let (encoded, _, failed) = WINDOWS_1252.encode(&text);
            if failed {
                return Err("El separador no se puede representar en Windows-1252.".into());
            }
            encoded.into_owned()
        } else {
            text.as_bytes().to_vec()
        };
        Ok((Self { text, raw, spaces }, latin))
    }

    pub(super) fn format(&self, latin: bool, no_header: bool) -> Format {
        Format {
            separator: Some(self.text.clone()),
            collapse_spaces: self.spaces,
            encoding: Some(if latin { "Windows-1252" } else { "UTF-8" }.into()),
            no_header,
        }
    }
}

// Compare parsed field counts rather than raw occurrences. Prefer a matching
// header and conventional CSV separators over punctuation in dates or prose.
fn detect(bytes: &[u8]) -> (String, bool) {
    let mut best = (0, ",".to_string(), false);
    for &sep in b",;\t|:#~ " {
        if !bytes.contains(&sep) {
            continue;
        }
        let mut reader = ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .delimiter(sep)
            .from_reader(bytes);
        let mut freq = HashMap::new();
        let mut first = 0;
        let mut doubled = matches!(sep, b'|' | b':');
        let mut spaces = false;
        let mut row = ByteRecord::new();
        for i in 0..32 {
            if !matches!(reader.read_byte_record(&mut row), Ok(true)) {
                break;
            }
            let mut width = row.len();
            if sep == b' ' {
                // In runs mode, padding at either end of a record is ignored.
                let nonempty = row.iter().filter(|v| !v.is_empty()).count();
                spaces |= nonempty < width;
                width = nonempty;
            }
            if i == 0 {
                first = width;
            }
            if width > 1 {
                if doubled
                    && (width.is_multiple_of(2)
                        || row.iter().skip(1).step_by(2).any(|s| !s.is_empty()))
                {
                    doubled = false;
                }
                *freq.entry(width).or_insert(0usize) += 1;
            }
        }
        let score = freq
            .into_iter()
            .map(|(width, count)| {
                let priority = match sep {
                    b',' | b';' | b'\t' | b'|' => 200,
                    b' ' => 0,
                    _ => 100,
                };
                count * 1000 + usize::from(width == first) * 500 + priority + width.min(99)
            })
            .max()
            .unwrap_or(0);
        if score > best.0 {
            best = (
                score,
                (sep as char)
                    .to_string()
                    .repeat(if doubled { 2 } else { 1 }),
                spaces,
            );
        }
    }
    (best.1, best.2)
}

pub(super) enum DataReader<R: Read> {
    Csv(Box<csv::Reader<R>>),
    Sequence(Sequence<R>),
}
impl<R: Read> DataReader<R> {
    pub(super) fn new(input: R, sep: &Delimiter, capacity: usize) -> Self {
        if sep.simple() {
            Self::Csv(Box::new(
                ReaderBuilder::new()
                    .delimiter(sep.raw[0])
                    .has_headers(false)
                    .flexible(true)
                    .buffer_capacity(capacity)
                    .from_reader(input),
            ))
        } else {
            Self::Sequence(Sequence {
                input: BufReader::with_capacity(capacity, input),
                position: csv::Position::new(),
                sep: sep.clone(),
                line: Vec::new(),
                field: Vec::new(),
            })
        }
    }
    pub(super) fn position(&self) -> &csv::Position {
        match self {
            Self::Csv(r) => r.position(),
            Self::Sequence(r) => &r.position,
        }
    }
    pub(super) fn get_mut(&mut self) -> &mut R {
        match self {
            Self::Csv(r) => r.get_mut(),
            Self::Sequence(r) => r.input.get_mut(),
        }
    }
    pub(super) fn read_byte_record(&mut self, row: &mut ByteRecord) -> csv::Result<bool> {
        match self {
            Self::Csv(r) => r.read_byte_record(row),
            Self::Sequence(r) => Ok(r.read_record(row)?),
        }
    }
}
impl<R: Read + Seek> DataReader<R> {
    pub(super) fn seek_record(&mut self, offset: u64) -> Result<()> {
        match self {
            Self::Csv(r) => {
                // A preceding terminator prevents csv-core treating an in-field U+FEFF as a BOM.
                let start = offset.saturating_sub(1);
                let mut pos = csv::Position::new();
                pos.set_byte(start);
                r.seek_raw(SeekFrom::Start(start), pos).map_err(err)
            }
            Self::Sequence(r) => {
                r.input.seek(SeekFrom::Start(offset)).map_err(err)?;
                r.position.set_byte(offset);
                Ok(())
            }
        }
    }
}

pub(super) struct Sequence<R> {
    input: BufReader<R>,
    position: csv::Position,
    sep: Delimiter,
    line: Vec<u8>,
    field: Vec<u8>,
}

impl<R: Read> Sequence<R> {
    // One physical line at a time, retaining the exact terminator inside quotes.
    fn read_line(&mut self) -> std::io::Result<()> {
        self.line.clear();
        loop {
            let bytes = self.input.fill_buf()?;
            if bytes.is_empty() {
                break;
            }
            let end = memchr2(b'\r', b'\n', bytes);
            let take = end.map_or(bytes.len(), |i| i + 1);
            self.line.extend_from_slice(&bytes[..take]);
            self.input.consume(take);
            if end.is_some() {
                break;
            }
        }
        Ok(())
    }

    fn read_record(&mut self, row: &mut ByteRecord) -> std::io::Result<bool> {
        row.clear();
        row.set_position(Some(self.position.clone()));
        self.field.clear();
        let mut quoted = false;
        'lines: loop {
            self.read_line()?;
            if self.line.is_empty() {
                if quoted {
                    row.push_field(&self.field);
                }
                return Ok(quoted);
            }
            let start = self.position.byte();
            self.position.set_byte(start + self.line.len() as u64);
            let mut line = self.line.as_slice();
            if start == 0 {
                line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
            }
            let end = line.len() - usize::from(matches!(line.last(), Some(b'\r' | b'\n')));
            let (mut rest, terminator) = line.split_at(end);
            if !quoted {
                if self.sep.spaces {
                    rest = trim_spaces(rest);
                }
                if rest.is_empty() {
                    continue;
                }
            }
            loop {
                if !quoted && rest.first() == Some(&b'"') {
                    quoted = true;
                    rest = &rest[1..];
                }
                while quoted {
                    let Some(n) = memchr(b'"', rest) else {
                        self.field.extend_from_slice(rest);
                        self.field.extend_from_slice(terminator);
                        continue 'lines;
                    };
                    self.field.extend_from_slice(&rest[..n]);
                    rest = &rest[n + 1..];
                    if rest.first() == Some(&b'"') {
                        self.field.push(b'"');
                        rest = &rest[1..];
                    } else {
                        quoted = false;
                    }
                }
                let split = memmem::find(rest, &self.sep.raw);
                let value = &rest[..split.unwrap_or(rest.len())];
                if self.field.is_empty() {
                    row.push_field(value);
                } else {
                    self.field.extend_from_slice(value);
                    row.push_field(&self.field);
                    self.field.clear();
                }
                let Some(i) = split else {
                    return Ok(true);
                };
                rest = &rest[i + self.sep.raw.len()..];
                if self.sep.spaces {
                    rest = trim_spaces(rest);
                    if rest.is_empty() {
                        return Ok(true);
                    }
                }
            }
        }
    }
}
fn trim_spaces(mut bytes: &[u8]) -> &[u8] {
    while bytes.first() == Some(&b' ') {
        bytes = &bytes[1..];
    }
    bytes
}

// Export is always UTF-8. Quote partial delimiter overlaps (e.g. "a|" before
// "||") and preserve empty fields when repeated spaces would otherwise merge.
pub(super) enum RecordWriter<W: Write> {
    Csv(Box<csv::Writer<W>>),
    Sequence(BufWriter<W>, Vec<u8>, bool),
}
impl<W: Write> RecordWriter<W> {
    pub(super) fn new(dest: W, sep: &Delimiter) -> Self {
        if sep.text.len() == 1 && !sep.spaces {
            Self::Csv(Box::new(
                csv::WriterBuilder::new()
                    .delimiter(sep.raw[0])
                    .flexible(true)
                    .buffer_capacity(128 * 1024)
                    .from_writer(dest),
            ))
        } else {
            Self::Sequence(
                BufWriter::with_capacity(128 * 1024, dest),
                sep.text.as_bytes().to_vec(),
                sep.spaces,
            )
        }
    }
    pub(super) fn write_byte_record(&mut self, row: &ByteRecord) -> csv::Result<()> {
        match self {
            Self::Csv(w) => w.write_byte_record(row),
            Self::Sequence(w, sep, spaces) => {
                for (i, field) in row.iter().enumerate() {
                    if i != 0 {
                        w.write_all(sep)?;
                    }
                    if (field.is_empty() && (*spaces || row.len() == 1))
                        || field.contains(&sep[0])
                        || memchr::memchr3(b'"', b'\r', b'\n', field).is_some()
                    {
                        w.write_all(b"\"")?;
                        let mut rest = field;
                        while let Some(at) = memchr(b'"', rest) {
                            w.write_all(&rest[..at])?;
                            w.write_all(b"\"\"")?;
                            rest = &rest[at + 1..];
                        }
                        w.write_all(rest)?;
                        w.write_all(b"\"")?;
                    } else {
                        w.write_all(field)?;
                    }
                }
                w.write_all(b"\n")?;
                Ok(())
            }
        }
    }
    pub(super) fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Csv(w) => w.flush(),
            Self::Sequence(w, ..) => w.flush(),
        }
    }
}
