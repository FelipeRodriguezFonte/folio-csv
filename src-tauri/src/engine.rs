use crate::filter::{self, Query};
mod query;
use csv::{ByteRecord, ReaderBuilder};
use encoding_rs::WINDOWS_1252;
use query::Cache;
pub use query::Execution;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs::{File, Metadata};
use std::io::{BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock};
use std::time::SystemTime;

pub type Result<T> = std::result::Result<T, String>;
type Edits = HashMap<u64, BTreeMap<usize, String>>;
const STEP: u64 = 64;
const MAX_LENGTH_BYTES: usize = 64 * 1024 * 1024;
const SAMPLE: u64 = 256;
const PAGE: usize = 256;
const MAX_CELL: usize = 4096;
trait Source: Read + Seek + Send {}
impl<T: Read + Seek + Send> Source for T {}
type Reader = csv::Reader<Box<dyn Source>>;

fn seek_record(r: &mut Reader, offset: u64) -> Result<()> {
    // Include the previous terminator on noninitial reads so csv-core won't
    // consume a literal U+FEFF in the first field as a file BOM.
    let start = offset.saturating_sub(1);
    let mut pos = csv::Position::new();
    pos.set_byte(start);
    r.seek_raw(SeekFrom::Start(start), pos).map_err(err)
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Format {
    pub separator: Option<String>,
    pub encoding: Option<String>,
    pub no_header: bool,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Sort {
    pub column: usize,
    pub desc: bool,
}
#[derive(Clone, Serialize, Debug)]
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
    pub status: Status,
}
#[derive(Serialize, Debug)]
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
}
#[derive(Serialize, Debug)]
pub struct Row {
    pub id: u64,
    pub cells: Vec<String>,
    pub changed: Vec<usize>,
    pub truncated: Vec<usize>,
}
#[derive(Default)]
struct Index {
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

fn note_length(lengths: &mut Vec<u8>, row: &ByteRecord, csv: &Reader) {
    if lengths.len() < MAX_LENGTH_BYTES {
        let len = csv.position().byte() - row.position().unwrap().byte();
        lengths.push(u8::try_from(len).unwrap_or(0));
    }
}
#[derive(Clone)]
struct Change {
    id: u64,
    column: usize,
    before: Option<String>,
    after: Option<String>,
}
#[derive(Default)]
struct History {
    edits: Arc<Edits>,
    undo: Vec<Change>,
    redo: Vec<Change>,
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
        let row = map.entry(change.id).or_default();
        if let Some(v) = value {
            if row.insert(change.column, v.clone()).is_none() {
                self.changes += 1;
            }
        } else {
            if row.remove(&change.column).is_some() {
                self.changes -= 1;
            }
            if row.is_empty() {
                map.remove(&change.id);
            }
        }
    }
}

