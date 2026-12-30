use folio_csv::{
    engine::{DiffRequest, Document, Format, DIFF_PAGE_SIZE},
    workspace::{Action, Workspace},
};
use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;

fn fixture(text: &str) -> (NamedTempFile, Arc<Document>) {
    let mut f = NamedTempFile::new().unwrap();
    f.write_all(text.as_bytes()).unwrap();
    let doc = Document::open(
        Some(f.path().to_owned()),
        Format {
            separator: Some(",".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while !doc.status().ready {
        assert!(Instant::now() < deadline && doc.status().error.is_none());
        std::thread::sleep(Duration::from_millis(5));
    }
    (f, doc)
}

fn keyed() -> DiffRequest {
    DiffRequest {
        key_column: Some("id".into()),
        case_sensitive: false,
    }
}

#[test]
fn disk_key_join_passes_200k_and_keeps_duplicate_order_across_runs() {
    // All values are unique except the first and last key, separated by
    // multiple sort runs. The other file puts distinct keys in reverse order.
    use std::fmt::Write as _;
    let mut left = String::from("id,txt\ndup,one\n");
    let mut right = String::from("txt,ID\nONE,DUP\n");
    for i in 0..200_001 {
        writeln!(left, "{i},x{i}").unwrap();
        let k = 200_000 - i;
        writeln!(right, "x{k},{k}").unwrap();
    }
    left.push_str("dup,two\nremoved,old\n");
    right.push_str("changed,dup\nnew,added\n");
    let (_fa, a) = fixture(&left);
    let (_fb, b) = fixture(&right);
    let report = a.diff_offline(&b, keyed()).unwrap();
    let s = &report.summary;
    assert_eq!(
        (
            s.rows_a,
            s.rows_b,
            s.unchanged,
            s.modified,
            s.added,
            s.removed
        ),
        (200_004, 200_004, 200_002, 1, 1, 1)
    );
    let rows = report.page("modified", 0).unwrap();
    assert_eq!(rows[0].key, "dup (#2)");
    assert_eq!(rows[0].changes[0].before, "two");
    assert_eq!(rows[0].changes[0].after, "changed");
    assert_eq!(report.page("added", 0).unwrap()[0].key, "added");
    assert_eq!(report.page("removed", 0).unwrap()[0].key, "removed");
}

#[test]
fn pages_reach_late_differences_in_every_filter_and_keep_unsaved_edits() {
    let (_fa, a) = fixture(&("id,value\n".to_owned() + &"1,same\n".repeat(811)));
    let (_fb, b) = fixture(&("id,value\n".to_owned() + &"1,new\n".repeat(811) + "2,extra\n"));
    b.edit(810, 1, "last".into()).unwrap();
    for req in [DiffRequest::default(), keyed()] {
        let report = a.diff_offline(&b, req).unwrap();
        assert_eq!((report.summary.modified, report.summary.added), (811, 1));
        assert_eq!(
            report.page("all", 0).unwrap().len(),
            DIFF_PAGE_SIZE as usize
        );
        assert_eq!(report.page("all", 800).unwrap().len(), 12);
        let last = report.page("modified", 800).unwrap();
        assert_eq!(last.len(), 11);
        assert_eq!(last[10].changes[0].after, "last");
        assert_eq!(report.page("added", 0).unwrap().len(), 1);
        assert!(report.page("added", 1).unwrap().is_empty());
        assert!(report.page("all", u64::MAX).unwrap().is_empty());
        assert!(report.page("unknown", 0).is_err());
    }
}

#[test]
fn disk_and_fast_match_reordered_columns_case_empty_keys_and_quoted_values() {
    let (_fa, a) = fixture(
        "id,v,v,left\nÄ,first,\"a\nb\",1\n,empty,unchanged,2\nÄ,last,\"x,y\",3\nZ,only,,4\n",
    );
    let (_fb, b) = fixture(
        "v,v,ID,right\nempty,unchanged,,22\nfirst,\"a\nb\",ä,11\nlast,\"x\ty\",Ä,33\nonly,,Y,44\n",
    );
    for case_sensitive in [true, false] {
        for key_column in [None, Some("v".into()), Some("id".into())] {
            let req = DiffRequest {
                case_sensitive,
                key_column,
            };
            let fast = a.diff(&b, req.clone()).unwrap();
            let disk = a.diff_offline(&b, req).unwrap();
            let s = &disk.summary;
            assert_eq!(s.only_in_a, fast.only_in_a);
            assert_eq!(s.only_in_b, fast.only_in_b);
            assert_eq!(
                (s.added, s.removed, s.modified, s.unchanged),
                (fast.added, fast.removed, fast.modified, fast.unchanged)
            );
            let canonical = |rows: Vec<folio_csv::engine::DiffRow>| {
                let mut values: Vec<_> = rows
                    .iter()
                    .map(|r| serde_json::to_string(r).unwrap())
                    .collect();
                values.sort();
                values
            };
            assert_eq!(
                canonical(disk.page("all", 0).unwrap()),
                canonical(fast.samples)
            );
        }
    }
}

#[test]
fn workspace_exports_all_tsv_cells_protects_sources_and_releases_reports() {
    let ws = Workspace::default();
    let dir = tempfile::tempdir().unwrap();
    let open = |name: &str, text: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        let value = ws
            .dispatch(Action::Open {
                path: Some(path),
                format: Format::default(),
                replace: None,
            })
            .unwrap();
        let id = value["id"].as_u64().unwrap() as u32;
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
    };
    let left = open("left.csv", "Valor,Valor,Pedido\n10,20,P1\n30,40,P2\n");
    let right = open("right.csv", "Valor,Valor,Pedido\n10,20,P1\n30,99,P2\n");
    let duplicate = ws
        .dispatch(Action::DiffOffline {
            id: left,
            other: right,
            options: DiffRequest::default(),
        })
        .unwrap();
    let duplicate_id = duplicate["report"].as_u64().unwrap() as u32;
    let csv = dir.path().join("duplicates.csv");
    let tsv = dir.path().join("duplicates.tsv");
    ws.export_diff_csv(duplicate_id, "all", &csv).unwrap();
    ws.export_diff(duplicate_id, "all", &tsv).unwrap();
    for (path, separator) in [(csv, b','), (tsv, b'\t')] {
        let mut reader = csv::ReaderBuilder::new().delimiter(separator).from_path(path).unwrap();
        let record = reader.records().next().unwrap().unwrap();
        assert_eq!(&record[2], "Valor (columna 2)");
        assert_eq!(&record[3], "40");
        assert_eq!(&record[4], "99");
    }
    ws.dispatch(Action::CloseDiff { report: duplicate_id }).unwrap();
    let a = open("a.csv", &("id,x,y\n".to_owned() + &"1,a,b\n".repeat(604)));
    let b = open(
        "b.csv",
        &("id,x,y\n".to_owned() + &"1,c,\"d\te\nf\"\n".repeat(604) + ",,\n"),
    );
    let compare = || {
        let res = ws
            .dispatch(Action::DiffOffline {
                id: a,
                other: b,
                options: DiffRequest::default(),
            })
            .unwrap();
        assert_eq!(res["rows"].as_array().unwrap().len(), 100);
        res["report"].as_u64().unwrap() as u32
    };
    let report = compare();
    let csv_path = dir.path().join("changes.csv");
    assert_eq!(
        ws.export_diff_csv(report, "modified", &csv_path).unwrap(),
        604
    );
    let records = csv::Reader::from_path(csv_path)
        .unwrap()
        .records()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(records.len(), 1208);
    assert_eq!(&records[1207][4], "d\te\nf");
    let out = dir.path().join("changes.tsv");
    assert!(ws
        .export_diff(report, "all", &dir.path().join("a.csv"))
        .is_err());
    assert_eq!(ws.export_diff(report, "all", &out).unwrap(), 605);
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(b'\t')
        .from_path(&out)
        .unwrap();
    let rows: Vec<_> = reader.records().map(|r| r.unwrap()).collect();
    drop(reader);
    assert_eq!(rows.len(), 1209);
    assert_eq!(&rows[1207][4], "d\te\nf");
    assert_eq!(&rows[1208][0], "Añadida");
    assert_eq!(ws.export_diff(report, "added", &out).unwrap(), 1);
    let exported = std::fs::read(&out).unwrap();
    assert!(ws.export_diff(report, "invalid", &out).is_err());
    assert_eq!(std::fs::read(&out).unwrap(), exported);
    let get = |report| {
        ws.dispatch(Action::DiffPage {
            report,
            filter: "modified".into(),
            start: 600,
        })
    };
    assert_eq!(get(report).unwrap().as_array().unwrap().len(), 4);
    ws.dispatch(Action::CloseDiff { report }).unwrap();
    assert!(get(report).is_err());
    let latest = compare();
    ws.dispatch(Action::CloseDiff { report }).unwrap();
    assert!(get(latest).is_ok());
    ws.dispatch(Action::Close { id: b }).unwrap();
    assert!(get(latest).is_err());
}

#[test]
fn cancellation_during_spill_leaves_documents_usable() {
    let (_file, a) = fixture(&("id,x\n".to_owned() + &"K,value\n".repeat(220_000)));
    let worker = a.clone();
    let task = std::thread::spawn(move || worker.diff_offline(&worker, keyed()));
    let deadline = Instant::now() + Duration::from_secs(10);
    while a.status().work == 0 && !task.is_finished() && Instant::now() < deadline {
        std::thread::yield_now();
    }
    a.cancel();
    assert!(matches!(task.join().unwrap(),Err(msg) if msg.contains("cancelada")));
    assert_eq!(a.status().count, 220_000);
    assert_eq!(a.cell(219_999, 1).unwrap(), "value");
}

#[test]
fn advanced_rules_map_columns_normalize_compound_keys_and_apply_tolerances() {
    use folio_csv::engine::{DiffRules, Normalization};
    let (_fa,a)=fixture("id,name,amount,date,ignored\n01,Málaga,100,23/01/2026,X\n01,New York,0.1,10/02/2026,Y\n01,Paris,3.00,10/02/2026,Z\n02,Abc,9007199254740993,10/02/2026,Z\n");
    let (_fb,b)=fixture("city,day,code,price,ignored\nNEWYORK,2026-02-10,01,0.11,no\nMalaga,2026-01-23,01,101,no\nparis,2026-02-10,01,3.10,no\nAbc,2026-02-10,02,9007199254740992,Z\n");
    let rules = DiffRules {
        pairs: Some(vec![[0, 2], [1, 0], [2, 3], [3, 1]]),
        keys: vec![0, 1],
        normalization: Normalization {
            ignore_spaces: true,
            ignore_accents: true,
            formats: true,
        },
        absolute: 0.01,
        percent: 1.0,
    };
    let fast = a
        .diff_with(&b, DiffRequest::default(), rules.clone())
        .unwrap();
    let disk = a
        .diff_offline_with(&b, DiffRequest::default(), rules.clone())
        .unwrap();
    assert_eq!(
        (fast.unchanged, fast.modified, fast.added, fast.removed),
        (2, 2, 0, 0)
    );
    assert_eq!(disk.summary.modified, 2);
    let rows = disk.page("all", 0).unwrap();
    let paris = rows.iter().find(|r| r.row_a == Some(3)).unwrap();
    assert_eq!((paris.row_b, paris.changes.len()), (Some(3), 1));
    assert_eq!(
        (paris.changes[0].column_a, paris.changes[0].column_b),
        (3, 4)
    );
    let mut invalid = rules.clone();
    invalid.keys = vec![4];
    assert!(a.diff_with(&b, DiffRequest::default(), invalid).is_err());
    let mut invalid = rules;
    invalid.pairs = Some(vec![[0, 1], [1, 1]]);
    assert!(a.diff_with(&b, DiffRequest::default(), invalid).is_err());
}

#[test]
fn composite_keys_do_not_collide_or_merge_nearby_identifiers() {
    use folio_csv::engine::DiffRules;
    let (_fa, a) = fixture("id,key,v\na:b,c,1\na,b:c,2\n001,x,3\n1,x,4\n");
    let (_fb, b) = fixture("id,key,v\na,b:c,2\na:b,c,1\n2,x,3\n1,x,4\n");
    let rules = DiffRules {
        keys: vec![0, 1],
        absolute: 100.,
        ..Default::default()
    };
    let diff = a.diff_with(&b, DiffRequest::default(), rules).unwrap();
    assert_eq!((diff.unchanged, diff.added, diff.removed), (3, 1, 1));
}

#[test]
fn reconciliation_plan_identifies_original_positions_and_raw_cell_values() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let open = |name: &str, text: &str| {
        let p = dir.path().join(name);
        std::fs::write(&p, text).unwrap();
        ws.dispatch(Action::Open {
            path: Some(p),
            format: Format::default(),
            replace: None,
        })
        .unwrap()["id"]
            .as_u64()
            .unwrap() as u32
    };
    let a = open("a.csv", "id,txt\n2,wipe\n1,old\n1,second\n");
    let b = open("b.csv", "id,txt\n1,old\n1,\"new\ntext\"\n3,add\n");
    let r = ws
        .dispatch(Action::DiffOffline {
            id: a,
            other: b,
            options: keyed(),
        })
        .unwrap();
    let id = r["report"].as_u64().unwrap() as u32;
    let path = dir.path().join("changes.jsonl");
    assert_eq!(ws.export_patch(id, &path).unwrap(), 3);
    let ops: Vec<serde_json::Value> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(ops[0]["action"], "update");
    assert_eq!(ops[0]["rowA"], 3);
    assert_eq!(ops[0]["rowB"], 2);
    assert_eq!(ops[0]["changes"][0]["after"], "new\ntext");
    assert_eq!(ops[1]["action"], "delete");
    assert_eq!(ops[2]["action"], "insert");
    assert!(ws.export_patch(id, &dir.path().join("a.csv")).is_err());
}

#[test]
fn trailing_decimal_separators_are_not_treated_as_equivalent_and_ignored_columns_are_visible() {
    use folio_csv::engine::{DiffRules, Normalization};
    let (_fa, a) = fixture("id,val,dropme\n1,1.,a\n2,\"1,\",b\n");
    let (_fb, b) = fixture("id,val,dropme\n1,1,a\n2,1,b\n");
    let rules = DiffRules {
        pairs: Some(vec![[0, 0], [1, 1]]),
        keys: vec![0],
        normalization: Normalization {
            formats: true,
            ..Default::default()
        },
        absolute: 0.0,
        percent: 0.0,
    };
    let diff = a.diff_with(&b, DiffRequest::default(), rules).unwrap();
    assert_eq!(diff.modified, 2);
    assert_eq!(diff.ignored_columns, vec!["dropme"]);
    assert!(diff.only_in_a.is_empty() && diff.only_in_b.is_empty());

    // Even with a large numeric tolerance, malformed trailing separators must not match.
    let (_fc, c) = fixture("id,val\n1,1.\n");
    let (_fd, d) = fixture("id,val\n1,1\n");
    let tol = DiffRules {
        pairs: Some(vec![[0, 0], [1, 1]]),
        keys: vec![0],
        absolute: 10.0,
        ..Default::default()
    };
    assert_eq!(
        c.diff_with(&d, DiffRequest::default(), tol)
            .unwrap()
            .modified,
        1
    );
}

#[cfg(unix)]
#[test]
fn workspace_rejects_symlink_destinations_for_save_export_and_patch() {
    use folio_csv::engine::SaveOptions;
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let open = |name: &str, text: &str| {
        let p = dir.path().join(name);
        std::fs::write(&p, text).unwrap();
        ws.dispatch(Action::Open {
            path: Some(p),
            format: Format::default(),
            replace: None,
        })
        .unwrap()["id"]
            .as_u64()
            .unwrap() as u32
    };
    let a = open("a.csv", "id,v\n1,old\n");
    let b = open("b.csv", "id,v\n1,new\n");
    let report = ws
        .dispatch(Action::DiffOffline {
            id: a,
            other: b,
            options: keyed(),
        })
        .unwrap()["report"]
        .as_u64()
        .unwrap() as u32;
    let victim = dir.path().join("victim.txt");
    std::fs::write(&victim, "keep-me").unwrap();
    let link = dir.path().join("link.out");
    std::os::unix::fs::symlink(&victim, &link).unwrap();
    assert!(ws.export_diff(report, "all", &link).is_err());
    assert!(ws.export_patch(report, &link).is_err());
    assert!(ws.save(a, &link, SaveOptions::default()).is_err());
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep-me");
}

#[test]
fn accuracy_diff_iso_keys_decimal_tolerance_and_exact_ids() {
    use folio_csv::engine::{DiffRules, Normalization};
    let (_fa, a) = fixture("id,v\n2024-03-01T00:00:00Z,0.30000000000000004\nb,.5\nc,1000000000000000001\nd,001\ne,2024-03-01T01:00:00+01:00\n");
    let (_fb, b) =
        fixture("id,v\n2024-03-01,0.3\nb,0.5\nc,1000000000000000002\nd,1\ne,2024-03-01\n");
    let rules = DiffRules {
        keys: vec![0],
        normalization: Normalization {
            formats: true,
            ..Default::default()
        },
        absolute: 0.001,
        ..Default::default()
    };
    for case_sensitive in [false, true] {
        let req = DiffRequest {
            case_sensitive,
            ..Default::default()
        };
        let fast = a.diff_with(&b, req.clone(), rules.clone()).unwrap();
        let disk = a.diff_offline_with(&b, req, rules.clone()).unwrap();
        for r in [&fast, &disk.summary] {
            assert_eq!((r.unchanged, r.modified, r.added, r.removed), (3, 2, 0, 0));
        }
    }
}

#[test]
fn repeated_edited_keys_offer_verified_identity_in_both_modes() {
    use folio_csv::engine::DiffRules;
    let (_fa, a) = fixture("Pedido,Cliente,Ciudad\n1,A,M\n2,A,M\n3,B,V\n4,B,V\n");
    let (_fb, b) = fixture("Pedido,Cliente,Ciudad\n1,A,S\n2,A,M\n3,C,V\n4,B,V\n");
    let (_fc, c) = fixture("Pedido,Cliente,Ciudad\n2,A,S\n1,A,M\n3,C,V\n4,B,V\n");
    let (_fd, d) = fixture("Pedido,Cliente,Ciudad\n1,A,M\n1,A,M\n3,B,V\n4,B,V\n");
    let (_fe, e) = fixture("Pedido,Cliente,Ciudad\n1,A,S\n1,A,M\n3,C,V\n4,B,V\n");
    for disk in [false, true] {
        let compare = |left: &Document, right: &Document, keys: Vec<usize>| {
            let rules = DiffRules {
                keys,
                ..Default::default()
            };
            if disk {
                left.diff_offline_with(right, DiffRequest::default(), rules)
                    .unwrap()
                    .summary
                    .clone()
            } else {
                left.diff_with(right, DiffRequest::default(), rules)
                    .unwrap()
            }
        };
        let ambiguous = compare(&a, &b, vec![1, 2]);
        assert!(ambiguous.repeated_key);
        assert_eq!(ambiguous.suggested_key, Some(0));
        let fixed = compare(&a, &b, vec![ambiguous.suggested_key.unwrap()]);
        assert_eq!(
            (fixed.modified, fixed.unchanged, fixed.added, fixed.removed),
            (2, 2, 0, 0)
        );
        assert!(!fixed.repeated_key);
        assert_eq!(compare(&a, &c, vec![1, 2]).suggested_key, None);
        assert_eq!(compare(&d, &e, vec![1, 2]).suggested_key, None);
    }
}

#[test]
fn automatic_key_checks_both_files_and_ignores_row_order() {
    let (_fa, a) = fixture("Ciudad,Pedido,Valor\nA,101,x\nB,102,y\nC,103,z\n");
    let (_fb, b) = fixture("Pedido,Ciudad,Valor\n103,A,x\n101,B,y\n102,C,z\n");
    assert_eq!(a.detect_diff_key(&b).unwrap(), Some(1));
    for rows in ["101\n101\n103", "101\n\"\"\n103", "201\n202\n203"] {
        let (_fc, c) = fixture(&format!("Pedido\n{rows}\n"));
        assert_eq!(a.detect_diff_key(&c).unwrap(), None);
        assert_eq!(c.detect_diff_key(&a).unwrap(), None);
    }
}

#[test]
fn detects_keys_over_one_million_and_rejects_late_duplicates() {
    use std::fmt::Write as _;
    let mut rows = String::from("Pedido,Estado\n");
    for id in 0..1_000_005 {
        writeln!(rows, "P{id:07},OK").unwrap();
    }
    let (_fa, a) = fixture(&rows);
    let (_fb, b) = fixture(&rows);
    assert_eq!(a.detect_diff_key(&b).unwrap(), Some(0));
    b.edit(1_000_004, 0, "P1000003".into()).unwrap();
    assert_eq!(a.detect_diff_key(&b).unwrap(), None);
}

#[test]
fn automatic_key_checks_unsorted_tail_and_entire_longer_file() {
    use std::fmt::Write as _;
    let mut rows = String::from("id,txt\n");
    for id in 0..4096 {
        writeln!(rows, "{id:04},z").unwrap();
    }
    let (_fa, a) = fixture(&rows);
    rows.push_str("5001,z\n5000,z\n");
    let (_fb, b) = fixture(&rows);
    assert_eq!(a.detect_diff_key(&b).unwrap(), Some(0));
    b.edit(4097, 0, "0002".into()).unwrap();
    assert_eq!(a.detect_diff_key(&b).unwrap(), None);
    b.edit(4097, 0, "  ".into()).unwrap();
    assert_eq!(a.detect_diff_key(&b).unwrap(), None);
}

#[test]
fn indexed_blocks_compare_reordered_records_and_preserve_source_positions() {
    use std::fmt::Write as _;
    let mut left = String::from("id,txt,ignored\r\n");
    let mut right = left.clone();
    for i in 0..17_000 {
        writeln!(left, "{i:05},\"old,\ntext\",a\r").unwrap();
        let k = match i {
            0 => 1,
            1 => 0,
            _ => i,
        };
        let value = if matches!(k, 0 | 8191 | 8192 | 16999) {
            "new"
        } else {
            "\"old,\ntext\""
        };
        let ignored = if k == 99 { "b" } else { "a" };
        writeln!(right, "{k:05},{value},{ignored}\r").unwrap();
    }
    let (_fa, a) = fixture(&left);
    let (_fb, b) = fixture(&right);
    let req = DiffRequest {
        case_sensitive: true,
        ..keyed()
    };
    let rules = folio_csv::engine::DiffRules {
        pairs: Some(vec![[0, 0], [1, 1]]),
        ..Default::default()
    };
    assert_eq!(a.detect_diff_key(&b).unwrap(), Some(0));
    let report = a.diff_offline_with(&b, req.clone(), rules.clone()).unwrap();
    assert_eq!(report.summary.unchanged, 16996);
    let rows = report.page("all", 0).unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| (r.row_a.unwrap(), r.row_b.unwrap()))
            .collect::<Vec<_>>(),
        [(1, 2), (8192, 8192), (8193, 8193), (17000, 17000)]
    );
    assert_eq!(rows[0].changes[0].before, "old,\ntext");
    b.edit(100, 1, "unsaved".into()).unwrap();
    assert_eq!(
        a.diff_offline_with(&b, req, rules)
            .unwrap()
            .summary
            .modified,
        5
    );
}

