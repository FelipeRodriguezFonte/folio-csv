//! folio-cli: headless command-line interface for Folio CSV 2.0.0.
//! Uses zero extra dependencies beyond folio_csv's existing engine APIs.
use folio_csv::engine::{
    audit_document, execute_sql_to_writer, export_audit, export_sql, load_recipe, split_export,
    AuditRequest, DiffRequest, DiffRules, Document, Format, Result, SaveOptions, SplitRequest,
    SqlSource,
};
use serde_json::json;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");

enum ExitErr {
    Usage(String),
    Runtime(String),
}

impl From<String> for ExitErr {
    fn from(s: String) -> Self {
        Self::Runtime(s)
    }
}

fn print_usage() {
    println!(
        "folio-cli {VERSION} — Interfaz de línea de comandos para Folio CSV

USO:
  folio-cli <subcomando> [opciones]

OPCIONES GLOBALES:
  -h, --help       Muestra esta ayuda
  -V, --version    Muestra la versión

SUBCOMANDOS:
  info <archivo> [--json]
      Muestra metadatos, formato, filas y columnas.

  sql --query \"<SQL>\" -i <archivo> [--as <alias>] [-i ...] [-o <salida>] [--format csv|tsv|json|jsonl]
      Ejecuta una consulta SQL de solo lectura sobre uno o varios archivos.

  diff <archivoA> <archivoB> [--key <col>] [--case-sensitive] [--json] [-o <salida>] [--filter all|added|removed|modified]
      Compara dos archivos en modo offline (sin límite fijo de filas).

  audit <archivo> [--json] [-o <salida>] [--format csv|tsv|json]
      Ejecuta la auditoría de calidad de datos.

  recipe <receta.json> <archivo> -o <salida> [--format csv|tsv|json|jsonl|xlsx] [--bom]
      Aplica una receta portable y guarda el resultado.

  convert <entrada> -o <salida> [--format csv|tsv|json|jsonl|xlsx] [--bom] [--sheet <hoja>]
      Convierte entre CSV, TSV, JSON, JSONL, Excel y Parquet.

  split <archivo> -d <carpeta> (--rows <N> | --parts <N> | --column <col>) [--prefix <p>] [--format csv|tsv] [--overwrite]
      Divide un archivo en múltiples archivos."
    );
}

fn wait_ready(doc: &Arc<Document>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let st = doc.status();
        if let Some(err) = st.error {
            return Err(err);
        }
        if st.ready {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err("Tiempo de espera agotado al indexar el archivo.".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn open_ready(path: &Path, sheet: Option<String>) -> Result<Arc<Document>> {
    if !path.is_file() {
        return Err(format!("No se encontró el archivo '{}'.", path.display()));
    }
    let fmt = Format {
        sheet,
        ..Default::default()
    };
    let doc = Document::open(Some(path.to_path_buf()), fmt)?;
    wait_ready(&doc)?;
    Ok(doc)
}

fn validate_cli_dest(dest: &Path, inputs: &[PathBuf]) -> Result<()> {
    if dest.parent().is_none_or(|p| p.as_os_str().is_empty()) {
        return Err("Ruta de destino no válida.".into());
    }
    if dest
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err("El destino no puede ser un enlace simbólico.".into());
    }
    if let Ok(canon_dest) = dest.canonicalize() {
        for inp in inputs {
            if inp.canonicalize().ok().as_ref() == Some(&canon_dest) {
                return Err("El destino no puede sobrescribir un archivo de entrada.".into());
            }
        }
    }
    Ok(())
}

fn infer_format(path: &Path, explicit: Option<&str>, allowed: &[&str], fallback: &str) -> String {
    if let Some(f) = explicit {
        return f.to_ascii_lowercase();
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let low = ext.to_ascii_lowercase();
        if allowed.contains(&low.as_str()) {
            return low;
        }
    }
    fallback.to_owned()
}

fn next_arg(args: &[String], i: &mut usize, flag: &str) -> std::result::Result<String, ExitErr> {
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| ExitErr::Usage(format!("Falta el valor para {flag}.")))
}

fn cmd_info(args: &[String]) -> std::result::Result<(), ExitErr> {
    let mut path: Option<PathBuf> = None;
    let mut as_json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => as_json = true,
            a if a.starts_with('-') => {
                return Err(ExitErr::Usage(format!("Opción desconocida en info: {a}")));
            }
            a => {
                if path.is_some() {
                    return Err(ExitErr::Usage("info acepta un solo archivo.".into()));
                }
                path = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }
    let Some(path) = path else {
        return Err(ExitErr::Usage("Uso: folio-cli info <archivo> [--json]".into()));
    };
    let doc = open_ready(&path, None)?;
    let info = doc.info();
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&info).map_err(|e| ExitErr::Runtime(e.to_string()))?
        );
    } else {
        println!("Archivo: {}", info.name);
        println!("Tamaño: {} bytes", info.size);
        println!("Filas: {}", info.status.total);
        println!("Columnas: {}", info.columns.len());
        for (idx, col) in info.columns.iter().enumerate() {
            println!("  {}: {} ({})", idx + 1, col.name, col.kind);
        }
    }
    Ok(())
}

