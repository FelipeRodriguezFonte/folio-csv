use folio_csv::{
    engine::{
        AdvancedTransform, AdvancedTransformRequest, Format, FormulaRequest,
    },
    filter::{Group, Query, Rule},
    workspace::{Action, Workspace},
};
use std::path::Path;
use std::time::{Duration, Instant};

fn open_doc(ws: &Workspace, dir: &Path, name: &str, content: &str) -> u32 {
    let path = dir.join(name);
    std::fs::write(&path, content).unwrap();
    let res = ws
        .dispatch(Action::Open {
            path: Some(path),
            format: Format {
                separator: Some(",".into()),
                ..Default::default()
            },
            replace: None,
        })
        .unwrap();
    let id = res["id"].as_u64().unwrap() as u32;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let st = ws.dispatch(Action::Status { id }).unwrap();
        if st["ready"].as_bool().unwrap() {
            assert!(st["error"].is_null(), "error: {}", st["error"]);
            return id;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn cell(ws: &Workspace, id: u32, row: u64, column: usize) -> String {
    ws.dispatch(Action::Cell { id, row, column })
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn formula_engine_functions_lazy_if_dates_unicode_and_atomic_undo() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let id = open_doc(
        &ws,
        dir.path(),
        "sales.csv",
        "Precio,Cantidad,D1,D2,Tag,\"Col]X\"\n10.5,2,2026-01-15,10/01/2026,🚀ab,ok\n20,0,2026-02-01,2026-01-20,hola,no\n",
    );

    // Arithmetic + lazy IF preventing division by zero.
    let res = ws
        .dispatch(Action::Formula {
            id,
            options: FormulaRequest {
                expression: "IF([Cantidad]=0, 0, ROUND([Precio] / [Cantidad], 2))".into(),
                new_column_name: Some("Unit".into()),
                dry_run: false,
                ..Default::default()
            },
        })
        .unwrap();
    assert_eq!(res["errorCount"], 0);
    assert_eq!(res["columnsCreated"], serde_json::json!(["Unit"]));
    assert_eq!(cell(&ws, id, 0, 6), "5.25");
    assert_eq!(cell(&ws, id, 1, 6), "0");

    // Single undo removes the whole calculated column and its values in ONE step!
    let undone = ws.dispatch(Action::History { id, redo: false }).unwrap();
    assert_eq!(undone["columns"].as_array().unwrap().len(), 6);
    let redone = ws.dispatch(Action::History { id, redo: true }).unwrap();
    assert_eq!(redone["columns"].as_array().unwrap().len(), 7);
    assert_eq!(cell(&ws, id, 0, 6), "5.25");

    // Uncaught division by zero emits #ERROR and reports error_count > 0.
    let div_err = ws
        .dispatch(Action::Formula {
            id,
            options: FormulaRequest {
                expression: "[Precio] / [Cantidad]".into(),
                new_column_name: Some("Ratio".into()),
                dry_run: true,
                ..Default::default()
            },
        })
        .unwrap();
    assert_eq!(div_err["errorCount"], 1);
    assert_eq!(div_err["preview"][1]["value"], "#ERROR");

    // IFERROR catches error cleanly.
    let safe = ws
        .dispatch(Action::Formula {
            id,
            options: FormulaRequest {
                expression: r#"IFERROR([Precio] / [Cantidad], -1)"#.into(),
                new_column_name: Some("Safe".into()),
                dry_run: true,
                ..Default::default()
            },
        })
        .unwrap();
    assert_eq!(safe["errorCount"], 0);
    assert_eq!(safe["preview"][1]["value"], "-1");

    // Escaped column name `\]`, Unicode LEN/MID, DATE_DIFF mixing ISO and DMY, single-pass FORMAT_DATE.
    let exprs = [
        (r#"[Col\]X] & ":" & LEN([Tag]) & ":" & MID([Tag], 1, 1)"#, "ok:3:🚀"),
        ("DATE_DIFF([D1], [D2])", "5"),
        (r#"FORMAT_DATE([D2], "%Y/%m/%d %%Y")"#, "2026/01/10 %Y"),
        (r#"COALESCE("", TRIM("  hi  "))"#, "hi"),
        (r#"ROW()"#, "1"),
    ];
    for (expr, expected) in exprs {
        let p = ws
            .dispatch(Action::Formula {
                id,
                options: FormulaRequest {
                    expression: expr.into(),
                    new_column_name: Some("Tmp".into()),
                    dry_run: true,
                    ..Default::default()
                },
            })
            .unwrap();
        assert_eq!(p["preview"][0]["value"], expected, "expr: {expr}");
    }

    // Deeply nested expression rejected safely without stack overflow.
    let deep = "(".repeat(80) + "1" + &")".repeat(80);
    assert!(ws
        .dispatch(Action::Formula {
            id,
            options: FormulaRequest {
                expression: deep,
                new_column_name: Some("Deep".into()),
                dry_run: true,
                ..Default::default()
            },
        })
        .is_err());
}

#[test]
fn advanced_transforms_split_merge_fill_regex_and_atomic_undo() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let id = open_doc(
        &ws,
        dir.path(),
        "adv.csv",
        "Nombre,Grupo,Ref\nAna Pérez López,A,PED-101\nLuis Gómez,,PED-202\nMarta,,sin-ref\n",
    );

    // 1. SplitColumn keeping remainder in last part + reporting overflow_rows + removing original in 1 undo step.
    let split = ws
        .dispatch(Action::AdvancedTransform {
            id,
            options: AdvancedTransformRequest {
                dry_run: false,
                op: AdvancedTransform::SplitColumn {
                    column: 0,
                    delimiter: " ".into(),
                    regex: false,
                    max_parts: 2,
                    prefix: "N".into(),
                    trim_parts: true,
                    keep_original: false,
                },
            },
        })
        .unwrap();
    assert_eq!(split["overflowRows"], 1);
    assert_eq!(split["columnsCreated"], serde_json::json!(["N_1", "N_2"]));
    assert_eq!(cell(&ws, id, 0, 0), "Ana");
    assert_eq!(cell(&ws, id, 0, 1), "Pérez López");

    // Undo restores original `Nombre` column in ONE step.
    let u1 = ws.dispatch(Action::History { id, redo: false }).unwrap();
    assert_eq!(u1["columns"][0]["name"], "Nombre");
    assert_eq!(cell(&ws, id, 0, 0), "Ana Pérez López");

    // 2. MergeColumns removing originals atomically.
    let merge = ws
        .dispatch(Action::AdvancedTransform {
            id,
            options: AdvancedTransformRequest {
                dry_run: false,
                op: AdvancedTransform::MergeColumns {
                    columns: vec![0, 1],
                    separator: " - ".into(),
                    new_name: "Todo".into(),
                    skip_empty: true,
                    remove_originals: true,
                },
            },
        })
        .unwrap();
    assert_eq!(merge["info"]["columns"].as_array().unwrap().len(), 2);
    assert_eq!(cell(&ws, id, 0, 1), "Ana Pérez López - A");
    assert_eq!(cell(&ws, id, 1, 1), "Luis Gómez"); // empty skipped

    // Cannot remove all columns.
    assert!(ws
        .dispatch(Action::AdvancedTransform {
            id,
            options: AdvancedTransformRequest {
                dry_run: true,
                op: AdvancedTransform::MergeColumns {
                    columns: vec![0, 1],
                    separator: " ".into(),
                    new_name: "Ref".into(),
                    skip_empty: true,
                    remove_originals: true,
                },
            },
        })
        .is_ok()); // allowed because Ref is being removed, leaving 1 column.
    let u2 = ws.dispatch(Action::History { id, redo: false }).unwrap();
    assert_eq!(u2["columns"].as_array().unwrap().len(), 3);

    // 3. FillBlanks down & up & constant.
    ws.dispatch(Action::AdvancedTransform {
        id,
        options: AdvancedTransformRequest {
            dry_run: false,
            op: AdvancedTransform::FillBlanks {
                column: 1,
                mode: "down".into(),
                value: String::new(),
                filtered_only: false,
            },
        },
    })
    .unwrap();
    assert_eq!(cell(&ws, id, 1, 1), "A");
    assert_eq!(cell(&ws, id, 2, 1), "A");
    ws.dispatch(Action::History { id, redo: false }).unwrap();
    assert_eq!(cell(&ws, id, 1, 1), "");

    // 4. RegexExtract rejects invalid group index and applies fallback cleanly.
    assert!(ws
        .dispatch(Action::AdvancedTransform {
            id,
            options: AdvancedTransformRequest {
                dry_run: true,
                op: AdvancedTransform::RegexExtract {
                    column: 2,
                    pattern: r"PED-(\d+)".into(),
                    group: 2,
                    new_name: "Num".into(),
                    fallback: String::new(),
                },
            },
        })
        .is_err());

    ws.dispatch(Action::AdvancedTransform {
        id,
        options: AdvancedTransformRequest {
            dry_run: false,
            op: AdvancedTransform::RegexExtract {
                column: 2,
                pattern: r"PED-(\d+)".into(),
                group: 1,
                new_name: "Num".into(),
                fallback: "N/A".into(),
            },
        },
    })
    .unwrap();
    assert_eq!(cell(&ws, id, 0, 3), "101");
    assert_eq!(cell(&ws, id, 2, 3), "N/A");
    let u3 = ws.dispatch(Action::History { id, redo: false }).unwrap();
    assert_eq!(u3["columns"].as_array().unwrap().len(), 3);

    // Filtered FillBlanks only touches visible rows.
    ws.dispatch(Action::Query {
        id,
        query: Query {
            search: String::new(),
            case_sensitive: false,
            mode: "all".into(),
            groups: vec![Group {
                mode: "all".into(),
                rules: vec![Rule {
                    column: 0,
                    op: "contains".into(),
                    value: "Luis".into(),
                    value2: String::new(),
                }],
            }],
        },
        sort: None,
        sorts: vec![],
    })
    .unwrap();
    let filled = ws
        .dispatch(Action::AdvancedTransform {
            id,
            options: AdvancedTransformRequest {
                dry_run: false,
                op: AdvancedTransform::FillBlanks {
                    column: 1,
                    mode: "constant".into(),
                    value: "Z".into(),
                    filtered_only: true,
                },
            },
        })
        .unwrap();
    assert_eq!(filled["cellsChanged"], 1);
}

#[test]
fn formula_and_structure_audit_adversarial_checks() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let id = open_doc(&ws, dir.path(), "f_adv.csv", "A,B\n1,10\n2,20\n3,30\n");

    // 1. Flat 1500-operator chain rejected cleanly (no stack overflow).
    let flat = vec!["1"; 1500].join("+");
    assert!(ws
        .dispatch(Action::Formula {
            id,
            options: FormulaRequest {
                expression: flat,
                new_column_name: Some("Flat".into()),
                dry_run: true,
                ..Default::default()
            },
        })
        .is_err());

    // 2. Unknown function rejected at compile time.
    assert!(ws
        .dispatch(Action::Formula {
            id,
            options: FormulaRequest {
                expression: "NO_EXISTE([A])".into(),
                new_column_name: Some("Bad".into()),
                dry_run: true,
                ..Default::default()
            },
        })
        .is_err());

    // 3. Numeric comparison does not truncate to 10 decimal places.
    let prec = ws
        .dispatch(Action::Formula {
            id,
            options: FormulaRequest {
                expression: "1.00000000001 == 1".into(),
                new_column_name: Some("Eq".into()),
                dry_run: true,
                ..Default::default()
            },
        })
        .unwrap();
    assert_eq!(prec["preview"][0]["value"], "false");

    // 4. Adding/removing column while sorted WITHOUT a filter remaps sorts correctly.
    ws.dispatch(Action::Query {
        id,
        query: folio_csv::filter::Query::default(),
        sort: Some(folio_csv::engine::Sort {
            column: 1,
            desc: true,
        }),
        sorts: vec![],
    })
    .unwrap();
    let added = ws
        .dispatch(Action::Structure {
            id,
            change: folio_csv::engine::Structure::AddColumn {
                at: 0,
                name: "Pre".into(),
                initial: String::new(),
            },
        })
        .unwrap();
    assert_eq!(added["sorts"][0]["column"], 2);
    let removed = ws
        .dispatch(Action::Structure {
            id,
            change: folio_csv::engine::Structure::RemoveColumn { at: 2 },
        })
        .unwrap();
    assert!(removed["sorts"].as_array().unwrap().is_empty());
}

#[test]
fn accuracy_formula_numbers_flags_and_text_ids() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let id = open_doc(&ws, dir.path(), "exact.csv",
        "n,x,flag,a,b,short,long\n-4,0.00000000001,TRUE,1000000000000000001,1000000000000000002,001,1\n");
    for (expr, expected) in [
        ("[n] % 2 = 0", "true"),
        ("CEIL(-0.5) = 0", "true"),
        ("CEIL(-0.5) < 0", "false"),
        ("[x] = 0.00000000001", "true"),
        ("[x] = 0", "false"),
        ("[x] * 1", "0.00000000001"),
        ("[flag] = TRUE", "true"),
        ("FALSE = [flag]", "false"),
        ("[a] == [b]", "false"),
        ("[a] < [b]", "true"),
        ("[short] == [long]", "false"),
        ("NUM([short]) = 1", "true"),
        ("[long] = 1", "true"),
    ] {
        let res = ws
            .dispatch(Action::Formula {
                id,
                options: FormulaRequest {
                    expression: expr.into(),
                    new_column_name: Some("Result".into()),
                    dry_run: true,
                    ..Default::default()
                },
            })
            .unwrap();
        assert_eq!(res["preview"][0]["value"], expected, "{expr}");
    }
}

#[test]
fn empty_numeric_comparison_and_argument_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let id = open_doc(&ws, dir.path(), "f.csv", "id,bal\n1,\n2,-5\n");
    let run = |expression: &str| {
        ws.dispatch(Action::Formula {
            id,
            options: FormulaRequest {
                expression: expression.into(),
                new_column_name: Some("Result".into()),
                dry_run: true,
                ..Default::default()
            },
        })
    };
    for (expr, want) in [
        (r#"IF([bal]<0,"Debt","OK")"#, "OK"),
        (r#"MIN("",50)"#, "50"),
        ("ROUND(123,-1)", "120"),
        ("1 < 2 < 3", "true"),
        ("3 < 2 < 1", "false"),
        (r#"MID("a",0,1)"#, ""),
        (r#"SPLIT_PART("a,b",",",0)"#, ""),
        (r#"ISNUMBER(".5")"#, "true"),
        (r#"REPLACE("abc","","x")"#, "abc"),
    ] {
        assert_eq!(run(expr).unwrap()["preview"][0]["value"], want, "{expr}");
    }
}