#[test]
fn indexed_blocks_reject_duplicates_across_boundaries_and_mismatched_keys() {
    use std::fmt::Write as _;
    let mut left = String::from("id,txt\n");
    for i in 0..16384 {
        writeln!(left, "{i:05},x").unwrap();
    }
    let (_fa, a) = fixture(&left);
    let (_fb, b) = fixture(&left.replace("08192,x", "08191,x"));
    let req = DiffRequest {
        case_sensitive: true,
        ..keyed()
    };
    assert_eq!(b.detect_diff_key(&b).unwrap(), None);
    assert!(
        b.diff_offline(&b, req.clone())
            .unwrap()
            .summary
            .repeated_key
    );
    let result = a.diff_offline(&b, req).unwrap();
    assert_eq!(
        (
            result.summary.added,
            result.summary.removed,
            result.summary.unchanged
        ),
        (1, 1, 16383)
    );
}

#[test]
fn shuffled_key_index_tracks_columns_source_and_edits() {
    use std::fmt::Write as _;
    let mut left = String::from("id,txt,ignored\n");
    let mut right = left.clone();
    for i in 0..20_001 {
        writeln!(left, "{i:06},old,a").unwrap();
        let k = 20_000 - i;
        let value = if k < 10_000 { "new" } else { "old" };
        let other = if k == 17_000 { "b" } else { "a" };
        writeln!(right, "{k:06},{value},{other}").unwrap();
    }
    let (_fa, a) = fixture(&left);
    let (_fb, b) = fixture(&right);
    let (_fc, c) = fixture(&left);
    let compare = |other: &Document, column| {
        let req = DiffRequest {
            case_sensitive: true,
            ..keyed()
        };
        let rules = folio_csv::engine::DiffRules {
            pairs: Some(vec![[0, 0], [column, column]]),
            ..Default::default()
        };
        a.diff_offline_with(other, req, rules).unwrap()
    };
    assert_eq!(a.detect_diff_key(&b).unwrap(), Some(0));
    let report = compare(&b, 1);
    assert_eq!(report.summary.modified, 10_000);
    assert_eq!(report.summary.unchanged, 10_001);
    let page = report.page("all", 9900).unwrap();
    assert_eq!(
        (page[99].row_a, page[99].row_b),
        (Some(10_000), Some(10_002))
    );
    assert_eq!(compare(&b, 2).summary.modified, 1);
    assert_eq!(compare(&c, 1).summary.unchanged, 20_001);
    b.edit(0, 1, "unsaved".into()).unwrap();
    assert_eq!(compare(&b, 1).summary.modified, 10_001);
    b.edit(0, 0, "another".into()).unwrap();
    let changed = compare(&b, 1).summary;
    assert_eq!(
        (changed.added, changed.removed, changed.modified),
        (1, 1, 10_000)
    );
}

