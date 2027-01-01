use crate::{
    engine::{
        audit_document, chart_data, concat_export, concat_preview, execute_sql, export_audit,
        export_pivot, export_sql, export_svg, export_validation, join_export, join_preview,
        list_sql_tables, load_recipe, pivot_table, run_recipe_batch, save_recipe, split_export,
        split_preview, validate_data, AdvancedTransformRequest, AuditRequest, BatchOptions,
        BatchRunResult, ChartRequest, ConcatRequest, ConcatResult, DiffArchive, DiffRequest,
        DiffRules, Document, DuplicateRequest, Format, FormulaRequest, GroupRequest, JoinRequest,
        JoinResult, PivotRequest, Recipe, ReplaceRequest, Result, SaveOptions, Sort, SplitRequest,
        SplitResult, SqlSource, Structure, TransformRequest, ValidationRequest, DIFF_PAGE_SIZE,
    },
    filter::Query,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU32, Ordering::Relaxed},
        Arc, Mutex,
    },
};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    Recovery {
        id: u32,
        token: Option<String>,
        #[serde(default)]
        restore: bool,
    },
    DiscardRecovery { token: String },
    CheckSource { id: u32 },
    Open {
        path: Option<PathBuf>,
        format: Format,
        #[serde(default)]
        replace: Option<u32>,
    },
    Preview {
        path: Option<PathBuf>,
        format: Format,
    },
    Info {
        id: u32,
    },
    Status {
        id: u32,
    },
    Close {
        id: u32,
    },
    CancelOpening,
    Cancel {
        id: u32,
    },
    Page {
        id: u32,
        start: u64,
        limit: usize,
        from: usize,
        to: usize,
    },
    RangeValues {
        id: u32,
        start: u64,
        count: usize,
        columns: Vec<usize>,
        revision: u64,
    },
    Cell {
        id: u32,
        row: u64,
        column: usize,
    },
    Edit {
        id: u32,
        row: u64,
        column: usize,
        value: String,
    },
    Structure {
        id: u32,
        change: Structure,
    },
    RowValues {
        id: u32,
        row: u64,
    },
    EditRow {
        id: u32,
        row: u64,
        values: Vec<(usize, String)>,
    },
    History {
        id: u32,
        redo: bool,
    },
    Validate {
        id: u32,
        query: Query,
    },
    Suggestions {
        id: u32,
        column: usize,
    },
    Stats {
        id: u32,
        column: usize,
    },
    Replace {
        id: u32,
        options: ReplaceRequest,
    },
    GroupBy {
        id: u32,
        options: GroupRequest,
    },
    Duplicates {
        id: u32,
        options: DuplicateRequest,
    },
    TransformColumn {
        id: u32,
        options: TransformRequest,
    },
    Diff {
        id: u32,
        other: u32,
        options: DiffRequest,
    },
    DiffOffline {
        id: u32,
        other: u32,
        options: DiffRequest,
    },
    DetectDiffKey { id: u32, other: u32 },
    Compare {
        id: u32,
        other: u32,
        options: DiffRequest,
        #[serde(default)]
        rules: DiffRules,
        disk: bool,
    },
    DiffPage {
        report: u32,
        filter: String,
        start: u64,
    },
    CloseDiff {
        report: u32,
    },
    JoinPreview {
        id: u32,
        other: u32,
        options: JoinRequest,
    },
    ConcatPreview {
        ids: Vec<u32>,
        options: ConcatRequest,
    },
    SplitPreview {
        id: u32,
        options: SplitRequest,
    },
    Audit {
        id: u32,
        options: AuditRequest,
    },
    ValidateData {
        id: u32,
        options: ValidationRequest,
    },
    Formula {
        id: u32,
        options: FormulaRequest,
    },
    AdvancedTransform {
        id: u32,
        options: AdvancedTransformRequest,
    },
    ValidateRecipe {
        id: u32,
        recipe: Recipe,
    },
    RunRecipe {
        id: u32,
        recipe: Recipe,
    },
    Pivot {
        id: u32,
        options: PivotRequest,
    },
    Chart {
        id: u32,
        options: ChartRequest,
    },
    SqlTables {
        #[serde(default)]
        id: Option<u32>,
    },
    SqlQuery {
        #[serde(default)]
        id: Option<u32>,
        sql: String,
    },
    Query {
        id: u32,
        query: Query,
        #[serde(default)]
        sort: Option<Sort>,
        #[serde(default)]
        sorts: Vec<Sort>,
    },
}
struct Report {
    number: u32,
    owner: u32,
    other: u32,
    data: Arc<DiffArchive>,
}

