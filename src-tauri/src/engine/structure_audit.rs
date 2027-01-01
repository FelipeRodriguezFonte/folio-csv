// Inspect the original delimited stream, before the table reader normalizes
// ragged records or applies edits. Keep no field values, even in examples.
use super::*;

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StructureReport {
    pub expected_fields: usize,
    pub records: u64,
    pub short_rows: u64,
    pub long_rows: u64,
    pub malformed_quotes: u64,
    pub affected_records: u64,
    pub samples: Vec<StructureIssue>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StructureIssue {
    pub line: u64,
    pub fields: usize,
    pub quote: Option<&'static str>,
    pub header: bool,
}

#[derive(Default, PartialEq)]
enum Field {
    #[default]
    Start,
    Plain,
    Quoted,
    Closed,
}

#[derive(Default)]
struct Record {
    field: Field,
    line: u64,
    fields: usize,
    quote: Option<&'static str>,
}

impl Record {
    fn finish(
        &mut self,
        report: &mut StructureReport,
        header: &mut bool,
        spaces: bool,
        emit: &mut impl FnMut(&StructureIssue, usize) -> Result<()>,
    ) -> Result<()> {
        if self.fields == 0 {
            return Ok(());
        }
        if spaces && self.field == Field::Start {
            self.fields -= 1;
        }
        if self.field == Field::Quoted {
            self.quote = Some("unclosed");
        }
        if report.expected_fields == 0 {
            report.expected_fields = self.fields;
        }
        if !*header {
            report.records += 1;
        }
        report.short_rows += u64::from(self.fields < report.expected_fields);
        report.long_rows += u64::from(self.fields > report.expected_fields);
        report.malformed_quotes += u64::from(self.quote.is_some());
        if self.fields != report.expected_fields || self.quote.is_some() {
            report.affected_records += 1;
            let issue = StructureIssue {
                line: self.line,
                fields: self.fields,
                quote: self.quote,
                header: *header,
            };
            emit(&issue, report.expected_fields)?;
            if report.samples.len() < 12 {
                report.samples.push(issue);
            }
        }
        *header = false;
        *self = Self::default();
        Ok(())
    }
}

pub(super) fn scan(
    doc: &Document,
    token: u64,
    mut emit: impl FnMut(&StructureIssue, usize) -> Result<()>,
) -> Result<Option<StructureReport>> {
    if doc.json_kind.is_some() || matches!(doc.source_kind.as_deref(), Some("xlsx" | "parquet")) {
        return Ok(None);
    }
    let mut input = source(&doc.path, &doc.sample, &doc.backing)?;
    let sep = &doc.delimiter.raw;
    let spaces = doc.delimiter.spaces;
    let mut header = doc.header.is_some();
    let mut report = StructureReport::default();
    let mut row = Record::default();
    let mut line = 1u64;
    let mut cr = false;
    let mut first = true;
    // Leave enough lookahead for a literal separator split across reads.
    let mut buf = vec![0; 128 * 1024 + sep.len()];
    let mut retained = 0;
    loop {
        doc.active(token)?;
        let n = input.read(&mut buf[retained..]).map_err(err)?;
        let end = retained + n;
        let limit = if n == 0 {
            end
        } else {
            end.saturating_sub(sep.len().max(3) - 1)
        };
        let mut i = 0;
        if first && (end >= 3 || n == 0) {
            first = false;
            if buf[..end].starts_with(b"\xef\xbb\xbf") {
                i = 3;
            }
        }
        while i < limit {
            let b = buf[i];
            i += 1;
            if b == b'\n' && cr {
                cr = false;
                continue;
            }
            cr = b == b'\r';
            if matches!(b, b'\r' | b'\n') {
                if row.field != Field::Quoted {
                    row.finish(&mut report, &mut header, spaces, &mut emit)?;
                }
                line += 1;
                continue;
            }
            if row.field == Field::Quoted {
                if b == b'"' {
                    row.field = Field::Closed;
                }
                continue;
            }
            if spaces && b == b' ' && row.field == Field::Start {
                continue;
            }
            if row.fields == 0 {
                row.line = line;
                row.fields = 1;
            }
            if b == sep[0] && buf[i - 1..end].starts_with(sep) {
                i += sep.len() - 1;
                row.fields += 1;
                row.field = Field::Start;
                continue;
            }
            row.field = match (&row.field, b) {
                (Field::Start | Field::Closed, b'"') => Field::Quoted,
                (Field::Closed, _) => {
                    row.quote.get_or_insert("afterClosing");
                    Field::Plain
                }
                (Field::Plain, b'"') => {
                    row.quote.get_or_insert("unexpected");
                    Field::Plain
                }
                _ => Field::Plain,
            };
        }
        if n == 0 {
            break;
        }
        buf.copy_within(i..end, 0);
        retained = end - i;
    }
    row.finish(&mut report, &mut header, spaces, &mut emit)?;
    doc.check_source()?;
    Ok(Some(report))
}

pub(super) fn export_csv(doc: &Document, path: &Path, token: u64) -> Result<u64> {
    let destination = crate::engine::recovery::export_stamp(path, doc.path())?;
    doc.check_source()?;
    let mut tmp = tempfile::NamedTempFile::new_in(output_parent(path)?).map_err(err)?;
    let mut writer = csv::Writer::from_writer(tmp.as_file_mut());
    writer
        .write_record([
            "Línea inicial",
            "Cabecera",
            "Campos esperados",
            "Campos encontrados",
            "Diferencia",
            "Comillas",
        ])
        .map_err(err)?;
    let report = scan(doc, token, |issue, expected| {
        let quote = match issue.quote {
            Some("unclosed") => "Sin cerrar",
            Some("unexpected") => "Dentro de campo sin entrecomillar",
            Some("afterClosing") => "Texto después del cierre",
            _ => "",
        };
        writer
            .serialize((
                issue.line,
                if issue.header { "Sí" } else { "No" },
                expected,
                issue.fields,
                issue.fields as i64 - expected as i64,
                quote,
            ))
            .map_err(err)
    })?
    .ok_or("La exportación de estructura requiere un archivo delimitado.")?;
    writer.flush().map_err(err)?;
    drop(writer);
    tmp.as_file().sync_all().map_err(err)?;
    doc.active(token)?;
    doc.check_source()?;
    crate::engine::recovery::publish(tmp, path, destination)?;
    Ok(report.affected_records)
}

#[test]
fn cancelled_export_preserves_destination_and_removes_temporary_file() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("input.csv");
    std::fs::write(&source, "a,b\n1,2\n3\n").unwrap();
    let doc = Document::open(Some(source), Format::default()).unwrap();
    let target_dir = tempfile::tempdir().unwrap();
    let dest = target_dir.path().join("issues.csv");
    std::fs::write(&dest, "previous").unwrap();
    let token = doc.start();
    doc.cancel();
    assert_eq!(
        export_csv(&doc, &dest, token).unwrap_err(),
        "Operación cancelada."
    );
    assert_eq!(std::fs::read_to_string(dest).unwrap(), "previous");
    assert_eq!(std::fs::read_dir(target_dir.path()).unwrap().count(), 1);
}
