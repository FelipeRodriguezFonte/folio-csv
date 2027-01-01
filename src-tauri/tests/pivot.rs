use folio_csv::{
    engine::{ChartRequest, Format, PivotRequest},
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

#[test]
fn pivot_weighted_avg_2d_others_grouping_and_export() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let id = open_doc(
        &ws,
        dir.path(),
        "pivot.csv",
        "Grupo,Cat,Valor\nA,X,10\nA,Y,10\nA,Z,10\nB,X,100\nC,W,\n",
    );

    // Weighted average avoids Simpson's paradox: (10+10+10+100)/4 = 32.5, NOT (10+100)/2 = 55!
    let p_avg = ws
        .dispatch(Action::Pivot {
            id,
            options: PivotRequest {
                row_column: 0,
                col_column: None,
                value_column: Some(2),
                agg: "avg".into(),
                filtered: false,
                top_rows: 10,
                top_cols: 10,
                sort_by: "value_desc".into(),
            },
        })
        .unwrap();
    assert_eq!(p_avg["grandTotal"].as_f64().unwrap(), 32.5);
    assert_eq!(p_avg["rows"][0]["label"], "B");
    assert_eq!(p_avg["rows"][0]["total"], 100.0);

    // 2D pivot with top_cols=1 groups remaining columns into "Otros" and exposes omittedCols.
    let p2 = ws
        .dispatch(Action::Pivot {
            id,
            options: PivotRequest {
                row_column: 0,
                col_column: Some(1),
                value_column: Some(2),
                agg: "sum".into(),
                filtered: false,
                top_rows: 2,
                top_cols: 1,
                sort_by: "value_desc".into(),
            },
        })
        .unwrap();
    assert_eq!(p2["colKeys"], serde_json::json!(["X", "Otros"]));
    assert_eq!(p2["omittedCols"], 3);
    assert_eq!(p2["omittedRows"], 1);
    assert_eq!(p2["grandTotal"], 130.0);

    let csv_out = dir.path().join("pivot.csv.out");
    let count = ws
        .export_pivot(
            id,
            PivotRequest {
                row_column: 0,
                col_column: Some(1),
                value_column: Some(2),
                agg: "sum".into(),
                ..Default::default()
            },
            "csv",
            &csv_out,
        )
        .unwrap();
    assert_eq!(count, 3);
    assert!(std::fs::read_to_string(&csv_out).unwrap().contains("Total"));

    // Reject overwriting open file.
    assert!(ws
        .export_pivot(
            id,
            PivotRequest {
                row_column: 0,
                ..Default::default()
            },
            "csv",
            &dir.path().join("pivot.csv")
        )
        .is_err());
}

