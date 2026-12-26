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
    Compare {
        id: u32,
        other: u32,
        options: DiffRequest,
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
    report: Mutex<Option<Report>>,
    docs: Mutex<HashMap<u32, Arc<Document>>>,
    next: AtomicU32,
    pub pending: Mutex<Vec<PathBuf>>,
}
impl Workspace {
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
        let docs: Vec<Arc<Document>> = self.docs.lock().unwrap().drain().map(|(_, d)| d).collect();
        for d in docs {
            d.close();
        }
        self.report.lock().unwrap().take();
    }
    fn validate_destination(&self, path: &Path) -> Result<()> {
        let clean: PathBuf = path.components().collect();
        if clean.file_name().is_none() {
            return Err("Ruta de destino no válida.".into());
        }
        let parent = match clean.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        if parent
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err("La carpeta de destino no puede ser un enlace simbólico.".into());
        }
        if let Ok(meta) = clean.symlink_metadata() {
            if meta.file_type().is_symlink() {
                return Err("El destino no puede ser un enlace simbólico.".into());
            }
            if meta.is_dir() {
                return Err("El destino no puede ser una carpeta existente.".into());
            }
        }
        // Snapshot open paths OUTSIDE the docs mutex so slow network canonicalize() can't block the workspace.
        let open_paths: Vec<PathBuf> = self
            .docs
            .lock()
            .unwrap()
            .values()
            .filter_map(|d| d.path().map(Path::to_path_buf))
            .collect();
        let canon_dest = clean.canonicalize().ok();
        #[cfg(unix)]
        let dest_id = std::fs::metadata(&clean).ok().map(|m| {
            use std::os::unix::fs::MetadataExt;
            (m.dev(), m.ino())
        });
        for src in open_paths {
            if let Some(ref cd) = canon_dest {
                if src.canonicalize().ok().as_ref() == Some(cd) {
                    return Err("Selecciona un destino distinto de los archivos abiertos.".into());
                }
            }
            #[cfg(unix)]
            if let Some(did) = dest_id {
                if std::fs::metadata(&src).ok().map(|m| {
                    use std::os::unix::fs::MetadataExt;
                    (m.dev(), m.ino())
                }) == Some(did)
                {
                    return Err("Selecciona un destino distinto de los archivos abiertos.".into());
                }
            }
        }
        Ok(())
    }
    pub fn save(&self, id: u32, path: &Path, options: SaveOptions) -> Result<u64> {
        self.validate_destination(path)?;
        self.get(id)?.save_with(path, options)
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
        Ok(match request {
            Action::Open {
                path,
                format,
                replace,
            } => {
                let canon_new = path.as_ref().and_then(|p| p.canonicalize().ok());
                if replace.is_none() {
                    if let Some(ref canon) = canon_new {
                        let open: Vec<(u32, Arc<Document>)> = self
                            .docs
                            .lock()
                            .unwrap()
                            .iter()
                            .map(|(&id, d)| (id, d.clone()))
                            .collect();
                        if let Some((id, d)) = open.into_iter().find(|(_, d)| {
                            d.path().and_then(|s| s.canonicalize().ok()).as_ref() == Some(canon)
                        }) {
                            return Ok(json!({"id": id, "info": d.info()}));
                        }
                    }
                }
                let d = Document::open(path, format)?;
                let id = self.next.fetch_add(1, Relaxed) + 1;
                let info = d.info();
                let mut guard = self.docs.lock().unwrap();
                if replace.is_none() {
                    if let Some(ref canon) = canon_new {
                        if let Some((&existing_id, existing_doc)) = guard.iter().find(|(_, ed)| {
                            ed.path().and_then(|s| s.canonicalize().ok()).as_ref() == Some(canon)
                        }) {
                            let existing_info = existing_doc.info();
                            drop(guard);
                            d.close();
                            return Ok(json!({"id": existing_id, "info": existing_info}));
                        }
                    }
                }
                guard.insert(id, d);
                drop(guard);
                json!({"id":id,"info":info})
            }
            Action::Preview { path, format } => json!(Document::preview(path, format)?),
            Action::Info { id } => json!(self.get(id)?.info()),
            Action::Status { id } => json!(self.get(id)?.status()),
            Action::Cancel { id } => {
                self.get(id)?.cancel();
                Value::Null
            }
            Action::Close { id } => {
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
