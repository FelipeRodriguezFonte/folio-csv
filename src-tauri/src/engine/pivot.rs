//! 1D/2D pivot tables with exact weighted aggregation (no Simpson's paradox)
//! and bounded chart data series (bar, line, pie, histogram, scatter + SVG export).
use super::*;
use std::collections::HashSet;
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
    sum: f64,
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
                self.sum += n;
                self.min = Some(self.min.map_or(n, |m| m.min(n)));
                self.max = Some(self.max.map_or(n, |m| m.max(n)));
            }
        }
    }

    fn merge(&mut self, other: &AggAcc) {
        self.count += other.count;
        self.non_empty += other.non_empty;
        self.numeric_count += other.numeric_count;
        self.sum += other.sum;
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
            "sum" => (self.numeric_count > 0).then_some(self.sum),
            "avg" => (self.numeric_count > 0).then_some(self.sum / self.numeric_count as f64),
            "min" => self.min,
            "max" => self.max,
            _ => None,
        }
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
    let token = doc.start();
    let snap = snapshot(doc, req.filtered)?;
    if req.row_column >= snap.width {
        return Err("Columna de filas no válida.".into());
    }
    if req.col_column.is_some_and(|c| c >= snap.width) {
        return Err("Columna de columnas no válida.".into());
    }
    let agg = check_agg(&req.agg, req.value_column, snap.width)?;
    let top_rows = if req.top_rows == 0 {
        50
    } else {
        req.top_rows.clamp(1, MAX_TOP_ROWS)
    };
    let top_cols = if req.top_cols == 0 {
        15
    } else {
        req.top_cols.clamp(1, MAX_TOP_COLS)
    };
    doc.check_source()?;

    let mut row_totals: HashMap<String, AggAcc> = HashMap::new();
    let mut col_totals: HashMap<String, AggAcc> = HashMap::new();
    let mut matrix: HashMap<String, HashMap<String, AggAcc>> = HashMap::new();
    let mut grand = AggAcc::default();
    let mut rows_capped = false;
    let mut cols_capped = false;
    let mut known_cols: HashSet<String> = HashSet::new();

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
        grand.observe(val);

        let r_has = row_totals.contains_key(rk);
        if !r_has && row_totals.len() >= PIVOT_ROW_CAP {
            rows_capped = true;
            continue;
        }
        row_totals
            .entry(rk.to_owned())
            .or_default()
            .observe(val);

        if let Some(cc) = req.col_column {
            let ck = text(&row, cc);
            let c_has = known_cols.contains(ck);
            if !c_has && known_cols.len() >= PIVOT_COL_CAP {
                cols_capped = true;
                continue;
            }
            if !c_has {
                known_cols.insert(ck.to_owned());
            }
            col_totals
                .entry(ck.to_owned())
                .or_default()
                .observe(val);
            matrix
                .entry(rk.to_owned())
                .or_default()
                .entry(ck.to_owned())
                .or_default()
                .observe(val);
        }
    }
    doc.active(token)?;
    doc.check_source()?;
    doc.work.store(snap.total, Relaxed);

    let total_row_groups = row_totals.len();
    let total_col_groups = col_totals.len();

    // Rank columns by full total before truncating to top_cols + "Otros".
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
    let mut final_col_keys = kept_cols.clone();
    let mut final_col_totals: Vec<Option<f64>> = kept_cols
        .iter()
        .map(|k| col_totals.get(k).and_then(|a| a.eval(agg)))
        .collect();
    if !other_cols.is_empty() {
        let mut others_acc = AggAcc::default();
        for ck in &other_cols {
            if let Some(a) = col_totals.get(ck) {
                others_acc.merge(a);
            }
        }
        final_col_keys.push("Otros".into());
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
    ranked_rows.truncate(top_rows);

    let rows: Vec<PivotRow> = ranked_rows
        .into_iter()
        .map(|(rk, r_acc)| {
            let mut cells = Vec::with_capacity(final_col_keys.len());
            if req.col_column.is_some() {
                let row_map = matrix.get(&rk);
                for ck in &kept_cols {
                    cells.push(row_map.and_then(|m| m.get(ck)).and_then(|a| a.eval(agg)));
                }
                if !other_cols.is_empty() {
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
                    cells.push(if hit { acc.eval(agg) } else { None });
                }
            }
            PivotRow {
                label: rk,
                cells,
                total: r_acc.eval(agg),
            }
        })
        .collect();

    Ok(PivotResult {
        row_header: snap.names[req.row_column].clone(),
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
    let delim = match format {
        "" | "csv" => b',',
        "tsv" => b'\t',
        _ => return Err("Formato no válido. Elige CSV o TSV.".into()),
    };
    let result = pivot_table(doc, req)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or("Ruta de destino no válida.")?;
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
            v.map(|n| {
                if n.fract() == 0.0 && n.abs() < 1e15 {
                    format!("{n:.0}")
                } else {
                    format!("{n:.4}")
                        .trim_end_matches('0')
                        .trim_end_matches('.')
                        .to_owned()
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
    tmp.persist(path).map_err(err)?;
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
                    label: format!("{min:.2}").trim_end_matches('0').trim_end_matches('.').to_owned(),
                    value: numeric_count as f64,
                    count: numeric_count,
                    x: Some(min),
                    y: Some(numeric_count as f64),
                }]
            } else {
                let mut counts = vec![0u64; bins];
                let span = max - min;
                let mut reader2 = doc.new_reader()?;
                let mut next2 = None;
                for pos in 0..snap.total {
                    if pos.is_multiple_of(4096) {
                        doc.active(token)?;
                    }
                    let id = snap.ids.as_ref().map_or(pos, |v| v[pos as usize]);
                    doc.read_logical(&mut reader2, &mut next2, id, &mut row, &snap.layout, &snap.edits)?;
                    if let Some(n) = number(text(&row, req.x_column)).filter(|n| n.is_finite()) {
                        let idx = (((n - min) / span) * (bins as f64))
                            .floor()
                            .clamp(0.0, (bins - 1) as f64) as usize;
                        counts[idx] += 1;
                    }
                }
                counts
                    .into_iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let lo = min + span * (i as f64 / bins as f64);
                        let hi = min + span * ((i + 1) as f64 / bins as f64);
                        ChartPoint {
                            label: format!("{lo:.1}–{hi:.1}"),
                            value: c as f64,
                            count: c,
                            x: Some((lo + hi) * 0.5),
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
            let mut pairs: Vec<(f64, f64)> = Vec::new();
            let mut skipped_rows = 0u64;
            // Running sums for exact Pearson r over all valid pairs.
            let mut n = 0u64;
            let (mut sx, mut sy, mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0, 0.0, 0.0);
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
                        sx += x;
                        sy += y;
                        sxx += x * x;
                        syy += y * y;
                        sxy += x * y;
                        if pairs.len() < max_pts * 4 {
                            pairs.push((x, y));
                        }
                    }
                    _ => skipped_rows += 1,
                }
            }
            if n == 0 {
                return Err("No hay pares numéricos válidos para el gráfico de dispersión.".into());
            }
            let nf = n as f64;
            let num = nf * sxy - sx * sy;
            let den = ((nf * sxx - sx * sx).max(0.0) * (nf * syy - sy * sy).max(0.0)).sqrt();
            let correlation = (den > 0.0).then(|| (num / den).clamp(-1.0, 1.0));
            let sampled = n > max_pts as u64;
            let series: Vec<ChartPoint> = if pairs.len() <= max_pts {
                pairs
                    .into_iter()
                    .map(|(x, y)| ChartPoint {
                        label: format!("({x}, {y})"),
                        value: y,
                        count: 1,
                        x: Some(x),
                        y: Some(y),
                    })
                    .collect()
            } else {
                let step = pairs.len() as f64 / max_pts as f64;
                (0..max_pts)
                    .map(|i| {
                        let (x, y) = pairs[(i as f64 * step) as usize];
                        ChartPoint {
                            label: format!("({x}, {y})"),
                            value: y,
                            count: 1,
                            x: Some(x),
                            y: Some(y),
                        }
                    })
                    .collect()
            };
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
                if !groups.contains_key(xk) && groups.len() >= PIVOT_ROW_CAP {
                    capped = true;
                    continue;
                }
                groups.entry(xk.to_owned()).or_default().observe(val);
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
                    items.sort_by(|a, b| {
                        filter::parse_date(&a.0)
                            .cmp(&filter::parse_date(&b.0))
                            .then_with(|| a.0.cmp(&b.0))
                    });
                } else if num_hits / len >= 0.8 {
                    items.sort_by(|a, b| {
                        number(&a.0)
                            .unwrap_or(f64::INFINITY)
                            .total_cmp(&number(&b.0).unwrap_or(f64::INFINITY))
                            .then_with(|| a.0.cmp(&b.0))
                    });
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
                        series.push(ChartPoint {
                            label: "Otros".into(),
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

pub fn export_svg(svg: &str, path: &Path) -> Result<()> {
    if svg.len() > MAX_SVG_BYTES {
        return Err("El gráfico SVG supera el tamaño máximo permitido (10 MiB).".into());
    }
    let trimmed = svg.trim_start();
    if !trimmed.starts_with("<svg") {
        return Err("El contenido no es un gráfico SVG válido.".into());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or("Ruta de destino no válida.")?;
    let mut tmp = NamedTempFile::new_in(parent).map_err(err)?;
    tmp.as_file_mut().write_all(trimmed.as_bytes()).map_err(err)?;
    tmp.as_file().sync_all().map_err(err)?;
    tmp.persist(path).map_err(err)?;
    Ok(())
}
