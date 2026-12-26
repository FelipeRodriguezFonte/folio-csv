// Pure-Rust support for gzip (.gz), Excel (.xlsx/.xlsm/.xlsb/.xls/.ods), and Apache Parquet.
// Keeps cross-compilation (macOS universal + Windows x64 MinGW) free of native C libraries.
use super::*;
use calamine::{open_workbook_auto, Data, Reader as _};
use flate2::read::MultiGzDecoder;
use parquet::file::reader::{FileReader, SerializedFileReader};
use parquet::record::Field;
use rust_xlsxwriter::{Format as XlsxFormat, Workbook};
use std::io::{BufWriter, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const PREVIEW_ROWS: usize = 6;
const PREVIEW_COLS: usize = 48;
const PREVIEW_CELL: usize = 180;
pub(super) const EXCEL_MAX_ROWS: usize = 1_048_576;
pub(super) const EXCEL_MAX_COLS: usize = 16_384;

fn compact(value: &str) -> String {
    if value.len() > PREVIEW_CELL {
        format!("{}…", &value[..value.floor_char_boundary(PREVIEW_CELL)])
    } else {
        value.to_owned()
    }
}

fn ext_lower(path: Option<&Path>) -> Option<String> {
    path.and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
}

// ---------- Gzip (.gz) ----------

pub(super) fn is_gzip(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b
}

pub(super) fn strip_gz_path(path: Option<&Path>) -> Option<PathBuf> {
    let p = path?;
    if ext_lower(Some(p)).as_deref() == Some("gz") {
        Some(p.with_extension(""))
    } else {
        Some(p.to_path_buf())
    }
}

pub(super) fn read_gzip_sample(reader: impl Read, max_bytes: usize) -> Result<(Vec<u8>, bool)> {
    let mut decoder = MultiGzDecoder::new(reader);
    let mut buf = Vec::with_capacity(max_bytes.min(64 * 1024));
    decoder
        .by_ref()
        .take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("No se pudo descomprimir el archivo .gz: {e}"))?;
    let more = buf.len() > max_bytes;
    buf.truncate(max_bytes);
    Ok((buf, more))
}

pub(super) fn decompress_gzip(reader: impl Read) -> Result<(tempfile::NamedTempFile, u64)> {
    let mut decoder = MultiGzDecoder::new(reader);
    let mut tmp = tempfile::NamedTempFile::new().map_err(err)?;
    let size = {
        let mut w = BufWriter::with_capacity(128 * 1024, tmp.as_file_mut());
        let n = std::io::copy(&mut decoder, &mut w)
            .map_err(|e| format!("No se pudo descomprimir el archivo .gz: {e}"))?;
        w.flush().map_err(err)?;
        n
    };
    tmp.as_file_mut().seek(SeekFrom::Start(0)).map_err(err)?;
    Ok((tmp, size))
}

// ---------- Excel (.xlsx / .xlsm / .xlsb / .xls / .ods) ----------

pub(super) fn is_excel(path: Option<&Path>, bytes: &[u8], format: &Format) -> bool {
    if format.kind.as_deref() == Some("xlsx") {
        return true;
    }
    let ext = ext_lower(path);
    let is_zip = bytes.starts_with(&[0x50, 0x4b, 0x03, 0x04]);
    let is_ole = bytes.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]);
    (is_zip && matches!(ext.as_deref(), Some("xlsx" | "xlsm" | "xlsb" | "ods")))
        || (is_ole && ext.as_deref() == Some("xls"))
}

fn cell_to_string(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => {
            if f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 {
                format!("{f:.0}")
            } else {
                f.to_string()
            }
        }
        Data::Bool(b) => b.to_string(),
        Data::DateTime(dt) => {
            if let Some(naive) = dt.as_datetime() {
                let s = naive.to_string();
                s.strip_suffix(" 00:00:00").map_or(s.clone(), str::to_owned)
            } else {
                dt.as_f64().to_string()
            }
        }
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Error(e) => format!("#{e:?}"),
    }
}

