#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use folio_csv::{
    engine::{
        AuditRequest, BatchOptions, ConcatRequest, JoinRequest, PivotRequest, Recipe, Result,
        SaveOptions, SplitRequest, ValidationRequest,
    },
    workspace::{Action, Workspace},
};
use std::{path::PathBuf, sync::Arc};
use tauri::{Emitter, Manager, RunEvent, State};

#[tauri::command]
async fn dispatch(request: Action, state: State<'_, Arc<Workspace>>) -> Result<serde_json::Value> {
    let ws = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || ws.dispatch(request))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
fn pending(state: State<'_, Arc<Workspace>>) -> Vec<PathBuf> {
    std::mem::take(&mut *state.pending.lock().unwrap())
}
#[tauri::command]
async fn pick(preview: Option<bool>) -> Vec<PathBuf> {
    let picker = rfd::AsyncFileDialog::new()
        .set_title("Abrir archivos de datos")
        .add_filter(
            "Datos (CSV, JSON, Excel, Parquet, GZ)",
            &[
                "csv", "tsv", "txt", "psv", "dat", "json", "jsonl", "ndjson", "gz", "xlsx", "xlsm",
                "xlsb", "xls", "ods", "parquet",
            ],
        )
        .add_filter("Todos los archivos", &["*"]);
    if preview.unwrap_or_default() {
        return picker
            .pick_file()
            .await
            .into_iter()
            .map(|f| f.path().to_owned())
            .collect();
    }
    picker
        .pick_files()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|f| f.path().to_owned())
        .collect()
}
#[tauri::command]
async fn export(
    id: u32,
    name: String,
    filtered: bool,
    bom: Option<bool>,
    columns: Option<Vec<usize>>,
    format: Option<String>,
    state: State<'_, Arc<Workspace>>,
) -> Result<Option<PathBuf>> {
    let ws = state.inner().clone();
    ws.check_source(id)?;
    let dest = rfd::AsyncFileDialog::new()
        .set_title("Guardar una copia")
        .set_file_name(name)
        .save_file()
        .await;
    if let Some(file) = dest {
        let path = file.path().to_owned();
        let options = SaveOptions {
            filtered,
            bom: bom.unwrap_or(false),
            columns,
            format,
        };
        return tauri::async_runtime::spawn_blocking(move || {
            ws.save(id, &path, options)?;
            Ok(Some(path))
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(None)
}
#[tauri::command]
async fn export_diff(
    report: u32,
    filter: String,
    patch: Option<bool>,
    csv: Option<bool>,
    state: State<'_, Arc<Workspace>>,
) -> Result<Option<PathBuf>> {
    let ws = state.inner().clone();
    let patch = patch.unwrap_or(false);
    let csv = csv.unwrap_or(false);
    let picker = rfd::AsyncFileDialog::new();
    let dest = if patch {
        picker
            .set_title("Guardar plan de conciliación")
            .set_file_name("Cambios.jsonl")
            .add_filter("JSON Lines", &["jsonl"])
    } else if csv {
        picker.set_title("Exportar diferencias").set_file_name("Diferencias.csv").add_filter("CSV", &["csv"])
    } else {
        picker
            .set_title("Exportar diferencias")
            .set_file_name("Diferencias.tsv")
            .add_filter("TSV", &["tsv"])
    }
    .save_file()
    .await;
    let Some(file) = dest else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        if patch {
            ws.export_patch(report, &path)?;
        } else if csv {
            ws.export_diff_csv(report, &filter, &path)?;
        } else {
            ws.export_diff(report, &filter, &path)?;
        }
        Ok(Some(path))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn export_join(
    id: u32,
    other: u32,
    options: JoinRequest,
    state: State<'_, Arc<Workspace>>,
) -> Result<Option<serde_json::Value>> {
    let ws = state.inner().clone();
    let is_tsv = options.format == "tsv";
    let dest = rfd::AsyncFileDialog::new()
        .set_title("Guardar resultado del JOIN")
        .set_file_name(if is_tsv { "Union_JOIN.tsv" } else { "Union_JOIN.csv" })
        .add_filter(if is_tsv { "TSV" } else { "CSV" }, &[if is_tsv { "tsv" } else { "csv" }])
        .save_file()
        .await;
    let Some(file) = dest else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let result = ws.export_join(id, other, options, &path)?;
        Ok(Some(serde_json::json!({ "path": path, "result": result })))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn export_concat(
    ids: Vec<u32>,
    options: ConcatRequest,
    state: State<'_, Arc<Workspace>>,
) -> Result<Option<serde_json::Value>> {
    let ws = state.inner().clone();
    let is_tsv = options.format == "tsv";
    let dest = rfd::AsyncFileDialog::new()
        .set_title("Guardar unión de archivos")
        .set_file_name(if is_tsv { "Union.tsv" } else { "Union.csv" })
        .add_filter(if is_tsv { "TSV" } else { "CSV" }, &[if is_tsv { "tsv" } else { "csv" }])
        .save_file()
        .await;
    let Some(file) = dest else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let result = ws.export_concat(&ids, options, &path)?;
        Ok(Some(serde_json::json!({ "path": path, "result": result })))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn export_split(
    id: u32,
    options: SplitRequest,
    state: State<'_, Arc<Workspace>>,
) -> Result<Option<serde_json::Value>> {
    let ws = state.inner().clone();
    let dest = rfd::AsyncFileDialog::new()
        .set_title("Elegir carpeta de destino para dividir")
        .pick_folder()
        .await;
    let Some(folder) = dest else {
        return Ok(None);
    };
    let directory = folder.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let result = ws.export_split(id, options, &directory)?;
        Ok(Some(serde_json::json!({ "directory": directory, "result": result })))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn export_audit(
    id: u32,
    options: AuditRequest,
    format: String,
    state: State<'_, Arc<Workspace>>,
) -> Result<Option<serde_json::Value>> {
    let ws = state.inner().clone();
    let ext = match format.as_str() {
        "json" => "json",
        "tsv" => "tsv",
        _ => "csv",
    };
    let dest = rfd::AsyncFileDialog::new()
        .set_title("Exportar informe de calidad")
        .set_file_name(if format == "structure-csv" { "Incidencias_Estructura.csv".into() } else { format!("Auditoria_Calidad.{ext}") })
        .add_filter(ext.to_uppercase(), &[ext])
        .save_file()
        .await;
    let Some(file) = dest else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let count = ws.export_audit(id, options, &format, &path)?;
        Ok(Some(serde_json::json!({ "path": path, "count": count })))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn export_validation(
    id: u32,
    options: ValidationRequest,
    format: String,
    state: State<'_, Arc<Workspace>>,
) -> Result<Option<serde_json::Value>> {
    let ws = state.inner().clone();
    let ext = match format.as_str() {
        "json" => "json",
        "tsv" => "tsv",
        _ => "csv",
    };
    let dest = rfd::AsyncFileDialog::new()
        .set_title("Exportar incidencias de validación")
        .set_file_name(format!("Incidencias_Validacion.{ext}"))
        .add_filter(ext.to_uppercase(), &[ext])
        .save_file()
        .await;
    let Some(file) = dest else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let count = ws.export_validation(id, options, &format, &path)?;
        Ok(Some(serde_json::json!({ "path": path, "count": count })))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn save_recipe_file(
    recipe: Recipe,
    state: State<'_, Arc<Workspace>>,
) -> Result<Option<PathBuf>> {
    let ws = state.inner().clone();
    let default_name = if recipe.name.trim().is_empty() {
        "Receta.json".to_owned()
    } else {
        format!(
            "{}.json",
            folio_csv::engine::sanitize_filename_segment(recipe.name.trim())
        )
    };
    let dest = rfd::AsyncFileDialog::new()
        .set_title("Exportar receta")
        .set_file_name(default_name)
        .add_filter("JSON", &["json"])
        .save_file()
        .await;
    let Some(file) = dest else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        ws.save_recipe(&recipe, &path)?;
        Ok(Some(path))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn load_recipe_file(state: State<'_, Arc<Workspace>>) -> Result<Option<Recipe>> {
    let ws = state.inner().clone();
    let dest = rfd::AsyncFileDialog::new()
        .set_title("Importar receta")
        .add_filter("JSON", &["json"])
        .pick_file()
        .await;
    let Some(file) = dest else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || Ok(Some(ws.load_recipe(&path)?)))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn run_recipe_batch(
    inputs: Vec<PathBuf>,
    recipe: Recipe,
    options: BatchOptions,
    state: State<'_, Arc<Workspace>>,
) -> Result<Option<serde_json::Value>> {
    let ws = state.inner().clone();
    let dest = rfd::AsyncFileDialog::new()
        .set_title("Elegir carpeta de salida para el lote")
        .pick_folder()
        .await;
    let Some(folder) = dest else {
        return Ok(None);
    };
    let directory = folder.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let result = ws.run_recipe_batch(&inputs, &directory, &recipe, &options)?;
        Ok(Some(
            serde_json::json!({ "directory": directory, "result": result }),
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn export_groups(
    rows: Vec<Vec<String>>,
    state: State<'_, Arc<Workspace>>,
) -> Result<Option<PathBuf>> {
    let ws = state.inner().clone();
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title("Exportar grupos")
        .set_file_name("Grupos.csv")
        .add_filter("CSV", &["csv"])
        .save_file()
        .await
    else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        ws.export_groups(rows, &path)?;
        Ok(Some(path))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn export_pivot(
    id: u32,
    options: PivotRequest,
    format: String,
    state: State<'_, Arc<Workspace>>,
) -> Result<Option<serde_json::Value>> {
    let ws = state.inner().clone();
    let ext = if format == "tsv" { "tsv" } else { "csv" };
    let dest = rfd::AsyncFileDialog::new()
        .set_title("Exportar tabla dinámica")
        .set_file_name(format!("Tabla_Dinamica.{ext}"))
        .add_filter(ext.to_uppercase(), &[ext])
        .save_file()
        .await;
    let Some(file) = dest else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let count = ws.export_pivot(id, options, &format, &path)?;
        Ok(Some(serde_json::json!({ "path": path, "count": count })))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn export_chart_svg(
    svg: String,
    name: Option<String>,
    state: State<'_, Arc<Workspace>>,
) -> Result<Option<PathBuf>> {
    let ws = state.inner().clone();
    let filename = name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Grafico.svg")
        .to_owned();
    let dest = rfd::AsyncFileDialog::new()
        .set_title("Exportar gráfico SVG")
        .set_file_name(filename)
        .add_filter("SVG", &["svg"])
        .save_file()
        .await;
    let Some(file) = dest else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        ws.export_svg(&svg, &path)?;
        Ok(Some(path))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn export_sql(
    id: Option<u32>,
    sql: String,
    format: String,
    state: State<'_, Arc<Workspace>>,
) -> Result<Option<serde_json::Value>> {
    let ws = state.inner().clone();
    let ext = match format.as_str() {
        "tsv" => "tsv",
        "json" => "json",
        "jsonl" => "jsonl",
        _ => "csv",
    };
    let dest = rfd::AsyncFileDialog::new()
        .set_title("Exportar resultado SQL")
        .set_file_name(format!("Resultado_SQL.{ext}"))
        .add_filter(ext.to_uppercase(), &[ext])
        .save_file()
        .await;
    let Some(file) = dest else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let count = ws.export_sql(id, &sql, &format, &path)?;
        Ok(Some(serde_json::json!({ "path": path, "count": count })))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
fn quit(app: tauri::AppHandle, state: State<'_, Arc<Workspace>>) -> Result<()> {
    state.clear_recovery()?;
    state.shutdown();
    app.exit(0);
    Ok(())
}
fn main() {
    let ws = Arc::new(Workspace::default());
    ws.pending.lock().unwrap().extend(
        std::env::args_os()
            .skip(1)
            .map(PathBuf::from)
            .filter(|p| p.is_file()),
    );
    let app = tauri::Builder::default()
        .manage(ws.clone())
        .setup(|app| {
            let dir = app.path().app_local_data_dir()?.join("recovery-v1");
            app.state::<Arc<Workspace>>().set_recovery_dir(dir);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            dispatch,
            pending,
            pick,
            export,
            export_diff,
            export_join,
            export_concat,
            export_split,
            export_audit,
            export_validation,
            save_recipe_file,
            load_recipe_file,
            run_recipe_batch,
            export_groups,
            export_pivot,
            export_chart_svg,
            export_sql,
            quit
        ])
        .build(tauri::generate_context!())
        .expect("No se pudo iniciar Folio CSV");
    app.run(move |app, event| match event {
        #[cfg(target_os = "macos")]
        RunEvent::Opened { urls } => {
            ws.pending
                .lock()
                .unwrap()
                .extend(urls.iter().filter_map(|u| u.to_file_path().ok()).filter(|p| p.is_file()));
            let _ = app.emit("open-files", ());
        }
        RunEvent::Exit => ws.shutdown(),
        RunEvent::ExitRequested {
            code: None, api, ..
        } if app.get_webview_window("main").is_some_and(|window| {
            // Cmd+Q also needs the frontend to clear its recovery snapshot.
            // Before the window is shown the quit listener may not exist yet.
            ws.dirty() || window.is_visible().unwrap_or(false)
        }) => {
            api.prevent_exit();
            let _ = app.emit("confirm-quit", ());
        }
        _ => {}
    });
}
