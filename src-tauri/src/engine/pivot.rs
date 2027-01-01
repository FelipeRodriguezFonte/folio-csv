//! 1D/2D pivot tables with exact weighted aggregation (no Simpson's paradox)
//! and bounded chart data series (bar, line, pie, histogram, scatter + SVG export).
use super::*;
use tempfile::NamedTempFile;

const PIVOT_ROW_CAP: usize = 100_000;
const PIVOT_COL_CAP: usize = 2_000;
const MAX_TOP_ROWS: usize = 500;
const MAX_TOP_COLS: usize = 50;
const MAX_SVG_BYTES: usize = 10 * 1024 * 1024;

#[derive(Clone, Debug, Default)]
struct AggAcc {
    count: u64,
    non_empty: u64,
    numeric_count: u64,
    sum: AggregateSum,
    min: Option<f64>,
    max: Option<f64>,
}

impl AggAcc {
    fn observe(&mut self, value: Option<&str>) {
        self.count += 1;
        let Some(v) = value else { return };
        if v.is_empty() {
            return;
        }
        self.non_empty += 1;
        if let Some(n) = number(v) {
            if n.is_finite() {
                self.numeric_count += 1;
                self.sum.add(n);
                self.min = Some(self.min.map_or(n, |m| m.min(n)));
                self.max = Some(self.max.map_or(n, |m| m.max(n)));
            }
        }
    }

    fn merge(&mut self, other: &AggAcc) {
        self.count += other.count;
        self.non_empty += other.non_empty;
        self.numeric_count += other.numeric_count;
        self.sum.merge(other.sum);
        if let Some(n) = other.min {
            self.min = Some(self.min.map_or(n, |m| m.min(n)));
        }
        if let Some(n) = other.max {
            self.max = Some(self.max.map_or(n, |m| m.max(n)));
        }
    }

    fn eval(&self, agg: &str) -> Option<f64> {
        match agg {
            "count" => Some(self.count as f64),
            "count_non_empty" => Some(self.non_empty as f64),
            "sum" => self.sum.result(self.numeric_count, false),
            "avg" => self.sum.result(self.numeric_count, true),
            "min" => self.min,
            "max" => self.max,
            _ => None,
        }
    }
}

// Avoid allocating a key for every input row when groups repeat.
fn group_entry<'a, T: Default>(map: &'a mut HashMap<String, T>, key: &str) -> &'a mut T {
    if !map.contains_key(key) {
        map.insert(key.to_owned(), T::default());
    }
    map.get_mut(key).unwrap()
}

fn unique_label(existing: &[String], base: &str) -> String {
    if !existing.iter().any(|k| k == base) {
        return base.to_owned();
    }
    let alt = format!("{base} (resto)");
    if !existing.iter().any(|k| k == &alt) {
        return alt;
    }
    let mut n = 2usize;
    loop {
        let cand = format!("{base} ({n})");
        if !existing.iter().any(|k| k == &cand) {
            return cand;
        }
        n += 1;
    }
}

fn check_agg(agg: &str, value_column: Option<usize>, width: usize) -> Result<&'static str> {
    let norm = match agg {
        "" | "count" => "count",
        "count_non_empty" => "count_non_empty",
        "sum" => "sum",
        "avg" => "avg",
        "min" => "min",
        "max" => "max",
        _ => return Err("Agregación no válida.".into()),
    };
    if matches!(norm, "sum" | "avg" | "min" | "max" | "count_non_empty") {
        let vc = value_column.ok_or("Selecciona una columna de valor para esta agregación.")?;
        if vc >= width {
            return Err("Columna de valor no válida.".into());
        }
    } else if let Some(vc) = value_column {
        if vc >= width {
            return Err("Columna de valor no válida.".into());
        }
    }
    Ok(norm)
}