#[test]
fn detects_case_variant_headers_and_checks_later_alternatives() {
    let (_fa, a) = fixture("pedido,Ciudad\nP1,Madrid\nP2,Vigo\nP3,Cadiz\n");
    let (_fb, b) = fixture("PEDIDO,Ciudad\nP3,Cadiz\nP1,Madrid\nP2,Vigo\n");
    assert_eq!(a.detect_diff_key(&b).unwrap(), Some(0));
    let (_fc, c) = fixture("Ciudad,Estado,Pedido\nM,OK,1\nM,OK,2\nV,OK,3\nV,OK,4\n");
    let (_fd, d) = fixture("Ciudad,Estado,Pedido\nM,NO,1\nM,OK,2\nW,OK,3\nV,OK,4\n");
    let request = DiffRequest {
        key_column: Some("Ciudad".into()),
        case_sensitive: true,
    };
    assert_eq!(c.diff(&d, request.clone()).unwrap().suggested_key, Some(2));
    assert_eq!(
        c.diff_offline(&d, request).unwrap().summary.suggested_key,
        Some(2)
    );
}

#[test]
fn headers_reserve_exact_matches_before_folding_in_both_engines() {
    let (_fa, a) = fixture("id,ID,Ciudad\n1,A,Madrid\n2,B,Vigo\n");
    let (_fb, b) = fixture("ID,id,Ciudad\nB,2,Vigo\nA,1,Madrid\n");
    for (left, right) in [(&a, &b), (&b, &a)] {
        assert_eq!(left.detect_diff_key(right).unwrap(), Some(0));
        for case_sensitive in [true, false] {
            for name in ["id", "ID"] {
                let req = DiffRequest {
                    key_column: Some(name.into()),
                    case_sensitive,
                };
                let fast = left.diff(right, req.clone()).unwrap();
                let disk = left.diff_offline(right, req).unwrap();
                for s in [&fast, &disk.summary] {
                    assert_eq!(s.column_pairs, [[0, 1], [1, 0], [2, 2]]);
                    assert_eq!((s.added, s.removed, s.modified, s.unchanged), (0, 0, 0, 2));
                }
            }
        }
    }
    let (_fc, c) = fixture("Id,id,ID,Valor,Valor\nA,1,B,x,y\n");
    let (_fd, d) = fixture("id,ID,iD,Valor,Valor\n1,B,A,x,z\n");
    let summary = c.diff(&d, keyed()).unwrap();
    assert_eq!(
        summary.column_pairs,
        [[0, 2], [1, 0], [2, 1], [3, 3], [4, 4]]
    );
    assert_eq!(summary.samples[0].key, "1");
    assert_eq!(summary.samples[0].changes.len(), 1);
    assert_eq!(summary.samples[0].changes[0].column_a, 5);
}

