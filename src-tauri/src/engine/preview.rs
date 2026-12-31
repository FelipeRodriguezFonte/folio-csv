use super::*;

const ROWS: usize = 6;
const COLUMNS: usize = 48;
const CELL: usize = 180;

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub format: Format,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub width: usize,
    pub uneven: bool,
    pub detection: Option<delimited::Detection>,
    pub incomplete: bool,
    pub sheets: Vec<String>,
}

fn compact(value: &str) -> String {
    if value.len() > CELL {
        format!("{}…", &value[..value.floor_char_boundary(CELL)])
    } else {
        value.to_owned()
    }
}
impl Document {
    // Read a bounded prefix. Do not register a document, build an index, touch
    // the current edits, or turn the final partial record into a preview row.
    pub fn preview(path: Option<PathBuf>, format: Format) -> Result<Preview> {
        if let Some(path) = &path {
            if !path.is_file() {
                return Err("Selecciona un archivo de datos.".into());
            }
        }
        let sample = path.is_none().then(demo);
        let mut bytes = Vec::new();
        source(&path, &sample, &None)?
            .take((SAMPLE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(err)?;
        if let Some(p) = path.as_deref() {
            if formats::is_excel(Some(p), &bytes, &format) {
                return formats::preview_excel(p, &format);
            }
            if formats::is_parquet(Some(p), &bytes, &format)? {
                return formats::preview_parquet(p);
            }
        }
        let (compressed, bytes, more, logical_path) = if formats::is_gzip(&bytes) {
            let (gz_bytes, gz_more) =
                formats::read_gzip_sample(source(&path, &sample, &None)?, SAMPLE_BYTES)?;
            (true, gz_bytes, gz_more, formats::strip_gz_path(path.as_deref()))
        } else {
            let more = bytes.len() > SAMPLE_BYTES;
            bytes.truncate(SAMPLE_BYTES);
            (false, bytes, more, path.clone())
        };
        let encoding = Encoding::detect(&bytes, format.encoding.as_deref(), more)?;
        let decoded;
        let bytes = if encoding.is_utf16() {
            decoded = delimited::decode_utf16_sample(&bytes, encoding, more);
            decoded.as_slice()
        } else {
            bytes.as_slice()
        };
        if let Some(jkind) = json::detect_json(logical_path.as_deref(), bytes, &format, encoding) {
            let mut p = json::preview_json(bytes, jkind, encoding, &format, more)?;
            p.format.compressed = compressed;
            return Ok(p);
        }
        let latin = encoding.is_latin();
        let mut detected_format = format.clone();
        let detection = if format.separator.is_none() {
            let ((text, spaces), report) = delimited::detect(bytes, more);
            detected_format.separator = Some(text);
            detected_format.collapse_spaces = spaces;
            Some(report)
        } else {
            None
        };
        let delimiter = Delimiter::resolve(bytes, &detected_format, encoding, more)?;
        let mut csv = DataReader::new(bytes, &delimiter, 32 * 1024);
        let mut row = ByteRecord::new();
        let mut preview = Preview {
            format: Format {
                compressed,
                kind: format.kind.clone(),
                ..delimiter.format(encoding, format.no_header)
            },
            columns: vec![],
            rows: vec![],
            width: 0,
            uneven: false,
            detection,
            incomplete: false,
            sheets: vec![],
        };
        while preview.rows.len() < ROWS && csv.read_byte_record(&mut row).map_err(err)? {
            if more && csv.position().byte() >= bytes.len() as u64 {
                preview.incomplete = true;
                break;
            }
            decode(&mut row, latin)?;
            let header = preview.width == 0 && !format.no_header;
            if preview.width > 0 && row.len() != preview.width {
                preview.uneven = true;
            }
            preview.width = preview.width.max(row.len());
            for i in preview.columns.len()..preview.width.min(COLUMNS) {
                let name = if header { text(&row, i) } else { "" };
                preview.columns.push(if name.trim().is_empty() {
                    format!("Columna {}", i + 1)
                } else {
                    compact(name)
                });
            }
            if !header {
                preview.rows.push(
                    (0..row.len().min(COLUMNS))
                        .map(|i| compact(text(&row, i)))
                        .collect(),
                );
            }
        }
        if preview.width == 0 && !preview.incomplete {
            return Err("El archivo está vacío.".into());
        }
        Ok(preview)
    }
}