fn cmd_sql(args: &[String]) -> std::result::Result<(), ExitErr> {
    let mut query: Option<String> = None;
    let mut inputs: Vec<(PathBuf, Option<String>)> = Vec::new();
    let mut output: Option<PathBuf> = None;
    let mut format: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--query" | "-q" => query = Some(next_arg(args, &mut i, "--query")?),
            "-i" | "--input" => {
                let p = PathBuf::from(next_arg(args, &mut i, "-i")?);
                inputs.push((p, None));
            }
            "--as" => {
                let alias = next_arg(args, &mut i, "--as")?;
                let Some(last) = inputs.last_mut() else {
                    return Err(ExitErr::Usage("--as debe ir inmediatamente después de -i.".into()));
                };
                last.1 = Some(alias);
            }
            "-o" | "--output" => output = Some(PathBuf::from(next_arg(args, &mut i, "-o")?)),
            "--format" | "-f" => format = Some(next_arg(args, &mut i, "--format")?),
            a => return Err(ExitErr::Usage(format!("Opción desconocida en sql: {a}"))),
        }
        i += 1;
    }
    let Some(sql) = query else {
        return Err(ExitErr::Usage("sql requiere --query \"<SQL>\".".into()));
    };
    if inputs.is_empty() {
        return Err(ExitErr::Usage("sql requiere al menos un archivo con -i <archivo>.".into()));
    }
    let input_paths: Vec<PathBuf> = inputs.iter().map(|(p, _)| p.clone()).collect();
    let mut sources = Vec::with_capacity(inputs.len());
    for (idx, (p, alias)) in inputs.into_iter().enumerate() {
        let doc = open_ready(&p, None)?;
        let name = alias.unwrap_or_else(|| doc.info().name);
        sources.push(SqlSource {
            id: (idx + 1) as u32,
            name,
            doc,
        });
    }
    if let Some(out) = output {
        let fmt = infer_format(&out, format.as_deref(), &["csv", "tsv", "json", "jsonl"], "csv");
        validate_cli_dest(&out, &input_paths)?;
        export_sql(&sources, &sql, &fmt, &out)?;
    } else {
        let fmt = format.unwrap_or_else(|| "csv".into()).to_ascii_lowercase();
        let stdout = io::stdout();
        let mut handle = stdout.lock();
        execute_sql_to_writer(&sources, &sql, &fmt, &mut handle)?;
        handle.flush().map_err(|e| ExitErr::Runtime(e.to_string()))?;
    }
    Ok(())
}

