use folio_csv::{
    engine::{parse_allowed_list, AuditRequest, Format, ValidationRequest, ValidationRule},
    filter::Query,
    workspace::{Action, Workspace},
};
use std::path::Path;
use std::time::{Duration, Instant};

fn open_doc(ws: &Workspace, dir: &Path, name: &str, content: &str) -> u32 {
    open_with_format(ws, dir, name, content, ",", false)
}

fn open_with_format(
    ws: &Workspace,
    dir: &Path,
    name: &str,
    content: &str,
    sep: &str,
    no_header: bool,
) -> u32 {
    let path = dir.join(name);
    std::fs::write(&path, content).unwrap();
    let res = ws
        .dispatch(Action::Open {
            path: Some(path),
            format: Format {
                separator: Some(sep.into()),
                no_header,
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

#[test]
fn audit_profiles_types_anomalies_outliers_and_pending_edits() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let mut csv = String::from("id,code,email,url,uuid,flag,date,amount,city,empty\n");
    for i in 1..=12 {
        let amt = if i == 12 { "10000" } else { "10,5" };
        let city = if i % 2 == 0 { "Madrid" } else { "madrid" };
        let email = if i == 3 {
            "not-an-email"
        } else {
            "user@example.com"
        };
        let code = if i == 4 {
            " 08001 "
        } else if i == 5 {
            "08001\u{200B}"
        } else {
            "08001"
        };
        let flag = if i % 2 == 0 { "true" } else { "no" };
        let dt = if i % 2 == 0 {
            "2026-01-15"
        } else {
            "15/01/2026"
        };
        csv.push_str(&format!(
            "{i},\"{code}\",{email},https://folio.app/x,550e8400-e29b-41d4-a716-446655440000,{flag},{dt},\"{amt}\",{city},\n"
        ));
    }
    // Completely empty row.
    csv.push_str(",,,,,,,,,\n");
    let id = open_doc(&ws, dir.path(), "audit.csv", &csv);
    // Unsaved edit turns an amount into a non-numeric string.
    ws.dispatch(Action::Edit {
        id,
        row: 0,
        column: 7,
        value: "oops".into(),
    })
    .unwrap();

    let report = ws
        .dispatch(Action::Audit {
            id,
            options: AuditRequest { filtered: false },
        })
        .unwrap();
    assert_eq!(report["totalRows"], 13);
    assert_eq!(report["emptyRows"], 1);
    assert!(report["healthScore"].as_u64().unwrap() < 100);

    let cols = report["columns"].as_array().unwrap();
    assert_eq!(cols[0]["inferredType"], "integer");
    assert_eq!(cols[1]["inferredType"], "text"); // Leading zero codes stay text.
    assert_eq!(cols[1]["whitespaceIssues"], 1);
    assert_eq!(cols[1]["controlCharIssues"], 1);
    assert_eq!(cols[2]["inferredType"], "email");
    assert_eq!(cols[2]["mixedTypeIssues"], 1);
    assert_eq!(cols[3]["inferredType"], "url");
    assert_eq!(cols[4]["inferredType"], "uuid");
    assert_eq!(cols[5]["inferredType"], "boolean");
    assert_eq!(cols[6]["inferredType"], "date");
    assert_eq!(cols[7]["inferredType"], "number");
    assert_eq!(cols[7]["mixedTypeIssues"], 1);
    assert_eq!(cols[7]["outlierCount"], 1);
    assert_eq!(cols[8]["inconsistentCaseGroups"], 1);
    assert_eq!(cols[9]["inferredType"], "empty");

    // Filtered audit sees only the edited row.
    ws.dispatch(Action::Query {
        id,
        query: Query {
            search: "oops".into(),
            case_sensitive: false,
            groups: vec![],
            mode: "all".into(),
        },
        sort: None,
        sorts: vec![],
    })
    .unwrap();
    let f_report = ws
        .dispatch(Action::Audit {
            id,
            options: AuditRequest { filtered: true },
        })
        .unwrap();
    assert_eq!(f_report["totalRows"], 1);
    assert_eq!(f_report["filtered"], true);
    assert!(f_report["structure"].is_null());
}

#[test]
fn validation_rules_single_pass_list_and_full_export_beyond_500_cap() {
    assert_eq!(
        parse_allowed_list(r"A\|B | C\\D | E"),
        vec!["A|B", r"C\D", "E"]
    );
    // Double-escape must NOT double-decode: `\\|` is literal `\` followed by delimiter.
    assert_eq!(parse_allowed_list(r"foo\\|bar"), vec![r"foo\", "bar"]);

    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let id = open_doc(
        &ws,
        dir.path(),
        "rules.csv",
        "id,email,price,date,tag,status\n1,a@b.co,10,2026-02-01,🚀,A|B\n2,bad,999,2026-05-01,abcd,NO\n1,,5,2026-01-01,ok,A|B\n",
    );

    let rules = vec![
        ValidationRule {
            column: 0,
            kind: "unique".into(),
            ..Default::default()
        },
        ValidationRule {
            column: 1,
            kind: "not_empty".into(),
            ..Default::default()
        },
        ValidationRule {
            column: 1,
            kind: "type".into(),
            param: "email".into(),
            ..Default::default()
        },
        ValidationRule {
            column: 2,
            kind: "range".into(),
            param: "1".into(),
            param2: "100".into(),
            ..Default::default()
        },
        ValidationRule {
            column: 3,
            kind: "range".into(),
            param: "2026-01-15".into(),
            param2: "2026-03-01".into(),
            ..Default::default()
        },
        ValidationRule {
            column: 4,
            kind: "length".into(),
            param: "1".into(),
            param2: "2".into(),
            ..Default::default()
        },
        ValidationRule {
            column: 5,
            kind: "allowed_values".into(),
            param: r"A\|B|OK".into(),
            case_sensitive: false,
            ..Default::default()
        },
        ValidationRule {
            column: 5,
            kind: "regex".into(),
            param: r"^(A\|B|OK)$".into(),
            ..Default::default()
        },
    ];
    let res = ws
        .dispatch(Action::ValidateData {
            id,
            options: ValidationRequest {
                filtered: false,
                rules: rules.clone(),
            },
        })
        .unwrap();
    assert_eq!(res["totalRows"], 3);
    assert_eq!(res["validRows"], 1);
    assert_eq!(res["invalidRows"], 2);
    assert_eq!(res["totalViolations"], 9);

    // Invalid rules fail cleanly before scanning.
    for bad in [
        ValidationRule {
            column: 99,
            kind: "not_empty".into(),
            ..Default::default()
        },
        ValidationRule {
            column: 2,
            kind: "range".into(),
            param: "100".into(),
            param2: "1".into(),
            ..Default::default()
        },
        ValidationRule {
            column: 2,
            kind: "regex".into(),
            param: "[unclosed".into(),
            ..Default::default()
        },
    ] {
        assert!(ws
            .dispatch(Action::ValidateData {
                id,
                options: ValidationRequest {
                    filtered: false,
                    rules: vec![bad],
                },
            })
            .is_err());
    }

    // Samples cap at 500 in preview, while export writes ALL 550 violations.
    let big = "v\n".to_owned() + &"\"\"\n".repeat(550);
    let big_id = open_doc(&ws, dir.path(), "big_val.csv", &big);
    let req = ValidationRequest {
        filtered: false,
        rules: vec![ValidationRule {
            column: 0,
            kind: "not_empty".into(),
            ..Default::default()
        }],
    };
    let big_res = ws
        .dispatch(Action::ValidateData {
            id: big_id,
            options: req.clone(),
        })
        .unwrap();
    assert_eq!(big_res["totalViolations"], 550);
    assert_eq!(big_res["samples"].as_array().unwrap().len(), 500);
    assert_eq!(big_res["samplesCapped"], true);

    let json_out = dir.path().join("violations.json");
    assert_eq!(
        ws.export_validation(big_id, req.clone(), "json", &json_out)
            .unwrap(),
        550
    );
    let parsed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&json_out).unwrap()).unwrap();
    assert_eq!(parsed.as_array().unwrap().len(), 550);

    let csv_out = dir.path().join("violations.csv");
    assert_eq!(
        ws.export_validation(big_id, req.clone(), "csv", &csv_out)
            .unwrap(),
        550
    );
    let audit_out = dir.path().join("audit.json");
    assert_eq!(
        ws.export_audit(id, AuditRequest { filtered: false }, "json", &audit_out)
            .unwrap(),
        6
    );

    // Reject overwriting an open file and symlinks.
    assert!(ws
        .export_audit(
            id,
            AuditRequest { filtered: false },
            "csv",
            &dir.path().join("rules.csv")
        )
        .is_err());

    #[cfg(unix)]
    {
        let victim = dir.path().join("victim.json");
        std::fs::write(&victim, "KEEP").unwrap();
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        assert!(ws
            .export_audit(id, AuditRequest { filtered: false }, "json", &link)
            .is_err());
        assert!(ws.export_validation(big_id, req, "json", &link).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "KEEP");
    }
}

#[test]
fn audit_adversarial_empty_health_decimals_and_regex_case() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();

    // 1. 100% empty dataset must score 0/100 (not 60/100).
    let emp_id = open_doc(&ws, dir.path(), "emp.csv", "a,b\n\"\",\"\"\n\"\",\"\"\n");
    let emp = ws
        .dispatch(Action::Audit {
            id: emp_id,
            options: AuditRequest { filtered: false },
        })
        .unwrap();
    assert_eq!(emp["healthScore"], 0);

    // 2. Column with 85% integers + 15% decimals is inferred as "number" with 0 mixed-type issues.
    let mut num_csv = String::from("p\n");
    for _ in 0..17 {
        num_csv.push_str("10\n");
    }
    for _ in 0..3 {
        num_csv.push_str("10.5\n");
    }
    let num_id = open_doc(&ws, dir.path(), "num.csv", &num_csv);
    let num_rep = ws
        .dispatch(Action::Audit {
            id: num_id,
            options: AuditRequest { filtered: false },
        })
        .unwrap();
    assert_eq!(num_rep["columns"][0]["inferredType"], "number");
    assert_eq!(num_rep["columns"][0]["mixedTypeIssues"], 0);

    // 3. Regex validation respects case_sensitive: false.
    let rx_id = open_doc(&ws, dir.path(), "rx.csv", "c\nABC\nabc\nxyz\n");
    let rx_rep = ws
        .dispatch(Action::ValidateData {
            id: rx_id,
            options: ValidationRequest {
                filtered: false,
                rules: vec![ValidationRule {
                    column: 0,
                    kind: "regex".into(),
                    param: "^abc$".into(),
                    param2: String::new(),
                    case_sensitive: false,
                }],
            },
        })
        .unwrap();
    assert_eq!(rx_rep["validRows"], 2);
    assert_eq!(rx_rep["invalidRows"], 1);
}

#[test]
fn io4_capped_audit_retains_known_case_groups_and_exports_limits() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let mut data = String::from("nombre,tipo\nAna,a\nANA,a\nana,a\n");
    for i in 0..50_001 {
        data.push_str(&format!("v{i},a\n"));
    }
    let id = open_doc(&ws, dir.path(), "in.csv", &data);
    let report = ws
        .dispatch(Action::Audit {
            id,
            options: AuditRequest { filtered: false },
        })
        .unwrap();
    assert_eq!(report["columns"][0]["uniqueCapped"], true);
    assert_eq!(report["columns"][0]["inconsistentCaseGroups"], 1);
    for (fmt, sep) in [("csv", b','), ("tsv", b'\t')] {
        let path = dir.path().join(format!("audit.{fmt}"));
        ws.export_audit(id, AuditRequest { filtered: false }, fmt, &path)
            .unwrap();
        let mut reader = csv::ReaderBuilder::new()
            .delimiter(sep)
            .from_path(path)
            .unwrap();
        let flag = reader
            .headers()
            .unwrap()
            .iter()
            .position(|v| v == "Únicas acotadas")
            .unwrap();
        let rows: Vec<_> = reader
            .records()
            .map(|r| r.unwrap()[flag].to_owned())
            .collect();
        assert_eq!(rows, ["Sí", "No"]);
    }
}

#[test]
fn structural_audit_counts_original_records_and_physical_lines() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let data = "\u{feff}id,note\r\n1,\"a\r\nb\"\"c\"\r\n\r\n2\r\n3,x,y\r\n4,ab\"c\r\n5,\"a\"b\r\n6,\"open\nend";
    let id = open_doc(&ws, dir.path(), "broken.csv", data);
    let r = ws
        .dispatch(Action::Audit {
            id,
            options: AuditRequest::default(),
        })
        .unwrap();
    let s = &r["structure"];
    assert_eq!(s["records"], 6);
    assert_eq!(s["expectedFields"], 2);
    assert_eq!(s["shortRows"], 1);
    assert_eq!(s["longRows"], 1);
    assert_eq!(s["affectedRecords"], 5);
    assert_eq!(s["malformedQuotes"], 3);
    assert_eq!(s["samples"][0]["line"], 5);
    assert_eq!(s["samples"][2]["quote"], "unexpected");
    assert_eq!(s["samples"][3]["quote"], "afterClosing");
    assert_eq!(s["samples"][4]["quote"], "unclosed");
}

