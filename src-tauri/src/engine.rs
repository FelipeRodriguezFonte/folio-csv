use crate::filter::{self, Query};
mod aggregate_sum;
use aggregate_sum::AggregateSum;
mod analytics;
mod audit;
mod combine;
mod delimited;
mod destination;
pub use destination::{output_parent, validate_output_dir};
mod diff;
mod formats;
mod formula;
mod indexing;
mod json;
mod pivot;
mod preview;
mod query;
mod recipe;
pub(crate) mod recovery;
use recovery::Stamp;
mod replace;
mod sql;
mod stats;
mod structure;
mod structure_audit;
pub use structure_audit::{StructureIssue, StructureReport};
pub use analytics::{
    DuplicateRequest, DuplicateResult, GroupRequest, GroupResult, GroupRow, TransformRequest,
};
pub use audit::{
    audit_document, export_audit, export_audit_report, export_validation, parse_allowed_list,
    validate_data, AnomalySample, AuditReport, AuditRequest, ColumnAudit, RuleSummary,
    ValidationReport, ValidationRequest, ValidationRule, ViolationSample,
};
pub use combine::{
    concat_export, concat_preview, join_export, join_preview, sanitize_filename_segment,
    split_export, split_preview, ConcatPreview, ConcatRequest, ConcatResult, JoinPreview,
    JoinRequest, JoinResult, SplitFileInfo, SplitPreview, SplitRequest, SplitResult,
};
pub use diff::{DiffRules, Normalization, DiffArchive, DiffCell, DiffRequest, DiffResult, DiffRow, DIFF_PAGE_SIZE};
pub use formula::{
    AdvancedTransform, AdvancedTransformRequest, AdvancedTransformResult, FormulaErrorSample,
    FormulaPreviewRow, FormulaRequest, FormulaResult,
};
use csv::{ByteRecord, ReaderBuilder};
use delimited::{DataReader, Delimiter, Encoding, RecordWriter, SAMPLE_BYTES};
use encoding_rs::WINDOWS_1252;
use json::JsonKind;
pub use preview::Preview;
pub use pivot::{
    chart_data, export_pivot, export_svg, pivot_table, ChartData, ChartPoint, ChartRequest,
    PivotRequest, PivotResult, PivotRow,
};
pub use recipe::{
    load_recipe, resolve_col, run_recipe_batch, save_recipe, BatchFileReport, BatchOptions, BatchRunResult,
    Recipe, RecipeRunResult, RecipeStep, StepReport, RECIPE_VERSION,
};
use query::Cache;
pub use query::Execution;
pub use replace::{ReplaceRequest, ReplaceResult};
pub use sql::{
    execute_sql, execute_sql_to_writer, export_sql, list_sql_tables, SqlResult, SqlSource,
    SqlTableInfo, SQL_MAX_ROWS, SQL_UI_ROW_CAP,
};
use serde::{Deserialize, Serialize};
pub use stats::ColumnStats;
use std::collections::{BTreeMap, HashMap};
use std::fs::{File, Metadata};
use std::io::{BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock};
use std::time::SystemTime;
pub use structure::Structure;
use structure::{Layout, Mutation};

pub type Result<T> = std::result::Result<T, String>;
type Edits = HashMap<u64, BTreeMap<usize, String>>;
const STEP: u64 = 64;
const MAX_LENGTH_BYTES: usize = 64 * 1024 * 1024;
const SAMPLE: u64 = 256;
const PAGE: usize = 256;
const MAX_CELL: usize = 4096;
trait Source: Read + Seek + Send {}
impl<T: Read + Seek + Send> Source for T {}
type Reader = DataReader<Box<dyn Source>>;