fn excel_sheet(
    path: &Path,
    requested: Option<&str>,
) -> Result<(Vec<String>, String, calamine::Range<Data>)> {
    let mut wb = open_workbook_auto(path)
        .map_err(|e| format!("No se pudo abrir el archivo de Excel: {e}"))?;
    let sheets = wb.sheet_names().to_vec();
    if sheets.is_empty() {
        return Err("El libro de Excel no contiene hojas.".into());
    }
    for name in &sheets {
        if requested.is_some_and(|s| s != name) {
            continue;
        }
        let range = if let calamine::Sheets::Xlsx(book) = &mut wb {
            // worksheet_range discards every blank, even explicitly written
            // trailing records. Keep row markers in column A without extending
            // the sheet to include formatting on unused columns.
            let mut reader = match book.worksheet_cells_reader(name) {
                Ok(reader) => reader,
                Err(calamine::XlsxError::NotAWorksheet(_)) => continue,
                Err(e) => return Err(format!("No se pudo leer la hoja «{name}»: {e}")),
            };
            let mut cells = Vec::new();
            while let Some(cell) = reader.next_cell().map_err(err)? {
                let pos = cell.get_position();
                if pos.1 == 0 || !matches!(cell.get_value(), calamine::DataRef::Empty) {
                    cells.push(calamine::Cell::new(
                        pos,
                        Data::from(cell.get_value().clone()),
                    ));
                }
            }
            // A sheet with only cell formatting has no records to open.
            if cells
                .iter()
                .all(|cell| matches!(cell.get_value(), Data::Empty))
            {
                cells.clear();
            }
            calamine::Range::from_sparse(cells).map_err(err)?
        } else {
            wb.worksheet_range(name)
                .map_err(|e| format!("No se pudo leer la hoja «{name}»: {e}"))?
        };
        if requested.is_some() || !range.is_empty() {
            return Ok((sheets.clone(), name.clone(), range));
        }
    }
    Err(if requested.is_some() {
        "La hoja seleccionada no está disponible.".into()
    } else {
        "El libro no contiene hojas con datos.".into()
    })
}

pub(super) fn preview_excel(path: &Path, format: &Format) -> Result<Preview> {
    let (sheets, sheet, range) = excel_sheet(path, format.sheet.as_deref())?;
    let mut columns = Vec::new();
    let mut rows = Vec::new();
    let mut width = 0usize;
    let mut uneven = false;
    for (idx, r) in range.rows().enumerate() {
        let is_header = idx == 0 && !format.no_header;
        if width > 0 && r.len() != width {
            uneven = true;
        }
        width = width.max(r.len());
        if is_header {
            columns = r
                .iter()
                .take(PREVIEW_COLS)
                .enumerate()
                .map(|(i, c)| {
                    let name = cell_to_string(c);
                    if name.trim().is_empty() {
                        format!("Columna {}", i + 1)
                    } else {
                        compact(&name)
                    }
                })
                .collect();
        } else {
            if rows.len() >= PREVIEW_ROWS {
                break;
            }
            rows.push(
                r.iter()
                    .take(PREVIEW_COLS)
                    .map(|c| compact(&cell_to_string(c)))
                    .collect(),
            );
        }
    }
    if columns.is_empty() {
        columns = (0..width.min(PREVIEW_COLS))
            .map(|i| format!("Columna {}", i + 1))
            .collect();
    } else if columns.len() < width.min(PREVIEW_COLS) {
        for i in columns.len()..width.min(PREVIEW_COLS) {
            columns.push(format!("Columna {}", i + 1));
        }
    }
    Ok(Preview {
        format: Format {
            separator: Some(",".into()),
            collapse_spaces: false,
            encoding: Some("UTF-8".into()),
            no_header: format.no_header,
            kind: Some("xlsx".into()),
            flatten: None,
            sheet: Some(sheet),
            compressed: false,
        },
        columns,
        rows,
        width,
        uneven,
        incomplete: false,
        sheets,
    })
}

pub(super) fn transcode_excel(
    path: &Path,
    sheet: Option<&str>,
) -> Result<(tempfile::NamedTempFile, u64, String)> {
    let (_, chosen, range) = excel_sheet(path, sheet)?;
    if range.is_empty() {
        return Err("La hoja seleccionada está vacía.".into());
    }
    let mut tmp = tempfile::NamedTempFile::new().map_err(err)?;
    {
        let mut w = csv::WriterBuilder::new()
            .flexible(true)
            .from_writer(BufWriter::with_capacity(128 * 1024, tmp.as_file_mut()));
        let mut fields = Vec::new();
        for r in range.rows() {
            fields.clear();
            for c in r {
                fields.push(cell_to_string(c));
            }
            w.write_record(&fields).map_err(err)?;
        }
        w.flush().map_err(err)?;
    }
    let size = tmp.as_file_mut().seek(SeekFrom::End(0)).map_err(err)?;
    tmp.as_file_mut().seek(SeekFrom::Start(0)).map_err(err)?;
    Ok((tmp, size, chosen))
}