#[derive(Default)]
struct View {
    cache: Cache,
    query: Option<Query>,
    execution: Option<Execution>,
    filter: Option<filter::Filter>,
    sort: Option<Sort>,
    ids: Option<Arc<Vec<u64>>>,
    revision: u64,
}
pub struct Document {
    path: Option<PathBuf>,
    sample: Option<Arc<[u8]>>,
    size: u64,
    modified: Option<SystemTime>,
    sep: u8,
    latin: bool,
    header: Option<ByteRecord>,
    columns: Vec<Column>,
    index: RwLock<Index>,
    history: Mutex<History>,
    view: RwLock<View>,
    generation: AtomicU64,
    work: AtomicU64,
    closed: AtomicBool,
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

fn source(path: &Option<PathBuf>, sample: &Option<Arc<[u8]>>) -> Result<Box<dyn Source>> {
    match path {
        Some(p) => Ok(Box::new(File::open(p).map_err(err)?)),
        None => Ok(Box::new(Cursor::new(sample.as_ref().unwrap().clone()))),
    }
}
fn reader(file: Box<dyn Source>, sep: u8) -> Reader {
    ReaderBuilder::new()
        .delimiter(sep)
        .has_headers(false)
        .flexible(true)
        .buffer_capacity(32 * 1024)
        .from_reader(file)
}
fn detect(bytes: &[u8]) -> u8 {
    // Use parsed records, so quoted delimiters and embedded newlines do not count.
    let mut best = (0, b',');
    for sep in *b",;\t|" {
        let mut r = ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .delimiter(sep)
            .from_reader(bytes);
        let mut freq = HashMap::new();
        for row in r.byte_records().take(32).flatten() {
            if row.len() > 1 {
                *freq.entry(row.len()).or_insert(0usize) += 1;
            }
        }
        let score = freq
            .into_iter()
            .map(|(width, n)| n * 1000 + width.min(999))
            .max()
            .unwrap_or(0);
        if score > best.0 {
            best = (score, sep);
        }
    }
    best.1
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
    let b = s.as_bytes();
    if b.len() == 10
        && ((b[4] == b'-' && b[7] == b'-') || (b[2] == b'/' && b[5] == b'/'))
        && b.iter().filter(|x| x.is_ascii_digit()).count() == 8
    {
        "date"
    } else if number(s).is_some() {
        "number"
    } else {
        "text"
    }
}

impl Document {
    pub fn open(path: Option<PathBuf>, format: Format) -> Result<Arc<Self>> {
        let sample = path.is_none().then(demo);
        let meta = path
            .as_ref()
            .map(std::fs::metadata)
            .transpose()
            .map_err(err)?;
        if meta.as_ref().is_some_and(|m| !m.is_file()) {
            return Err("Selecciona un archivo de datos.".into());
        }
        let mut file = source(&path, &sample)?;
        let size = file.seek(SeekFrom::End(0)).map_err(err)?;
        file.rewind().map_err(err)?;
        let mut bytes = vec![0; size.min(131072) as usize];
        file.read_exact(&mut bytes).map_err(err)?;
        file.rewind().map_err(err)?;
        if bytes.contains(&0) {
            return Err(
                "El archivo parece binario o UTF-16. Usa CSV en UTF-8 o Windows-1252.".into(),
            );
        }
        let sep = match format.separator.as_deref() {
            None | Some("") => detect(&bytes),
            Some(s) if matches!(s, "," | ";" | "\t" | "|") => s.as_bytes()[0],
            _ => return Err("Separador no válido.".into()),
        };
        let latin = match format.encoding.as_deref() {
            Some("Windows-1252") => true,
            Some("UTF-8") => false,
            _ => std::str::from_utf8(&bytes).is_err_and(|e| e.error_len().is_some()),
        };
        let mut csv = reader(file, sep);
        let mut first = ByteRecord::new();
        let header = if !format.no_header && csv.read_byte_record(&mut first).map_err(err)? {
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
            note_length(&mut ix.lengths, &row, &csv);
            ix.total += 1;
            ix.width = ix.width.max(row.len());
            decode(&mut row, latin)?;
            cols.resize_with(cols.len().max(row.len()), Default::default);
            for (j, (t, w)) in cols.iter_mut().enumerate().take(row.len()) {
                let v = text(&row, j);
                *w = (*w).max(v.chars().take(42).count());
                if !v.is_empty() {
                    let k = kind(v);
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
        let columns = (0..ix.width)
            .map(|i| {
                let n = header.as_ref().map(|r| text(r, i)).unwrap_or_default();
                let name = if n.trim().is_empty() {
                    format!("Columna {}", i + 1)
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
            sample,
            size,
            modified: meta.as_ref().and_then(|m| m.modified().ok()),
            sep,
            latin,
            header,
            columns,
            index: RwLock::new(ix),
            history: Mutex::default(),
            view: RwLock::default(),
            generation: AtomicU64::default(),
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
        let mut n = SAMPLE;
        let mut width = 0;
        let mut offsets = Vec::with_capacity(256);
        let mut lengths = std::mem::take(&mut self.index.write().unwrap().lengths);
        loop {
            let more = csv.read_byte_record(&mut row).map_err(err)?;
            if more {
                if n.is_multiple_of(STEP) {
                    offsets.push(row.position().unwrap().byte());
                }
                note_length(&mut lengths, &row, &csv);
                n += 1;
                width = width.max(row.len());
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
                    ix.lengths = lengths;
                    return Ok(());
                }
            }
        }
    }
    fn check(&self, meta: &Metadata) -> Result<()> {
        if meta.len() != self.size || meta.modified().ok() != self.modified {
            return Err(
                "El archivo ha cambiado en disco. Vuelve a abrirlo para actualizar el índice."
                    .into(),
            );
        }
        Ok(())
    }
    fn check_source(&self) -> Result<()> {
        if let Some(path) = &self.path {
            self.check(&std::fs::metadata(path).map_err(err)?)?;
        }
        Ok(())
    }
    fn new_reader(&self) -> Result<Reader> {
        self.check_source()?;
        Ok(reader(source(&self.path, &self.sample)?, self.sep))
    }
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
    pub fn info(&self) -> Info {
        let status = self.status();
        let mut columns = self.columns.clone();
        for i in columns.len()..status.width {
            columns.push(Column {
                name: format!("Columna {}", i + 1),
                kind: "text".into(),
                width: 150,
            });
        }
        Info {
            name: self
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or("Pedidos.csv".into()),
            path: self.path.clone(),
            size: self.size,
            format: Format {
                separator: Some((self.sep as char).to_string()),
                encoding: Some(if self.latin { "Windows-1252" } else { "UTF-8" }.into()),
                no_header: self.header.is_none(),
            },
            columns,
            status,
        }
    }
    pub fn status(&self) -> Status {
        let h = self.history.lock().unwrap();
        let v = self.view.read().unwrap();
        let ix = self.index.read().unwrap();
        Status {
            total: ix.total,
            count: v.ids.as_ref().map_or(ix.total, |m| m.len() as u64),
            ready: ix.ready,
            progress: if ix.ready {
                1.0
            } else {
                ix.bytes as f64 / self.size.max(1) as f64
            },
            work: self.work.load(Relaxed),
            execution: v.execution,
            error: ix.error.clone(),
            width: ix.width,
            revision: v.revision,
            undo: !h.undo.is_empty(),
            redo: !h.redo.is_empty(),
            changes: h.changes,
        }
    }
    pub fn close(&self) {
        self.closed.store(true, Relaxed);
        self.cancel();
    }
    pub fn cancel(&self) {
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
    fn patch(row: &mut ByteRecord, edits: &Edits, id: u64) {
        if let Some(patch) = edits.get(&id) {
            let mut new = ByteRecord::new();
            let len = row.len().max(patch.keys().last().map_or(0, |i| i + 1));
            for i in 0..len {
                new.push_field(
                    patch
                        .get(&i)
                        .map_or_else(|| row.get(i).unwrap_or_default(), |s| s.as_bytes()),
                );
            }
            *row = new;
        }
    }
    pub fn page(&self, start: u64, limit: usize, from: usize, to: usize) -> Result<Vec<Row>> {
        let (total, width) = {
            let ix = self.index.read().unwrap();
            (ix.total, ix.width)
        };
        let ids = self.view.read().unwrap().ids.clone();
        let count = ids.as_ref().map_or(total, |v| v.len() as u64);
        let edits = self.history.lock().unwrap().edits.clone();
        let mut r = self.new_reader()?;
        let mut next = None;
        let mut row = ByteRecord::new();
        let mut rows = Vec::new();
        for pos in start..start.saturating_add(limit.min(PAGE) as u64).min(count) {
            let id = ids.as_ref().map_or(pos, |v| v[pos as usize]);
            self.record(&mut r, &mut next, id, &mut row)?;
            Self::patch(&mut row, &edits, id);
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
            let changed = edits
                .get(&id)
                .map_or_else(Vec::new, |m| m.keys().copied().collect());
            rows.push(Row {
                id,
                cells,
                changed,
                truncated,
            });
        }
        Ok(rows)
    }
    fn original(&self, id: u64, column: usize) -> Result<String> {
        if id >= self.index.read().unwrap().total {
            return Err("Fila no válida.".into());
        }
        let mut r = self.new_reader()?;
        let mut row = ByteRecord::new();
        self.record(&mut r, &mut None, id, &mut row)?;
        Ok(text(&row, column).into())
    }
    pub fn cell(&self, id: u64, column: usize) -> Result<String> {
        if let Some(v) = self
            .history
            .lock()
            .unwrap()
            .edits
            .get(&id)
            .and_then(|r| r.get(&column))
        {
            return Ok(v.clone());
        }
        self.original(id, column)
    }
    pub fn edit(&self, id: u64, column: usize, value: String) -> Result<Status> {
        if column >= self.index.read().unwrap().width {
            return Err("Columna no válida.".into());
        }
        let original = self.original(id, column)?;
        let mut h = self.history.lock().unwrap();
        let before = h.edits.get(&id).and_then(|r| r.get(&column)).cloned();
        let after = (value != original).then_some(value);
        if before != after {
            let change = Change {
                id,
                column,
                before,
                after,
            };
            self.apply_change(&mut h, &change, true)?;
            h.undo.push(change);
            h.redo.clear();
        }
        drop(h);
        Ok(self.status())
    }
    pub fn history(&self, redo: bool) -> Result<Status> {
        let mut h = self.history.lock().unwrap();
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
    fn apply_change(&self, h: &mut History, change: &Change, forward: bool) -> Result<()> {
        let mut view = self.view.write().unwrap();
        // Advance the generation under the same lock used for query planning.
        self.cancel();
        // Release shared IDs before mutating this result (including undo/redo).
        view.cache.clear();
        view.query = None;
        h.apply(change, forward);
        if let Err(e) = self.reposition(&mut view, &h.edits, change) {
            h.apply(change, !forward);
            return Err(e);
        }
        view.revision += 1;
        Ok(())
    }

    // Only the edited record can enter, leave or move in the current result.
    // Look up neighbouring keys on disk, without materialising a second table.
    fn reposition(&self, view: &mut View, edits: &Edits, change: &Change) -> Result<()> {
        let Some(ids) = view.ids.as_mut() else {
            return Ok(());
        };
        let id = change.id;
        let mut r = self.new_reader()?;
        let mut row = ByteRecord::new();
        let mut next = None;
        self.record(&mut r, &mut next, id, &mut row)?;
        Self::patch(&mut row, edits, id);
        let matches = view.filter.as_ref().is_none_or(|f| f.matches(&row));
        if let Some(sort) = &view.sort {
            let old = ids.iter().position(|v| *v == id);
            if matches && old.is_some() && change.column != sort.column {
                return Ok(());
            }
            let mut left = 0;
            if matches {
                let key = self.sort_key(&row, id, sort);
                let mut right = ids.len() - usize::from(old.is_some());
                while left < right {
                    let mid = left + (right - left) / 2;
                    let other = ids[mid + usize::from(old.is_some_and(|p| mid >= p))];
                    self.record(&mut r, &mut next, other, &mut row)?;
                    Self::patch(&mut row, edits, other);
                    if self.sort_key(&row, other, sort) < key {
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

    fn sort_key(&self, row: &ByteRecord, id: u64, sort: &Sort) -> Key {
        let numeric = self
            .columns
            .get(sort.column)
            .is_some_and(|c| c.kind == "number");
        Key::new(text(row, sort.column), id, numeric, sort.desc)
    }
    fn start(&self) -> u64 {
        self.work.store(0, Relaxed);
        self.generation.fetch_add(1, Relaxed) + 1
    }
    fn active(&self, token: u64) -> Result<()> {
        if self.generation.load(Relaxed) != token || self.closed.load(Relaxed) {
            Err("Operación cancelada.".into())
        } else {
            Ok(())
        }
    }
    fn ready(&self) -> Result<(u64, usize)> {
        let ix = self.index.read().unwrap();
        if let Some(e) = &ix.error {
            return Err(e.clone());
        }
        if !ix.ready {
            return Err("Espera a que termine la lectura del archivo.".into());
        }
        Ok((ix.total, ix.width))
    }
    pub fn suggestions(&self, column: usize) -> Result<Vec<String>> {
        let (total, width) = self.ready()?;
        if column >= width {
            return Err("Columna no válida.".into());
        }
        let mut r = self.new_reader()?;
        let mut row = ByteRecord::new();
        let mut choices = std::collections::BTreeSet::new();
        let edits = self.history.lock().unwrap().edits.clone();
        let mut next = None;
        for id in 0..total.min(2048) {
            self.record(&mut r, &mut next, id, &mut row)?;
            Self::patch(&mut row, &edits, id);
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
        let (total, _) = self.ready()?;
        if let Some(source) = &self.path {
            if path
                .canonicalize()
                .is_ok_and(|p| source.canonicalize().ok() == Some(p))
            {
                return Err("Elige otro nombre para conservar el original.".into());
            }
        }
        let token = self.start();
        let ids = if filtered {
            self.view.read().unwrap().ids.clone()
        } else {
            None
        };
        let count = ids.as_ref().map_or(total, |m| m.len() as u64);
        let edits = self.history.lock().unwrap().edits.clone();
        let mut r = self.new_reader()?;
        let mut tmp =
            tempfile::NamedTempFile::new_in(path.parent().ok_or("Ruta de destino no válida.")?)
                .map_err(err)?;
        {
            let mut w = csv::WriterBuilder::new()
                .delimiter(self.sep)
                .flexible(true)
                .buffer_capacity(128 * 1024)
                .from_writer(tmp.as_file_mut());
            if let Some(h) = &self.header {
                w.write_byte_record(h).map_err(err)?;
            }
            let mut next = None;
            let mut row = ByteRecord::new();
            for pos in 0..count {
                if pos.is_multiple_of(4096) {
                    self.active(token)?;
                    self.work.store(pos, Relaxed);
                }
                let id = ids.as_ref().map_or(pos, |v| v[pos as usize]);
                self.record(&mut r, &mut next, id, &mut row)?;
                if !edits.is_empty() {
                    Self::patch(&mut row, &edits, id);
                }
                w.write_byte_record(&row).map_err(err)?;
            }
            w.flush().map_err(err)?;
        }
        self.active(token)?;
        if let Some(path) = &self.path {
            self.check(&std::fs::metadata(path).map_err(err)?)?;
        }
        tmp.as_file().sync_all().map_err(err)?;
        tmp.persist(path).map_err(err)?;
        Ok(count)
    }
}

// Sorted runs keep long strings and variable-width sort keys off the heap for large files.
#[derive(Debug)]
struct Key {
    id: u64,
    numeric: Option<f64>,
    text: String,
    desc: bool,
}
impl Key {
    fn new(s: &str, id: u64, numeric: bool, desc: bool) -> Self {
        let n = if numeric { number(s) } else { None };
        let text = if n.is_some() {
            String::new()
        } else if s.len() == 10
            && s.as_bytes()[2] == b'/'
            && s.as_bytes()[5] == b'/'
            && s.is_ascii()
        {
            format!("{}-{}-{}", &s[6..], &s[3..5], &s[..2])
        } else {
            s.to_lowercase()
        };
        Self {
            id,
            numeric: n,
            text,
            desc,
        }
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
        let o = match (self.numeric, other.numeric) {
            (Some(a), Some(b)) => a.total_cmp(&b),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => self.text.cmp(&other.text),
        };
        (if self.desc { o.reverse() } else { o }).then(self.id.cmp(&other.id))
    }
}
struct Run {
    file: std::io::BufReader<File>,
    remain: usize,
    desc: bool,
}
fn spill(keys: &mut Vec<Key>) -> Result<Run> {
    keys.sort_unstable();
    let desc = keys[0].desc;
    let remain = keys.len();
    let mut file = tempfile::tempfile().map_err(err)?;
    {
        let mut w = BufWriter::with_capacity(128 * 1024, &mut file);
        for k in keys.drain(..) {
            w.write_all(&k.id.to_le_bytes()).map_err(err)?;
            if let Some(n) = k.numeric {
                w.write_all(&u64::MAX.to_le_bytes()).map_err(err)?;
                w.write_all(&n.to_le_bytes()).map_err(err)?;
            } else {
                w.write_all(&(k.text.len() as u64).to_le_bytes())
                    .map_err(err)?;
                w.write_all(k.text.as_bytes()).map_err(err)?;
            }
        }
        w.flush().map_err(err)?;
    }
    file.rewind().map_err(err)?;
    Ok(Run {
        file: std::io::BufReader::new(file),
        remain,
        desc,
    })
}
impl Run {
    fn read(&mut self) -> Result<Option<Key>> {
        if self.remain == 0 {
            return Ok(None);
        }
        self.remain -= 1;
        let mut b = [0; 8];
        self.file.read_exact(&mut b).map_err(err)?;
        let id = u64::from_le_bytes(b);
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
        Ok(Some(Key {
            id,
            numeric,
            text,
            desc: self.desc,
        }))
    }
}