fn seek_record(r: &mut Reader, offset: u64) -> Result<()> {
    r.seek_record(offset)
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Format {
    pub separator: Option<String>,
    pub collapse_spaces: bool,
    pub encoding: Option<String>,
    pub no_header: bool,
    pub kind: Option<String>,
    pub flatten: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub json_depth: Option<usize>,
    pub sheet: Option<String>,
    pub compressed: bool,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SaveOptions {
    pub filtered: bool,
    pub bom: bool,
    pub columns: Option<Vec<usize>>,
    pub format: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Sort {
    pub column: usize,
    pub desc: bool,
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Column {
    pub name: String,
    pub kind: String,
    pub width: usize,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub name: String,
    pub path: Option<PathBuf>,
    pub size: u64,
    pub format: Format,
    pub columns: Vec<Column>,
    pub column_keys: Vec<usize>,
    pub defaults: Vec<String>,
    pub query: Query,
    pub sort: Option<Sort>,
    pub sorts: Vec<Sort>,
    pub status: Status,
}
#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub total: u64,
    pub count: u64,
    pub ready: bool,
    pub progress: f64,
    pub work: u64,
    pub execution: Option<Execution>,
    pub error: Option<String>,
    pub width: usize,
    pub revision: u64,
    pub undo: bool,
    pub redo: bool,
    pub changes: usize,
    pub duplicates_only: bool,
}
#[derive(Serialize, Debug)]
pub struct Row {
    pub id: u64,
    pub cells: Vec<String>,
    pub added: bool,
    pub changed: Vec<usize>,
    pub truncated: Vec<usize>,
}
#[derive(Default)]
struct Index {
    grouping: Grouping,
    has_blocks: bool,
    possible_groups: bool,
    offsets: Vec<u64>,
    // Optional one-byte lengths for skipping unused fields during parallel
    // filtering. Zero denotes a long record that needs the general CSV parser.
    lengths: Vec<u8>,
    total: u64,
    width: usize,
    bytes: u64,
    ready: bool,
    error: Option<String>,
}

// Evidence belongs to the source column, independent of filters or sort order.
// Decimal commas take precedence over ambiguous three-digit groups.
#[derive(Default)]
struct Grouping(Vec<u8>);
impl Grouping {
    fn observe(&mut self, row: &ByteRecord) {
        if memchr::memchr(b',', row.as_slice()).is_none() {
            return;
        }
        self.0.resize(self.0.len().max(row.len()), 0);
        for (flag, field) in self.0.iter_mut().zip(row.iter()) {
            if *flag & 2 != 0 || !field.contains(&b',') {
                continue;
            }
            if let Ok(v) = std::str::from_utf8(field) {
                if filter::grouped_number(v).is_some() {
                    if v.matches(',').count() > 1 {
                        *flag |= 1;
                    }
                } else if number(v).is_some() {
                    *flag |= 2;
                }
            }
        }
    }

    fn merge(&mut self, other: Self) {
        self.0.resize(self.0.len().max(other.0.len()), 0);
        for (flag, add) in self.0.iter_mut().zip(other.0) {
            *flag |= add;
        }
    }
}

fn note_length(lengths: &mut Vec<u8>, row: &ByteRecord, csv: &Reader) {
    if lengths.len() < MAX_LENGTH_BYTES {
        let len = csv.position().byte() - row.position().unwrap().byte();
        lengths.push(u8::try_from(len).unwrap_or(0));
    }
}
#[derive(Clone)]
struct Change {
    id: u64,
    source: u64,
    column: usize,
    before: Option<String>,
    after: Option<String>,
}
#[derive(Default)]
struct History {
    edits: Arc<Edits>,
    layout: Arc<Layout>,
    undo: Vec<Mutation>,
    redo: Vec<Mutation>,
    structural: usize,
    changes: usize,
}
impl History {
    fn apply(&mut self, change: &Change, forward: bool) {
        let value = if forward {
            &change.after
        } else {
            &change.before
        };
        let map = Arc::make_mut(&mut self.edits);
        let row = map.entry(change.source).or_default();
        if let Some(v) = value {
            if row.insert(change.column, v.clone()).is_none() {
                self.changes += 1;
            }
        } else {
            if row.remove(&change.column).is_some() {
                self.changes -= 1;
            }
            if row.is_empty() {
                map.remove(&change.source);
            }
        }
    }
}

#[derive(Default)]
struct View {
    cache: Cache,
    reusable: bool,
    query: Option<Query>,
    execution: Option<Execution>,
    filter: Option<filter::Filter>,
    sorts: Vec<Sort>,
    ids: Option<Arc<Vec<u64>>>,
    // A temporary duplicate selection is never a candidate set for query refinement.
    duplicates: Option<Arc<Vec<u64>>>,
    revision: u64,
}
impl View {
    fn visible_ids(&self) -> Option<&Arc<Vec<u64>>> {
        self.duplicates.as_ref().or(self.ids.as_ref())
    }
}
pub struct Document {
    path: Option<PathBuf>,
    backing: Option<Arc<tempfile::NamedTempFile>>,
    sample: Option<Arc<[u8]>>,
    size: u64,
    source_size: u64,
    stamp: Option<Stamp>,
    delimiter: Delimiter,
    encoding: Encoding,
    latin: bool,
    json_kind: Option<JsonKind>,
    json_depth: Option<usize>,
    source_kind: Option<String>,
    sheet: Option<String>,
    compressed: bool,
    header: Option<ByteRecord>,
    columns: Vec<Column>,
    grouped_columns: std::sync::OnceLock<Vec<bool>>,
    index: Arc<RwLock<Index>>,
    history: Mutex<History>,
    view: RwLock<View>,
    generation: AtomicU64,
    cancel_epoch: Arc<AtomicU64>,
    validation_epoch: Option<u64>,
    work: AtomicU64,
    closed: AtomicBool,
}

impl Drop for Document {
    fn drop(&mut self) {
        diff::invalidate(self);
    }
}

fn demo() -> Arc<[u8]> {
    let customers = [
        "Lucía Martínez",
        "Daniel Torres",
        "Sofía García",
        "Pablo Navarro",
        "Elena Ruiz",
        "Hugo Martín",
        "Clara López",
        "Mateo Sánchez",
        "Valeria Díaz",
        "Adrián Romero",
        "Paula Castro",
        "Nicolás Vega",
        "Laura Gómez",
        "Marcos León",
        "Alba Moreno",
        "Diego Alonso",
        "Julia Ortiz",
        "Álex Iglesias",
        "Carla Jiménez",
        "David Gil",
        "Inés Molina",
        "Carlos Pérez",
        "Marta Vidal",
        "Irene Ramos",
    ];
    let cities = [
        "Madrid",
        "Barcelona",
        "Valencia",
        "Sevilla",
        "Bilbao",
        "Málaga",
        "Zaragoza",
        "Granada",
        "Alicante",
        "Vigo",
        "Murcia",
        "Córdoba",
        "Oviedo",
        "Santander",
        "Salamanca",
        "Toledo",
        "A Coruña",
    ];
    let products = [
        "Lámpara de mesa",
        "Silla de roble",
        "Jarrón de cerámica",
        "Mesa auxiliar",
        "Sofá modular",
        "Espejo de pared",
        "Estantería",
        "Butaca de lino",
        "Mesa de centro",
        "Lámpara de pie",
        "Alfombra de lana",
        "Taburete alto",
        "Cómoda de nogal",
        "Banco de madera",
        "Cojín de lino",
        "Sillón de lectura",
    ];
    let states = [
        "Entregado",
        "En tránsito",
        "Pendiente",
        "Entregado",
        "Entregado",
        "Cancelado",
        "En tránsito",
        "Entregado",
        "Pendiente",
        "Entregado",
        "En tránsito",
        "Pendiente",
        "Entregado",
        "Entregado",
        "Cancelado",
        "En tránsito",
        "Entregado",
    ];
    let prices = [
        4990, 12900, 3650, 18500, 124900, 7900, 26995, 49500, 24500, 11990, 31900, 8950, 89900,
        17500, 2490, 56900,
    ];
    let mut bytes = Vec::with_capacity(2_000_000);
    writeln!(
        bytes,
        "Pedido;Fecha;Cliente;Ciudad;Producto;Unidades;Importe;Estado"
    )
    .unwrap();
    let mut random: u64 = 19;
    for i in 0..24_850 {
        random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
        let k = if i < 16 { i } else { (random >> 32) as usize };
        let qty = if i < 16 {
            [2, 4, 1, 1, 1, 2, 1, 2, 1, 3, 1, 4, 1, 2, 4, 1][i]
        } else {
            1 + k / 23 % 5
        };
        let price = prices[k % products.len()] * qty;
        let day = if i < 16 { i / 4 } else { 4 + (i - 16) / 31 };
        writeln!(
            bytes,
            "PED-{};{}-{:02}-{:02};{};{};{};{};{},{:02};{}",
            34850 - i,
            2026 - day / 336,
            12 - day / 28 % 12,
            28 - day % 28,
            customers[k % customers.len()],
            cities[if i < 16 { i } else { k / 11 % cities.len() }],
            products[k % products.len()],
            qty,
            price / 100,
            price % 100,
            states[k % states.len()]
        )
        .unwrap();
    }
    bytes.into()
}

fn source(
    path: &Option<PathBuf>,
    sample: &Option<Arc<[u8]>>,
    backing: &Option<Arc<tempfile::NamedTempFile>>,
) -> Result<Box<dyn Source>> {
    if let Some(tmp) = backing {
        return Ok(Box::new(tmp.reopen().map_err(err)?));
    }
    match path {
        Some(p) => Ok(Box::new(File::open(p).map_err(err)?)),
        None => Ok(Box::new(Cursor::new(sample.as_ref().unwrap().clone()))),
    }
}
fn decode(row: &mut ByteRecord, latin: bool) -> Result<()> {
    if latin {
        if row.as_slice().is_ascii() {
            return Ok(());
        }
        let mut utf = ByteRecord::new();
        for field in row.iter() {
            let (s, _) = WINDOWS_1252.decode_without_bom_handling(field);
            utf.push_field(s.as_bytes());
        }
        *row = utf;
    } else if std::str::from_utf8(row.as_slice()).is_err() {
        return Err(
            "Hay texto que no es UTF-8. Reabre el archivo con la codificación Windows-1252.".into(),
        );
    }
    Ok(())
}
fn text(row: &ByteRecord, col: usize) -> &str {
    row.get(col)
        .and_then(|b| std::str::from_utf8(b).ok())
        .unwrap_or_default()
}
use crate::filter::decimal as number;
fn kind(s: &str) -> &'static str {
    if s.len() == 10 && filter::parse_date(s).is_some() {
        "date"
    } else if number(s).is_some() {
        "number"
    } else {
        "text"
    }
}

impl Document {
    pub fn open(path: Option<PathBuf>, format: Format) -> Result<Arc<Self>> {
        Self::open_cancellable(path, format, || false)
    }

    pub(crate) fn open_cancellable(
        path: Option<PathBuf>,
        format: Format,
        cancelled: impl Fn() -> bool,
    ) -> Result<Arc<Self>> {
        let sample = path.is_none().then(demo);
        let meta = path
            .as_ref()
            .map(std::fs::metadata)
            .transpose()
            .map_err(err)?;
        if meta.as_ref().is_some_and(|m| !m.is_file()) {
            return Err("Selecciona un archivo de datos.".into());
        }
        let mut file = source(&path, &sample, &None)?;
        let source_size = file.seek(SeekFrom::End(0)).map_err(err)?;
        file.rewind().map_err(err)?;
        let mut bytes = vec![0; source_size.min(SAMPLE_BYTES as u64) as usize];
        file.read_exact(&mut bytes).map_err(err)?;
        file.rewind().map_err(err)?;
        let (backing, size, delimiter, encoding, latin, no_header, json_kind, json_depth, source_kind, sheet, compressed) =
            if formats::is_excel(path.as_deref(), &bytes, &format) {
                let p = path
                    .as_deref()
                    .ok_or("Selecciona un archivo de Excel válido.")?;
                let (tmp, csv_size, chosen_sheet) =
                    formats::transcode_excel(p, format.sheet.as_deref())?;
                (
                    Some(Arc::new(tmp)),
                    csv_size,
                    Delimiter::from_raw(",".into(), vec![b','], false),
                    Encoding::Utf8,
                    false,
                    format.no_header,
                    None,
                    None,
                    Some("xlsx".into()),
                    Some(chosen_sheet),
                    false,
                )
            } else if formats::is_parquet(path.as_deref(), &bytes, &format)? {
                let p = path
                    .as_deref()
                    .ok_or("Selecciona un archivo Parquet válido.")?;
                let (tmp, csv_size) = formats::transcode_parquet(p)?;
                (
                    Some(Arc::new(tmp)),
                    csv_size,
                    Delimiter::from_raw(",".into(), vec![b','], false),
                    Encoding::Utf8,
                    false,
                    false,
                    None,
                    None,
                    Some("parquet".into()),
                    None,
                    false,
                )
            } else {
                let (gz_tmp, logical_size, logical_bytes, logical_path, compressed) =
                    if formats::is_gzip(&bytes) {
                        let (tmp, gz_size) = formats::decompress_gzip(file, formats::GZIP_MAX_BYTES, &cancelled)?;
                        let mut head = vec![0; gz_size.min(SAMPLE_BYTES as u64) as usize];
                        let mut reopened = tmp.reopen().map_err(err)?;
                        reopened.read_exact(&mut head).map_err(err)?;
                        (
                            Some(tmp),
                            gz_size,
                            head,
                            formats::strip_gz_path(path.as_deref()),
                            true,
                        )
                    } else {
                        (None, source_size, bytes, path.clone(), false)
                    };
                let more = logical_size > logical_bytes.len() as u64;
                let encoding = Encoding::detect(&logical_bytes, format.encoding.as_deref(), more)?;
                let decoded_probe;
                let probe_bytes = if encoding.is_utf16() {
                    decoded_probe = delimited::decode_utf16_sample(
                        &logical_bytes,
                        encoding,
                        more,
                    );
                    decoded_probe.as_slice()
                } else {
                    logical_bytes.as_slice()
                };
                let detected_json =
                    json::detect_json(logical_path.as_deref(), probe_bytes, &format, encoding);
                if let Some(jkind) = detected_json {
                    let depth = json::flatten_depth(&format)?;
                    let gz_arc = gz_tmp.map(Arc::new);
                    let (tmp, utf8_size) = json::transcode_json(
                        || {
                            if let Some(g) = &gz_arc {
                                Ok(Box::new(g.reopen().map_err(err)?) as Box<dyn Source>)
                            } else {
                                source(&path, &sample, &None)
                            }
                        },
                        jkind,
                        encoding,
                        depth,
                    )?;
                    (
                        Some(Arc::new(tmp)),
                        utf8_size,
                        Delimiter::from_raw(",".into(), vec![b','], false),
                        encoding,
                        false,
                        false,
                        Some(jkind),
                        Some(depth),
                        Some(jkind.label().into()),
                        None,
                        compressed,
                    )
                } else if encoding.is_utf16() {
                    let reader: Box<dyn Source> = if let Some(g) = gz_tmp {
                        Box::new(g.reopen().map_err(err)?)
                    } else {
                        source(&path, &sample, &None)?
                    };
                    let (tmp, utf8_size) = delimited::transcode_to_utf8(reader, encoding)?;
                    let mut probe = vec![0; utf8_size.min(SAMPLE_BYTES as u64) as usize];
                    let mut reopened = tmp.reopen().map_err(err)?;
                    reopened.read_exact(&mut probe).map_err(err)?;
                    let probe_more = utf8_size > probe.len() as u64;
                    let delimiter = Delimiter::resolve(&probe, &format, encoding, probe_more)?;
                    (
                        Some(Arc::new(tmp)),
                        utf8_size,
                        delimiter,
                        encoding,
                        encoding.is_latin(),
                        format.no_header,
                        None,
                        None,
                        format.kind.clone(),
                        None,
                        compressed,
                    )
                } else {
                    let delimiter = Delimiter::resolve(&logical_bytes, &format, encoding, more)?;
                    (
                        gz_tmp.map(Arc::new),
                        logical_size,
                        delimiter,
                        encoding,
                        encoding.is_latin(),
                        format.no_header,
                        None,
                        None,
                        format.kind.clone(),
                        None,
                        compressed,
                    )
                }
            };
        let file = source(&path, &sample, &backing)?;
        if cancelled() {
            return Err("Apertura cancelada.".into());
        }
        let mut csv = Reader::new(file, &delimiter, 32 * 1024);
        let mut first = ByteRecord::new();
        let header = if !no_header && csv.read_byte_record(&mut first).map_err(err)? {
            decode(&mut first, latin)?;
            Some(first)
        } else {
            None
        };
        let mut ix = Index {
            width: header.as_ref().map_or(0, ByteRecord::len),
            ..Default::default()
        };
        let mut row = ByteRecord::new();
        let mut cols: Vec<(String, usize)> = Vec::new();
        while ix.total < SAMPLE {
            if !csv.read_byte_record(&mut row).map_err(err)? {
                ix.ready = true;
                break;
            }
            if ix.total.is_multiple_of(STEP) {
                ix.offsets.push(row.position().unwrap().byte());
            }
            if row.as_slice().contains(&0) && source_kind.is_none() && json_kind.is_none() {
                return Err("El archivo contiene bytes nulos.".into());
            }
            note_length(&mut ix.lengths, &row, &csv);
            ix.total += 1;
            ix.width = ix.width.max(row.len());
            decode(&mut row, latin)?;
            cols.resize_with(cols.len().max(row.len()), Default::default);
            ix.grouping.observe(&row);
            for (j, (t, w)) in cols.iter_mut().enumerate().take(row.len()) {
                let v = text(&row, j);
                *w = (*w).max(v.chars().take(42).count());
                if !v.is_empty() {
                    let k = if v.contains(',') && filter::grouped_number(v).is_some() {
                        "number"
                    } else {
                        kind(v)
                    };
                    if t.is_empty() {
                        *t = k.into()
                    } else if k != t {
                        *t = "text".into()
                    }
                }
            }
        }
        if ix.width == 0 {
            return Err("El archivo está vacío.".into());
        }
        ix.bytes = csv.position().byte();
        let mut reserved: std::collections::HashSet<String> = header
            .iter()
            .flat_map(|h| (0..h.len()).map(|i| text(h, i).to_owned()))
            .collect();
        let columns = (0..ix.width)
            .map(|i| {
                let n = header.as_ref().map(|r| text(r, i)).unwrap_or_default();
                let name = if n.trim().is_empty() {
                    let base = format!("Columna {}", i + 1);
                    let mut candidate = base.clone();
                    let mut suffix = 2;
                    while !reserved.insert(candidate.clone()) {
                        candidate = format!("{base} ({suffix})");
                        suffix += 1;
                    }
                    candidate
                } else {
                    n.to_string()
                };
                let (mut kind, w) = cols.get(i).cloned().unwrap_or_default();
                if kind.is_empty() {
                    kind = "text".into()
                }
                if matches!(name.to_lowercase().as_str(), "estado" | "status") {
                    kind = "status".into()
                }
                let width = (w * 8 + 32)
                    .max(name.chars().count() * 8 + 68)
                    .clamp(110, 340);
                Column { name, kind, width }
            })
            .collect();
        let ready = ix.ready;
        let doc = Arc::new(Self {
            path,
            backing,
            sample,
            size,
            source_size,
            stamp: meta.as_ref().map(Stamp::new),
            delimiter,
            encoding,
            latin,
            json_kind,
            json_depth,
            source_kind,
            sheet,
            compressed,
            header,
            columns,
            grouped_columns: Default::default(),
            index: Arc::new(RwLock::new(ix)),
            history: Mutex::default(),
            view: RwLock::default(),
            generation: AtomicU64::default(),
            cancel_epoch: Arc::default(),
            validation_epoch: None,
            work: AtomicU64::default(),
            closed: AtomicBool::default(),
        });
        if !ready {
            let d = doc.clone();
            std::thread::spawn(move || {
                if let Err(e) = d.scan(csv) {
                    d.index.write().unwrap().error = Some(e);
                }
            });
        }
        Ok(doc)
    }

    fn scan(&self, mut csv: Reader) -> Result<()> {
        let mut row = ByteRecord::new();
        if self.parallel_index(&mut csv)? {
            return Ok(());
        }
        let mut n = self.index.read().unwrap().total;
        let mut previous = self.index.read().unwrap().bytes;
        let mut width = 0;
        let mut grouping = Grouping::default();
        let mut offsets = Vec::with_capacity(256);
        let mut lengths = std::mem::take(&mut self.index.write().unwrap().lengths);
        loop {
            let more = csv.read_byte_record(&mut row).map_err(err)?;
            if more {
                if n.is_multiple_of(STEP) {
                    offsets.push(previous);
                }
                let end = csv.position().byte();
                if lengths.len() < MAX_LENGTH_BYTES {
                    lengths.push(u8::try_from(end - previous).unwrap_or(0));
                }
                previous = end;
                n += 1;
                width = width.max(row.len());
                grouping.observe(&row);
                if self.source_kind.is_none() && self.json_kind.is_none() && row.as_slice().contains(&0) {
                    return Err(
                        "El archivo parece binario. Usa CSV en UTF-8, UTF-16 o Windows-1252.".into(),
                    );
                }
                if !self.latin && std::str::from_utf8(row.as_slice()).is_err() {
                    return Err(
                        "Hay texto que no es UTF-8. Reabre el archivo con Windows-1252.".into(),
                    );
                }
            }
            if !more || n.is_multiple_of(16384) {
                if self.closed.load(Relaxed) {
                    return Ok(());
                }
                let mut ix = self.index.write().unwrap();
                ix.total = n;
                ix.width = ix.width.max(width);
                ix.offsets.append(&mut offsets);
                ix.bytes = csv.position().byte();
                ix.ready = !more;
                if !more {
                    ix.grouping.merge(grouping);
                    ix.lengths = lengths;
                    return Ok(());
                }
            }
        }
    }
    fn check(&self, meta: &Metadata) -> Result<()> {
        if self.stamp.as_ref().is_some_and(|stamp| *stamp != Stamp::new(meta)) {
            return Err(
                "El archivo ha cambiado en disco. Vuelve a abrirlo para actualizar el índice."
                    .into(),
            );
        }
        Ok(())
    }
    pub fn check_source(&self) -> Result<()> {
        if let Some(path) = &self.path {
            self.check(&std::fs::metadata(path).map_err(|e| format!(
                "No se puede comprobar el original «{}». Se ha cancelado la operación: {e}", path.display()
            ))?)?;
        }
        Ok(())
    }
    fn new_reader(&self) -> Result<Reader> {
        self.check_source()?;
        Ok(Reader::new(
            source(&self.path, &self.sample, &self.backing)?,
            &self.delimiter,
            32 * 1024,
        ))
    }
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
    fn base_columns(&self, width: usize) -> Vec<Column> {
        let mut columns = self.columns.clone();
        for i in columns.len()..width {
            columns.push(Column {
                name: format!("Columna {}", i + 1),
                kind: "text".into(),
                width: 150,
            });
        }
        columns
    }
    pub fn info(&self) -> Info {
        let h = self.history.lock().unwrap();
        let v = self.view.read().unwrap();
        let status = self.make_status(&h, &v);
        let columns = if h.layout.live() {
            h.layout.metadata()
        } else {
            self.base_columns(status.width)
        };
        Info {
            defaults: (0..status.width)
                .map(|i| {
                    String::from_utf8_lossy(h.layout.default_at(i).unwrap_or_default()).into_owned()
                })
                .collect(),
            column_keys: (0..status.width).map(|i| h.layout.key(i)).collect(),
            query: v.query.clone().unwrap_or_default(),
            sort: v.sorts.first().cloned(),
            sorts: v.sorts.clone(),
            name: self
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or("Pedidos.csv".into()),
            path: self.path.clone(),
            size: self.source_size,
            format: if let Some(jk) = self.json_kind {
                Format {
                    separator: Some(",".into()),
                    collapse_spaces: false,
                    encoding: Some(self.encoding.label().into()),
                    no_header: false,
                    kind: Some(jk.label().into()),
                    flatten: self.json_depth.map(|depth| depth > 1),
                    json_depth: self.json_depth,
                    sheet: None,
                    compressed: self.compressed,
                }
            } else {
                Format {
                    kind: self.source_kind.clone(),
                    sheet: self.sheet.clone(),
                    compressed: self.compressed,
                    ..self.delimiter.format(self.encoding, self.header.is_none())
                }
            },
            columns,
            status,
        }
    }
    pub fn status(&self) -> Status {
        let h = self.history.lock().unwrap();
        let v = self.view.read().unwrap();
        self.make_status(&h, &v)
    }
    fn make_status(&self, h: &History, v: &View) -> Status {
        let ix = self.index.read().unwrap();
        let total = h.layout.count(ix.total);
        Status {
            total,
            count: v.visible_ids().map_or(total, |m| m.len() as u64),
            duplicates_only: v.duplicates.is_some(),
            ready: ix.ready,
            progress: if ix.ready {
                1.0
            } else {
                ix.bytes as f64 / self.size.max(1) as f64
            },
            work: self.work.load(Relaxed),
            execution: v.execution,
            error: ix.error.clone(),
            width: h.layout.width(ix.width),
            revision: v.revision,
            undo: !h.undo.is_empty(),
            redo: !h.redo.is_empty(),
            changes: h.changes + h.structural,
        }
    }
    pub fn close(&self) {
        self.closed.store(true, Relaxed);
        self.cancel();
        diff::invalidate(self);
    }
    pub fn cancel(&self) {
        self.cancel_epoch.fetch_add(1, Relaxed);
        self.generation.fetch_add(1, Relaxed);
    }
    fn record(
        &self,
        r: &mut Reader,
        next: &mut Option<u64>,
        id: u64,
        row: &mut ByteRecord,
    ) -> Result<()> {
        if next.is_none_or(|n| n > id || id - n > STEP) {
            let offset = *self
                .index
                .read()
                .unwrap()
                .offsets
                .get((id / STEP) as usize)
                .ok_or("Fila fuera del índice.")?;
            seek_record(r, offset)?;
            *next = Some(id / STEP * STEP);
        }
        while next.unwrap() <= id {
            if !r.read_byte_record(row).map_err(err)? {
                return Err("No se pudo leer la fila. Reabre el archivo.".into());
            }
            *next = Some(next.unwrap() + 1);
        }
        decode(row, self.latin)
    }
    fn read_logical(
        &self,
        r: &mut Reader,
        next: &mut Option<u64>,
        id: u64,
        row: &mut ByteRecord,
        layout: &Layout,
        edits: &Edits,
    ) -> Result<()> {
        let source = layout.source(id);
        if layout.live() && source >= layout.original {
            row.clear();
        } else {
            self.record(r, next, source, row)?;
        }
        Self::materialize(row, edits, layout, source);
        Ok(())
    }
    fn materialize(row: &mut ByteRecord, edits: &Edits, layout: &Layout, source: u64) {
        let patch = if edits.is_empty() {
            None
        } else {
            edits.get(&source)
        };
        if patch.is_none()
            && (!layout.live() || (source < layout.original && !layout.column_changed()))
        {
            return;
        }
        let width = layout.width(
            row.len()
                .max(patch.and_then(|m| m.keys().last()).map_or(0, |i| i + 1)),
        );
        let mut new = ByteRecord::new();
        for col in 0..width {
            let field = patch
                .and_then(|m| m.get(&layout.key(col)))
                .map_or_else(|| layout.base_value(row, col, source), |s| s.as_bytes());
            new.push_field(field);
        }
        *row = new;
    }
    pub fn page(&self, start: u64, limit: usize, from: usize, to: usize) -> Result<Vec<Row>> {
        let (layout, edits, ids, total, width) = {
            let h = self.history.lock().unwrap();
            let v = self.view.read().unwrap();
            let ix = self.index.read().unwrap();
            (
                h.layout.clone(),
                h.edits.clone(),
                v.visible_ids().cloned(),
                h.layout.count(ix.total),
                h.layout.width(ix.width),
            )
        };
        let count = ids.as_ref().map_or(total, |v| v.len() as u64);
        let mut r = self.new_reader()?;
        let mut next = None;
        let mut row = ByteRecord::new();
        let mut rows = Vec::new();
        for pos in start..start.saturating_add(limit.min(PAGE) as u64).min(count) {
            let id = ids.as_ref().map_or(pos, |v| v[pos as usize]);
            self.read_logical(&mut r, &mut next, id, &mut row, &layout, &edits)?;
            let mut truncated = Vec::new();
            let cells = (from..to.min(width))
                .map(|j| {
                    let s = text(&row, j);
                    if s.len() > MAX_CELL {
                        truncated.push(j);
                        return s[..s.floor_char_boundary(MAX_CELL)].to_owned();
                    }
                    s.to_owned()
                })
                .collect();
            let source = layout.source(id);
            let changed = edits.get(&source).map_or_else(Vec::new, |m| {
                (from..to.min(width))
                    .filter(|&i| m.contains_key(&layout.key(i)))
                    .collect()
            });
            rows.push(Row {
                id,
                added: layout.live() && source >= layout.original,
                cells,
                changed,
                truncated,
            });
        }
        Ok(rows)
    }
    // Resolve the selection against one view revision, independently of the
    // virtualized viewport. Return complete cells in the requested visual order.
    pub fn range_values(
        &self,
        start: u64,
        count: usize,
        columns: &[usize],
        revision: u64,
    ) -> Result<Vec<Vec<String>>> {
        if count == 0 || columns.is_empty() || count.saturating_mul(columns.len()) > 5_000 {
            return Err("Selecciona entre 1 y 5.000 celdas.".into());
        }
        let (layout, edits, ids) = {
            let h = self.history.lock().unwrap();
            let (total, width) = self.ready(&h)?;
            let v = self.view.read().unwrap();
            let ids = v.visible_ids();
            let len = ids.map_or(total, |rows| rows.len() as u64);
            if revision != v.revision
                || start.saturating_add(count as u64) > len
                || columns.iter().any(|&col| col >= width)
            {
                return Err("La selección ha cambiado. Vuelve a seleccionarla.".into());
            }
            (h.layout.clone(), h.edits.clone(), ids.cloned())
        };
        let mut reader = self.new_reader()?;
        let mut next = None;
        let mut row = ByteRecord::new();
        let mut result = Vec::with_capacity(count);
        let mut remaining = 32 * 1024 * 1024usize;
        for pos in start..start + count as u64 {
            let id = ids.as_ref().map_or(pos, |rows| rows[pos as usize]);
            self.read_logical(&mut reader, &mut next, id, &mut row, &layout, &edits)?;
            let mut values = Vec::with_capacity(columns.len());
            for &column in columns {
                let s = text(&row, column);
                remaining = remaining
                    .checked_sub(s.len())
                    .ok_or("La selección supera 32 MiB. Selecciona menos celdas.")?;
                values.push(s.to_owned());
            }
            result.push(values);
        }
        self.check_source()?;
        if self.view.read().unwrap().revision != revision {
            return Err("La vista cambió durante la lectura. Vuelve a copiar.".into());
        }
        Ok(result)
    }

    fn raw(&self, h: &History, id: u64, column: usize) -> Result<ByteRecord> {
        let ix = self.index.read().unwrap();
        if id >= h.layout.count(ix.total) || column >= h.layout.width(ix.width) {
            return Err("Celda fuera del archivo.".into());
        }
        let source = h.layout.source(id);
        let virtual_row = source >= ix.total;
        drop(ix);
        let mut row = ByteRecord::new();
        if !virtual_row {
            self.record(&mut self.new_reader()?, &mut None, source, &mut row)?;
        }
        Ok(row)
    }
    pub fn row_values(&self, id: u64) -> Result<Vec<String>> {
        let h = self.history.lock().unwrap();
        let mut row = self.raw(&h, id, 0)?;
        Self::materialize(&mut row, &h.edits, &h.layout, h.layout.source(id));
        let width = h.layout.width(self.index.read().unwrap().width);
        Ok((0..width).map(|i| text(&row, i).to_string()).collect())
    }
    pub fn cell(&self, id: u64, column: usize) -> Result<String> {
        let h = self.history.lock().unwrap();
        let mut row = self.raw(&h, id, column)?;
        Self::materialize(&mut row, &h.edits, &h.layout, h.layout.source(id));
        Ok(text(&row, column).into())
    }
    pub fn edit(&self, id: u64, column: usize, value: String) -> Result<Status> {
        self.edit_row(id, vec![(column, value)])
    }
    pub fn edit_row(&self, id: u64, values: Vec<(usize, String)>) -> Result<Status> {
        let mut h = self.history.lock().unwrap();
        self.ready(&h)?;
        let fields: BTreeMap<_, _> = values.into_iter().collect();
        if let Some(&last) = fields.keys().last() {
            let row = self.raw(&h, id, last)?;
            let source = h.layout.source(id);
            let changes = fields
                .into_iter()
                .filter_map(|(column, value)| {
                    let key = h.layout.key(column);
                    let before = h.edits.get(&source).and_then(|m| m.get(&key)).cloned();
                    let after = (value.as_bytes() != h.layout.base_value(&row, column, source))
                        .then_some(value);
                    (before != after).then_some(Change {
                        id,
                        source,
                        column: key,
                        before,
                        after,
                    })
                })
                .collect::<Vec<_>>();
            if !changes.is_empty() {
                let mutation = Mutation::Cells(changes);
                self.apply_change(&mut h, &mutation, true)?;
                h.undo.push(mutation);
                h.redo.clear();
            }
        }
        drop(h);
        Ok(self.status())
    }
    pub fn history(&self, redo: bool) -> Result<Status> {
        let mut h = self.history.lock().unwrap();
        self.ready(&h)?;
        if let Some(change) = if redo { h.redo.last() } else { h.undo.last() }.cloned() {
            self.apply_change(&mut h, &change, redo)?;
            if redo {
                h.redo.pop();
                h.undo.push(change);
            } else {
                h.undo.pop();
                h.redo.push(change);
            }
        }
        drop(h);
        Ok(self.status())
    }
    // Only the edited record can enter, leave or move in the current result.
    // Look up neighbouring keys on disk, without materialising a second table.
    fn reposition(&self, view: &mut View, h: &History, id: u64) -> Result<()> {
        let Some(ids) = view.ids.as_mut() else {
            return Ok(());
        };
        let mut r = self.new_reader()?;
        let mut row = ByteRecord::new();
        let mut next = None;
        self.read_logical(&mut r, &mut next, id, &mut row, &h.layout, &h.edits)?;
        let matches = view.filter.as_ref().is_none_or(|f| f.matches(&row));
        if !view.sorts.is_empty() {
            let old = ids.iter().position(|v| *v == id);
            let mut left = 0;
            if matches {
                let key = self.sort_key(&row, id, &view.sorts, &h.layout);
                let mut right = ids.len() - usize::from(old.is_some());
                while left < right {
                    let mid = left + (right - left) / 2;
                    let other = ids[mid + usize::from(old.is_some_and(|p| mid >= p))];
                    self.read_logical(&mut r, &mut next, other, &mut row, &h.layout, &h.edits)?;
                    if self.sort_key(&row, other, &view.sorts, &h.layout) < key {
                        left = mid + 1;
                    } else {
                        right = mid;
                    }
                }
            }
            if matches && old == Some(left) {
                return Ok(());
            }
            if let Some(old) = old {
                Arc::make_mut(ids).remove(old);
            }
            if matches {
                Arc::make_mut(ids).insert(left, id);
            }
        } else {
            match (ids.binary_search(&id), matches) {
                (Ok(i), false) => {
                    Arc::make_mut(ids).remove(i);
                }
                (Err(i), true) => Arc::make_mut(ids).insert(i, id),
                _ => {}
            }
        }
        Ok(())
    }

    // Sequential indexing already classified every row. Parallel blocks only
    // flag possible groups, so most files never need a second pass. Cache a
    // successful full-source classification independently of the visible view.
    fn ensure_grouping(&self, check: impl Fn() -> Result<()>) -> Result<()> {
        if self.grouped_columns.get().is_some() {
            return Ok(());
        }
        let ix = self.index.read().unwrap();
        let flags = if !ix.has_blocks {
            ix.grouping.0.clone()
        } else if !ix.possible_groups && !ix.grouping.0.contains(&1) {
            Vec::new()
        } else {
            let total = ix.total;
            drop(ix);
            let mut reader = self.new_reader()?;
            let mut row = ByteRecord::new();
            if self.header.is_some() {
                reader.read_byte_record(&mut row).map_err(err)?;
            }
            let mut grouping = Grouping::default();
            for id in 0..total {
                if id.is_multiple_of(4096) { check()?; }
                if !reader.read_byte_record(&mut row).map_err(err)? {
                    return Err("El archivo cambió durante la lectura.".into());
                }
                grouping.observe(&row);
            }
            self.check_source()?;
            grouping.0
        };
        let _ = self.grouped_columns.set(flags.into_iter().map(|v| v == 1).collect());
        Ok(())
    }

    fn grouped(&self, key: usize) -> bool {
        self.grouped_columns.get().and_then(|v| v.get(key)).copied().unwrap_or(false)
    }

    fn sort_key(&self, row: &ByteRecord, id: u64, sorts: &[Sort], layout: &Layout) -> Key {
        let parts = sorts
            .iter()
            .map(|sort| {
                let numeric = layout.is_numeric(sort.column, &self.columns);
                let s = text(row, sort.column);
                if numeric && self.grouped(layout.key(sort.column)) {
                    if let Some(n) = filter::grouped_number(s) {
                        return KeyPart {
                            numeric: Some(n),
                            text: String::new(),
                            desc: sort.desc,
                        };
                    }
                }
                KeyPart::new(s, numeric, sort.desc)
            })
            .collect();
        Key { id, parts }
    }
    fn start(&self) -> u64 {
        self.work.store(0, Relaxed);
        self.generation.fetch_add(1, Relaxed) + 1
    }
    fn active(&self, token: u64) -> Result<()> {
        if self.generation.load(Relaxed) != token
            || self.closed.load(Relaxed)
            || self.validation_epoch.is_some_and(|epoch| self.cancel_epoch.load(Relaxed) != epoch)
        {
            Err("Operación cancelada.".into())
        } else {
            Ok(())
        }
    }
    fn ready(&self, h: &History) -> Result<(u64, usize)> {
        let ix = self.index.read().unwrap();
        if let Some(e) = &ix.error {
            return Err(e.clone());
        }
        if !ix.ready {
            return Err("Espera a que termine la lectura del archivo.".into());
        }
        Ok((h.layout.count(ix.total), h.layout.width(ix.width)))
    }
    pub fn suggestions(&self, column: usize) -> Result<Vec<String>> {
        let (total, width, layout, edits) = {
            let h = self.history.lock().unwrap();
            let (total, width) = self.ready(&h)?;
            (total, width, h.layout.clone(), h.edits.clone())
        };
        if column >= width {
            return Err("Columna no válida.".into());
        }
        let mut r = self.new_reader()?;
        let mut row = ByteRecord::new();
        let mut choices = std::collections::BTreeSet::new();
        let mut next = None;
        for id in 0..total.min(2048) {
            self.read_logical(&mut r, &mut next, id, &mut row, &layout, &edits)?;
            let value = text(&row, column);
            if value.len() <= 120 && !value.is_empty() && !value.contains(['\n', '\r', '|']) {
                choices.insert(value.to_owned());
            }
            if choices.len() >= 100 {
                break;
            }
        }
        Ok(choices.into_iter().collect())
    }

    pub fn save(&self, path: &Path, filtered: bool) -> Result<u64> {
        self.save_with(
            path,
            SaveOptions {
                filtered,
                ..Default::default()
            },
        )
    }

    pub fn save_with(&self, path: &Path, options: SaveOptions) -> Result<u64> {
        self.write_output(path, options, false)
    }

    /// CLI and batch conversions use a comma for CSV, regardless of the source.
    pub fn convert_with(&self, path: &Path, options: SaveOptions) -> Result<u64> {
        self.write_output(path, options, true)
    }

    fn write_output(&self, path: &Path, options: SaveOptions, convert: bool) -> Result<u64> {
        if let Some(source) = &self.path {
            if same_file::is_same_file(path, source).unwrap_or(false)
            {
                return Err("Elige otro nombre para conservar el original.".into());
            }
        }
        self.check_source()?;
        let destination = recovery::destination_stamp(path)?;
        let export_format = options.format.as_deref().unwrap_or("csv");
        if !matches!(export_format, "csv" | "tsv" | "json" | "jsonl" | "xlsx") {
            return Err("Formato de exportación no válido.".into());
        }
        // Row numbers and column keys must refer to the same revision as the view.
        let (token, total, width, ids, layout, edits) = {
            let h = self.history.lock().unwrap();
            let (total, width) = self.ready(&h)?;
            let view = self.view.read().unwrap();
            let ids = if options.filtered {
                view.visible_ids().cloned()
            } else {
                None
            };
            (
                self.cancel_epoch.load(Relaxed),
                total,
                width,
                ids,
                h.layout.clone(),
                h.edits.clone(),
            )
        };
        let check_save = || -> Result<()> {
            if self.closed.load(Relaxed) || self.cancel_epoch.load(Relaxed) != token {
                return Err("Operación cancelada.".into());
            }
            Ok(())
        };
        if let Some(cols) = &options.columns {
            if cols.is_empty() || cols.iter().any(|&c| c >= width) {
                return Err("Columnas de exportación no válidas.".into());
            }
        }
        let count = ids.as_ref().map_or(total, |m| m.len() as u64);
        let mut r = self.new_reader()?;
        let mut tmp = tempfile::NamedTempFile::new_in(output_parent(path)?)
            .map_err(err)?;
        {
            if export_format == "xlsx" {
                let all_headers: Vec<String> = if layout.live() {
                    layout.metadata()
                } else {
                    self.base_columns(width)
                }
                .into_iter()
                .map(|c| c.name)
                .collect();
                let header_vec = self.header.as_ref().map(|_| {
                    options.columns.as_ref().map_or_else(
                        || all_headers.clone(),
                        |cols| {
                            cols.iter()
                                .map(|&c| all_headers.get(c).cloned().unwrap_or_default())
                                .collect()
                        },
                    )
                });
                let mut next = None;
                let mut row = ByteRecord::new();
                let selected_cols = options.columns.as_deref();
                let iter = (0..count).map(|pos| {
                    if pos.is_multiple_of(4096) {
                        check_save()?;
                        self.work.store(pos, Relaxed);
                    }
                    let id = ids.as_ref().map_or(pos, |v| v[pos as usize]);
                    self.read_logical(&mut r, &mut next, id, &mut row, &layout, &edits)?;
                    let cells: Vec<String> = match selected_cols {
                        Some(cols) => cols.iter().map(|&c| text(&row, c).to_owned()).collect(),
                        None => (0..width).map(|c| text(&row, c).to_owned()).collect(),
                    };
                    Ok(cells)
                });
                // Write Excel workbook directly into temp file path, then persist atomically.
                self.ensure_grouping(check_save)?;
                let grouping = (0..selected_cols.map_or(width, |v| v.len()))
                    .map(|c| self.grouped(layout.key(selected_cols.map_or(c, |v| v[c]))))
                    .collect::<Vec<_>>();
                formats::export_xlsx(tmp.path(), header_vec.as_deref(), &grouping, iter)?;
            } else if export_format == "json" || export_format == "jsonl" {
                let mut headers: Vec<String> = if layout.live() {
                    layout.metadata()
                } else {
                    self.base_columns(width)
                }
                .into_iter()
                .map(|c| c.name)
                .collect();
                json::disambiguate_headers(&mut headers);
                let mut w = BufWriter::with_capacity(128 * 1024, tmp.as_file_mut());
                let is_array = export_format == "json";
                if is_array {
                    w.write_all(if count == 0 { b"[]\n" } else { b"[\n" })
                        .map_err(err)?;
                }
                let mut next = None;
                let mut row = ByteRecord::new();
                for pos in 0..count {
                    if pos.is_multiple_of(4096) {
                        check_save()?;
                        self.work.store(pos, Relaxed);
                    }
                    if is_array && pos > 0 {
                        w.write_all(b",\n").map_err(err)?;
                    }
                    let id = ids.as_ref().map_or(pos, |v| v[pos as usize]);
                    self.read_logical(&mut r, &mut next, id, &mut row, &layout, &edits)?;
                    json::write_json_row(
                        &mut w,
                        &headers,
                        &row,
                        options.columns.as_deref(),
                        self.json_kind.is_some(),
                    )?;
                    if !is_array {
                        w.write_all(b"\n").map_err(err)?;
                    }
                }
                if is_array && count > 0 {
                    w.write_all(b"\n]\n").map_err(err)?;
                }
                w.flush().map_err(err)?;
            } else {
                if options.bom {
                    tmp.as_file_mut().write_all(b"\xef\xbb\xbf").map_err(err)?;
                }
                let tab = Delimiter::from_raw("\t".into(), vec![b'\t'], false);
                let comma = Delimiter::from_raw(",".into(), vec![b','], false);
                let delimiter = if export_format == "tsv" {
                    &tab
                } else if convert {
                    &comma
                } else {
                    &self.delimiter
                };
                let mut w = RecordWriter::new(tmp.as_file_mut(), delimiter);
                let mut projected = ByteRecord::new();
                let select = |src: &ByteRecord, dst: &mut ByteRecord, cols: &[usize]| {
                    dst.clear();
                    for &col in cols {
                        dst.push_field(src.get(col).unwrap_or_default());
                    }
                };
                if let Some(h) = &self.header {
                    let header_row = if layout.column_changed() {
                        Some(layout.header(h))
                    } else {
                        None
                    };
                    let src = header_row.as_ref().unwrap_or(h);
                    if let Some(cols) = &options.columns {
                        select(src, &mut projected, cols);
                        w.write_byte_record(&projected).map_err(err)?;
                    } else {
                        w.write_byte_record(src).map_err(err)?;
                    }
                }
                let mut next = None;
                let mut row = ByteRecord::new();
                for pos in 0..count {
                    if pos.is_multiple_of(4096) {
                        check_save()?;
                        self.work.store(pos, Relaxed);
                    }
                    let id = ids.as_ref().map_or(pos, |v| v[pos as usize]);
                    self.read_logical(&mut r, &mut next, id, &mut row, &layout, &edits)?;
                    if let Some(cols) = &options.columns {
                        select(&row, &mut projected, cols);
                        w.write_byte_record(&projected).map_err(err)?;
                    } else {
                        w.write_byte_record(&row).map_err(err)?;
                    }
                }
                w.flush().map_err(err)?;
            }
        }
        check_save()?;
        tmp.as_file().sync_all().map_err(err)?;
        check_save()?;
        self.check_source()?;
        recovery::publish(tmp, path, destination)?;
        Ok(count)
    }
}

// Sorted runs keep long strings and variable-width sort keys off the heap for large files.
#[derive(Debug)]
struct KeyPart {
    numeric: Option<f64>,
    text: String,
    desc: bool,
}
impl KeyPart {
    fn new(s: &str, numeric: bool, desc: bool) -> Self {
        let n = if numeric { number(s) } else { None };
        let text = if n.is_some() {
            String::new()
        } else if let Some(ts) = filter::parse_date(s) {
            format!("\0{:032x}", (ts as u128) ^ (1u128 << 127))
        } else {
            s.to_lowercase()
        };
        Self {
            numeric: n,
            text,
            desc,
        }
    }
    fn cmp_part(&self, other: &Self) -> std::cmp::Ordering {
        let blank = self.numeric.is_none() && self.text.is_empty();
        let other_blank = other.numeric.is_none() && other.text.is_empty();
        if blank != other_blank {
            return blank.cmp(&other_blank);
        }
        let o = match (self.numeric, other.numeric) {
            (Some(a), Some(b)) => a.total_cmp(&b),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => self.text.cmp(&other.text),
        };
        if self.desc {
            o.reverse()
        } else {
            o
        }
    }
}
#[derive(Debug)]
struct Key {
    id: u64,
    parts: Vec<KeyPart>,
}
impl Key {
    fn mem_bytes(&self) -> usize {
        size_of::<Self>()
            + self
                .parts
                .iter()
                .map(|p| size_of::<KeyPart>() + p.text.len())
                .sum::<usize>()
    }
}
impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Key {}
impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Key {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        for (a, b) in self.parts.iter().zip(&other.parts) {
            let ord = a.cmp_part(b);
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
        }
        self.id.cmp(&other.id)
    }
}
// Keep closed spill paths between merge passes to bound open descriptors.
struct Run {
    path: tempfile::TempPath,
    remain: usize,
    descs: Vec<bool>,
}

struct OpenRun {
    file: std::io::BufReader<File>,
    remain: usize,
    descs: Vec<bool>,
}
impl Run {
    fn open(&self) -> Result<OpenRun> {
        Ok(OpenRun {
            file: std::io::BufReader::new(File::open(&self.path).map_err(err)?),
            remain: self.remain,
            descs: self.descs.clone(),
        })
    }
}

fn write_key(w: &mut impl Write, k: Key) -> Result<()> {
            w.write_all(&k.id.to_le_bytes()).map_err(err)?;
            for p in k.parts {
                if let Some(n) = p.numeric {
                    w.write_all(&u64::MAX.to_le_bytes()).map_err(err)?;
                    w.write_all(&n.to_le_bytes()).map_err(err)?;
                } else {
                    w.write_all(&(p.text.len() as u64).to_le_bytes())
                        .map_err(err)?;
                    w.write_all(p.text.as_bytes()).map_err(err)?;
                }
            }
    Ok(())
}

fn spill(keys: &mut Vec<Key>) -> Result<Run> {
    keys.sort_unstable();
    let descs = keys[0].parts.iter().map(|p| p.desc).collect();
    let remain = keys.len();
    let mut tmp = tempfile::NamedTempFile::new().map_err(err)?;
    {
        let mut w = BufWriter::with_capacity(128 * 1024, tmp.as_file_mut());
        for key in keys.drain(..) {
            write_key(&mut w, key)?;
        }
        w.flush().map_err(err)?;
    }
    Ok(Run {
        path: tmp.into_temp_path(),
        remain,
        descs,
    })
}
impl OpenRun {
    fn read(&mut self) -> Result<Option<Key>> {
        if self.remain == 0 {
            return Ok(None);
        }
        self.remain -= 1;
        let mut b = [0; 8];
        self.file.read_exact(&mut b).map_err(err)?;
        let id = u64::from_le_bytes(b);
        let mut parts = Vec::with_capacity(self.descs.len());
        for &desc in &self.descs {
            self.file.read_exact(&mut b).map_err(err)?;
            let len = u64::from_le_bytes(b);
            let (numeric, text) = if len == u64::MAX {
                self.file.read_exact(&mut b).map_err(err)?;
                (Some(f64::from_le_bytes(b)), String::new())
            } else {
                let mut bytes = vec![0; len as usize];
                self.file.read_exact(&mut bytes).map_err(err)?;
                (None, String::from_utf8(bytes).map_err(err)?)
            };
            parts.push(KeyPart {
                numeric,
                text,
                desc,
            });
        }
        Ok(Some(Key { id, parts }))
    }
}

#[cfg(test)]
mod robustness_tests {
    use super::*;

    #[test]
    fn robust_edits_and_history_require_a_complete_valid_index() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), "id,value\n1,a\n").unwrap();
        let d = Document::open(Some(file.path().into()), Format::default()).unwrap();
        assert!(d.status().ready);
        d.edit(0, 1, "b".into()).unwrap();
        for (ready, error) in [(false, None), (true, Some("index error".to_string()))] {
            {
                let mut ix = d.index.write().unwrap();
                ix.ready = ready;
                ix.error = error;
            }
            assert!(d.edit(0, 0, "2".into()).is_err());
            assert!(d.edit_row(0, vec![(1, "c".into())]).is_err());
            assert!(d.history(false).is_err());
            assert_eq!(d.cell(0, 1).unwrap(), "b");
        }
        d.index.write().unwrap().error = None;
        d.history(false).unwrap();
        assert_eq!(d.cell(0, 1).unwrap(), "a");
    }
}
