// Single-byte delimiters use csv-core throughout. Sequences and runs of spaces
// need a separate parser that also reports offsets in the original file.
use super::*;
use encoding_rs::{UTF_16BE, UTF_16LE, WINDOWS_1252};
use memchr::{memchr, memchr2, memmem};
use std::io::{BufRead, BufReader};

pub(super) const SAMPLE_BYTES: usize = 128 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Encoding {
    Utf8,
    Windows1252,
    Utf16Le,
    Utf16Be,
}

impl Encoding {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Windows1252 => "Windows-1252",
            Self::Utf16Le => "UTF-16LE",
            Self::Utf16Be => "UTF-16BE",
        }
    }
    pub(super) fn is_latin(self) -> bool {
        matches!(self, Self::Windows1252)
    }
    pub(super) fn is_utf16(self) -> bool {
        matches!(self, Self::Utf16Le | Self::Utf16Be)
    }
    pub(super) fn detect(bytes: &[u8], requested: Option<&str>) -> Result<Self> {
        match requested {
            Some("UTF-16LE") => return Ok(Self::Utf16Le),
            Some("UTF-16BE") => return Ok(Self::Utf16Be),
            Some("Windows-1252") => {
                if bytes.contains(&0) {
                    return Err(
                        "El archivo parece binario o UTF-16. Prueba con UTF-16LE o UTF-16BE."
                            .into(),
                    );
                }
                return Ok(Self::Windows1252);
            }
            Some("UTF-8") => {
                if bytes.contains(&0) {
                    return Err(
                        "El archivo parece binario o UTF-16. Prueba con UTF-16LE o UTF-16BE."
                            .into(),
                    );
                }
                return Ok(Self::Utf8);
            }
            _ => {}
        }
        if bytes.starts_with(b"\xff\xfe\x00\x00") || bytes.starts_with(b"\x00\x00\xfe\xff") {
            return Err(
                "El archivo parece UTF-32 o binario. Usa CSV en UTF-8, UTF-16 o Windows-1252."
                    .into(),
            );
        }
        if bytes.starts_with(b"\xff\xfe") {
            return Ok(Self::Utf16Le);
        }
        if bytes.starts_with(b"\xfe\xff") {
            return Ok(Self::Utf16Be);
        }
        if bytes.contains(&0) {
            let len = bytes.len().min(4096) & !1;
            let pairs = len / 2;
            if pairs >= 2 {
                let (mut even_zero, mut odd_zero, mut both_zero) = (0usize, 0usize, 0usize);
                for pair in bytes[..len].as_chunks::<2>().0 {
                    match (pair[0] == 0, pair[1] == 0) {
                        (true, true) => both_zero += 1,
                        (true, false) => even_zero += 1,
                        (false, true) => odd_zero += 1,
                        (false, false) => {}
                    }
                }
                if both_zero == 0 && odd_zero * 4 >= pairs * 3 {
                    return Ok(Self::Utf16Le);
                }
                if both_zero == 0 && even_zero * 4 >= pairs * 3 {
                    return Ok(Self::Utf16Be);
                }
            }
            return Err(
                "El archivo parece binario. Usa CSV en UTF-8, UTF-16 o Windows-1252.".into(),
            );
        }
        if std::str::from_utf8(bytes).is_err_and(|e| e.error_len().is_some()) {
            Ok(Self::Windows1252)
        } else {
            Ok(Self::Utf8)
        }
    }
}

pub(super) fn decode_utf16_sample(bytes: &[u8], enc: Encoding, more: bool) -> Vec<u8> {
    let (raw, decoder_enc) = match enc {
        Encoding::Utf16Le => (bytes.strip_prefix(b"\xff\xfe").unwrap_or(bytes), UTF_16LE),
        Encoding::Utf16Be => (bytes.strip_prefix(b"\xfe\xff").unwrap_or(bytes), UTF_16BE),
        _ => return bytes.to_vec(),
    };
    let mut usable = if more { raw.len() & !1 } else { raw.len() };
    if more && usable >= 2 {
        let last = match enc {
            Encoding::Utf16Le => u16::from_le_bytes([raw[usable - 2], raw[usable - 1]]),
            Encoding::Utf16Be => u16::from_be_bytes([raw[usable - 2], raw[usable - 1]]),
            _ => 0,
        };
        if (0xD800..=0xDBFF).contains(&last) {
            usable -= 2;
        }
    }
    let (decoded, _) = decoder_enc.decode_without_bom_handling(&raw[..usable]);
    decoded.into_owned().into_bytes()
}