#[test]
fn structural_audit_scans_past_preview_and_bounds_samples() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let data = format!(
        "id,note\n1,\"{}\"\n{}",
        "x".repeat(150000),
        "2\n".repeat(25)
    );
    let id = open_doc(&ws, dir.path(), "long.csv", &data);
    let r = ws
        .dispatch(Action::Audit {
            id,
            options: AuditRequest::default(),
        })
        .unwrap();
    assert_eq!(r["structure"]["shortRows"], 25);
    assert_eq!(r["structure"]["samples"].as_array().unwrap().len(), 12);
    assert_eq!(r["structure"]["malformedQuotes"], 0);
}

#[test]
fn structural_audit_handles_split_separator_without_header() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let data = format!("{}||b\r\n1||\"x||y\"\n2\n", "a".repeat(131073));
    let id = open_with_format(&ws, dir.path(), "split.csv", &data, "||", true);
    let r = ws
        .dispatch(Action::Audit {
            id,
            options: AuditRequest::default(),
        })
        .unwrap();
    let s = &r["structure"];
    assert_eq!(s["records"], 3);
    assert_eq!(s["expectedFields"], 2);
    assert_eq!(s["affectedRecords"], 1);
    assert_eq!(s["samples"][0]["line"], 3);
    for (fmt, sep) in [("csv", b','), ("tsv", b'\t')] {
        let path = dir.path().join(format!("audit.{fmt}"));
        ws.export_audit(id, AuditRequest::default(), fmt, &path)
            .unwrap();
        let mut reader = csv::ReaderBuilder::new()
            .delimiter(sep)
            .from_path(path)
            .unwrap();
        let row = reader.records().next().unwrap().unwrap();
        assert_eq!(
            row.iter().skip(row.len() - 4).collect::<Vec<_>>(),
            ["2", "1", "0", "0"]
        );
    }
}