/// Returns `Some(f64)` only for plain numbers without leading-zero identifiers like "08001"
/// or explicit `+` prefixes, so postal codes and phone numbers stay strings in Excel.
fn parse_exportable_number(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with('+') {
        return None;
    }
    let unsigned = s.strip_prefix('-').unwrap_or(s);
    if unsigned.len() > 1
        && unsigned.starts_with('0')
        && !unsigned.starts_with("0.")
        && !unsigned.starts_with("0,")
    {
        return None;
    }
    // Reject hex, NaN, inf, or mixed thousand/decimal separators.
    if s.contains('.') && s.contains(',') {
        return None;
    }
    // Excel retains at most 15 significant decimal digits. Long codes
    // must reach the writer as strings, before a lossy floating point parse.
    let mantissa = unsigned.split(['e', 'E']).next().unwrap_or_default();
    if mantissa
        .chars()
        .filter(char::is_ascii_digit)
        .skip_while(|c| *c == '0')
        .count()
        > 15
    {
        return None;
    }
    let n = filter::decimal(s)?;
    n.is_finite().then_some(n)
}

pub(super) fn export_xlsx(
    path: &Path,
    header: Option<&[String]>,
    rows: impl Iterator<Item = Result<Vec<String>>>,
) -> Result<u64> {
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet_with_constant_memory().map_err(err)?;
    let bold = XlsxFormat::new().set_bold();
    let blank = XlsxFormat::new().set_num_format("@");
    let mut excel_row: u32 = 0;

    if let Some(cols) = header {
        if cols.len() > EXCEL_MAX_COLS {
            return Err(format!(
                "Excel admite un máximo de {EXCEL_MAX_COLS} columnas; la selección tiene {}.",
                cols.len()
            ));
        }
        for (c, name) in cols.iter().enumerate() {
            ws.write_string_with_format(excel_row, c as u16, name, &bold)
                .map_err(err)?;
        }
        excel_row += 1;
    }

    let mut written = 0u64;
    for row_res in rows {
        let cells = row_res?;
        if (excel_row as usize) >= EXCEL_MAX_ROWS {
            return Err(format!(
                "Excel admite un máximo de {EXCEL_MAX_ROWS} filas por hoja. Filtra la vista o exporta en CSV/JSON."
            ));
        }
        if cells.len() > EXCEL_MAX_COLS {
            return Err(format!(
                "Excel admite un máximo de {EXCEL_MAX_COLS} columnas; la fila tiene {}.",
                cells.len()
            ));
        }
        if cells.iter().all(String::is_empty) {
            ws.write_blank(excel_row, 0, &blank).map_err(err)?;
        }
        for (c, val) in cells.iter().enumerate() {
            if let Some(num) = parse_exportable_number(val) {
                ws.write_number(excel_row, c as u16, num).map_err(err)?;
            } else if !val.is_empty() {
                ws.write_string(excel_row, c as u16, val).map_err(err)?;
            }
        }
        excel_row += 1;
        written += 1;
    }
    wb.save(path).map_err(err)?;
    Ok(written)
}

// ---------- Apache Parquet (.parquet) ----------

pub(super) fn is_parquet(path: Option<&Path>, bytes: &[u8], format: &Format) -> bool {
    if format.kind.as_deref() == Some("parquet") {
        return true;
    }
    bytes.starts_with(b"PAR1") || ext_lower(path).as_deref() == Some("parquet")
}

fn map_parquet_err(e: parquet::errors::ParquetError) -> String {
    let msg = e.to_string();
    if msg.to_ascii_uppercase().contains("ZSTD") {
        "Este archivo Parquet usa compresión Zstd, no soportada en esta versión.".into()
    } else {
        format!("No se pudo leer el archivo Parquet: {msg}")
    }
}

/// Howard Hinnant's exact civil-from-days conversion (days since 1970-01-01).
fn days_to_ymd(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y as i32, m as u32, d as u32)
}

fn format_timestamp_secs(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, m, d) = days_to_ymd(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60
    )
}

