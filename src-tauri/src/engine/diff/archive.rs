//! A private JSON Lines spool plus seekable offsets for each filter. Only
//! the current page is sent to the webview. Dropping the report removes it.
use super::*;
use std::io::{BufRead, BufReader};
use tempfile::NamedTempFile;

pub const DIFF_PAGE_SIZE: u64 = 100;

fn index(filter: &str) -> Result<usize> {
    match filter {
        "all" => Ok(0),
        "added" => Ok(1),
        "removed" => Ok(2),
        "modified" => Ok(3),
        _ => Err("Filtro de diferencias no válido.".into()),
    }
}

type Output = BufWriter<NamedTempFile>;
pub(super) struct ArchiveWriter {
    rows: Output,
    offsets: [Output; 4],
    pos: u64,
    buf: Vec<u8>,
}

impl ArchiveWriter {
    pub(super) fn new() -> Result<Self> {
        let open = || NamedTempFile::new().map(BufWriter::new).map_err(err);
        Ok(Self {
            rows: open()?,
            offsets: [open()?, open()?, open()?, open()?],
            pos: 0,
            buf: Vec::new(),
        })
    }

    pub(super) fn push(&mut self, row: &DiffRow) -> Result<()> {
        self.buf.clear();
        serde_json::to_writer(&mut self.buf, row).map_err(err)?;
        self.buf.push(b'\n');
        self.rows.write_all(&self.buf).map_err(err)?;
        for i in [0, index(&row.kind)?] {
            self.offsets[i]
                .write_all(&self.pos.to_le_bytes())
                .map_err(err)?;
        }
        self.pos += self.buf.len() as u64;
        Ok(())
    }

    pub(super) fn finish(self, summary: DiffResult, other_path: Option<PathBuf>) -> Result<DiffArchive> {
        let [all, added, removed, modified] = self.offsets;
        Ok(DiffArchive {
            summary,
            other_path,
            rows: self.rows.into_inner().map_err(err)?,
            offsets: [
                all.into_inner().map_err(err)?,
                added.into_inner().map_err(err)?,
                removed.into_inner().map_err(err)?,
                modified.into_inner().map_err(err)?,
            ],
        })
    }
}

pub struct DiffArchive {
    pub summary: DiffResult,
    other_path: Option<PathBuf>,
    rows: NamedTempFile,
    offsets: [NamedTempFile; 4],
}

impl DiffArchive {
    fn visit(
        &self,
        filter: &str,
        start: u64,
        limit: u64,
        mut sink: impl FnMut(DiffRow, u64) -> Result<()>,
    ) -> Result<u64> {
        let i = index(filter)?;
        let s = &self.summary;
        let total = [
            s.added + s.removed + s.modified,
            s.added,
            s.removed,
            s.modified,
        ][i];
        let count = total.saturating_sub(start).min(limit);
        if count == 0 {
            return Ok(0);
        }
        let mut offsets = BufReader::new(self.offsets[i].reopen().map_err(err)?);
        offsets.seek(SeekFrom::Start(start * 8)).map_err(err)?;
        let mut data = BufReader::with_capacity(128 * 1024, self.rows.reopen().map_err(err)?);
        let mut line = Vec::new();
        let mut pos = 0;
        for n in 0..count {
            let mut raw = [0; 8];
            offsets.read_exact(&mut raw).map_err(err)?;
            let target = u64::from_le_bytes(raw);
            if target != pos {
                data.seek_relative(target as i64 - pos as i64)
                    .map_err(err)?;
            }
            line.clear();
            data.read_until(b'\n', &mut line).map_err(err)?;
            pos = target + line.len() as u64;
            sink(serde_json::from_slice(&line).map_err(err)?, n)?;
        }
        Ok(count)
    }

    pub fn page(&self, filter: &str, start: u64) -> Result<Vec<DiffRow>> {
        let mut rows = Vec::new();
        self.visit(filter, start, DIFF_PAGE_SIZE, |row, _| {
            rows.push(row);
            Ok(())
        })?;
        Ok(rows)
    }

    pub(crate) fn patch(&self, path: &Path, owner: &Document) -> Result<u64> {
        let sources = [owner.path(), self.other_path.as_deref()].into_iter().flatten();
        let destination = crate::engine::recovery::export_stamp(path, sources)?;
        let token = owner.start();
        let parent = output_parent(path)?;
        let mut tmp = NamedTempFile::new_in(parent).map_err(err)?;
        let mut out = BufWriter::new(tmp.as_file_mut());
        let count = self.visit("all", 0, u64::MAX, |row, n| {
            if n.is_multiple_of(1024) {
                owner.active(token)?;
                owner.work.store(n, Relaxed);
            }
            let action = match row.kind.as_str() {
                "added" => "insert",
                "removed" => "delete",
                _ => "update",
            };
            serde_json::to_writer(
                &mut out,
                &serde_json::json!({
                    "action": action,
                    "rowA": row.row_a,
                    "rowB": row.row_b,
                    "key": row.key,
                    "changes": row.changes,
                }),
            )
            .map_err(err)?;
            out.write_all(b"\n").map_err(err)
        })?;
        out.flush().map_err(err)?;
        drop(out);
        tmp.as_file_mut().sync_all().map_err(err)?;
        owner.active(token)?;
        crate::engine::recovery::publish(tmp, path, destination)?;
        owner.work.store(count, Relaxed);
        Ok(count)
    }

    pub fn export(&self, path: &Path, filter: &str, owner: &Document) -> Result<u64> {
        self.export_delimited(path, filter, owner, b'\t')
    }

    pub fn export_csv(&self, path: &Path, filter: &str, owner: &Document) -> Result<u64> {
        self.export_delimited(path, filter, owner, b',')
    }

    pub(crate) fn export_delimited(&self, path: &Path, filter: &str, owner: &Document, delimiter: u8) -> Result<u64> {
        let sources = [owner.path(), self.other_path.as_deref()].into_iter().flatten();
        let destination = crate::engine::recovery::export_stamp(path, sources)?;
        let token = owner.start();
        let parent = output_parent(path)?;
        let mut tmp = NamedTempFile::new_in(parent).map_err(err)?;
        let mut out = csv::WriterBuilder::new()
            .delimiter(delimiter)
            .from_writer(tmp.as_file_mut());
        out.write_record(["Tipo", "Clave", "Columna", "Antes", "Después"])
            .map_err(err)?;
        let count = self.visit(filter, 0, u64::MAX, |row, n| {
            if n.is_multiple_of(1024) {
                owner.active(token)?;
                owner.work.store(n, Relaxed);
            }
            let label = match row.kind.as_str() {
                "added" => "Añadida",
                "removed" => "Eliminada",
                _ => "Modificada",
            };
            // An entirely empty addition/removal still contributes one row.
            if row.changes.is_empty() {
                out.write_record([label, &row.key, "", "", ""])
                    .map_err(err)?;
            }
            for cell in row.changes {
                out.write_record([label, &row.key, &cell.column, &cell.before, &cell.after])
                    .map_err(err)?;
            }
            Ok(())
        })?;
        out.flush().map_err(err)?;
        drop(out);
        tmp.as_file_mut().sync_all().map_err(err)?;
        owner.active(token)?;
        crate::engine::recovery::publish(tmp, path, destination)?;
        owner.work.store(count, Relaxed);
        Ok(count)
    }
}