#[test]
fn structure_export_writes_every_issue_and_protects_input() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let data = format!(
        "id,note\n1,\"a\nb\"\n{}3,\"private\"x,extra\n",
        "2\n".repeat(25)
    );
    let id = open_doc(&ws, dir.path(), "broken.csv", &data);
    let path = dir.path().join("issues.csv");
    let export = |path: &Path| ws.export_audit(id, AuditRequest::default(), "structure-csv", path);
    assert_eq!(export(&path).unwrap(), 26);
    let rows = csv::Reader::from_path(&path)
        .unwrap()
        .records()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows.len(), 26);
    assert_eq!(
        rows[0].iter().collect::<Vec<_>>(),
        ["4", "No", "2", "1", "-1", ""]
    );
    assert_eq!(
        rows[25].iter().collect::<Vec<_>>(),
        ["29", "No", "2", "3", "1", "Texto después del cierre"]
    );
    let input = dir.path().join("broken.csv");
    assert!(export(&input).is_err());
    assert_eq!(std::fs::read_to_string(&input).unwrap(), data);
    let saved = std::fs::read(&path).unwrap();
    assert!(ws
        .export_audit(id, AuditRequest { filtered: true }, "structure-csv", &path)
        .is_ok()); // no active filtered view
    std::fs::write(&input, "changed").unwrap();
    assert!(export(&path).is_err());
    assert_eq!(std::fs::read(path).unwrap(), saved);
}