#[derive(Default)]
pub struct Workspace {
    recovery_dir: std::sync::OnceLock<PathBuf>,
    snapshots: Mutex<HashMap<u32, PathBuf>>,
    report: Mutex<Option<Report>>,
    docs: Mutex<HashMap<u32, Arc<Document>>>,
    next: AtomicU32,
    opening_epoch: AtomicU32,
    register: Mutex<()>,
    pub pending: Mutex<Vec<PathBuf>>,
}
impl Workspace {
    pub fn set_recovery_dir(&self, dir: PathBuf) {
        let _ = self.recovery_dir.set(dir);
    }

    fn snapshot_path(&self, token: &str) -> Result<PathBuf> {
        if token.len() != 32 || !token.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("Identificador de recuperación inválido.".into());
        }
        let dir = self.recovery_dir.get().ok_or("Recuperación no disponible.")?;
        Ok(dir.join(format!("{token}.json")))
    }

    fn forget(&self, id: u32) -> Result<()> {
        let mut files = self.snapshots.lock().unwrap();
        if let Some(path) = files.get(&id) {
            crate::engine::recovery::remove(path)?;
            files.remove(&id);
        }
        Ok(())
    }

    pub fn clear_recovery(&self) -> Result<()> {
        let mut files = self.snapshots.lock().unwrap();
        for path in files.values() {
            crate::engine::recovery::remove(path)?;
        }
        files.clear();
        Ok(())
    }

    pub fn check_source(&self, id: u32) -> Result<()> {
        self.get(id)?.check_source()
    }

    fn get(&self, id: u32) -> Result<Arc<Document>> {
        self.docs
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .ok_or_else(|| "El archivo ya está cerrado.".into())
    }
    pub fn dirty(&self) -> bool {
        self.docs
            .lock()
            .unwrap()
            .values()
            .any(|d| d.status().changes > 0)
    }
    pub fn shutdown(&self) {
        self.opening_epoch.fetch_add(1, Relaxed);
        let docs: Vec<Arc<Document>> = self.docs.lock().unwrap().drain().map(|(_, d)| d).collect();
        for d in docs {
            d.close();
        }
        self.report.lock().unwrap().take();
    }
    fn validate_destination(&self, path: &Path) -> Result<()> {
        let clean: PathBuf = path.components().collect();
        crate::engine::output_parent(&clean)?;
        // Compare file identities outside the docs mutex, including hard links.
        let open_paths: Vec<PathBuf> = self
            .docs
            .lock()
            .unwrap()
            .values()
            .filter_map(|d| d.path().map(Path::to_path_buf))
            .collect();
        for src in open_paths {
            if same_file::is_same_file(&clean, src).unwrap_or(false) {
                return Err("Selecciona un destino distinto de los archivos abiertos.".into());
            }
        }
        Ok(())
    }
    pub fn save(&self, id: u32, path: &Path, options: SaveOptions) -> Result<u64> {
        self.validate_destination(path)?;
        let doc = self.get(id)?;
        let status = doc.status();
        let complete = matches!(options.format.as_deref(), None | Some("csv"))
            && options.columns.is_none()
            && !options.filtered;
        let count = doc.save_with(path, options)?;
        if complete {
            let files = self.snapshots.lock().unwrap();
            if let Some(file) = files.get(&id) {
                if doc.status().revision == status.revision {
                    crate::engine::recovery::remove(file)?;
                }
            }
        }
        Ok(count)
    }
    fn report(&self, number: u32) -> Result<(u32, Arc<DiffArchive>)> {
        self.report
            .lock()
            .unwrap()
            .as_ref()
            .filter(|r| r.number == number)
            .map(|r| (r.owner, r.data.clone()))
            .ok_or_else(|| "El informe de diferencias ya está cerrado.".into())
    }
    pub fn export_patch(&self, number: u32, path: &Path) -> Result<u64> {
        self.validate_destination(path)?;
        let (owner, data) = self.report(number)?;
        data.patch(path, self.get(owner)?.as_ref())
    }
    pub fn export_diff(&self, number: u32, filter: &str, path: &Path) -> Result<u64> {
        self.validate_destination(path)?;
        let (owner, data) = self.report(number)?;
        data.export(path, filter, self.get(owner)?.as_ref())
    }
    pub fn export_diff_csv(&self, number: u32, filter: &str, path: &Path) -> Result<u64> {
        self.validate_destination(path)?;
        let (owner, data) = self.report(number)?;
        data.export_delimited(path, filter, self.get(owner)?.as_ref(), b',')
    }
    pub fn export_join(
        &self,
        id: u32,
        other: u32,
        options: JoinRequest,
        path: &Path,
    ) -> Result<JoinResult> {
        self.validate_destination(path)?;
        let a = self.get(id)?;
        let b = self.get(other)?;
        join_export(&a, &b, &options, path)
    }
    pub fn export_concat(
        &self,
        ids: &[u32],
        options: ConcatRequest,
        path: &Path,
    ) -> Result<ConcatResult> {
        self.validate_destination(path)?;
        if ids.len() < 2 {
            return Err("Selecciona al menos dos archivos abiertos para unir.".into());
        }
        let mut docs = Vec::with_capacity(ids.len());
        let mut names = Vec::with_capacity(ids.len());
        for &id in ids {
            let d = self.get(id)?;
            names.push(d.info().name);
            docs.push(d);
        }
        concat_export(&docs, &names, &options, path)
    }
    pub fn export_split(
        &self,
        id: u32,
        options: SplitRequest,
        dir: &Path,
    ) -> Result<SplitResult> {
        let doc = self.get(id)?;
        split_export(&doc, &options, dir, |dest| self.validate_destination(dest))
    }
    pub fn export_audit(
        &self,
        id: u32,
        options: AuditRequest,
        format: &str,
        path: &Path,
    ) -> Result<u64> {
        self.validate_destination(path)?;
        let doc = self.get(id)?;
        export_audit(&doc, &options, format, path)
    }
    pub fn export_validation(
        &self,
        id: u32,
        options: ValidationRequest,
        format: &str,
        path: &Path,
    ) -> Result<u64> {
        self.validate_destination(path)?;
        let doc = self.get(id)?;
        export_validation(&doc, &options, format, path)
    }
    pub fn save_recipe(&self, recipe: &Recipe, path: &Path) -> Result<()> {
        self.validate_destination(path)?;
        save_recipe(recipe, path)
    }
    pub fn load_recipe(&self, path: &Path) -> Result<Recipe> {
        load_recipe(path)
    }
    pub fn run_recipe_batch(
        &self,
        inputs: &[PathBuf],
        out_dir: &Path,
        recipe: &Recipe,
        options: &BatchOptions,
    ) -> Result<BatchRunResult> {
        run_recipe_batch(inputs, out_dir, recipe, options, |dest| {
            self.validate_destination(dest)
        })
    }
    pub fn export_groups(&self, rows: Vec<Vec<String>>, path: &Path) -> Result<()> {
        let destination = crate::engine::recovery::export_stamp(path, [])?;
        self.validate_destination(path)?;
        let mut tmp = tempfile::NamedTempFile::new_in(crate::engine::output_parent(path)?)
            .map_err(|e| e.to_string())?;
        {
            let mut writer = csv::Writer::from_writer(tmp.as_file_mut());
            for row in rows {
                writer.write_record(row).map_err(|e| e.to_string())?;
            }
            writer.flush().map_err(|e| e.to_string())?;
        }
        tmp.as_file().sync_all().map_err(|e| e.to_string())?;
        crate::engine::recovery::publish(tmp, path, destination)?;
        Ok(())
    }
    pub fn export_pivot(
        &self,
        id: u32,
        options: PivotRequest,
        format: &str,
        path: &Path,
    ) -> Result<u64> {
        self.validate_destination(path)?;
        let doc = self.get(id)?;
        export_pivot(&doc, &options, format, path)
    }
    pub fn export_svg(&self, svg: &str, path: &Path) -> Result<()> {
        self.validate_destination(path)?;
        export_svg(svg, path)
    }
    fn sql_sources(&self, active_id: Option<u32>) -> Vec<SqlSource> {
        let mut entries: Vec<(u32, Arc<Document>)> = self
            .docs
            .lock()
            .unwrap()
            .iter()
            .map(|(&id, doc)| (id, doc.clone()))
            .collect();
        entries.sort_by_key(|(id, _)| (if Some(*id) == active_id { 0 } else { 1 }, *id));
        entries
            .into_iter()
            .map(|(id, doc)| SqlSource {
                id,
                name: doc.info().name,
                doc,
            })
            .collect()
    }
    pub fn export_sql(
        &self,
        id: Option<u32>,
        sql: &str,
        format: &str,
        path: &Path,
    ) -> Result<u64> {
        self.validate_destination(path)?;
        let sources = self.sql_sources(id);
        export_sql(&sources, sql, format, path)
    }
    fn run_disk_diff(
        &self,
        id: u32,
        other: u32,
        options: DiffRequest,
        rules: DiffRules,
    ) -> Result<Value> {
        let owner = self.get(id)?;
        let b = self.get(other)?;
        let data = Arc::new(owner.diff_offline_with(&b, options, rules)?);
        let number = self.next.fetch_add(1, Relaxed) + 1;
        let rows = data.page("all", 0)?;
        let response = json!({"summary":data.summary, "report": number, "rows":rows, "pageSize": DIFF_PAGE_SIZE});
        let mut current = self.report.lock().unwrap();
        self.get(id)?;
        self.get(other)?;
        *current = Some(Report {
            number,
            owner: id,
            other,
            data,
        });
        Ok(response)
    }
    pub fn dispatch(&self, request: Action) -> Result<Value> {
        let edited = match &request {
            Action::Edit { id, .. } | Action::EditRow { id, .. } | Action::Structure { id, .. }
            | Action::History { id, .. } | Action::Replace { id, .. } | Action::Duplicates { id, .. }
            | Action::TransformColumn { id, .. } | Action::Formula { id, .. }
            | Action::AdvancedTransform { id, .. } | Action::RunRecipe { id, .. } => {
                let doc = self.get(*id)?;
                Some((*id, doc.status().revision, doc))
            }
            _ => None,
        };
        let mut result = self.execute(request)?;
        if let Some((id, revision, doc)) = edited {
            let files = self.snapshots.lock().unwrap();
            if let Some(file) = files.get(&id) {
                if doc.status().revision != revision {
                    if let Err(e) = doc.checkpoint(file) {
                        // The edit succeeded in memory. Do not report a failed edit or roll it back.
                        result["recoveryWarning"] = json!(format!("Cambio aplicado sin copia de recuperación: {e}"));
                    }
                }
            }
        }
        Ok(result)
    }

    fn execute(&self, request: Action) -> Result<Value> {
        Ok(match request {
            Action::CheckSource { id } => {
                self.check_source(id)?;
                Value::Null
            }
            Action::DiscardRecovery { token } => {
                let file = self.snapshot_path(&token)?;
                let files = self.snapshots.lock().unwrap();
                if files.values().any(|f| f == &file) {
                    return Err("El archivo de recuperación sigue en uso.".into());
                }
                crate::engine::recovery::remove(&file)?;
                Value::Null
            }
            Action::Recovery { id, token, restore } => {
                let doc = self.get(id)?;
                if let Some(token) = token {
                    let file = self.snapshot_path(&token)?;
                    if restore {
                        doc.wait_for_recovery()?;
                    }
                    let mut files = self.snapshots.lock().unwrap();
                    self.get(id)?;
                    if files.iter().any(|(other, path)| *other != id && path == &file) {
                        return Err("La copia ya está en uso.".into());
                    }
                    if restore {
                        doc.restore_checkpoint(&file)
                            .map_err(|e| format!("{e} Copia conservada en {}", file.display()))?;
                    } else if doc.status().changes > 0 {
                        doc.checkpoint(&file)?;
                    }
                    files.insert(id, file);
                } else {
                    self.forget(id)?;
                }
                json!(doc.info())
            }
            Action::Open {
                path,
                format,
                replace,
            } => {
                let epoch = self.opening_epoch.load(Relaxed);
                let cancelled = || self.opening_epoch.load(Relaxed) != epoch;
                let canon = path.as_deref().and_then(|p| p.canonicalize().ok());
                let existing = || {
                    let target = canon.as_ref()?;
                    let open: Vec<_> = self.docs.lock().unwrap().iter()
                        .map(|(&id, d)| (id, d.clone())).collect();
                    open.into_iter().find(|(_, d)| {
                        d.path().is_some_and(|p| {
                            same_file::is_same_file(p, target).unwrap_or(false)
                                || p.canonicalize().ok().as_ref() == Some(target)
                        })
                    })
                };
                if replace.is_none() {
                    if let Some((id, doc)) = existing() {
                        return Ok(json!({"id": id, "info": doc.info()}));
                    }
                }
                let d = Document::open_cancellable(path, format, cancelled)?;
                let info = d.info();
                // Serialize only the second duplicate check and registration.
                // Filesystem calls and document locks never hold the docs map.
                let _registration = self.register.lock().unwrap();
                if replace.is_none() {
                    if let Some((id, doc)) = existing() {
                        d.close();
                        return Ok(json!({"id": id, "info": doc.info()}));
                    }
                }
                let mut docs = self.docs.lock().unwrap();
                if cancelled() {
                    drop(docs);
                    d.close();
                    return Err("Apertura cancelada.".into());
                }
                let id = self.next.fetch_add(1, Relaxed) + 1;
                let old = replace.and_then(|prev| docs.remove(&prev));
                docs.insert(id, d);
                drop(docs);
                if let (Some(prev), Some(old)) = (replace, old) {
                    old.close();
                    let _ = self.forget(prev);
                    self.report.lock().unwrap().take_if(|r| r.owner == prev || r.other == prev);
                }
                json!({"id":id,"info":info})
            }
            Action::CancelOpening => {
                self.opening_epoch.fetch_add(1, Relaxed);
                Value::Null
            }
            Action::Preview { path, format } => json!(Document::preview(path, format)?),
            Action::Info { id } => json!(self.get(id)?.info()),
            Action::Status { id } => json!(self.get(id)?.status()),
            Action::Cancel { id } => {
                self.get(id)?.cancel();
                Value::Null
            }
            Action::Close { id } => {
                let mut files = self.snapshots.lock().unwrap();
                if let Some(path) = files.get(&id) {
                    crate::engine::recovery::remove(path)?;
                    files.remove(&id);
                }
                if let Some(d) = self.docs.lock().unwrap().remove(&id) {
                    d.close();
                }
                self.report
                    .lock()
                    .unwrap()
                    .take_if(|r| r.owner == id || r.other == id);
                Value::Null
            }
            Action::Page {
                id,
                start,
                limit,
                from,
                to,
            } => json!(self.get(id)?.page(start, limit, from, to)?),
            Action::RangeValues {
                id,
                start,
                count,
                columns,
                revision,
            } => {
                json!(self
                    .get(id)?
                    .range_values(start, count, &columns, revision)?)
            }
            Action::Cell { id, row, column } => json!(self.get(id)?.cell(row, column)?),
            Action::Edit {
                id,
                row,
                column,
                value,
            } => json!(self.get(id)?.edit(row, column, value)?),
            Action::Structure { id, change } => json!(self.get(id)?.structure(change)?),
            Action::RowValues { id, row } => json!(self.get(id)?.row_values(row)?),
            Action::EditRow { id, row, values } => json!(self.get(id)?.edit_row(row, values)?),
            Action::History { id, redo } => {
                let d = self.get(id)?;
                d.history(redo)?;
                json!(d.info())
            }
            Action::Validate { id, query } => {
                crate::filter::compile(&query, self.get(id)?.status().width)?;
                Value::Null
            }
            Action::Suggestions { id, column } => json!(self.get(id)?.suggestions(column)?),
            Action::Stats { id, column } => json!(self.get(id)?.stats(column)?),
            Action::Replace { id, options } => json!(self.get(id)?.replace_all(options)?),
            Action::GroupBy { id, options } => json!(self.get(id)?.group_by(options)?),
            Action::Duplicates { id, options } => json!(self.get(id)?.duplicates(options)?),
            Action::TransformColumn { id, options } => {
                json!(self.get(id)?.transform_column(options)?)
            }
            Action::Diff { id, other, options } => {
                let b = self.get(other)?;
                json!(self.get(id)?.diff(&b, options)?)
            }
            Action::DiffOffline { id, other, options } => {
                self.run_disk_diff(id, other, options, DiffRules::default())?
            }
            Action::DetectDiffKey { id, other } => json!(self.get(id)?.detect_diff_key(self.get(other)?.as_ref())?),
            Action::Compare {
                id,
                other,
                options,
                rules,
                disk,
            } => {
                if disk {
                    self.run_disk_diff(id, other, options, rules)?
                } else {
                    let b = self.get(other)?;
                    json!(self.get(id)?.diff_with(&b, options, rules)?)
                }
            }
            Action::DiffPage {
                report,
                filter,
                start,
            } => {
                let (_, data) = self.report(report)?;
                json!(data.page(&filter, start)?)
            }
            Action::CloseDiff { report } => {
                self.report.lock().unwrap().take_if(|r| r.number == report);
                Value::Null
            }
            Action::JoinPreview { id, other, options } => {
                let a = self.get(id)?;
                let b = self.get(other)?;
                json!(join_preview(&a, &b, &options)?)
            }
            Action::ConcatPreview { ids, options } => {
                if ids.len() < 2 {
                    return Err("Selecciona al menos dos archivos abiertos para unir.".into());
                }
                let mut docs = Vec::with_capacity(ids.len());
                let mut names = Vec::with_capacity(ids.len());
                for id in ids {
                    let d = self.get(id)?;
                    names.push(d.info().name);
                    docs.push(d);
                }
                json!(concat_preview(&docs, &names, &options)?)
            }
            Action::SplitPreview { id, options } => {
                let doc = self.get(id)?;
                json!(split_preview(&doc, &options)?)
            }
            Action::Audit { id, options } => {
                let doc = self.get(id)?;
                json!(audit_document(&doc, &options)?)
            }
            Action::ValidateData { id, options } => {
                let doc = self.get(id)?;
                json!(validate_data(&doc, &options)?)
            }
            Action::Formula { id, options } => {
                let doc = self.get(id)?;
                json!(doc.apply_formula(options)?)
            }
            Action::AdvancedTransform { id, options } => {
                let doc = self.get(id)?;
                json!(doc.advanced_transform(options)?)
            }
            Action::ValidateRecipe { id, recipe } => {
                let doc = self.get(id)?;
                json!(doc.validate_recipe(&recipe)?)
            }
            Action::RunRecipe { id, recipe } => {
                let doc = self.get(id)?;
                json!(doc.run_recipe(recipe)?)
            }
            Action::Pivot { id, options } => {
                let doc = self.get(id)?;
                json!(pivot_table(&doc, &options)?)
            }
            Action::Chart { id, options } => {
                let doc = self.get(id)?;
                json!(chart_data(&doc, &options)?)
            }
            Action::SqlTables { id } => {
                let sources = self.sql_sources(id);
                json!(list_sql_tables(&sources))
            }
            Action::SqlQuery { id, sql } => {
                let sources = self.sql_sources(id);
                json!(execute_sql(&sources, &sql)?)
            }
            Action::Query {
                id,
                query,
                sort,
                sorts,
            } => {
                let list = if sorts.is_empty() {
                    sort.into_iter().collect()
                } else {
                    sorts
                };
                json!(self.get(id)?.query_multi(query, list)?)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::GzEncoder, Compression};
    use std::io::Write;

    #[test]
    fn export_groups_preserves_fields_and_replaces_only_on_success() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("groups.csv");
        let ws = Workspace::default();
        let rows = vec![
            vec!["Ciudad".to_string(), "Filas".to_string()],
            vec!["Cádiz, sur\n\"Centro\"".to_string(), "3".to_string()],
        ];
        ws.export_groups(rows.clone(), &path).unwrap();
        assert!(ws
            .export_groups(vec![vec!["x".into()], vec!["y".into(), "z".into()]], &path)
            .is_err());
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .from_path(path)
            .unwrap();
        assert_eq!(
            reader
                .deserialize::<Vec<String>>()
                .collect::<std::result::Result<Vec<_>, _>>()
                .unwrap(),
            rows
        );
    }

    #[test]
    fn robust_reopen_and_clean_shutdown_release_documents_and_archives() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.csv.gz");
        let mut compressed =
            GzEncoder::new(std::fs::File::create(&source).unwrap(), Compression::fast());
        compressed.write_all(b"id,v\n1,a\n").unwrap();
        compressed.finish().unwrap();
        let other = dir.path().join("other.csv");
        std::fs::write(&other, "id,v\n1,b\n").unwrap();
        let ws = Workspace::default();
        let open = |path: &Path, replace| {
            let result = ws
                .dispatch(Action::Open {
                    path: Some(path.into()),
                    format: Format::default(),
                    replace,
                })
                .unwrap();
            result["id"].as_u64().unwrap() as u32
        };
        let first = open(&source, None);
        let old = Arc::downgrade(&ws.get(first).unwrap());
        let id = open(&source, Some(first));
        assert!(old.upgrade().is_none());
        let b = open(&other, None);
        let current = Arc::downgrade(&ws.get(id).unwrap());
        ws.dispatch(Action::DiffOffline {
            id,
            other: b,
            options: DiffRequest::default(),
        })
        .unwrap();
        let report = Arc::downgrade(&ws.report.lock().unwrap().as_ref().unwrap().data);
        assert!(!ws.dirty());
        ws.shutdown();
        ws.shutdown();
        assert!(current.upgrade().is_none());
        assert!(report.upgrade().is_none());
        assert!(ws.get(id).is_err());
        assert!(source.exists());
    }
}