fn parquet_field_to_string(field: &Field) -> String {
    match field {
        Field::Null => String::new(),
        Field::Bool(b) => b.to_string(),
        Field::Byte(v) => v.to_string(),
        Field::Short(v) => v.to_string(),
        Field::Int(v) => v.to_string(),
        Field::Long(v) => v.to_string(),
        Field::UByte(v) => v.to_string(),
        Field::UShort(v) => v.to_string(),
        Field::UInt(v) => v.to_string(),
        Field::ULong(v) => v.to_string(),
        Field::Float(v) => v.to_string(),
        Field::Double(v) => v.to_string(),
        Field::Float16(v) => v.to_string(),
        Field::Str(s) => s.clone(),
        Field::Bytes(b) => match std::str::from_utf8(b.data()) {
            Ok(s) => s.to_owned(),
            Err(_) => {
                let mut hex = String::with_capacity(b.data().len() * 2 + 2);
                hex.push_str("0x");
                for byte in b.data() {
                    hex.push_str(&format!("{byte:02x}"));
                }
                hex
            }
        },
        Field::Date(days) => {
            let (y, m, d) = days_to_ymd(i64::from(*days));
            format!("{y:04}-{m:02}-{d:02}")
        }
        Field::TimestampMillis(ms) => format_timestamp_secs(ms.div_euclid(1_000)),
        Field::TimestampMicros(us) => format_timestamp_secs(us.div_euclid(1_000_000)),
        other => other.to_string(),
    }
}

pub(super) fn preview_parquet(path: &Path) -> Result<Preview> {
    let file = File::open(path).map_err(err)?;
    let reader = SerializedFileReader::new(file).map_err(map_parquet_err)?;
    let schema = reader.metadata().file_metadata().schema_descr();
    let root = schema.root_schema();
    let width = root.get_fields().len();
    if width == 0 {
        return Err("El archivo Parquet no contiene columnas.".into());
    }
    let columns: Vec<String> = root
        .get_fields()
        .iter()
        .take(PREVIEW_COLS)
        .map(|f| compact(f.name()))
        .collect();
    let mut rows = Vec::new();
    let iter = reader.get_row_iter(None).map_err(map_parquet_err)?;
    for row_res in iter.take(PREVIEW_ROWS) {
        let row = row_res.map_err(map_parquet_err)?;
        rows.push(
            row.get_column_iter()
                .take(PREVIEW_COLS)
                .map(|(_, f)| compact(&parquet_field_to_string(f)))
                .collect(),
        );
    }
    Ok(Preview {
        format: Format {
            separator: Some(",".into()),
            collapse_spaces: false,
            encoding: Some("UTF-8".into()),
            no_header: false,
            kind: Some("parquet".into()),
            flatten: None,
            sheet: None,
            compressed: false,
        },
        columns,
        rows,
        width,
        uneven: false,
        incomplete: false,
        sheets: Vec::new(),
    })
}

pub(super) fn transcode_parquet(path: &Path) -> Result<(tempfile::NamedTempFile, u64)> {
    let file = File::open(path).map_err(err)?;
    let reader = SerializedFileReader::new(file).map_err(map_parquet_err)?;
    let schema = reader.metadata().file_metadata().schema_descr();
    let root = schema.root_schema();
    let col_names: Vec<String> = root
        .get_fields()
        .iter()
        .map(|f| f.name().to_owned())
        .collect();
    if col_names.is_empty() {
        return Err("El archivo Parquet no contiene columnas.".into());
    }
    let mut tmp = tempfile::NamedTempFile::new().map_err(err)?;
    {
        let mut w = csv::WriterBuilder::new()
            .flexible(true)
            .from_writer(BufWriter::with_capacity(128 * 1024, tmp.as_file_mut()));
        w.write_record(&col_names).map_err(err)?;
        let iter = reader.get_row_iter(None).map_err(map_parquet_err)?;
        let mut fields = Vec::with_capacity(col_names.len());
        for row_res in iter {
            let row = row_res.map_err(map_parquet_err)?;
            fields.clear();
            for (_, f) in row.get_column_iter() {
                fields.push(parquet_field_to_string(f));
            }
            w.write_record(&fields).map_err(err)?;
        }
        w.flush().map_err(err)?;
    }
    let size = tmp.as_file_mut().seek(SeekFrom::End(0)).map_err(err)?;
    tmp.as_file_mut().seek(SeekFrom::Start(0)).map_err(err)?;
    Ok((tmp, size))
}