pub(super) fn transcode_to_utf8(
    mut input: Box<dyn Source>,
    enc: Encoding,
) -> Result<(tempfile::NamedTempFile, u64)> {
    let decoder_enc = match enc {
        Encoding::Utf16Le => UTF_16LE,
        Encoding::Utf16Be => UTF_16BE,
        Encoding::Windows1252 => WINDOWS_1252,
        Encoding::Utf8 => return Err("El archivo ya está en UTF-8.".into()),
    };
    let mut decoder = decoder_enc.new_decoder_with_bom_removal();
    let mut tmp = tempfile::NamedTempFile::new().map_err(err)?;
    let mut total = 0u64;
    {
        let mut out = BufWriter::with_capacity(128 * 1024, tmp.as_file_mut());
        let mut in_buf = vec![0u8; 64 * 1024];
        let mut out_buf = vec![0u8; 256 * 1024];
        let mut first = true;
        loop {
            let n = input.read(&mut in_buf).map_err(err)?;
            let last = n == 0;
            let mut slice = &in_buf[..n];
            if first {
                first = false;
                slice = match enc {
                    Encoding::Utf16Le => slice.strip_prefix(b"\xff\xfe").unwrap_or(slice),
                    Encoding::Utf16Be => slice.strip_prefix(b"\xfe\xff").unwrap_or(slice),
                    _ => slice,
                };
            }
            let mut offset = 0usize;
            loop {
                let (result, read, written, _) =
                    decoder.decode_to_utf8(&slice[offset..], &mut out_buf, last);
                if written > 0 {
                    out.write_all(&out_buf[..written]).map_err(err)?;
                    total += written as u64;
                }
                offset += read;
                match result {
                    encoding_rs::CoderResult::InputEmpty => break,
                    encoding_rs::CoderResult::OutputFull => continue,
                }
            }
            if last {
                break;
            }
        }
        out.flush().map_err(err)?;
    }
    Ok((tmp, total))
}
#[derive(Clone)]
pub(super) struct Delimiter {
    pub(super) text: String,
    pub(super) raw: Vec<u8>,
    pub(super) finder: Arc<memmem::Finder<'static>>,
    pub(super) spaces: bool,
}
impl Delimiter {
    pub(super) fn from_raw(text: String, raw: Vec<u8>, spaces: bool) -> Self {
        let finder = Arc::new(memmem::Finder::new(&raw).into_owned());
        Self {
            text,
            raw,
            finder,
            spaces,
        }
    }
    pub(super) fn simple(&self) -> bool {
        !self.spaces && self.raw.len() == 1
    }
    pub(super) fn resolve(
        bytes: &[u8],
        format: &Format,
        encoding: Encoding,
    ) -> Result<Self> {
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
        let raw = if encoding.is_latin() {
            let (encoded, _, failed) = WINDOWS_1252.encode(&text);
            if failed {
                return Err("El separador no se puede representar en Windows-1252.".into());
            }
            encoded.into_owned()
        } else {
            text.as_bytes().to_vec()
        };
        Ok(Self::from_raw(text, raw, spaces))
    }

