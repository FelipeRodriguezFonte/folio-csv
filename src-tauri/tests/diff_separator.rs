use std::{fs, process::Command};
use tempfile::tempdir;

fn compare(input: &str, options: &[&str]) -> std::process::Output {
    let dir = tempdir().unwrap();
    let a = dir.path().join("a.csv");
    let b = dir.path().join("b.csv");
    fs::write(&a, input).unwrap();
    fs::write(&b, input.replace("30\n", "31\n").replace("ABC", "abc")).unwrap();
    Command::new(env!("CARGO_BIN_EXE_folio-cli"))
        .arg("diff")
        .arg(a)
        .arg(b)
        .args(options)
        .arg("--json")
        .output()
        .unwrap()
}

#[test]
fn detect_partial_records_and_quoted_empty_fields() {
    let mut cases = vec![];
    for n in [5000, 6000] {
        cases.push((format!("ID;Calle, número, piso, puerta, CP;Precio\n1;Sol, 1, 2, A, 28001;25\n2;\"{}\";30\n",
            "Luna Sur, 2, 1, B, 28002\n".repeat(n)), ";"));
    }
    for n in [131041, 131042, 140000] {
        cases.push((
            format!(
                "ID;Nota larga;Precio\n1;Madrid {};25\n2;Lugo;30\n",
                "x".repeat(n)
            ),
            ";",
        ));
    }
    for sep in ["|", ":", "||", "::"] {
        cases.push((
            format!("ID{sep}\"\"{sep}Precio\n1{sep}\"\"{sep}25\n2{sep}\"\"{sep}30\n"),
            sep,
        ));
    }
    for (input, sep) in cases {
        for opts in [
            &[][..],
            &["--key", "ID"],
            &["--separator", sep, "--key", "ID"],
        ] {
            let out = compare(&input, opts);
            assert!(
                out.status.success(),
                "{sep} {} {opts:?}: {}",
                input.len(),
                String::from_utf8_lossy(&out.stderr)
            );
            let x: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(x["commonColumns"].as_array().unwrap().len(), 3);
            for (key, value) in [
                ("rowsA", 2),
                ("rowsB", 2),
                ("modified", 1),
                ("unchanged", 1),
                ("added", 0),
                ("removed", 0),
            ] {
                assert_eq!(x[key], value, "{sep} {} {opts:?} {key}", input.len());
            }
        }
    }
}

#[test]
fn separator_requires_a_value_before_another_option() {
    let input = "ID;Estado\n1;ABC\n";
    for flag in [
        "--separator",
        "--sep",
        "--separator-a",
        "--sep-a",
        "--separator-b",
        "--sep-b",
    ] {
        for next in ["--case-sensitive", "--json", "-o"] {
            assert_eq!(compare(input, &[flag, next]).status.code(), Some(2));
        }
    }
    let out = compare(input, &["--separator", ";", "--case-sensitive"]);
    let x: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(x["modified"], 1);
}