#[test]
fn charts_line_dates_pie_negatives_histogram_scatter_and_svg_safety() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let id = open_doc(
        &ws,
        dir.path(),
        "charts.csv",
        "Fecha,Cat,X,Y\n2026-02-01,A,1,2\n15/01/2026,B,2,4\n2026-03-01,C,3,6\n2026-04-01,D,4,8\n2026-05-01,E,bad,10\n",
    );

    // Line sorts ISO and DMY dates chronologically!
    let line = ws
        .dispatch(Action::Chart {
            id,
            options: ChartRequest {
                kind: "line".into(),
                x_column: 0,
                y_column: Some(3),
                agg: "sum".into(),
                filtered: false,
                max_items: 20,
            },
        })
        .unwrap();
    assert_eq!(line["series"][0]["label"], "15/01/2026");
    assert_eq!(line["series"][1]["label"], "2026-02-01");

    // Pie groups overflow into "Otros" and rejects negative values.
    let pie = ws
        .dispatch(Action::Chart {
            id,
            options: ChartRequest {
                kind: "pie".into(),
                x_column: 1,
                y_column: Some(3),
                agg: "sum".into(),
                filtered: false,
                max_items: 2,
            },
        })
        .unwrap();
    assert_eq!(pie["omitted"], 3);
    assert_eq!(pie["series"].as_array().unwrap().len(), 3);
    assert_eq!(pie["series"][2]["label"], "Otros");

    let neg_id = open_doc(&ws, dir.path(), "neg.csv", "Cat,V\nA,10\nB,-5\n");
    assert!(ws
        .dispatch(Action::Chart {
            id: neg_id,
            options: ChartRequest {
                kind: "pie".into(),
                x_column: 0,
                y_column: Some(1),
                agg: "sum".into(),
                filtered: false,
                max_items: 10,
            },
        })
        .is_err());

    // Histogram skips non-numeric rows explicitly.
    let hist = ws
        .dispatch(Action::Chart {
            id,
            options: ChartRequest {
                kind: "histogram".into(),
                x_column: 2,
                y_column: None,
                agg: "count".into(),
                filtered: false,
                max_items: 5,
            },
        })
        .unwrap();
    assert_eq!(hist["skippedRows"], 1);
    assert_eq!(hist["series"].as_array().unwrap().len(), 5);

    // Histogram constant column (min == max) returns 1 bin cleanly.
    let const_id = open_doc(&ws, dir.path(), "const.csv", "V\n7\n7\n7\n");
    let const_hist = ws
        .dispatch(Action::Chart {
            id: const_id,
            options: ChartRequest {
                kind: "histogram".into(),
                x_column: 0,
                y_column: None,
                agg: "count".into(),
                filtered: false,
                max_items: 5,
            },
        })
        .unwrap();
    assert_eq!(const_hist["series"].as_array().unwrap().len(), 1);

    // Scatter computes exact Pearson correlation r = 1.0.
    let scat = ws
        .dispatch(Action::Chart {
            id,
            options: ChartRequest {
                kind: "scatter".into(),
                x_column: 2,
                y_column: Some(3),
                agg: "count".into(),
                filtered: false,
                max_items: 100,
            },
        })
        .unwrap();
    assert_eq!(scat["skippedRows"], 1);
    let r = scat["correlation"].as_f64().unwrap();
    assert!((r - 1.0).abs() < 1e-9);

    // SVG export validates content and rejects symlinks.
    let svg_path = dir.path().join("chart.svg");
    assert!(ws.export_svg("not-svg", &svg_path).is_err());
    ws.export_svg(r#"<svg xmlns="http://www.w3.org/2000/svg"></svg>"#, &svg_path)
        .unwrap();
    #[cfg(unix)]
    {
        let victim = dir.path().join("victim.svg");
        std::fs::write(&victim, "KEEP").unwrap();
        let link = dir.path().join("link.svg");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        assert!(ws.export_svg("<svg></svg>", &link).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "KEEP");
    }
}