#[test]
fn inferred_and_explicit_pairs_agree_without_folding_values() {
    use folio_csv::engine::DiffRules;
    let (_fa, a) = fixture("pedido,Ciudad\nP1,Madrid\nP2,Vigo\n");
    let (_fb, b) = fixture("Ciudad,PEDIDO\nVigo,P2\nmadrid,P1\n");
    assert_eq!(a.detect_diff_key(&b).unwrap(), Some(0));
    for case_sensitive in [true, false] {
        let req = DiffRequest {
            case_sensitive,
            key_column: Some("Pedido".into()),
        };
        let explicit = DiffRules {
            pairs: Some(vec![[0, 1], [1, 0]]),
            ..Default::default()
        };
        let automatic = a.diff(&b, req.clone()).unwrap();
        let manual = a.diff_with(&b, req.clone(), explicit).unwrap();
        let disk = a.diff_offline(&b, req).unwrap();
        for s in [&automatic, &manual, &disk.summary] {
            assert_eq!(s.column_pairs, [[0, 1], [1, 0]]);
            assert_eq!(s.modified, u64::from(case_sensitive));
            assert_eq!(s.added + s.removed, 0);
        }
    }
}

#[test]
fn compare_accepts_omitted_rules_as_automatic_pairs() {
    let action: Action = serde_json::from_value(serde_json::json!({
        "action":"compare","id":1,"other":2,"disk":true,
        "options":{"caseSensitive":true,"keyColumn":"pedido"}
    }))
    .unwrap();
    let Action::Compare { rules, .. } = action else {
        panic!("expected compare")
    };
    assert!(rules.pairs.is_none() && rules.keys.is_empty());
}
