use folio_csv::{engine::SaveOptions, workspace::Workspace};
use serde_json::{json, Value};
use std::{fs, path::Path};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

fn call(ws: &Workspace, action: Value) -> Result<Value, String> {
    ws.dispatch(serde_json::from_value(action).unwrap())
}
fn open(dir: &Path) -> Workspace {
    let ws = Workspace::default();
    ws.set_recovery_dir(dir.join("recovery"));
    let res = call(
        &ws,
        json!({"action":"open","path":dir.join("in.csv"),"format":{"separator":";"}}),
    )
    .unwrap();
    assert_eq!(res["id"], 1);
    ws
}
fn bind(ws: &Workspace, restore: bool) -> Result<Value, String> {
    call(
        ws,
        json!({"action":"recovery","id":1,"token":TOKEN,"restore":restore}),
    )
}
fn row(ws: &Workspace, r: usize) -> Value {
    call(ws, json!({"action":"row_values","id":1,"row":r})).unwrap()
}
fn edit(ws: &Workspace) {
    let result = call(
        ws,
        json!({"action":"edit","id":1,"row":0,"column":1,"value":"Á;B\nC"}),
    )
    .unwrap();
    assert!(result.get("recoveryWarning").is_none(), "{result}");
}
fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("in.csv"), "ID;Valor\n1;uno\n2;dos\n").unwrap();
    dir
}

#[test]
fn restores_sparse_changes_across_workspaces_and_only_full_save_clears_them() {
    let dir = fixture();
    let root = dir.path();
    let snap = root.join(format!("recovery/{TOKEN}.json"));
    {
        let ws = open(root);
        bind(&ws, false).unwrap();
        edit(&ws);
        call(&ws,json!({"action":"structure","id":1,"change":{"kind":"add_row","at":1,"values":["3","tres"]}})).unwrap();
        call(&ws,json!({"action":"structure","id":1,"change":{"kind":"add_column","at":2,"name":"Extra","initial":"x"}})).unwrap();
        call(
            &ws,
            json!({"action":"structure","id":1,"change":{"kind":"remove_row","at":2}}),
        )
        .unwrap();
        assert!(snap.is_file());
    }
    let ws = open(root);
    let restored = bind(&ws, true).unwrap();
    assert_eq!(restored["status"]["changes"], 4);
    assert_eq!(row(&ws, 0), json!(["1", "Á;B\nC", "x"]));
    assert_eq!(row(&ws, 1), json!(["3", "tres", "x"]));
    ws.save(
        1,
        &root.join("partial.csv"),
        SaveOptions {
            columns: Some(vec![0]),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(snap.is_file());
    ws.save(1, &root.join("copy.csv"), SaveOptions::default())
        .unwrap();
    assert!(!snap.exists());
    assert!(fs::read_to_string(root.join("copy.csv"))
        .unwrap()
        .contains("tres"));
    assert_eq!(
        fs::read_to_string(root.join("in.csv")).unwrap(),
        "ID;Valor\n1;uno\n2;dos\n"
    );
}

#[test]
fn external_replacement_rejects_save_and_recovery_even_with_same_length() {
    let dir = fixture();
    let root = dir.path();
    let ws = open(root);
    bind(&ws, false).unwrap();
    edit(&ws);
    let input = root.join("in.csv");
    fs::rename(&input, root.join("old.csv")).unwrap();
    fs::write(&input, "ID;Valor\n1;UNO\n2;DOS\n").unwrap();
    let dest = root.join("copy.csv");
    fs::write(&dest, "intacto").unwrap();
    assert!(ws.check_source(1).is_err());
    assert!(ws.save(1, &dest, SaveOptions::default()).is_err());
    assert_eq!(fs::read_to_string(&dest).unwrap(), "intacto");
    drop(ws);
    let fresh = open(root);
    assert!(bind(&fresh, true).unwrap_err().contains("Copia conservada"));
    assert_eq!(row(&fresh, 0), json!(["1", "UNO"]));
    assert!(root.join(format!("recovery/{TOKEN}.json")).exists());
}

#[test]
fn undo_redo_disable_close_and_corrupt_snapshot() {
    let dir = fixture();
    let root = dir.path();
    let ws = open(root);
    let snap = root.join(format!("recovery/{TOKEN}.json"));
    bind(&ws, false).unwrap();
    edit(&ws);
    call(&ws, json!({"action":"history","id":1,"redo":false})).unwrap();
    assert!(!snap.exists());
    call(&ws, json!({"action":"history","id":1,"redo":true})).unwrap();
    assert!(snap.exists());
    call(&ws, json!({"action":"recovery","id":1,"token":null})).unwrap();
    assert!(!snap.exists());
    bind(&ws, false).unwrap();
    assert!(snap.exists());
    call(&ws, json!({"action":"close","id":1})).unwrap();
    assert!(!snap.exists());
    fs::write(&snap, "{").unwrap();
    let fresh = open(root);
    assert!(bind(&fresh, true).is_err());
    assert_eq!(row(&fresh, 0), json!(["1", "uno"]));
    assert_eq!(fs::read_to_string(&snap).unwrap(), "{");
    call(&fresh, json!({"action":"discard_recovery","token":TOKEN})).unwrap();
    assert!(!snap.exists());
}

#[test]
fn failed_checkpoint_warns_without_undoing_the_edit_and_missing_source_blocks_save() {
    let dir = fixture();
    let root = dir.path();
    fs::write(root.join("recovery"), "no es un directorio").unwrap();
    let ws = open(root);
    bind(&ws, false).unwrap();
    let result = call(
        &ws,
        json!({"action":"edit","id":1,"row":0,"column":1,"value":"pendiente"}),
    )
    .unwrap();
    assert!(result["recoveryWarning"].is_string());
    assert_eq!(row(&ws, 0), json!(["1", "pendiente"]));
    fs::remove_file(root.join("in.csv")).unwrap();
    let dest = root.join("copy.csv");
    assert!(ws.save(1, &dest, SaveOptions::default()).is_err());
    assert!(!dest.exists());
    ws.clear_recovery().unwrap();
}

#[test]
fn confirmed_edit_survives_process_exit_without_shutdown() {
    // Exit only the isolated test child. No destructors or normal quit handler run.
    if let Some(dir) = std::env::var_os("FOLIO_TEST_INTERRUPTED_WORKSPACE") {
        let ws = open(Path::new(&dir));
        bind(&ws, false).unwrap();
        edit(&ws);
        std::process::exit(42);
    }
    let dir = fixture();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "confirmed_edit_survives_process_exit_without_shutdown",
        ])
        .env("FOLIO_TEST_INTERRUPTED_WORKSPACE", dir.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(42));
    let ws = open(dir.path());
    bind(&ws, true).unwrap();
    assert_eq!(row(&ws, 0), json!(["1", "Á;B\nC"]));
    ws.clear_recovery().unwrap();
    assert!(!dir.path().join(format!("recovery/{TOKEN}.json")).exists());
}