#[test]
fn pivot_and_chart_audit_adversarial_checks() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();

    // 1. SVG rejects active content & accepts BOM-prefixed valid SVG.
    let svg_out = dir.path().join("ok.svg");
    ws.export_svg("\u{FEFF}<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>", &svg_out)
        .unwrap();
    for bad in [
        "<svgfoo></svgfoo>",
        "<svg><script>alert(1)</script></svg>",
        "<svg onload=\"alert(1)\"></svg>",
        "<svg><a href=\"javascript:alert(1)\"></a></svg>",
        "<svg><foreignObject></foreignObject></svg>",
        "<svg><!ENTITY x \"y\"></svg>",
    ] {
        assert!(ws.export_svg(bad, &svg_out).is_err(), "should reject: {bad}");
    }

    // 2. Scatter correlation stays accurate on large-mean small-variance data (Welford).
    let mut big_mean = String::from("x,y\n");
    for i in 0..20 {
        big_mean.push_str(&format!("{},{}\n", 1_000_000_000i64 + i, 2_000_000_000i64 + i * 2));
    }
    let bm_id = open_doc(&ws, dir.path(), "bm.csv", &big_mean);
    let scat = ws
        .dispatch(Action::Chart {
            id: bm_id,
            options: ChartRequest {
                kind: "scatter".into(),
                x_column: 0,
                y_column: Some(1),
                agg: "count".into(),
                filtered: false,
                max_items: 50,
            },
        })
        .unwrap();
    let r = scat["correlation"].as_f64().unwrap();
    assert!((r - 1.0).abs() < 1e-9, "expected r=1.0, got {r}");

    // 3. Real category named "Otros" does not collide with synthetic overflow bucket.
    let pie_id = open_doc(&ws, dir.path(), "otros.csv", "cat,v\nOtros,100\nA,90\nB,10\nC,5\n");
    let pie = ws
        .dispatch(Action::Chart {
            id: pie_id,
            options: ChartRequest {
                kind: "pie".into(),
                x_column: 0,
                y_column: Some(1),
                agg: "sum".into(),
                filtered: false,
                max_items: 2,
            },
        })
        .unwrap();
    let labels: Vec<&str> = pie["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels.len(), 3);
    assert_eq!(labels[0], "Otros");
    assert_eq!(labels[2], "Otros (resto)");
    assert_eq!(pie["series"][0]["grouped"], false);
    assert_eq!(pie["series"][2]["grouped"], true);

    // 4. Histogram with extreme span (-1e308..1e308) and small span (0.01..0.05) never emits NaN.
    let ext_id = open_doc(&ws, dir.path(), "ext.csv", "v\n-1e308\n0\n1e308\n");
    let ext_h = ws
        .dispatch(Action::Chart {
            id: ext_id,
            options: ChartRequest {
                kind: "histogram".into(),
                x_column: 0,
                y_column: None,
                agg: "count".into(),
                filtered: false,
                max_items: 5,
            },
        })
        .unwrap();
    for pt in ext_h["series"].as_array().unwrap() {
        assert!(!pt["label"].as_str().unwrap().contains("NaN"));
    }
    let small_id = open_doc(&ws, dir.path(), "small.csv", "v\n0.01\n0.02\n0.03\n0.04\n0.05\n");
    let small_h = ws
        .dispatch(Action::Chart {
            id: small_id,
            options: ChartRequest {
                kind: "histogram".into(),
                x_column: 0,
                y_column: None,
                agg: "count".into(),
                filtered: false,
                max_items: 5,
            },
        })
        .unwrap();
    let first_lbl = small_h["series"][0]["label"].as_str().unwrap();
    let last_lbl = small_h["series"][4]["label"].as_str().unwrap();
    assert_ne!(first_lbl, last_lbl);
}

#[test]
fn accuracy_pivot_includes_unretained_rows_in_all_totals() {
    use std::fmt::Write;
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let mut csv = String::from("r,c,v\n");
    for i in 0..100_000 {
        writeln!(csv, "{i},A,1").unwrap();
    }
    csv.push_str("extra,A,5\nextra,B,7\n0,A,3\n");
    let id = open_doc(&ws, dir.path(), "large.csv", &csv);
    let pivot = ws
        .dispatch(Action::Pivot {
            id,
            options: PivotRequest {
                row_column: 0,
                col_column: Some(1),
                value_column: Some(2),
                agg: "sum".into(),
                top_rows: 1,
                top_cols: 2,
                ..Default::default()
            },
        })
        .unwrap();
    assert_eq!(pivot["rowsCapped"], true);
    assert_eq!(pivot["grandTotal"], 100015.0);
    assert_eq!(pivot["colTotals"], serde_json::json!([100008.0, 7.0]));
    assert_eq!(pivot["rows"][0]["total"], 4.0);
}

#[test]
fn robust_svg_accepts_labels_and_rejects_non_chart_markup_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("chart.svg");
    let ws = Workspace::default();
    let good = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 30 30" aria-label="Region: Ontario = 50"><g><rect width="10" height="3" fill="#087f69" style="cursor: pointer;"><title> online=true &amp; text</title></rect><text>Region: Ontario = 50</text></g></svg>"##;
    ws.export_svg(good, &dest).unwrap();
    for invalid in [
        "<svg><text></svg>",
        "<svg/invalid></svg>",
        "<svg><text>\0</text></svg>",
        "<svg/><svg/>",
        "<svg><image/></svg>",
        "<svg><g onclick='x'/></svg>",
        "<svg><path style='display:none'/></svg>",
        "<svg><rect fill='url(external)'/></svg>",
        "<svg><a/></svg>",
        "<svg><text>&unknown;</text></svg>",
        "123😀",
    ] {
        assert!(ws.export_svg(invalid, &dest).is_err(), "{invalid}");
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), good);
    }
}