fn cmd_diff(args: &[String]) -> std::result::Result<(), ExitErr> {
    let mut positional: Vec<PathBuf> = Vec::new();
    let mut key: Option<String> = None;
    let mut case_sensitive = false;
    let mut as_json = false;
    let mut output: Option<PathBuf> = None;
    let mut filter = "all".to_owned();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--key" => key = Some(next_arg(args, &mut i, "--key")?),
            "--case-sensitive" => case_sensitive = true,
            "--json" => as_json = true,
            "-o" | "--output" => output = Some(PathBuf::from(next_arg(args, &mut i, "-o")?)),
            "--filter" => filter = next_arg(args, &mut i, "--filter")?,
            a if a.starts_with('-') => {
                return Err(ExitErr::Usage(format!("Opción desconocida en diff: {a}")));
            }
            a => positional.push(PathBuf::from(a)),
        }
        i += 1;
    }
    if positional.len() != 2 {
        return Err(ExitErr::Usage(
            "Uso: folio-cli diff <archivoA> <archivoB> [--key <col>] [--case-sensitive] [--json] [-o <salida>]".into(),
        ));
    }
    if !matches!(filter.as_str(), "all" | "added" | "removed" | "modified") {
        return Err(ExitErr::Usage("Valor no válido para --filter (all|added|removed|modified).".into()));
    }
    let a = open_ready(&positional[0], None)?;
    let b = open_ready(&positional[1], None)?;
    let req = DiffRequest {
        key_column: key,
        case_sensitive,
    };
    let archive = a.diff_offline_with(&b, req, DiffRules::default())?;
    if let Some(out) = output {
        validate_cli_dest(&out, &positional)?;
        archive.export(&out, &filter, &a)?;
    }
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&archive.summary)
                .map_err(|e| ExitErr::Runtime(e.to_string()))?
        );
    } else {
        let s = &archive.summary;
        println!(
            "Filas A: {} | Filas B: {} | Añadidas: {} | Eliminadas: {} | Modificadas: {} | Iguales: {}",
            s.rows_a, s.rows_b, s.added, s.removed, s.modified, s.unchanged
        );
    }
    Ok(())
}

fn cmd_audit(args: &[String]) -> std::result::Result<(), ExitErr> {
    let mut path: Option<PathBuf> = None;
    let mut as_json = false;
    let mut output: Option<PathBuf> = None;
    let mut format: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => as_json = true,
            "-o" | "--output" => output = Some(PathBuf::from(next_arg(args, &mut i, "-o")?)),
            "--format" | "-f" => format = Some(next_arg(args, &mut i, "--format")?),
            a if a.starts_with('-') => {
                return Err(ExitErr::Usage(format!("Opción desconocida en audit: {a}")));
            }
            a => {
                if path.is_some() {
                    return Err(ExitErr::Usage("audit acepta un solo archivo.".into()));
                }
                path = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }
    let Some(path) = path else {
        return Err(ExitErr::Usage(
            "Uso: folio-cli audit <archivo> [--json] [-o <salida>] [--format csv|tsv|json]".into(),
        ));
    };
    let doc = open_ready(&path, None)?;
    let req = AuditRequest { filtered: false };
    if let Some(out) = output {
        let fmt = infer_format(&out, format.as_deref(), &["csv", "tsv", "json"], "csv");
        validate_cli_dest(&out, &[path])?;
        export_audit(&doc, &req, &fmt, &out)?;
    }
    let report = audit_document(&doc, &req)?;
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| ExitErr::Runtime(e.to_string()))?
        );
    } else {
        println!(
            "Salud: {}/100 | Filas: {} | Columnas: {} | Incidencias: {}",
            report.health_score, report.total_rows, report.total_columns, report.total_issues
        );
    }
    Ok(())
}