// ---------- A. Pivot Tables ----------

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PivotRequest {
    pub row_column: usize,
    pub col_column: Option<usize>,
    pub value_column: Option<usize>,
    pub agg: String,
    pub filtered: bool,
    pub top_rows: usize,
    pub top_cols: usize,
    pub sort_by: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PivotRow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
    pub label: String,
    pub cells: Vec<Option<f64>>,
    pub total: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PivotResult {
    pub row_header: String,
    pub col_header: Option<String>,
    pub value_header: Option<String>,
    pub agg: String,
    pub col_keys: Vec<String>,
    pub rows: Vec<PivotRow>,
    pub col_totals: Vec<Option<f64>>,
    pub grand_total: Option<f64>,
    pub total_input_rows: u64,
    pub total_row_groups: usize,
    pub total_col_groups: usize,
    pub omitted_rows: usize,
    pub omitted_cols: usize,
    pub rows_capped: bool,
    pub cols_capped: bool,
}

struct PivotSnapshot {
    total: u64,
    width: usize,
    names: Vec<String>,
    layout: Arc<Layout>,
    edits: Arc<Edits>,
    ids: Option<Arc<Vec<u64>>>,
}

fn snapshot(doc: &Arc<Document>, filtered: bool) -> Result<PivotSnapshot> {
    let h = doc.history.lock().unwrap();
    let (full_total, width) = doc.ready(&h)?;
    let cols = if h.layout.live() {
        h.layout.metadata()
    } else {
        doc.base_columns(width)
    };
    let ids = if filtered {
        doc.view.read().unwrap().visible_ids().cloned()
    } else {
        None
    };
    let total = ids.as_ref().map_or(full_total, |v| v.len() as u64);
    Ok(PivotSnapshot {
        total,
        width,
        names: cols.into_iter().map(|c| c.name).collect(),
        layout: h.layout.clone(),
        edits: h.edits.clone(),
        ids,
    })
}

pub fn pivot_table(doc: &Arc<Document>, req: &PivotRequest) -> Result<PivotResult> {
    build_pivot(doc, req, false)
}

fn build_pivot(doc: &Arc<Document>, req: &PivotRequest, full: bool) -> Result<PivotResult> {
    let token = doc.start();
    let snap = snapshot(doc, req.filtered)?;
    if req.row_column >= snap.width {
        return Err("Columna de filas no válida.".into());
    }
    if req.col_column.is_some_and(|c| c >= snap.width) {
        return Err("Columna de columnas no válida.".into());
    }
    let agg = check_agg(&req.agg, req.value_column, snap.width)?;
    let top_rows = if full {
        PIVOT_ROW_CAP
    } else if req.top_rows == 0 {
        50
    } else {
        req.top_rows.clamp(1, MAX_TOP_ROWS)
    };
    let top_cols = if full {
        PIVOT_COL_CAP
    } else if req.top_cols == 0 {
        15
    } else {
        req.top_cols.clamp(1, MAX_TOP_COLS)
    };
    doc.check_source()?;

    let mut row_totals: HashMap<String, AggAcc> = HashMap::new();
    let mut col_totals: HashMap<String, AggAcc> = HashMap::new();
    let mut matrix: HashMap<String, HashMap<String, AggAcc>> = HashMap::new();
    let mut capped_other_total = AggAcc::default();
    let mut capped_other_by_row: HashMap<String, AggAcc> = HashMap::new();
    let mut grand = AggAcc::default();
    let mut rows_capped = false;
    let mut cols_capped = false;

    let mut reader = doc.new_reader()?;
    let mut next = None;
    let mut row = ByteRecord::new();

    for pos in 0..snap.total {
        if pos.is_multiple_of(4096) {
            doc.active(token)?;
            doc.work.store(pos, Relaxed);
        }
        let id = snap.ids.as_ref().map_or(pos, |v| v[pos as usize]);
        doc.read_logical(&mut reader, &mut next, id, &mut row, &snap.layout, &snap.edits)?;
        let rk = text(&row, req.row_column);
        let val = req.value_column.map(|vc| text(&row, vc));

        let r_exists = if let Some(acc) = row_totals.get_mut(rk) {
            acc.observe(val);
            true
        } else if row_totals.len() >= PIVOT_ROW_CAP {
            rows_capped = true;
            false
        } else {
            let mut acc = AggAcc::default();
            acc.observe(val);
            row_totals.insert(rk.to_owned(), acc);
            true
        };
        // The row cap limits stored matrix cells, never the input to totals.
        grand.observe(val);
        if let Some(cc) = req.col_column {
            let ck = text(&row, cc);
            if col_totals.len() >= PIVOT_COL_CAP && !col_totals.contains_key(ck) {
                cols_capped = true;
                capped_other_total.observe(val);
                if r_exists {
                    group_entry(&mut capped_other_by_row, rk).observe(val);
                }
            } else {
                group_entry(&mut col_totals, ck).observe(val);
                if full && row_totals.len().saturating_mul(col_totals.len()) > 10_000_000 {
                    return Err("La tabla completa supera el límite de exportación. Filtra los datos antes de exportar.".into());
                }
                if r_exists {
                    let cells = group_entry(&mut matrix, rk);
                    group_entry(cells, ck).observe(val);
                }
            }
        }
    }
    doc.active(token)?;
    doc.check_source()?;
    doc.work.store(snap.total, Relaxed);

    let total_row_groups = row_totals.len();
    let total_col_groups = col_totals.len();

    let (kept_cols, other_cols): (Vec<String>, Vec<String>) = if req.col_column.is_some() {
        let mut ranked: Vec<(String, f64)> = col_totals
            .iter()
            .map(|(k, acc)| (k.clone(), acc.eval(agg).unwrap_or(f64::NEG_INFINITY)))
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let split = top_cols.min(ranked.len());
        let kept = ranked[..split].iter().map(|(k, _)| k.clone()).collect();
        let rest = ranked[split..].iter().map(|(k, _)| k.clone()).collect();
        (kept, rest)
    } else {
        (Vec::new(), Vec::new())
    };
    let omitted_cols = other_cols.len();
    let has_others_col = !other_cols.is_empty() || cols_capped;
    let mut final_col_keys = kept_cols.clone();
    let mut final_col_totals: Vec<Option<f64>> = kept_cols
        .iter()
        .map(|k| col_totals.get(k).and_then(|a| a.eval(agg)))
        .collect();
    if has_others_col {
        let mut others_acc = capped_other_total.clone();
        for ck in &other_cols {
            if let Some(a) = col_totals.get(ck) {
                others_acc.merge(a);
            }
        }
        final_col_keys.push(unique_label(&final_col_keys, "Otros"));
        final_col_totals.push(others_acc.eval(agg));
    }

    // Sort rows deterministically before truncating to top_rows.
    let mut ranked_rows: Vec<(String, AggAcc)> = row_totals.into_iter().collect();
    let sort_by = if req.sort_by.is_empty() {
        "value_desc"
    } else {
        req.sort_by.as_str()
    };
    ranked_rows.sort_by(|a, b| match sort_by {
        "value_asc" => a
            .1
            .eval(agg)
            .unwrap_or(f64::INFINITY)
            .total_cmp(&b.1.eval(agg).unwrap_or(f64::INFINITY))
            .then_with(|| a.0.cmp(&b.0)),
        "label_asc" => a.0.cmp(&b.0),
        "label_desc" => b.0.cmp(&a.0),
        _ => b
            .1
            .eval(agg)
            .unwrap_or(f64::NEG_INFINITY)
            .total_cmp(&a.1.eval(agg).unwrap_or(f64::NEG_INFINITY))
            .then_with(|| a.0.cmp(&b.0)),
    });
    let omitted_rows = ranked_rows.len().saturating_sub(top_rows);
    if full
        && (rows_capped
            || cols_capped
            || ranked_rows.len().saturating_mul(final_col_keys.len()) > 10_000_000)
    {
        return Err("La tabla completa supera el límite de exportación. Filtra los datos antes de exportar.".into());
    }
    if omitted_rows > 0 && !rows_capped {
        // Merge accumulators (not displayed averages) for the preview remainder.
        let label = unique_label(
            &ranked_rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>(),
            "Otros",
        );
        let mut total = AggAcc::default();
        for (key, acc) in ranked_rows.drain(top_rows..) {
            total.merge(&acc);
            if let Some(cells) = matrix.remove(&key) {
                for (col, value) in cells {
                    matrix
                        .entry(label.clone())
                        .or_default()
                        .entry(col)
                        .or_default()
                        .merge(&value);
                }
            }
            if let Some(value) = capped_other_by_row.remove(&key) {
                capped_other_by_row
                    .entry(label.clone())
                    .or_default()
                    .merge(&value);
            }
        }
        ranked_rows.push((label, total));
    } else {
        ranked_rows.truncate(top_rows);
    }

    let mut rows: Vec<PivotRow> = ranked_rows
        .into_iter()
        .map(|(rk, r_acc)| {
            let mut cells = Vec::with_capacity(final_col_keys.len());
            if req.col_column.is_some() {
                let row_map = matrix.get(&rk);
                for ck in &kept_cols {
                    cells.push(row_map.and_then(|m| m.get(ck)).and_then(|a| a.eval(agg)));
                }
                if has_others_col {
                    let mut acc = AggAcc::default();
                    let mut hit = false;
                    if let Some(m) = row_map {
                        for ck in &other_cols {
                            if let Some(a) = m.get(ck) {
                                acc.merge(a);
                                hit = true;
                            }
                        }
                    }
                    if let Some(ca) = capped_other_by_row.get(&rk) {
                        acc.merge(ca);
                        hit = true;
                    }
                    cells.push(if hit { acc.eval(agg) } else { None });
                }
            }
            PivotRow {
                source_label: None,
                label: rk,
                cells,
                total: r_acc.eval(agg),
            }
        })
        .collect();

    // Rename only display labels, after all lookups by the original keys.
    if let Some(i) = final_col_keys.iter().position(|k| k == "Total") {
        final_col_keys[i] = unique_label(&final_col_keys, "Total (dato)");
    }
    if let Some(i) = rows.iter().position(|r| r.label == "Total") {
        let labels = rows.iter().map(|r| r.label.clone()).collect::<Vec<_>>();
        rows[i].source_label = Some(rows[i].label.clone());
        rows[i].label = unique_label(&labels, "Total (dato)");
    }
    let mut row_header = snap.names[req.row_column].clone();
    if row_header == "Total" || final_col_keys.contains(&row_header) {
        row_header = unique_label(&final_col_keys, &format!("{row_header} (fila)"));
    }
    Ok(PivotResult {
        row_header,
        col_header: req.col_column.map(|c| snap.names[c].clone()),
        value_header: req.value_column.map(|c| snap.names[c].clone()),
        agg: agg.into(),
        col_keys: final_col_keys,
        rows,
        col_totals: final_col_totals,
        grand_total: grand.eval(agg),
        total_input_rows: snap.total,
        total_row_groups,
        total_col_groups,
        omitted_rows,
        omitted_cols,
        rows_capped,
        cols_capped,
    })
}

pub fn export_pivot(
    doc: &Arc<Document>,
    req: &PivotRequest,
    format: &str,
    path: &Path,
) -> Result<u64> {
    let destination = crate::engine::recovery::export_stamp(path, doc.path())?;
    let delim = match format {
        "" | "csv" => b',',
        "tsv" => b'\t',
        _ => return Err("Formato no válido. Elige CSV o TSV.".into()),
    };
    let result = build_pivot(doc, req, true)?;
    let parent = output_parent(path)?;
    let mut tmp = NamedTempFile::new_in(parent).map_err(err)?;
    {
        let mut w = csv::WriterBuilder::new()
            .delimiter(delim)
            .from_writer(tmp.as_file_mut());
        let mut header = vec![result.row_header.clone()];
        header.extend(result.col_keys.iter().cloned());
        header.push("Total".into());
        w.write_record(&header).map_err(err)?;
        let fmt_opt = |v: Option<f64>| {
            v.filter(|n| n.is_finite())
                .map(|n| {
                    let n = if n == 0.0 { 0.0 } else { n };
                    if n.fract() == 0.0 && n.abs() < 1e15 {
                        format!("{n:.0}")
                    } else {
                        let s = format!("{n:.10}");
                        let t = s.trim_end_matches('0').trim_end_matches('.');
                        if t == "-0" {
                            "0".to_owned()
                        } else {
                            t.to_owned()
                        }
                    }
                })
                .unwrap_or_default()
        };
        for r in &result.rows {
            let mut rec = Vec::with_capacity(header.len());
            rec.push(r.label.clone());
            for &c in &r.cells {
                rec.push(fmt_opt(c));
            }
            rec.push(fmt_opt(r.total));
            w.write_record(&rec).map_err(err)?;
        }
        let mut totals = vec!["Total".to_owned()];
        for &c in &result.col_totals {
            totals.push(fmt_opt(c));
        }
        totals.push(fmt_opt(result.grand_total));
        w.write_record(&totals).map_err(err)?;
        w.flush().map_err(err)?;
    }
    tmp.as_file().sync_all().map_err(err)?;
    doc.check_source()?;
    crate::engine::recovery::publish(tmp, path, destination)?;
    Ok(result.rows.len() as u64)
}

// ---------- B. Charts ----------

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChartRequest {
    pub kind: String,
    pub x_column: usize,
    pub y_column: Option<usize>,
    pub agg: String,
    pub filtered: bool,
    pub max_items: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartPoint {
    pub grouped: bool,
    pub label: String,
    pub value: f64,
    pub count: u64,
    pub x: Option<f64>,
    pub y: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartData {
    pub kind: String,
    pub x_label: String,
    pub y_label: String,
    pub total_rows: u64,
    pub series: Vec<ChartPoint>,
    pub total_groups: usize,
    pub omitted: usize,
    pub skipped_rows: u64,
    pub capped: bool,
    pub sampled: bool,
    pub correlation: Option<f64>,
}

pub fn chart_data(doc: &Arc<Document>, req: &ChartRequest) -> Result<ChartData> {
    let token = doc.start();
    let snap = snapshot(doc, req.filtered)?;
    if req.x_column >= snap.width {
        return Err("Columna del eje X no válida.".into());
    }
    let kind = req.kind.as_str();
    if !matches!(kind, "bar" | "line" | "pie" | "histogram" | "scatter") {
        return Err("Tipo de gráfico no válido.".into());
    }
    doc.check_source()?;
    let x_label = snap.names[req.x_column].clone();

    let mut reader = doc.new_reader()?;
    let mut next = None;
    let mut row = ByteRecord::new();

    match kind {
        "histogram" => {
            let bins = if req.max_items == 0 {
                15
            } else {
                req.max_items.clamp(5, 50)
            };
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            let mut numeric_count = 0u64;
            let mut skipped_rows = 0u64;
            for pos in 0..snap.total {
                if pos.is_multiple_of(4096) {
                    doc.active(token)?;
                    doc.work.store(pos, Relaxed);
                }
                let id = snap.ids.as_ref().map_or(pos, |v| v[pos as usize]);
                doc.read_logical(&mut reader, &mut next, id, &mut row, &snap.layout, &snap.edits)?;
                if let Some(n) = number(text(&row, req.x_column)).filter(|n| n.is_finite()) {
                    numeric_count += 1;
                    min = min.min(n);
                    max = max.max(n);
                } else {
                    skipped_rows += 1;
                }
            }
            if numeric_count == 0 {
                return Err("La columna seleccionada no contiene números válidos.".into());
            }
            let series = if min == max {
                vec![ChartPoint {
                    grouped: false,
                    label: if min == 0.0 { "0".into() } else { min.to_string() },
                    value: numeric_count as f64,
                    count: numeric_count,
                    x: Some(min),
                    y: Some(numeric_count as f64),
                }]
            } else {
                let mut counts = vec![0u64; bins];
                let raw_span = max - min;
                let use_scaled = !raw_span.is_finite();
                let scaled_min = min * 0.5;
                let scaled_span = max * 0.5 - scaled_min;
                let mut reader2 = doc.new_reader()?;
                let mut next2 = None;
                for pos in 0..snap.total {
                    if pos.is_multiple_of(4096) {
                        doc.active(token)?;
                        doc.work.store(pos, Relaxed);
                    }
                    let id = snap.ids.as_ref().map_or(pos, |v| v[pos as usize]);
                    doc.read_logical(&mut reader2, &mut next2, id, &mut row, &snap.layout, &snap.edits)?;
                    if let Some(n) = number(text(&row, req.x_column)).filter(|n| n.is_finite()) {
                        let frac = if use_scaled {
                            (n * 0.5 - scaled_min) / scaled_span
                        } else {
                            (n - min) / raw_span
                        };
                        let idx = if frac.is_finite() {
                            (frac * (bins as f64)).floor().clamp(0.0, (bins - 1) as f64) as usize
                        } else if n >= max {
                            bins - 1
                        } else {
                            0
                        };
                        counts[idx] += 1;
                    }
                }
                let step_est = if use_scaled { scaled_span / bins as f64 * 2.0 } else { raw_span / bins as f64 };
                let prec = if step_est < 0.01 {
                    4
                } else if step_est < 0.5 {
                    3
                } else {
                    1
                };
                counts
                    .into_iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let f0 = i as f64 / bins as f64;
                        let f1 = (i + 1) as f64 / bins as f64;
                        let lo = if use_scaled {
                            (scaled_min + scaled_span * f0) * 2.0
                        } else {
                            min + raw_span * f0
                        };
                        let hi = if use_scaled {
                            (scaled_min + scaled_span * f1) * 2.0
                        } else {
                            min + raw_span * f1
                        };
                        let mid = if use_scaled {
                            lo * 0.5 + hi * 0.5
                        } else {
                            (lo + hi) * 0.5
                        };
                        ChartPoint {
                            grouped: false,
                            label: format!("{lo:.prec$}–{hi:.prec$}"),
                            value: c as f64,
                            count: c,
                            x: mid.is_finite().then_some(mid),
                            y: Some(c as f64),
                        }
                    })
                    .collect()
            };
            doc.check_source()?;
            Ok(ChartData {
                kind: kind.into(),
                x_label,
                y_label: "Frecuencia".into(),
                total_rows: snap.total,
                total_groups: series.len(),
                series,
                omitted: 0,
                skipped_rows,
                capped: false,
                sampled: false,
                correlation: None,
            })
        }
        "scatter" => {
            let y_col = req
                .y_column
                .ok_or("Selecciona una columna numérica para el eje Y.")?;
            if y_col >= snap.width {
                return Err("Columna del eje Y no válida.".into());
            }
            let max_pts = if req.max_items == 0 {
                500
            } else {
                req.max_items.clamp(50, 2_000)
            };
            let mut reservoir: Vec<(f64, f64)> = Vec::with_capacity(max_pts);
            let mut skipped_rows = 0u64;
            // Online Welford/Pebay covariance (numerically stable for large-mean data).
            let mut n = 0u64;
            let (mut sx, mut sy) = (0.0f64, 0.0f64);
            let (mut mean_x, mut mean_y, mut m2x, mut m2y, mut cxy) = (0.0, 0.0, 0.0, 0.0, 0.0);
            let mut rng_state: u64 = 0x9E37_79B9_7F4A_7C15;
            for pos in 0..snap.total {
                if pos.is_multiple_of(4096) {
                    doc.active(token)?;
                    doc.work.store(pos, Relaxed);
                }
                let id = snap.ids.as_ref().map_or(pos, |v| v[pos as usize]);
                doc.read_logical(&mut reader, &mut next, id, &mut row, &snap.layout, &snap.edits)?;
                match (
                    number(text(&row, req.x_column)).filter(|v| v.is_finite()),
                    number(text(&row, y_col)).filter(|v| v.is_finite()),
                ) {
                    (Some(x), Some(y)) => {
                        n += 1;
                        let nf = n as f64;
                        // Rescale the accumulated moments before squaring large deltas.
                        if x.abs() > sx {
                            let ratio = sx / x.abs();
                            mean_x *= ratio;
                            m2x *= ratio * ratio;
                            cxy *= ratio;
                            sx = x.abs();
                        }
                        if y.abs() > sy {
                            let ratio = sy / y.abs();
                            mean_y *= ratio;
                            m2y *= ratio * ratio;
                            cxy *= ratio;
                            sy = y.abs();
                        }
                        let nx = if sx == 0.0 { 0.0 } else { x / sx };
                        let ny = if sy == 0.0 { 0.0 } else { y / sy };
                        let dx = nx - mean_x;
                        let dy = ny - mean_y;
                        mean_x += dx / nf;
                        mean_y += dy / nf;
                        let dx2 = nx - mean_x;
                        let dy2 = ny - mean_y;
                        m2x += dx * dx2;
                        m2y += dy * dy2;
                        cxy += dx * dy2;

                        // Deterministic Algorithm R reservoir sampling over 100% of valid pairs.
                        if reservoir.len() < max_pts {
                            reservoir.push((x, y));
                        } else {
                            rng_state = rng_state
                                .wrapping_mul(6364136223846793005)
                                .wrapping_add(1442695040888963407);
                            let j = (rng_state >> 32).wrapping_mul(n) >> 32;
                            if (j as usize) < max_pts {
                                reservoir[j as usize] = (x, y);
                            }
                        }
                    }
                    _ => skipped_rows += 1,
                }
            }
            if n == 0 {
                return Err("No hay pares numéricos válidos para el gráfico de dispersión.".into());
            }
            let den = (m2x.max(0.0) * m2y.max(0.0)).sqrt();
            let correlation = (den > 0.0 && den.is_finite() && cxy.is_finite())
                .then(|| (cxy / den).clamp(-1.0, 1.0));
            let sampled = n > max_pts as u64;
            let series: Vec<ChartPoint> = reservoir
                .into_iter()
                .map(|(x, y)| ChartPoint {
                    grouped: false,
                    label: format!("({x}, {y})"),
                    value: y,
                    count: 1,
                    x: Some(x),
                    y: Some(y),
                })
                .collect();
            doc.check_source()?;
            Ok(ChartData {
                kind: kind.into(),
                x_label,
                y_label: snap.names[y_col].clone(),
                total_rows: snap.total,
                total_groups: n as usize,
                series,
                omitted: 0,
                skipped_rows,
                capped: false,
                sampled,
                correlation,
            })
        }
        _ => {
            // bar / line / pie
            let agg = check_agg(&req.agg, req.y_column, snap.width)?;
            let max_items = if req.max_items == 0 {
                if kind == "pie" { 10 } else { 20 }
            } else {
                req.max_items.clamp(2, 100)
            };
            let mut groups: HashMap<String, AggAcc> = HashMap::new();
            let mut capped = false;
            for pos in 0..snap.total {
                if pos.is_multiple_of(4096) {
                    doc.active(token)?;
                    doc.work.store(pos, Relaxed);
                }
                let id = snap.ids.as_ref().map_or(pos, |v| v[pos as usize]);
                doc.read_logical(&mut reader, &mut next, id, &mut row, &snap.layout, &snap.edits)?;
                let xk = text(&row, req.x_column);
                let val = req.y_column.map(|yc| text(&row, yc));
                if let Some(acc) = groups.get_mut(xk) {
                    acc.observe(val);
                } else if groups.len() >= PIVOT_ROW_CAP {
                    capped = true;
                } else {
                    let mut acc = AggAcc::default();
                    acc.observe(val);
                    groups.insert(xk.to_owned(), acc);
                }
            }
            let total_groups = groups.len();
            let mut items: Vec<(String, AggAcc, f64)> = groups
                .into_iter()
                .filter_map(|(k, acc)| acc.eval(agg).map(|v| (k, acc, v)))
                .collect();

            if kind == "pie" && items.iter().any(|(_, _, v)| *v < 0.0) {
                return Err(
                    "Los gráficos de sectores no admiten valores negativos. Usa un gráfico de barras."
                        .into(),
                );
            }

            if kind == "line" {
                let len = items.len().max(1) as f64;
                let date_hits = items
                    .iter()
                    .filter(|(k, _, _)| filter::parse_date(k).is_some())
                    .count() as f64;
                let num_hits = items
                    .iter()
                    .filter(|(k, _, _)| number(k).is_some())
                    .count() as f64;
                if date_hits / len >= 0.8 {
                    let mut keyed: Vec<(i128, String, AggAcc, f64)> = items
                        .into_iter()
                        .map(|(k, acc, v)| (filter::parse_date(&k).unwrap_or(i128::MAX), k, acc, v))
                        .collect();
                    keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                    items = keyed.into_iter().map(|(_, k, acc, v)| (k, acc, v)).collect();
                } else if num_hits / len >= 0.8 {
                    let mut keyed: Vec<(f64, String, AggAcc, f64)> = items
                        .into_iter()
                        .map(|(k, acc, v)| (number(&k).unwrap_or(f64::INFINITY), k, acc, v))
                        .collect();
                    keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                    items = keyed.into_iter().map(|(_, k, acc, v)| (k, acc, v)).collect();
                } else {
                    items.sort_by(|a, b| a.0.cmp(&b.0));
                }
            } else {
                items.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
            }

            let omitted = items.len().saturating_sub(max_items);
            let mut other_acc = AggAcc::default();
            if omitted > 0 && kind == "pie" && matches!(agg, "count" | "sum") {
                for (_, acc, _) in &items[max_items..] {
                    other_acc.merge(acc);
                }
            }
            items.truncate(max_items);
            let mut series: Vec<ChartPoint> = items
                .into_iter()
                .map(|(label, acc, value)| ChartPoint {
                    grouped: false,
                    label,
                    value,
                    count: acc.count,
                    x: None,
                    y: None,
                })
                .collect();
            if omitted > 0 && kind == "pie" && matches!(agg, "count" | "sum") {
                if let Some(v) = other_acc.eval(agg) {
                    if v > 0.0 {
                        let existing: Vec<String> = series.iter().map(|p| p.label.clone()).collect();
                        series.push(ChartPoint {
                            grouped: true,
                            label: unique_label(&existing, "Otros"),
                            value: v,
                            count: other_acc.count,
                            x: None,
                            y: None,
                        });
                    }
                }
            }
            let y_label = match req.y_column {
                Some(yc) => format!("{} ({agg})", snap.names[yc]),
                None => "Recuento".into(),
            };
            doc.check_source()?;
            Ok(ChartData {
                kind: kind.into(),
                x_label,
                y_label,
                total_rows: snap.total,
                series,
                total_groups,
                omitted,
                skipped_rows: 0,
                capped,
                sampled: false,
                correlation: None,
            })
        }
    }
}

// The desktop serializes a small, static SVG vocabulary. Validate the XML
// structure, keeping user-provided labels separate from element attributes.
fn validate_chart_svg(svg: &str) -> Result<()> {
    use quick_xml::{events::Event, Reader, XmlVersion};
    const INVALID: &str = "El gráfico SVG es inválido o contiene elementos no permitidos.";
    if svg.chars().any(|c| c < ' ' && !matches!(c, '\n' | '\r' | '\t')) {
        return Err(INVALID.into());
    }
    let mut reader = Reader::from_str(svg);
    let mut depth = 0usize;
    let mut root = false;
    loop {
        let event = reader.read_event().map_err(|_| INVALID)?;
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                if depth == 0 {
                    if root || tag.name().as_ref() != "svg" {
                        return Err(INVALID.into());
                    }
                    root = true;
                } else if depth >= 64
                    || !matches!(
                        tag.name().as_ref(),
                        "g" | "rect" | "text" | "title" | "line" | "circle" | "path" | "polyline"
                    )
                {
                    return Err(INVALID.into());
                }
                for (i, attr) in tag.attributes().enumerate() {
                    if i >= 32 {
                        return Err(INVALID.into());
                    }
                    let attr = attr.map_err(|_| INVALID)?;
                    let value = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|_| INVALID)?;
                    let allowed = match attr.key.as_ref() {
                        "xmlns" => depth == 0 && value == "http://www.w3.org/2000/svg",
                        "style" => matches!(
                            value.trim().trim_end_matches(';'),
                            "cursor: pointer"
                                | "cursor: default"
                                | "cursor:pointer"
                                | "cursor:default"
                        ),
                        "fill" | "stroke" => {
                            value == "none"
                                || value.strip_prefix('#').is_some_and(|hex| {
                                    matches!(hex.len(), 3 | 6 | 8)
                                        && hex.bytes().all(|c| c.is_ascii_hexdigit())
                                })
                        }
                        "class" | "role" | "aria-label" | "viewBox" | "width" | "height" | "x"
                        | "y" | "x1" | "y1" | "x2" | "y2" | "cx" | "cy" | "rx" | "ry" | "r"
                        | "d" | "transform" | "points" | "font-family" | "font-size"
                        | "text-anchor" | "stroke-width" | "fill-opacity" => true,
                        _ => false,
                    };
                    if !allowed {
                        return Err(INVALID.into());
                    }
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                }
            }
            Event::End(_) => depth = depth.checked_sub(1).ok_or(INVALID)?,
            Event::Text(t) if depth > 0 || t.trim().is_empty() => {}
            Event::GeneralRef(r)
                if depth > 0
                    && (matches!(r.as_ref(), "amp" | "lt" | "gt" | "quot" | "apos")
                        || r.resolve_char_ref().map_err(|_| INVALID)?.is_some()) => {}
            Event::Eof if root && depth == 0 => return Ok(()),
            _ => return Err(INVALID.into()),
        }
    }
}

pub fn export_svg(svg: &str, path: &Path) -> Result<()> {
    let destination = crate::engine::recovery::export_stamp(path, [])?;
    if svg.len() > MAX_SVG_BYTES {
        return Err("El gráfico SVG supera el tamaño máximo permitido (10 MiB).".into());
    }
    let no_bom = svg.strip_prefix('\u{FEFF}').unwrap_or(svg);
    let trimmed = no_bom.trim_start();
    validate_chart_svg(trimmed)?;
    let parent = output_parent(path)?;
    let mut tmp = NamedTempFile::new_in(parent).map_err(err)?;
    tmp.as_file_mut()
        .write_all(trimmed.as_bytes())
        .map_err(err)?;
    tmp.as_file().sync_all().map_err(err)?;
    crate::engine::recovery::publish(tmp, path, destination)?;
    Ok(())
}
