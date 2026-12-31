// Playwright uses the real desktop engine over a private stdio pipe.
use folio_csv::workspace::{Action, Workspace};
use serde_json::json;
use std::io::{self, BufRead};
fn main() {
    let mut ws = Workspace::default();
    let scratch = tempfile::tempdir().unwrap();
    ws.set_recovery_dir(scratch.path().to_owned());
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        // Browser reload alone leaves Rust memory alive. Simulate an interrupted
        // process by dropping documents while preserving the private scratch directory.
        if line == r#"{"action":"interrupt_test_session"}"# {
            ws.shutdown();
            ws = Workspace::default();
            ws.set_recovery_dir(scratch.path().to_owned());
            println!("{}", json!({"data":null}));
            continue;
        }
        let result = serde_json::from_str::<Action>(&line)
            .map_err(|e| e.to_string())
            .and_then(|a| ws.dispatch(a));
        println!(
            "{}",
            match result {
                Ok(data) => json!({"data":data}),
                Err(error) => json!({"error":error}),
            }
        );
    }
}