#[test]
fn cli_structure_csv_handles_clean_and_unsupported_sources() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("report.csv");
    let run = |source: &str, data: &str| {
        let path = dir.path().join(source);
        std::fs::write(&path, data).unwrap();
        std::process::Command::new(env!("CARGO_BIN_EXE_folio-cli"))
            .arg("audit")
            .arg(path)
            .args(["--structure", "-o"])
            .arg(&out)
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(run("clean.csv", "id,note\n1,test\n2,ok\n"));
    let saved = std::fs::read_to_string(&out).unwrap();
    assert_eq!(saved.lines().count(), 1);
    assert!(!run("source.json", r#"[{"id":1}]"#));
    assert_eq!(std::fs::read_to_string(out).unwrap(), saved);
}

#[test]
fn public_structure_export_protects_hard_link_to_input() {
    use folio_csv::engine::{export_audit, Document};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.csv");
    let dest = dir.path().join("alias.csv");
    let original = "id,value\n1,x\n2\n";
    std::fs::write(&path, original).unwrap();
    std::fs::hard_link(&path, &dest).unwrap();
    let doc = Document::open(Some(path.clone()), Format::default()).unwrap();
    for fmt in ["structure-csv", "csv", "json"] {
        assert!(export_audit(&doc, &AuditRequest::default(), fmt, &dest).is_err());
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), original);
    }
}

#[test]
fn unique_count_trims_both_lookup_and_insertion() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    for (name, data) in [("a.csv", "v\n foo\nfoo \n foo \n"), ("b.csv", "v\nfoo\n foo\nfoo \n")] {
        let id = open_doc(&ws, dir.path(), name, data);
        let report = ws.dispatch(Action::Audit { id, options: AuditRequest { filtered: false } }).unwrap();
        assert_eq!(report["columns"][0]["unique"], 1);
    }
}
