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
