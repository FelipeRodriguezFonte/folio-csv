use flate2::{write::GzEncoder, Compression};
use folio_csv::engine::{Document, Format, GroupRequest, SaveOptions};
use parquet::{
    basic::{Compression as PqCompression, Repetition, Type as PhysicalType},
    column::writer::ColumnWriter,
    data_type::ByteArray,
    file::{properties::WriterProperties, writer::SerializedFileWriter},
    schema::types::Type,
};
use rust_xlsxwriter::{ExcelDateTime, Workbook};
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;
use tempfile::{Builder, NamedTempFile};

fn wait_ready(d: &Arc<Document>) {
    for _ in 0..500 {
        let s = d.status();
        if let Some(e) = s.error {
            panic!("index error: {e}");
        }
        if s.ready {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("index timeout");
}

fn open_path(path: &std::path::Path, format: Format) -> Arc<Document> {
    let d = Document::open(Some(path.to_owned()), format).unwrap();
    wait_ready(&d);
    d
}

fn gzip_bytes(input: &[u8]) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(input).unwrap();
    enc.finish().unwrap()
}

#[test]
fn gzip_csv_multimember_and_jsonl_preview_open_edit_and_corrupt() {
    // Multi-member gzip CSV (concatenated gzip streams).
    let mut gz_csv = NamedTempFile::with_suffix(".csv.gz").unwrap();
    gz_csv
        .write_all(&gzip_bytes(b"Ciudad;Importe\nMadrid;10,5\n"))
        .unwrap();
    gz_csv
        .write_all(&gzip_bytes(b"Vigo;20\nBilbao;30,25\n"))
        .unwrap();
    gz_csv.flush().unwrap();

    let prev = Document::preview(Some(gz_csv.path().to_owned()), Format::default()).unwrap();
    assert!(prev.format.compressed);
    assert_eq!(prev.columns, vec!["Ciudad", "Importe"]);
    assert_eq!(prev.rows.len(), 3);

    let d = open_path(gz_csv.path(), Format::default());
    assert!(d.info().format.compressed);
    assert_eq!(d.status().total, 3);
    assert_eq!(d.cell(2, 0).unwrap(), "Bilbao");
    d.edit(0, 0, "Sevilla".into()).unwrap();
    assert_eq!(d.cell(0, 0).unwrap(), "Sevilla");
    d.history(false).unwrap();
    assert_eq!(d.cell(0, 0).unwrap(), "Madrid");

    // Gzipped JSON Lines (.jsonl.gz).
    let mut gz_jsonl = NamedTempFile::with_suffix(".jsonl.gz").unwrap();
    gz_jsonl
        .write_all(&gzip_bytes(
            r#"{"id":1,"ciudad":"A Coruña","cp":"08001"}
{"id":2,"ciudad":"Málaga","cp":"29001"}
"#
            .as_bytes(),
        ))
        .unwrap();
    gz_jsonl.flush().unwrap();

    let p_json = Document::preview(Some(gz_jsonl.path().to_owned()), Format::default()).unwrap();
    assert!(p_json.format.compressed);
    assert_eq!(p_json.format.kind.as_deref(), Some("jsonl"));
    assert_eq!(p_json.rows.len(), 2);

    let d_json = open_path(gz_jsonl.path(), Format::default());
    assert!(d_json.info().format.compressed);
    assert_eq!(d_json.info().format.kind.as_deref(), Some("jsonl"));
    assert_eq!(d_json.status().total, 2);

    // Corrupt .gz yields a clear Spanish error.
    let mut corrupt = NamedTempFile::with_suffix(".csv.gz").unwrap();
    corrupt
        .write_all(&[0x1f, 0x8b, 0x08, 0x00, 0xff, 0xff, 0x00])
        .unwrap();
    corrupt.flush().unwrap();
    let err = Document::preview(Some(corrupt.path().to_owned()), Format::default())
        .unwrap_err()
        .to_lowercase();
    assert!(err.contains("descomprimir") || err.contains(".gz"), "{err}");
}

#[test]
fn excel_multisheet_preview_switch_sheet_and_xlsx_export_roundtrip() {
    let mut wb = Workbook::new();
    let ws1 = wb.add_worksheet();
    ws1.set_name("Ventas").unwrap();
    ws1.write_string(0, 0, "Pedido").unwrap();
    ws1.write_string(0, 1, "Ciudad").unwrap();
    ws1.write_string(0, 2, "CP").unwrap();
    ws1.write_string(0, 3, "Importe").unwrap();
    ws1.write_string(0, 4, "Fecha").unwrap();
    ws1.write_string(1, 0, "PED-1").unwrap();
    ws1.write_string(1, 1, "Málaga").unwrap();
    ws1.write_string(1, 2, "08001").unwrap();
    ws1.write_number(1, 3, 125.5).unwrap();
    let dt = ExcelDateTime::from_ymd(2026, 4, 15).unwrap();
    let date_fmt = rust_xlsxwriter::Format::new().set_num_format("yyyy-mm-dd");
    ws1.write_datetime_with_format(1, 4, &dt, &date_fmt).unwrap();

    ws1.write_string(2, 0, "PED-2").unwrap();
    ws1.write_string(2, 1, "Vigo").unwrap();
    // Leave CP empty on row 2
    ws1.write_number(2, 3, 40.0).unwrap();

    let ws2 = wb.add_worksheet();
    ws2.set_name("Resumen").unwrap();
    ws2.write_string(0, 0, "Región").unwrap();
    ws2.write_string(0, 1, "Total").unwrap();
    ws2.write_string(1, 0, "Norte").unwrap();
    ws2.write_number(1, 1, 900.0).unwrap();

    let src = Builder::new().suffix(".xlsx").tempfile().unwrap();
    wb.save(src.path()).unwrap();

    // Preview lists both sheets and defaults to the first.
    let prev = Document::preview(Some(src.path().to_owned()), Format::default()).unwrap();
    assert_eq!(prev.format.kind.as_deref(), Some("xlsx"));
    assert_eq!(prev.sheets, vec!["Ventas", "Resumen"]);
    assert_eq!(prev.format.sheet.as_deref(), Some("Ventas"));
    assert_eq!(prev.columns, vec!["Pedido", "Ciudad", "CP", "Importe", "Fecha"]);
    assert_eq!(prev.rows.len(), 2);
    assert_eq!(prev.rows[0][1], "Málaga");
    assert_eq!(prev.rows[0][2], "08001");
    assert_eq!(prev.rows[0][3], "125.5");
    assert_eq!(prev.rows[0][4], "2026-04-15");

    // Switching sheet in preview and open works.
    let prev2 = Document::preview(
        Some(src.path().to_owned()),
        Format {
            sheet: Some("Resumen".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(prev2.format.sheet.as_deref(), Some("Resumen"));
    assert_eq!(prev2.columns, vec!["Región", "Total"]);
    assert_eq!(prev2.rows[0], vec!["Norte", "900"]);

    let d_resumen = open_path(
        src.path(),
        Format {
            sheet: Some("Resumen".into()),
            ..Default::default()
        },
    );
    assert_eq!(d_resumen.info().format.sheet.as_deref(), Some("Resumen"));
    assert_eq!(d_resumen.cell(0, 0).unwrap(), "Norte");
    assert_eq!(d_resumen.cell(0, 1).unwrap(), "900");

    // Open Ventas, edit a cell, verify overwrite protection, then export to a new .xlsx and reopen.
    let d = open_path(src.path(), Format::default());
    d.edit(0, 1, "Sevilla".into()).unwrap();
    let overwrite_err = d
        .save_with(
            src.path(),
            SaveOptions {
                format: Some("xlsx".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(overwrite_err.contains("original"), "{overwrite_err}");

    let out = Builder::new().suffix(".xlsx").tempfile().unwrap().into_temp_path();
    let written = d
        .save_with(
            &out,
            SaveOptions {
                format: Some("xlsx".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(written, 2);

    let reopened = open_path(&out, Format::default());
    assert_eq!(reopened.status().total, 2);
    assert_eq!(reopened.cell(0, 1).unwrap(), "Sevilla");
    // Leading-zero postal code MUST remain "08001" (not numeric 8001).
    assert_eq!(reopened.cell(0, 2).unwrap(), "08001");
    assert_eq!(reopened.cell(0, 3).unwrap(), "125.5");
    assert_eq!(reopened.cell(1, 2).unwrap(), "");
    assert_eq!(reopened.cell(1, 3).unwrap(), "40");
}

#[test]
fn parquet_preview_open_filter_groupby_and_export() {
    let schema = Arc::new(
        Type::group_type_builder("pedidos")
            .with_fields(vec![
                Arc::new(
                    Type::primitive_type_builder("ciudad", PhysicalType::BYTE_ARRAY)
                        .with_repetition(Repetition::OPTIONAL)
                        .with_converted_type(parquet::basic::ConvertedType::UTF8)
                        .build()
                        .unwrap(),
                ),
                Arc::new(
                    Type::primitive_type_builder("importe", PhysicalType::DOUBLE)
                        .with_repetition(Repetition::REQUIRED)
                        .build()
                        .unwrap(),
                ),
                Arc::new(
                    Type::primitive_type_builder("unidades", PhysicalType::INT32)
                        .with_repetition(Repetition::REQUIRED)
                        .build()
                        .unwrap(),
                ),
                Arc::new(
                    Type::primitive_type_builder("entregado", PhysicalType::BOOLEAN)
                        .with_repetition(Repetition::REQUIRED)
                        .build()
                        .unwrap(),
                ),
            ])
            .build()
            .unwrap(),
    );
    let props = Arc::new(
        WriterProperties::builder()
            .set_compression(PqCompression::SNAPPY)
            .build(),
    );
    let src = Builder::new().suffix(".parquet").tempfile().unwrap();
    let file = std::fs::File::create(src.path()).unwrap();
    let mut writer = SerializedFileWriter::new(file, schema, props).unwrap();
    {
        let mut rg = writer.next_row_group().unwrap();
        // ciudad (optional UTF8 with null on row 2)
        if let Some(mut col) = rg.next_column().unwrap() {
            match col.untyped() {
                ColumnWriter::ByteArrayColumnWriter(w) => {
                    w.write_batch(
                        &[ByteArray::from("Madrid"), ByteArray::from("Vigo")],
                        Some(&[1, 1, 0]),
                        None,
                    )
                    .unwrap();
                }
                _ => panic!("unexpected writer"),
            }
            col.close().unwrap();
        }
        // importe
        if let Some(mut col) = rg.next_column().unwrap() {
            match col.untyped() {
                ColumnWriter::DoubleColumnWriter(w) => {
                    w.write_batch(&[10.5, 25.0, 5.5], None, None).unwrap();
                }
                _ => panic!("unexpected writer"),
            }
            col.close().unwrap();
        }
        // unidades
        if let Some(mut col) = rg.next_column().unwrap() {
            match col.untyped() {
                ColumnWriter::Int32ColumnWriter(w) => {
                    w.write_batch(&[2, 5, 1], None, None).unwrap();
                }
                _ => panic!("unexpected writer"),
            }
            col.close().unwrap();
        }
        // entregado
        if let Some(mut col) = rg.next_column().unwrap() {
            match col.untyped() {
                ColumnWriter::BoolColumnWriter(w) => {
                    w.write_batch(&[true, false, true], None, None).unwrap();
                }
                _ => panic!("unexpected writer"),
            }
            col.close().unwrap();
        }
        rg.close().unwrap();
    }
    writer.close().unwrap();

    let renamed = Builder::new().suffix(".dat").tempfile().unwrap();
    std::fs::copy(src.path(), renamed.path()).unwrap();
    let detected = Document::preview(Some(renamed.path().into()), Format::default()).unwrap();
    assert_eq!(detected.format.kind.as_deref(), Some("parquet"));

    let prev = Document::preview(Some(src.path().to_owned()), Format::default()).unwrap();
    assert_eq!(prev.format.kind.as_deref(), Some("parquet"));
    assert_eq!(prev.columns, vec!["ciudad", "importe", "unidades", "entregado"]);
    assert_eq!(prev.rows.len(), 3);
    assert_eq!(prev.rows[0], vec!["Madrid", "10.5", "2", "true"]);
    assert_eq!(prev.rows[2][0], "");

    let d = open_path(src.path(), Format::default());
    assert_eq!(d.info().format.kind.as_deref(), Some("parquet"));
    assert_eq!(d.status().total, 3);

    // Group by works on Parquet-backed document.
    let grp = d
        .group_by(GroupRequest {
            column: 0,
            value_column: Some(1),
            filtered_only: false,
        })
        .unwrap();
    assert_eq!(grp.total, 3);
    assert_eq!(grp.groups.len(), 3);

    // Export Parquet -> XLSX and CSV cleanly.
    let out_xlsx = Builder::new().suffix(".xlsx").tempfile().unwrap().into_temp_path();
    let n_xlsx = d
        .save_with(
            &out_xlsx,
            SaveOptions {
                format: Some("xlsx".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(n_xlsx, 3);
    let back = open_path(&out_xlsx, Format::default());
    assert_eq!(back.status().total, 3);
    assert_eq!(back.cell(1, 0).unwrap(), "Vigo");
    assert_eq!(back.cell(1, 1).unwrap(), "25");

    let out_csv = Builder::new().suffix(".csv").tempfile().unwrap().into_temp_path();
    let n_csv = d
        .save_with(
            &out_csv,
            SaveOptions {
                format: Some("csv".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(n_csv, 3);
}

#[test]
fn excel_skips_empty_first_sheet_and_keeps_selector_on_empty_sheet() {
    let mut wb = Workbook::new();
    wb.add_worksheet()
        .set_name("Inicio")
        .unwrap()
        .write_blank(0, 0, &rust_xlsxwriter::Format::new().set_bold())
        .unwrap();
    let data = wb.add_worksheet();
    data.set_name("Ventas").unwrap();
    data.write_string(0, 0, "ID").unwrap();
    data.write_number(1, 0, 42).unwrap();
    let file = Builder::new().suffix(".xlsx").tempfile().unwrap();
    wb.save(file.path()).unwrap();
    let preview = Document::preview(Some(file.path().into()), Format::default()).unwrap();
    assert_eq!(preview.sheets, ["Inicio", "Ventas"]);
    assert_eq!(preview.format.sheet.as_deref(), Some("Ventas"));
    assert_eq!(
        open_path(file.path(), Format::default())
            .cell(0, 0)
            .unwrap(),
        "42"
    );
    let fmt = Format {
        sheet: Some("Inicio".into()),
        ..Default::default()
    };
    let empty = Document::preview(Some(file.path().into()), fmt.clone()).unwrap();
    assert_eq!(empty.width, 0);
    assert_eq!(empty.sheets, ["Inicio", "Ventas"]);
    assert!(Document::open(Some(file.path().into()), fmt).is_err());
}

#[test]
fn xlsx_preserves_large_identifiers_and_explicit_trailing_empty_rows() {
    let mut f = Builder::new().suffix(".csv").tempfile().unwrap();
    f.write_all(b"code,zip\n9007199254740993,08001\n1234567890123456,10000\n,\n,\n")
        .unwrap();
    let doc = open_path(f.path(), Format::default());
    let out = Builder::new().suffix(".xlsx").tempfile().unwrap().into_temp_path();
    assert_eq!(
        doc.save_with(
            &out,
            SaveOptions {
                format: Some("xlsx".into()),
                ..Default::default()
            }
        )
        .unwrap(),
        4
    );
    let back = open_path(&out, Format::default());
    assert_eq!(back.status().total, 4);
    assert_eq!(back.row_values(0).unwrap(), ["9007199254740993", "08001"]);
    assert_eq!(back.row_values(1).unwrap(), ["1234567890123456", "10000"]);
    assert_eq!(back.row_values(3).unwrap(), ["", ""]);
}

#[test]
fn robust_excel_ignores_distant_formatting_but_retains_internal_blank_rows() {
    let f = Builder::new().suffix(".xlsx").tempfile().unwrap();
    let mut wb = Workbook::new();
    let sheet = wb.add_worksheet();
    sheet.write_string(0, 0, "name").unwrap();
    sheet.write_string(2, 0, "Ana").unwrap();
    sheet
        .write_blank(30_000, 0, &rust_xlsxwriter::Format::new().set_bold())
        .unwrap();
    wb.save(f.path()).unwrap();
    let preview = Document::preview(Some(f.path().into()), Format::default()).unwrap();
    assert_eq!(preview.rows.len(), 2);
    let doc = open_path(f.path(), Format::default());
    assert_eq!(doc.status().total, 2);
    assert_eq!(doc.cell(1, 0).unwrap(), "Ana");
}

#[test]
fn robust_excel_rejects_excessive_sparse_dimensions_before_materializing() {
    let f = Builder::new().suffix(".xlsx").tempfile().unwrap();
    let mut wb = Workbook::new();
    let sheet = wb.add_worksheet();
    sheet.write_string(0, 0, "header").unwrap();
    sheet.write_string(900_000, 10, "last").unwrap();
    wb.save(f.path()).unwrap();
    assert!(Document::preview(Some(f.path().into()), Format::default())
        .err()
        .unwrap()
        .contains("límite"));
    assert!(Document::open(Some(f.path().into()), Format::default())
        .err()
        .unwrap()
        .contains("límite"));
}

#[test]
fn io4_par1_text_and_explicit_csv() {
    for (ext, kind) in [(".csv", None), (".parquet", Some("csv".into()))] {
        let mut f = Builder::new().suffix(ext).tempfile().unwrap();
        f.write_all(b"PAR1,PAR2,PAR3\n10,20,30\n").unwrap();
        let fmt = Format {
            kind,
            ..Default::default()
        };
        let p = Document::preview(Some(f.path().into()), fmt).unwrap();
        assert_eq!(p.columns, ["PAR1", "PAR2", "PAR3"]);
        let doc = open_path(f.path(), p.format.clone());
        assert_eq!(doc.info().format.kind, p.format.kind);
        assert_eq!(doc.row_values(0).unwrap(), ["10", "20", "30"]);
    }
}

#[test]
fn xlsx_preserves_decimal_and_grouped_columns_after_projection() {
    let mut f = Builder::new().suffix(".csv").tempfile().unwrap();
    f.write_all(b"fraction,amount\n\"0,125\",\"1,000\"\n\"3,142\",\"1,000,000\"\n").unwrap();
    let doc = open_path(f.path(), Format::default());
    let out = Builder::new().suffix(".xlsx").tempfile().unwrap().into_temp_path();
    doc.save_with(&out, SaveOptions {
        columns: Some(vec![1, 0]),
        format: Some("xlsx".into()),
        ..Default::default()
    }).unwrap();
    let back = open_path(&out, Format::default());
    assert_eq!(back.row_values(0).unwrap(), ["1000", "0.125"]);
    assert_eq!(back.row_values(1).unwrap(), ["1000000", "3.142"]);
}

#[test]
fn xlsx_handles_irregular_rows_wider_than_header_without_panic() {
    let mut f = Builder::new().suffix(".csv").tempfile().unwrap();
    f.write_all(b"a;b\n1;2\n3;4;0,125;3,142\n").unwrap();
    let doc = open_path(f.path(), Format::default());
    let out = Builder::new().suffix(".xlsx").tempfile().unwrap().into_temp_path();
    assert_eq!(
        doc.save_with(
            &out,
            SaveOptions {
                format: Some("xlsx".into()),
                ..Default::default()
            }
        )
        .unwrap(),
        2
    );
    let back = open_path(&out, Format::default());
    assert_eq!(back.row_values(1).unwrap(), ["3", "4", "0.125", "3.142"]);
}