#[test]
fn edge6_constant_histogram_label_retains_value_and_normalizes_zero() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    for (i, (value, label)) in [
        ("-0.001", "-0.001"),
        ("0.00001", "0.00001"),
        ("-0.0", "0"),
        ("12.34567", "12.34567"),
    ]
    .iter()
    .enumerate()
    {
        let id = open_doc(
            &ws,
            dir.path(),
            &format!("h{i}.csv"),
            &format!("x,id\n{value},1\n{value},2\n"),
        );
        let chart = ws
            .dispatch(Action::Chart {
                id,
                options: ChartRequest {
                    kind: "histogram".into(),
                    x_column: 0,
                    y_column: None,
                    agg: "count".into(),
                    filtered: false,
                    max_items: 10,
                },
            })
            .unwrap();
        assert_eq!(chart["series"][0]["label"], *label);
        assert_eq!(chart["series"][0]["count"], 2);
    }
}

#[test]
fn pivot_retains_decimal_totals_across_groups() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let id = open_doc(&ws, dir.path(), "decimal.csv", "City,Value\nA,0.1\nB,0.2\n");
    for (agg, expected) in [("sum", 0.3), ("avg", 0.15)] {
        let pivot = ws
            .dispatch(Action::Pivot {
                id,
                options: PivotRequest {
                    row_column: 0,
                    col_column: None,
                    value_column: Some(1),
                    agg: agg.into(),
                    filtered: false,
                    top_rows: 10,
                    top_cols: 10,
                    sort_by: "value_desc".into(),
                },
            })
            .unwrap();
        assert_eq!(pivot["grandTotal"].as_f64(), Some(expected));
    }
}

#[test]
fn complete_export_includes_all_six_hundred_groups() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let rows = (0..600).map(|i| format!("g{i},1\n")).collect::<String>();
    let id = open_doc(&ws, dir.path(), "groups.csv", &format!("key,value\n{rows}"));
    let out = dir.path().join("pivot.csv");
    let req = PivotRequest {
        row_column: 0,
        value_column: Some(1),
        agg: "sum".into(),
        top_rows: 500,
        ..Default::default()
    };
    assert_eq!(ws.export_pivot(id, req, "csv", &out).unwrap(), 600);
    let records = csv::Reader::from_path(out)
        .unwrap()
        .records()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(records.len(), 601);
    assert_eq!(
        records[..600]
            .iter()
            .map(|r| &r[0])
            .collect::<std::collections::HashSet<_>>()
            .len(),
        600
    );
    assert_eq!(&records[600][1], "600");
}

#[test]
fn literal_total_is_distinct_from_sums_in_both_axes() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let id = open_doc(&ws, dir.path(), "p.csv", "g,c,v\nTotal,Total,5\nA,X,10\n");
    let out = dir.path().join("matrix.csv");
    ws.export_pivot(id, PivotRequest {
        row_column: 0, col_column: Some(1), value_column: Some(2),
        agg: "sum".into(), ..Default::default()
    }, "csv", &out).unwrap();
    let mut csv = csv::Reader::from_path(out).unwrap();
    let header = csv.headers().unwrap().clone();
    assert_eq!(header.iter().filter(|v| *v == "Total").count(), 1);
    let literal = header.iter().position(|v| v == "Total (dato)").unwrap();
    let records = csv.records().collect::<Result<Vec<_>, _>>().unwrap();
    let data = records.iter().find(|r| &r[0] == "Total (dato)").unwrap();
    assert_eq!(&data[literal], "5");
    let totals = records.last().unwrap();
    assert_eq!(&totals[0], "Total");
    assert_eq!(&totals[literal], "5");
    assert_eq!(&totals[header.len() - 1], "15");
}