    pub(super) fn format(&self, encoding: Encoding, no_header: bool) -> Format {
        Format {
            separator: Some(self.text.clone()),
            collapse_spaces: self.spaces,
            encoding: Some(encoding.label().into()),
            no_header,
            kind: None,
            flatten: None,
            sheet: None,
            compressed: false,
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
        let mut all_empty_gaps = sep == b' ';
        let mut rows_seen = 0usize;
        let mut row = ByteRecord::new();
        for i in 0..32 {
            if !matches!(reader.read_byte_record(&mut row), Ok(true)) {
                break;
            }
            rows_seen += 1;
            let width = row.len();
            if sep == b' ' {
                all_empty_gaps &= row.iter().any(|v| v.is_empty());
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
        if !(sep == b' ' && rows_seen > 0 && all_empty_gaps) {
            let score = freq
                .into_iter()
                .map(|(width, count)| {
                    let priority = match sep {
                        b',' | b';' | b'\t' | b'|' => 200,
                        b' ' => 1,
                        _ => 100,
                    };
                    let effective = if doubled { width.div_ceil(2) } else { width };
                    count * 1000
                        + usize::from(width == first) * 500
                        + priority
                        + effective.min(99)
                })
                .max()
                .unwrap_or(0);
            if score > best.0 {
                best = (
                    score,
                    (sep as char)
                        .to_string()
                        .repeat(if doubled { 2 } else { 1 }),
                    false,
                );
            }
        }
        if sep == b' ' {
            // Evaluate collapsed space runs using the real sequence reader so
            // quoted empty fields ("") are counted and padding is ignored.
            let space_runs = Delimiter::from_raw(" ".into(), vec![b' '], true);
            let mut reader = DataReader::new(bytes, &space_runs, 16 * 1024);
            let mut freq = HashMap::new();
            let mut first = 0;
            for i in 0..32 {
                if !matches!(reader.read_byte_record(&mut row), Ok(true)) {
                    break;
                }
                let width = row.len();
                if i == 0 {
                    first = width;
                }
                if width > 1 {
                    *freq.entry(width).or_insert(0usize) += 1;
                }
            }
            let score = freq
                .into_iter()
                .map(|(width, count)| {
                    count * 1000 + usize::from(width == first) * 500 + width.min(99)
                })
                .max()
                .unwrap_or(0);
            if score > best.0 {
                best = (score, " ".into(), true);
            }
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
                let split = if self.sep.raw.len() == 1 {
                    memchr(self.sep.raw[0], rest)
                } else {
                    self.sep.finder.find(rest)
                };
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

// Zero-copy record indexer for in-memory blocks (parallel indexing). Produces
// the exact same record end offsets (minus the synthetic leading LF) and max
// column width as `Sequence::read_record`, without allocating or copying fields.
pub(super) fn index_sequence_block(bytes: &[u8], sep: &Delimiter) -> (Vec<u32>, usize) {
    let mut ends = Vec::with_capacity(bytes.len() / 100);
    let mut width = 0usize;
    let mut pos = 0usize;
    let single = (sep.raw.len() == 1).then(|| sep.raw[0]);
    let sep_len = sep.raw.len();
    while pos < bytes.len() {
        let mut fields = 0usize;
        let mut quoted = false;
        'lines: loop {
            if pos >= bytes.len() {
                if quoted {
                    fields += 1;
                    width = width.max(fields);
                    ends.push((pos - 1) as u32);
                }
                break;
            }
            let line_start = pos;
            let line_end = match memchr2(b'\r', b'\n', &bytes[pos..]) {
                Some(n) => {
                    pos += n + 1;
                    line_start + n
                }
                None => {
                    pos = bytes.len();
                    pos
                }
            };
            let mut rest = &bytes[line_start..line_end];
            if line_start == 0 {
                rest = rest.strip_prefix(b"\xef\xbb\xbf").unwrap_or(rest);
            }
            if !quoted {
                if sep.spaces {
                    rest = trim_spaces(rest);
                }
                if rest.is_empty() {
                    continue 'lines;
                }
                if !sep.spaces && memchr(b'"', rest).is_none() {
                    fields = 1 + match single {
                        Some(b) => memchr::memchr_iter(b, rest).count(),
                        None => sep.finder.find_iter(rest).count(),
                    };
                    width = width.max(fields);
                    ends.push((pos - 1) as u32);
                    break 'lines;
                }
            }
            loop {
                if !quoted && rest.first() == Some(&b'"') {
                    quoted = true;
                    rest = &rest[1..];
                }
                while quoted {
                    let Some(n) = memchr(b'"', rest) else {
                        continue 'lines;
                    };
                    rest = &rest[n + 1..];
                    if rest.first() == Some(&b'"') {
                        rest = &rest[1..];
                    } else {
                        quoted = false;
                    }
                }
                fields += 1;
                let split = match single {
                    Some(b) => memchr(b, rest),
                    None => sep.finder.find(rest),
                };
                let Some(i) = split else {
                    width = width.max(fields);
                    ends.push((pos - 1) as u32);
                    break 'lines;
                };
                rest = &rest[i + sep_len..];
                if sep.spaces {
                    rest = trim_spaces(rest);
                    if rest.is_empty() {
                        width = width.max(fields);
                        ends.push((pos - 1) as u32);
                        break 'lines;
                    }
                }
            }
        }
    }
    (ends, width)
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
