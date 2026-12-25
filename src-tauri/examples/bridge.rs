// Playwright uses the real desktop engine over a private stdio pipe.
use folio_csv::workspace::{Action, Workspace};
use serde_json::json;
use std::io::{self, BufRead};
fn main() {
    let ws = Workspace::default();
    for line in io::stdin().lock().lines().map_while(Result::ok) {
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
