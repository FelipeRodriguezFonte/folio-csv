#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use folio_csv::{
    engine::{Result, SaveOptions},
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
                "xls", "ods", "parquet",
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
fn quit(app: tauri::AppHandle) {
    app.exit(0);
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
        .invoke_handler(tauri::generate_handler![
            dispatch, pending, pick, export, quit
        ])
        .build(tauri::generate_context!())
        .expect("No se pudo iniciar Folio CSV");
    app.run(move |app, event| match event {
        #[cfg(target_os = "macos")]
        RunEvent::Opened { urls } => {
            ws.pending
                .lock()
                .unwrap()
                .extend(urls.iter().filter_map(|u| u.to_file_path().ok()));
            let _ = app.emit("open-files", ());
        }
        RunEvent::ExitRequested {
            code: None, api, ..
        } if ws.dirty() && app.get_webview_window("main").is_some() => {
            api.prevent_exit();
            let _ = app.emit("confirm-quit", ());
        }
        _ => {}
    });
}
