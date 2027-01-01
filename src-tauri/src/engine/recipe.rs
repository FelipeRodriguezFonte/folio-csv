//! Portable multi-step automation recipes with atomic single-step undo,
//! schema-aware preflight validation, JSON import/export, and batch execution.
use super::formula::{
    validate_formula_syntax, AdvancedTransform, AdvancedTransformRequest, FormulaRequest,
};
use super::*;
use regex::Regex;
use std::collections::HashSet;
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;

pub const RECIPE_VERSION: u32 = 1;
const MAX_RECIPE_STEPS: usize = 50;
const MAX_RECIPE_BYTES: u64 = 1_048_576;
const MAX_BATCH_FILES: usize = 200;
const FILTER_REMOVE_CAP: usize = 200_000;

fn preserve_case() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Recipe {
    pub version: u32,
    pub name: String,
    pub description: String,
    pub steps: Vec<RecipeStep>,
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            version: RECIPE_VERSION,
            name: String::new(),
            description: String::new(),
            steps: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecipeStep {
    #[serde(rename_all = "camelCase")]
    TransformColumn { column: String, op: String },
    #[serde(rename_all = "camelCase")]
    Replace {
        #[serde(default)]
        column: Option<String>,
        find: String,
        #[serde(default)]
        replace: String,
        #[serde(default)]
        case_sensitive: bool,
        #[serde(default)]
        regex: bool,
    },
    #[serde(rename_all = "camelCase")]
    Deduplicate {
        columns: Vec<String>,
        #[serde(default = "preserve_case")]
        case_sensitive: bool,
    },
    #[serde(rename_all = "camelCase")]
    Formula {
        expression: String,
        #[serde(default)]
        target_column: Option<String>,
        #[serde(default)]
        new_column_name: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    SplitColumn {
        column: String,
        delimiter: String,
        #[serde(default)]
        regex: bool,
        max_parts: usize,
        #[serde(default)]
        prefix: String,
        #[serde(default)]
        trim_parts: bool,
        #[serde(default)]
        keep_original: bool,
    },
    #[serde(rename_all = "camelCase")]
    MergeColumns {
        columns: Vec<String>,
        #[serde(default)]
        separator: String,
        new_name: String,
        #[serde(default)]
        skip_empty: bool,
        #[serde(default)]
        remove_originals: bool,
    },
    #[serde(rename_all = "camelCase")]
    FillBlanks {
        column: String,
        mode: String,
        #[serde(default)]
        value: String,
    },
    #[serde(rename_all = "camelCase")]
    RegexExtract {
        column: String,
        pattern: String,
        #[serde(default)]
        group: usize,
        new_name: String,
        #[serde(default)]
        fallback: String,
    },
    #[serde(rename_all = "camelCase")]
    FilterKeep {
        column: String,
        op: String,
        #[serde(default)]
        value: String,
        #[serde(default)]
        value2: String,
        #[serde(default)]
        case_sensitive: bool,
    },
    #[serde(rename_all = "camelCase")]
    AddColumn {
        name: String,
        #[serde(default)]
        initial: String,
    },
    #[serde(rename_all = "camelCase")]
    RemoveColumn { column: String },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepReport {
    pub index: usize,
    pub kind: String,
    pub summary: String,
    pub rows_after: u64,
    pub columns_after: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeRunResult {
    pub steps: Vec<StepReport>,
    pub final_columns: Vec<String>,
    pub final_rows: u64,
    pub info: Option<Info>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BatchOptions {
    pub format: String,
    pub bom: bool,
    pub suffix: String,
    pub overwrite: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchFileReport {
    pub input_name: String,
    pub output_name: Option<String>,
    pub ok: bool,
    pub rows_in: u64,
    pub rows_out: u64,
    pub steps_applied: usize,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchRunResult {
    pub total_files: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub files: Vec<BatchFileReport>,
}

fn validate_recipe_struct(recipe: &Recipe) -> Result<()> {
    if recipe.version != RECIPE_VERSION {
        return Err(format!(
            "Versión de receta no compatible ({}). Se esperaba {RECIPE_VERSION}.",
            recipe.version
        ));
    }
    if recipe.steps.is_empty() {
        return Err("La receta debe incluir al menos un paso.".into());
    }
    if recipe.steps.len() > MAX_RECIPE_STEPS {
        return Err(format!(
            "La receta supera el máximo de {MAX_RECIPE_STEPS} pasos."
        ));
    }
    Ok(())
}

pub fn resolve_col(names: &[String], target: &str) -> Result<usize> {
    let exact: Vec<usize> = names
        .iter()
        .enumerate()
        .filter(|(_, n)| n.as_str() == target)
        .map(|(i, _)| i)
        .collect();
    if exact.len() == 1 {
        return Ok(exact[0]);
    }
    if exact.len() > 1 {
        return Err(format!("La columna «{target}» está repetida y es ambigua."));
    }
    let low = target.to_lowercase();
    let folded: Vec<usize> = names
        .iter()
        .enumerate()
        .filter(|(_, n)| n.to_lowercase() == low)
        .map(|(i, _)| i)
        .collect();
    match folded.as_slice() {
        [idx] => Ok(*idx),
        [] => Err(format!("No existe la columna «{target}».")),
        _ => Err(format!("La columna «{target}» es ambigua.")),
    }
}

fn valid_transform_op(op: &str) -> bool {
    matches!(
        op,
        "trim" | "collapse_spaces" | "upper" | "lower" | "title" | "comma_to_dot" | "dot_to_comma"
    )
}

impl Document {
    fn column_names(&self) -> Result<(u64, Vec<String>)> {
        let h = self.history.lock().unwrap();
        let (total, width) = self.ready(&h)?;
        let cols = if h.layout.live() {
            h.layout.metadata()
        } else {
            self.base_columns(width)
        };
        Ok((total, cols.into_iter().map(|c| c.name).collect()))
    }

    // A split depends on actual cell values, including edits and all prior
    // recipe steps. Share the source and ready index, but isolate mutations,
    // undo/redo and view state from the open document.
    fn validation_copy(&self) -> Result<Self> {
        let h = self.history.lock().unwrap();
        self.ready(&h)?;
        Ok(Self {
            path: self.path.clone(),
            backing: self.backing.clone(),
            sample: self.sample.clone(),
            size: self.size,
            source_size: self.source_size,
            stamp: self.stamp.clone(),
            delimiter: self.delimiter.clone(),
            encoding: self.encoding,
            latin: self.latin,
            json_kind: self.json_kind,
            json_depth: self.json_depth,
            source_kind: self.source_kind.clone(),
            sheet: self.sheet.clone(),
            compressed: self.compressed,
            header: self.header.clone(),
            columns: self.columns.clone(),
            grouped_columns: self.grouped_columns.clone(),
            index: self.index.clone(),
            history: Mutex::new(History {
                edits: h.edits.clone(),
                layout: h.layout.clone(),
                changes: h.changes,
                structural: h.structural,
                ..History::default()
            }),
            view: RwLock::default(),
            generation: AtomicU64::default(),
            cancel_epoch: self.cancel_epoch.clone(),
            validation_epoch: Some(self.cancel_epoch.load(Relaxed)),
            work: AtomicU64::default(),
            closed: AtomicBool::default(),
        })
    }

    pub fn validate_recipe(&self, recipe: &Recipe) -> Result<RecipeRunResult> {
        validate_recipe_struct(recipe)?;
        let (mut total, mut sim_names) = self.column_names()?;
        let generation = self.generation.load(Relaxed);
        let epoch = self.cancel_epoch.load(Relaxed);
        let mut simulation = None;
        let mut simulated = 0;
        let mut reports: Vec<StepReport> = Vec::with_capacity(recipe.steps.len());

        for (i, step) in recipe.steps.iter().enumerate() {
            let num = i + 1;
            let (kind, summary) = match step {
                RecipeStep::TransformColumn { column, op } => {
                    resolve_col(&sim_names, column)
                        .map_err(|e| format!("Paso {num}: {e}"))?;
                    if !valid_transform_op(op) {
                        return Err(format!("Paso {num}: transformación «{op}» no válida."));
                    }
                    ("transform_column", format!("Transformar «{column}» ({op})"))
                }
                RecipeStep::Replace {
                    column,
                    find,
                    case_sensitive,
                    regex,
                    ..
                } => {
                    if let Some(col) = column.as_deref().filter(|s| !s.is_empty()) {
                        resolve_col(&sim_names, col).map_err(|e| format!("Paso {num}: {e}"))?;
                    }
                    if find.is_empty() {
                        return Err(format!("Paso {num}: falta el texto a buscar."));
                    }
                    if *regex {
                        let pat = if *case_sensitive {
                            find.clone()
                        } else {
                            format!("(?i){find}")
                        };
                        Regex::new(&pat)
                            .map_err(|e| format!("Paso {num}: regex no válido ({e})."))?;
                    }
                    ("replace", format!("Reemplazar «{find}»"))
                }
                RecipeStep::Deduplicate { columns, .. } => {
                    if columns.is_empty() {
                        return Err(format!("Paso {num}: indica al menos una columna clave."));
                    }
                    for c in columns {
                        resolve_col(&sim_names, c).map_err(|e| format!("Paso {num}: {e}"))?;
                    }
                    ("deduplicate", format!("Eliminar duplicados ({})", columns.join(", ")))
                }
                RecipeStep::Formula {
                    expression,
                    target_column,
                    new_column_name,
                } => {
                    validate_formula_syntax(expression, &sim_names)
                        .map_err(|e| format!("Paso {num}: {e}"))?;
                    if let Some(target) = target_column.as_deref().filter(|s| !s.is_empty()) {
                        resolve_col(&sim_names, target)
                            .map_err(|e| format!("Paso {num}: {e}"))?;
                        ("formula", format!("Fórmula en «{target}»"))
                    } else {
                        let name = new_column_name
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| format!("Paso {num}: indica el nombre de la nueva columna."))?;
                        if sim_names
                            .iter()
                            .any(|n| n.to_lowercase() == name.to_lowercase())
                        {
                            return Err(format!("Paso {num}: ya existe la columna «{name}»."));
                        }
                        sim_names.push(name.to_owned());
                        ("formula", format!("Nueva columna «{name}» por fórmula"))
                    }
                }
                RecipeStep::SplitColumn { column, .. } => {
                    let copy = match &simulation {
                        Some(copy) => copy,
                        None => simulation.insert(self.validation_copy()?),
                    };
                    let result = copy.execute_steps(&recipe.steps[simulated..=i], simulated, epoch)?;
                    self.active(generation)?;
                    for (report, actual) in reports[simulated..].iter_mut().zip(&result.steps) {
                        report.rows_after = actual.rows_after;
                        report.columns_after = actual.columns_after;
                    }
                    simulated = i + 1;
                    total = result.final_rows;
                    sim_names = result.final_columns;
                    copy.history.lock().unwrap().undo.clear();
                    ("split_column", format!("Dividir «{column}»"))
                }
                RecipeStep::MergeColumns {
                    columns,
                    new_name,
                    remove_originals,
                    ..
                } => {
                    if columns.len() < 2 {
                        return Err(format!(
                            "Paso {num}: selecciona al menos dos columnas para combinar."
                        ));
                    }
                    let mut indices = Vec::with_capacity(columns.len());
                    let mut seen = HashSet::new();
                    for c in columns {
                        let idx = resolve_col(&sim_names, c)
                            .map_err(|e| format!("Paso {num}: {e}"))?;
                        if !seen.insert(idx) {
                            return Err(format!("Paso {num}: columna «{c}» repetida."));
                        }
                        indices.push(idx);
                    }
                    let name = new_name.trim();
                    if name.is_empty() {
                        return Err(format!("Paso {num}: falta el nombre de la nueva columna."));
                    }
                    let remaining: HashSet<String> = sim_names
                        .iter()
                        .enumerate()
                        .filter(|(k, _)| !(*remove_originals && seen.contains(k)))
                        .map(|(_, n)| n.to_lowercase())
                        .collect();
                    if remaining.contains(&name.to_lowercase()) {
                        return Err(format!("Paso {num}: ya existe la columna «{name}»."));
                    }
                    sim_names.push(name.to_owned());
                    if *remove_originals {
                        indices.sort_unstable_by(|a, b| b.cmp(a));
                        for idx in indices {
                            sim_names.remove(idx);
                        }
                    }
                    ("merge_columns", format!("Combinar columnas en «{name}»"))
                }
                RecipeStep::FillBlanks { column, mode, .. } => {
                    resolve_col(&sim_names, column).map_err(|e| format!("Paso {num}: {e}"))?;
                    if !matches!(mode.as_str(), "down" | "up" | "constant") {
                        return Err(format!("Paso {num}: modo «{mode}» no válido."));
                    }
                    ("fill_blanks", format!("Rellenar huecos en «{column}» ({mode})"))
                }
                RecipeStep::RegexExtract {
                    column,
                    pattern,
                    group,
                    new_name,
                    ..
                } => {
                    if pattern.is_empty() {
                        return Err(format!("Paso {num}: la expresión regular no puede estar vacía."));
                    }
                    let idx =
                        resolve_col(&sim_names, column).map_err(|e| format!("Paso {num}: {e}"))?;
                    let name = new_name.trim();
                    if name.is_empty() {
                        return Err(format!("Paso {num}: falta el nombre de la nueva columna."));
                    }
                    if sim_names
                        .iter()
                        .any(|n| n.to_lowercase() == name.to_lowercase())
                    {
                        return Err(format!("Paso {num}: ya existe la columna «{name}»."));
                    }
                    let re = Regex::new(pattern)
                        .map_err(|e| format!("Paso {num}: regex no válido ({e})."))?;
                    if *group >= re.captures_len() {
                        return Err(format!(
                            "Paso {num}: el grupo {group} no existe en el patrón."
                        ));
                    }
                    sim_names.insert(idx + 1, name.to_owned());
                    ("regex_extract", format!("Extraer regex a «{name}»"))
                }
                RecipeStep::FilterKeep {
                    column,
                    op,
                    value,
                    value2,
                    case_sensitive,
                } => {
                    let idx =
                        resolve_col(&sim_names, column).map_err(|e| format!("Paso {num}: {e}"))?;
                    let q = filter::Query {
                        search: String::new(),
                        case_sensitive: *case_sensitive,
                        mode: "all".into(),
                        groups: vec![filter::Group {
                            mode: "all".into(),
                            rules: vec![filter::Rule {
                                column: idx,
                                op: op.clone(),
                                value: value.clone(),
                                value2: value2.clone(),
                            }],
                        }],
                    };
                    filter::compile(&q, sim_names.len())
                        .map_err(|e| format!("Paso {num}: {e}"))?;
                    ("filter_keep", format!("Conservar filas donde «{column}» {op}"))
                }
                RecipeStep::AddColumn { name, .. } => {
                    let trimmed = name.trim();
                    if trimmed.is_empty() {
                        return Err(format!("Paso {num}: falta el nombre de la columna."));
                    }
                    if sim_names
                        .iter()
                        .any(|n| n.to_lowercase() == trimmed.to_lowercase())
                    {
                        return Err(format!("Paso {num}: ya existe la columna «{trimmed}»."));
                    }
                    sim_names.push(trimmed.to_owned());
                    ("add_column", format!("Añadir columna «{trimmed}»"))
                }
                RecipeStep::RemoveColumn { column } => {
                    let idx =
                        resolve_col(&sim_names, column).map_err(|e| format!("Paso {num}: {e}"))?;
                    if sim_names.len() <= 1 {
                        return Err(format!(
                            "Paso {num}: el archivo necesita al menos una columna."
                        ));
                    }
                    sim_names.remove(idx);
                    ("remove_column", format!("Eliminar columna «{column}»"))
                }
            };
            reports.push(StepReport {
                index: i,
                kind: kind.into(),
                summary,
                rows_after: total,
                columns_after: sim_names.len(),
            });
        }

        Ok(RecipeRunResult {
            steps: reports,
            final_columns: sim_names,
            final_rows: total,
            info: None,
        })
    }

    fn apply_filter_keep(
        &self,
        column: usize,
        op: &str,
        value: &str,
        value2: &str,
        case_sensitive: bool,
    ) -> Result<u64> {
        let token = self.start();
        let (total, width, layout, edits, start_rev) = {
            let h = self.history.lock().unwrap();
            let (total, width) = self.ready(&h)?;
            let v = self.view.read().unwrap();
            (total, width, h.layout.clone(), h.edits.clone(), v.revision)
        };
        let q = filter::Query {
            search: String::new(),
            case_sensitive,
            mode: "all".into(),
            groups: vec![filter::Group {
                mode: "all".into(),
                rules: vec![filter::Rule {
                    column,
                    op: op.to_owned(),
                    value: value.to_owned(),
                    value2: value2.to_owned(),
                }],
            }],
        };
        let compiled = filter::compile(&q, width)?;
        let mut reader = self.new_reader()?;
        let mut next = None;
        let mut row = ByteRecord::new();
        let mut to_remove = Vec::new();
        for id in 0..total {
            if id.is_multiple_of(4096) {
                self.active(token)?;
                self.work.store(id, Relaxed);
            }
            self.read_logical(&mut reader, &mut next, id, &mut row, &layout, &edits)?;
            if !compiled.matches(&row) {
                if to_remove.len() >= FILTER_REMOVE_CAP {
                    return Err(format!(
                        "El filtro eliminaría más de {FILTER_REMOVE_CAP} filas en memoria."
                    ));
                }
                to_remove.push((id, layout.source(id)));
            }
        }
        self.active(token)?;
        self.check_source()?;
        let removed = to_remove.len() as u64;
        if removed == 0 {
            return Ok(0);
        }
        let mut h = self.history.lock().unwrap();
        if self.view.read().unwrap().revision != start_rev {
            return Err("El archivo cambió durante el filtrado. Vuelve a intentarlo.".into());
        }
        let ix = self.index.read().unwrap();
        self.ensure_live_layout(&mut h, &ix);
        drop(ix);
        self.active(token)?;
        let mutation = Mutation::RemoveRows(to_remove);
        self.apply_change(&mut h, &mutation, true)?;
        h.undo.push(mutation);
        h.redo.clear();
        Ok(removed)
    }

    pub fn run_recipe(&self, recipe: Recipe) -> Result<RecipeRunResult> {
        let epoch = self.cancel_epoch.load(Relaxed);
        self.validate_recipe(&recipe)?;
        self.execute_steps(&recipe.steps, 0, epoch)
    }

    fn execute_steps(&self, steps: &[RecipeStep], offset: usize, epoch: u64) -> Result<RecipeRunResult> {
        let (undo_len, prev_redo) = {
            let h = self.history.lock().unwrap();
            (h.undo.len(), h.redo.clone())
        };
        let mut reports = Vec::with_capacity(steps.len());

        for (i, step) in steps.iter().enumerate() {
            let i = offset + i;
            let exec_res = (|| -> Result<(&'static str, String)> {
                if self.cancel_epoch.load(Relaxed) != epoch {
                    return Err("Operación cancelada.".into());
                }
                let (_, names) = self.column_names()?;
                match step {
                    RecipeStep::TransformColumn { column, op } => {
                        let col = resolve_col(&names, column)?;
                        let res = self.transform_column(TransformRequest {
                            column: col,
                            op: op.clone(),
                            filtered_only: false,
                            dry_run: false,
                        })?;
                        Ok((
                            "transform_column",
                            format!("Transformadas {} celdas en «{column}»", res.cells),
                        ))
                    }
                    RecipeStep::Replace {
                        column,
                        find,
                        replace,
                        case_sensitive,
                        regex,
                    } => {
                        let col = column
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .map(|c| resolve_col(&names, c))
                            .transpose()?;
                        let res = self.replace_all(ReplaceRequest {
                            find: find.clone(),
                            replace: replace.clone(),
                            column: col,
                            case_sensitive: *case_sensitive,
                            regex: *regex,
                            filtered_only: false,
                            dry_run: false,
                        })?;
                        Ok((
                            "replace",
                            format!("Reemplazadas {} coincidencias ({} celdas)", res.matches, res.cells),
                        ))
                    }
                    RecipeStep::Deduplicate {
                        columns,
                        case_sensitive,
                    } => {
                        let cols = columns
                            .iter()
                            .map(|c| resolve_col(&names, c))
                            .collect::<Result<Vec<_>>>()?;
                        let res = self.duplicates(DuplicateRequest {
                            columns: cols,
                            mode: "remove".into(),
                            filtered_only: false,
                            case_sensitive: *case_sensitive,
                        })?;
                        Ok((
                            "deduplicate",
                            format!("Eliminadas {} filas duplicadas", res.redundant_rows),
                        ))
                    }
                    RecipeStep::Formula {
                        expression,
                        target_column,
                        new_column_name,
                    } => {
                        let target = target_column
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .map(|c| resolve_col(&names, c))
                            .transpose()?;
                        let res = self.apply_formula(FormulaRequest {
                            expression: expression.clone(),
                            target_column: target,
                            new_column_name: if target.is_none() {
                                new_column_name.clone()
                            } else {
                                None
                            },
                            insert_at: None,
                            filtered_only: false,
                            dry_run: false,
                        })?;
                        Ok((
                            "formula",
                            format!(
                                "Fórmula aplicada ({} celdas, {} errores)",
                                res.cells_changed, res.error_count
                            ),
                        ))
                    }
                    RecipeStep::SplitColumn {
                        column,
                        delimiter,
                        regex,
                        max_parts,
                        prefix,
                        trim_parts,
                        keep_original,
                    } => {
                        let col = resolve_col(&names, column)?;
                        let res = self.advanced_transform(AdvancedTransformRequest {
                            dry_run: false,
                            op: AdvancedTransform::SplitColumn {
                                column: col,
                                delimiter: delimiter.clone(),
                                regex: *regex,
                                max_parts: *max_parts,
                                prefix: prefix.clone(),
                                trim_parts: *trim_parts,
                                keep_original: *keep_original,
                            },
                        })?;
                        Ok((
                            "split_column",
                            format!("Dividida «{column}» en {} columnas", res.columns_created.len()),
                        ))
                    }
                    RecipeStep::MergeColumns {
                        columns,
                        separator,
                        new_name,
                        skip_empty,
                        remove_originals,
                    } => {
                        let cols = columns
                            .iter()
                            .map(|c| resolve_col(&names, c))
                            .collect::<Result<Vec<_>>>()?;
                        self.advanced_transform(AdvancedTransformRequest {
                            dry_run: false,
                            op: AdvancedTransform::MergeColumns {
                                columns: cols,
                                separator: separator.clone(),
                                new_name: new_name.clone(),
                                skip_empty: *skip_empty,
                                remove_originals: *remove_originals,
                            },
                        })?;
                        Ok(("merge_columns", format!("Combinadas columnas en «{new_name}»")))
                    }
                    RecipeStep::FillBlanks {
                        column,
                        mode,
                        value,
                    } => {
                        let col = resolve_col(&names, column)?;
                        let res = self.advanced_transform(AdvancedTransformRequest {
                            dry_run: false,
                            op: AdvancedTransform::FillBlanks {
                                column: col,
                                mode: mode.clone(),
                                value: value.clone(),
                                filtered_only: false,
                            },
                        })?;
                        Ok((
                            "fill_blanks",
                            format!("Rellenadas {} celdas en «{column}»", res.cells_changed),
                        ))
                    }
                    RecipeStep::RegexExtract {
                        column,
                        pattern,
                        group,
                        new_name,
                        fallback,
                    } => {
                        let col = resolve_col(&names, column)?;
                        self.advanced_transform(AdvancedTransformRequest {
                            dry_run: false,
                            op: AdvancedTransform::RegexExtract {
                                column: col,
                                pattern: pattern.clone(),
                                group: *group,
                                new_name: new_name.clone(),
                                fallback: fallback.clone(),
                            },
                        })?;
                        Ok(("regex_extract", format!("Extraído regex en «{new_name}»")))
                    }
                    RecipeStep::FilterKeep {
                        column,
                        op,
                        value,
                        value2,
                        case_sensitive,
                    } => {
                        let col = resolve_col(&names, column)?;
                        let removed = self.apply_filter_keep(col, op, value, value2, *case_sensitive)?;
                        Ok((
                            "filter_keep",
                            format!("Eliminadas {removed} filas que no cumplían el filtro"),
                        ))
                    }
                    RecipeStep::AddColumn { name, initial } => {
                        self.structure(Structure::AddColumn {
                            at: names.len(),
                            name: name.clone(),
                            initial: initial.clone(),
                        })?;
                        Ok(("add_column", format!("Añadida columna «{name}»")))
                    }
                    RecipeStep::RemoveColumn { column } => {
                        let col = resolve_col(&names, column)?;
                        self.structure(Structure::RemoveColumn { at: col })?;
                        Ok(("remove_column", format!("Eliminada columna «{column}»")))
                    }
                }
            })();

            let exec_res = exec_res.and_then(|report| {
                if self.cancel_epoch.load(Relaxed) != epoch {
                    Err("Operación cancelada.".into())
                } else {
                    Ok(report)
                }
            });
            match exec_res {
                Ok((kind, summary)) => {
                    let (rows_after, cols_after) = self.column_names()?;
                    reports.push(StepReport {
                        index: i,
                        kind: kind.into(),
                        summary,
                        rows_after,
                        columns_after: cols_after.len(),
                    });
                }
                Err(msg) => {
                    // Roll back every mutation applied by earlier steps atomically,
                    // breaking immediately if undo fails to prevent an infinite busy loop.
                    let mut rollback_err: Option<String> = None;
                    while self.history.lock().unwrap().undo.len() > undo_len {
                        if let Err(re) = self.history(false) {
                            rollback_err = Some(re);
                            break;
                        }
                    }
                    self.history.lock().unwrap().redo = if rollback_err.is_none() {
                        prev_redo
                    } else {
                        Default::default()
                    };
                    return if let Some(re) = rollback_err {
                        Err(format!(
                            "Paso {}: {msg} (además, no se pudo revertir por completo: {re})",
                            i + 1
                        ))
                    } else {
                        Err(format!("Paso {}: {msg}", i + 1))
                    };
                }
            }
        }

        // Collapse all recipe mutations into a single atomic undo entry.
        {
            let mut h = self.history.lock().unwrap();
            if h.undo.len() > undo_len {
                let mut drained: Vec<Mutation> = h.undo.drain(undo_len..).collect();
                if drained.len() == 1 {
                    h.undo.push(drained.pop().unwrap());
                } else {
                    h.undo.push(Mutation::Batch(drained));
                }
            }
        }

        let (final_rows, final_columns) = self.column_names()?;
        Ok(RecipeRunResult {
            steps: reports,
            final_columns,
            final_rows,
            info: Some(self.info()),
        })
    }
}

// ---------- JSON Import / Export ----------

pub fn save_recipe(recipe: &Recipe, path: &Path) -> Result<()> {
    let destination = crate::engine::recovery::export_stamp(path, [])?;
    validate_recipe_struct(recipe)?;
    let parent = output_parent(path)?;
    let mut tmp = NamedTempFile::new_in(parent).map_err(err)?;
    let mut out = BufWriter::new(tmp.as_file_mut());
    serde_json::to_writer_pretty(&mut out, recipe).map_err(err)?;
    out.write_all(b"\n").map_err(err)?;
    out.flush().map_err(err)?;
    drop(out);
    tmp.as_file().sync_all().map_err(err)?;
    crate::engine::recovery::publish(tmp, path, destination)?;
    Ok(())
}

pub fn load_recipe(path: &Path) -> Result<Recipe> {
    let file = File::open(path).map_err(err)?;
    let meta = file.metadata().map_err(err)?;
    if !meta.is_file() {
        return Err("La ruta de receta no es un archivo regular.".into());
    }
    if meta.len() > MAX_RECIPE_BYTES {
        return Err("El archivo de receta supera el tamaño máximo de 1 MiB.".into());
    }
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(MAX_RECIPE_BYTES as usize + 1));
    file.take(MAX_RECIPE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(err)?;
    if bytes.len() as u64 > MAX_RECIPE_BYTES {
        return Err("El archivo de receta supera el tamaño máximo de 1 MiB.".into());
    }
    let recipe: Recipe = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Archivo de receta JSON no válido: {e}"))?;
    validate_recipe_struct(&recipe)?;
    Ok(recipe)
}

// ---------- Batch execution ----------

pub fn run_recipe_batch(
    inputs: &[PathBuf],
    out_dir: &Path,
    recipe: &Recipe,
    options: &BatchOptions,
    validate_dest: impl Fn(&Path) -> Result<()>,
) -> Result<BatchRunResult> {
    validate_recipe_struct(recipe)?;
    let out_dir_clean: PathBuf = out_dir.components().collect();
    validate_output_dir(&out_dir_clean)?;
    if !out_dir_clean.is_dir() {
        return Err("La carpeta de salida no existe o no es un directorio.".into());
    }
    if inputs.is_empty() || inputs.len() > MAX_BATCH_FILES {
        return Err(format!(
            "Selecciona entre 1 y {MAX_BATCH_FILES} archivos para procesar en lote."
        ));
    }
    let canon_inputs: HashSet<PathBuf> = inputs
        .iter()
        .filter_map(|p| p.canonicalize().ok())
        .collect();
    let fmt = match options.format.as_str() {
        "" => "csv",
        other @ ("csv" | "tsv" | "json" | "jsonl" | "xlsx") => other,
        _ => return Err("Formato de salida no válido.".into()),
    };
    let ext = fmt;
    let suffix = match options.suffix.trim() {
        "" => String::new(),
        raw => sanitize_filename_segment(raw),
    };
    let mut used_names: HashSet<String> = HashSet::new();
    let mut files = Vec::with_capacity(inputs.len());
    let mut succeeded = 0usize;
    let mut failed = 0usize;

    for input in inputs {
        let input_name = input
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("archivo")
            .to_owned();
        let stripped = input_name
            .strip_suffix(".gz")
            .or_else(|| input_name.strip_suffix(".GZ"))
            .unwrap_or(&input_name);
        let stem = stripped
            .rsplit_once('.')
            .map(|(b, _)| b)
            .unwrap_or(stripped);
        let base = sanitize_filename_segment(stem);
        let base_out = format!("{base}{suffix}");
        let mut out_name = format!("{base_out}.{ext}");
        if !used_names.insert(destination::filename_key(&out_name)) {
            let mut n = 2usize;
            loop {
                let candidate = format!("{base_out}_{n}.{ext}");
                if used_names.insert(destination::filename_key(&candidate)) {
                    out_name = candidate;
                    break;
                }
                n += 1;
            }
        }
        let dest = out_dir_clean.join(&out_name);

        let result = (|| -> Result<(u64, u64, usize)> {
            validate_dest(&dest)?;
            if let Ok(canon_dest) = dest.canonicalize() {
                if canon_inputs.contains(&canon_dest)
                    || inputs.iter().any(|src| same_file::is_same_file(src, &dest).unwrap_or(false))
                {
                    return Err(format!(
                        "El destino «{out_name}» coincide con un archivo de entrada del lote."
                    ));
                }
            }
            if !options.overwrite && dest.exists() {
                return Err(format!("Ya existe «{out_name}» en la carpeta de salida."));
            }
            let doc = Document::open(Some(input.clone()), Format::default())?;
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                let st = doc.status();
                if let Some(e) = st.error {
                    doc.close();
                    return Err(e);
                }
                if st.ready {
                    break;
                }
                if Instant::now() >= deadline {
                    doc.close();
                    return Err("Tiempo de espera agotado al leer el archivo.".into());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let rows_in = doc.status().total;
            let run_res = doc.run_recipe(recipe.clone());
            let run = match run_res {
                Ok(r) => r,
                Err(e) => {
                    doc.close();
                    return Err(e);
                }
            };
            let save_res = doc.convert_with(
                &dest,
                SaveOptions {
                    filtered: false,
                    bom: options.bom,
                    columns: None,
                    format: Some(fmt.to_owned()),
                },
            );
            doc.close();
            save_res?;
            Ok((rows_in, run.final_rows, run.steps.len()))
        })();

        match result {
            Ok((rows_in, rows_out, steps_applied)) => {
                succeeded += 1;
                files.push(BatchFileReport {
                    input_name,
                    output_name: Some(out_name),
                    ok: true,
                    rows_in,
                    rows_out,
                    steps_applied,
                    error: None,
                });
            }
            Err(e) => {
                failed += 1;
                files.push(BatchFileReport {
                    input_name,
                    output_name: None,
                    ok: false,
                    rows_in: 0,
                    rows_out: 0,
                    steps_applied: 0,
                    error: Some(e),
                });
            }
        }
    }

    Ok(BatchRunResult {
        total_files: inputs.len(),
        succeeded,
        failed,
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn robust_explicit_cancel_survives_step_restart_and_validation_copy() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), "id,value\n1,a\n").unwrap();
        let doc = Document::open(Some(file.path().into()), Format::default()).unwrap();
        let epoch = doc.cancel_epoch.load(Relaxed);
        let copy = doc.validation_copy().unwrap();
        let steps = [RecipeStep::AddColumn {
            name: "extra".into(),
            initial: String::new(),
        }];
        let validation_token = copy.start();
        doc.cancel();
        assert!(copy.active(validation_token).is_err());
        for d in [doc.as_ref(), &copy] {
            d.start();
            assert!(d
                .execute_steps(&steps, 1, epoch)
                .err()
                .unwrap()
                .contains("cancelada"));
            assert!(!d.status().undo);
            assert_eq!(d.status().width, 2);
        }
        doc.run_recipe(Recipe {
            steps: steps.to_vec(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(doc.status().width, 3);
    }
}