fn cmd_recipe(args: &[String]) -> std::result::Result<(), ExitErr> {
    let mut positional: Vec<PathBuf> = Vec::new();
    let mut output: Option<PathBuf> = None;
    let mut format: Option<String> = None;
    let mut bom = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => output = Some(PathBuf::from(next_arg(args, &mut i, "-o")?)),
            "--format" | "-f" => format = Some(next_arg(args, &mut i, "--format")?),
            "--bom" => bom = true,
            a if a.starts_with('-') => {
                return Err(ExitErr::Usage(format!("Opción desconocida en recipe: {a}")));
            }
            a => positional.push(PathBuf::from(a)),
        }
        i += 1;
    }
    if positional.len() != 2 {
        return Err(ExitErr::Usage(
            "Uso: folio-cli recipe <receta.json> <archivo> -o <salida> [--format csv|tsv|json|jsonl|xlsx] [--bom]".into(),
        ));
    }
    let Some(out) = output else {
        return Err(ExitErr::Usage("recipe requiere -o <salida>.".into()));
    };
    validate_cli_dest(&out, &positional)?;
    let recipe = load_recipe(&positional[0])?;
    let doc = open_ready(&positional[1], None)?;
    let res = doc.run_recipe(recipe)?;
    let fmt = infer_format(&out, format.as_deref(), &["csv", "tsv", "json", "jsonl", "xlsx"], "csv");
    doc.save_with(
        &out,
        SaveOptions {
            filtered: false,
            bom,
            columns: None,
            format: Some(fmt),
        },
    )?;
    println!(
        "{}",
        json!({
            "steps": res.steps.len(),
            "rows": res.final_rows,
            "columns": res.final_columns.len(),
            "output": out,
        })
    );
    Ok(())
}

fn cmd_convert(args: &[String]) -> std::result::Result<(), ExitErr> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut format: Option<String> = None;
    let mut bom = false;
    let mut sheet: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => output = Some(PathBuf::from(next_arg(args, &mut i, "-o")?)),
            "--format" | "-f" => format = Some(next_arg(args, &mut i, "--format")?),
            "--bom" => bom = true,
            "--sheet" => sheet = Some(next_arg(args, &mut i, "--sheet")?),
            a if a.starts_with('-') => {
                return Err(ExitErr::Usage(format!("Opción desconocida en convert: {a}")));
            }
            a => {
                if input.is_some() {
                    return Err(ExitErr::Usage("convert acepta un solo archivo de entrada.".into()));
                }
                input = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }
    let Some(input) = input else {
        return Err(ExitErr::Usage(
            "Uso: folio-cli convert <entrada> -o <salida> [--format csv|tsv|json|jsonl|xlsx] [--bom] [--sheet <hoja>]".into(),
        ));
    };
    let Some(out) = output else {
        return Err(ExitErr::Usage("convert requiere -o <salida>.".into()));
    };
    validate_cli_dest(&out, std::slice::from_ref(&input))?;
    let doc = open_ready(&input, sheet)?;
    let fmt = infer_format(&out, format.as_deref(), &["csv", "tsv", "json", "jsonl", "xlsx"], "csv");
    let rows = doc.save_with(
        &out,
        SaveOptions {
            filtered: false,
            bom,
            columns: None,
            format: Some(fmt),
        },
    )?;
    println!("Convertidas {rows} filas -> {}", out.display());
    Ok(())
}

fn cmd_split(args: &[String]) -> std::result::Result<(), ExitErr> {
    let mut input: Option<PathBuf> = None;
    let mut dir: Option<PathBuf> = None;
    let mut rows: Option<u64> = None;
    let mut parts: Option<u64> = None;
    let mut column_name: Option<String> = None;
    let mut prefix = String::new();
    let mut format = "csv".to_owned();
    let mut overwrite = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-d" | "--dir" => dir = Some(PathBuf::from(next_arg(args, &mut i, "-d")?)),
            "--rows" => {
                let raw = next_arg(args, &mut i, "--rows")?;
                rows = Some(raw.parse::<u64>().map_err(|_| {
                    ExitErr::Usage(format!("Valor inválido para --rows: {raw}"))
                })?);
            }
            "--parts" => {
                let raw = next_arg(args, &mut i, "--parts")?;
                parts = Some(raw.parse::<u64>().map_err(|_| {
                    ExitErr::Usage(format!("Valor inválido para --parts: {raw}"))
                })?);
            }
            "--column" => column_name = Some(next_arg(args, &mut i, "--column")?),
            "--prefix" => prefix = next_arg(args, &mut i, "--prefix")?,
            "--format" | "-f" => format = next_arg(args, &mut i, "--format")?.to_ascii_lowercase(),
            "--overwrite" => overwrite = true,
            a if a.starts_with('-') => {
                return Err(ExitErr::Usage(format!("Opción desconocida en split: {a}")));
            }
            a => {
                if input.is_some() {
                    return Err(ExitErr::Usage("split acepta un solo archivo.".into()));
                }
                input = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }
    let Some(input) = input else {
        return Err(ExitErr::Usage(
            "Uso: folio-cli split <archivo> -d <carpeta> (--rows <N> | --parts <N> | --column <col>)".into(),
        ));
    };
    let Some(dir) = dir else {
        return Err(ExitErr::Usage("split requiere -d <carpeta>.".into()));
    };
    if dir.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(ExitErr::Runtime("La carpeta de destino no puede ser un enlace simbólico.".into()));
    }
    let modes = u8::from(rows.is_some()) + u8::from(parts.is_some()) + u8::from(column_name.is_some());
    if modes != 1 {
        return Err(ExitErr::Usage(
            "Especifica exactamente uno de --rows, --parts o --column.".into(),
        ));
    }
    let doc = open_ready(&input, None)?;
    let (mode, col_idx) = if rows.is_some() {
        ("by_rows".to_owned(), None)
    } else if parts.is_some() {
        ("by_parts".to_owned(), None)
    } else {
        let target = column_name.unwrap();
        let cols = doc.info().columns;
        let idx = cols
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(&target))
            .ok_or_else(|| ExitErr::Runtime(format!("Columna no encontrada: '{target}'.")))?;
        ("by_column".to_owned(), Some(idx))
    };
    let req = SplitRequest {
        mode,
        rows_per_file: rows,
        parts,
        column: col_idx,
        filtered: false,
        include_header: true,
        prefix,
        format,
        bom: false,
        overwrite,
    };
    let inputs = [input];
    let res = split_export(&doc, &req, &dir, |dest| validate_cli_dest(dest, &inputs))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&res).map_err(|e| ExitErr::Runtime(e.to_string()))?
    );
    Ok(())
}

fn run() -> std::result::Result<(), ExitErr> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        return Err(ExitErr::Usage("Falta el subcomando.".into()));
    }
    match args[0].as_str() {
        "-h" | "--help" => {
            print_usage();
            Ok(())
        }
        "-V" | "--version" => {
            println!("folio-cli {VERSION}");
            Ok(())
        }
        "info" => cmd_info(&args[1..]),
        "sql" => cmd_sql(&args[1..]),
        "diff" => cmd_diff(&args[1..]),
        "audit" => cmd_audit(&args[1..]),
        "recipe" => cmd_recipe(&args[1..]),
        "convert" => cmd_convert(&args[1..]),
        "split" => cmd_split(&args[1..]),
        other => Err(ExitErr::Usage(format!(
            "Subcomando desconocido: '{other}'. Usa --help para ver la ayuda."
        ))),
    }
}

fn main() {
    if let Err(err) = run() {
        match err {
            ExitErr::Usage(msg) => {
                eprintln!("Error: {msg}");
                std::process::exit(2);
            }
            ExitErr::Runtime(msg) => {
                eprintln!("Error: {msg}");
                std::process::exit(1);
            }
        }
    }
}
