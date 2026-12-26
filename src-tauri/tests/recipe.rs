use folio_csv::{
    engine::{BatchOptions, Format, Recipe, RecipeStep, RECIPE_VERSION},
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
fn recipe_pipeline_collapses_into_single_undo_and_rolls_back_on_error() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let id = open_doc(
        &ws,
        dir.path(),
        "orders.csv",
        "Cliente,Precio,Cantidad\n\"  Ana  \",10,2\n\"  Ana  \",10,2\nLuis,0,5\nMarta,7,3\n",
    );

    let recipe = Recipe {
        version: RECIPE_VERSION,
        name: "Limpieza".into(),
        description: "Test pipeline".into(),
        steps: vec![
            RecipeStep::TransformColumn {
                column: "Cliente".into(),
                op: "trim".into(),
            },
            RecipeStep::Formula {
                expression: "[Precio] * [Cantidad]".into(),
                target_column: None,
                new_column_name: Some("Total".into()),
            },
            RecipeStep::FilterKeep {
                column: "Total".into(),
                op: "gt".into(),
                value: "0".into(),
                value2: String::new(),
                case_sensitive: false,
            },
            RecipeStep::Deduplicate {
                columns: vec!["Cliente".into(), "Total".into()],
            },
            RecipeStep::MergeColumns {
                columns: vec!["Cliente".into(), "Total".into()],
                separator: ": ".into(),
                new_name: "Resumen".into(),
                skip_empty: true,
                remove_originals: false,
            },
        ],
    };

    let run = ws
        .dispatch(Action::RunRecipe {
            id,
            recipe: recipe.clone(),
        })
        .unwrap();
    assert_eq!(run["finalRows"], 2);
    assert_eq!(run["finalColumns"], serde_json::json!(["Cliente", "Precio", "Cantidad", "Total", "Resumen"]));
    assert_eq!(cell(&ws, id, 0, 0), "Ana");
    assert_eq!(cell(&ws, id, 0, 3), "20");
    assert_eq!(cell(&ws, id, 0, 4), "Ana: 20");
    assert_eq!(cell(&ws, id, 1, 4), "Marta: 21");

    // ONE undo reverts all 5 steps atomically!
    let undone = ws.dispatch(Action::History { id, redo: false }).unwrap();
    assert_eq!(undone["status"]["total"], 4);
    assert_eq!(undone["columns"].as_array().unwrap().len(), 3);
    assert_eq!(cell(&ws, id, 0, 0), "  Ana  ");

    // ONE redo reapplies all 5 steps atomically!
    let redone = ws.dispatch(Action::History { id, redo: true }).unwrap();
    assert_eq!(redone["status"]["total"], 2);
    assert_eq!(redone["columns"].as_array().unwrap().len(), 5);
    assert_eq!(cell(&ws, id, 1, 4), "Marta: 21");

    // Failing recipe (invalid step 2) leaves document untouched.
    let bad = Recipe {
        version: RECIPE_VERSION,
        name: "Bad".into(),
        description: String::new(),
        steps: vec![
            RecipeStep::AddColumn {
                name: "Tmp".into(),
                initial: "x".into(),
            },
            RecipeStep::RemoveColumn {
                column: "NoExiste".into(),
            },
        ],
    };
    assert!(ws.dispatch(Action::RunRecipe { id, recipe: bad }).is_err());
    let info = ws.dispatch(Action::Info { id }).unwrap();
    assert_eq!(info["columns"].as_array().unwrap().len(), 5);
}

#[test]
fn recipe_json_validation_and_batch_execution_safety() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();

    let recipe = Recipe {
        version: RECIPE_VERSION,
        name: "Norm".into(),
        description: String::new(),
        steps: vec![
            RecipeStep::TransformColumn {
                column: "Nombre".into(),
                op: "upper".into(),
            },
            RecipeStep::Formula {
                expression: "[Valor] * 2".into(),
                target_column: None,
                new_column_name: Some("Doble".into()),
            },
        ],
    };
    let json_path = dir.path().join("receta.json");
    ws.save_recipe(&recipe, &json_path).unwrap();
    let loaded = ws.load_recipe(&json_path).unwrap();
    assert_eq!(loaded.name, "Norm");
    assert_eq!(loaded.steps.len(), 2);

    // Reject unknown version, empty steps, > 50 steps, and > 1 MiB file.
    let bad_ver = dir.path().join("bad_ver.json");
    std::fs::write(&bad_ver, r#"{"version":99,"name":"x","steps":[{"kind":"add_column","name":"A"}]}"#).unwrap();
    assert!(ws.load_recipe(&bad_ver).is_err());

    let empty = Recipe {
        version: RECIPE_VERSION,
        name: "empty".into(),
        description: String::new(),
        steps: vec![],
    };
    assert!(ws.save_recipe(&empty, &dir.path().join("e.json")).is_err());

    let too_many = Recipe {
        version: RECIPE_VERSION,
        name: "many".into(),
        description: String::new(),
        steps: (0..51)
            .map(|i| RecipeStep::AddColumn {
                name: format!("C{i}"),
                initial: String::new(),
            })
            .collect(),
    };
    assert!(ws.save_recipe(&too_many, &dir.path().join("m.json")).is_err());

    let huge = dir.path().join("huge.json");
    std::fs::write(&huge, vec![b' '; 1_048_577]).unwrap();
    assert!(ws.load_recipe(&huge).is_err());

    #[cfg(unix)]
    {
        let victim = dir.path().join("victim.json");
        std::fs::write(&victim, "KEEP").unwrap();
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        assert!(ws.save_recipe(&recipe, &link).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "KEEP");
    }

    // Batch execution: two subdirs with case-colliding names + one invalid file.
    let sub1 = dir.path().join("d1");
    let sub2 = dir.path().join("d2");
    let out_dir = dir.path().join("out");
    std::fs::create_dir_all(&sub1).unwrap();
    std::fs::create_dir_all(&sub2).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    let f1 = sub1.join("Ventas.csv");
    let f2 = sub2.join("ventas.csv");
    let f3 = sub2.join("falta_col.csv");
    std::fs::write(&f1, "Nombre,Valor\nana,5\n").unwrap();
    std::fs::write(&f2, "Nombre,Valor\nluis,8\n").unwrap();
    std::fs::write(&f3, "Otro,Valor\nx,1\n").unwrap();

    let batch = ws
        .run_recipe_batch(
            &[f1.clone(), f2.clone(), f3.clone()],
            &out_dir,
            &recipe,
            &BatchOptions {
                format: "csv".into(),
                bom: false,
                suffix: "_ok".into(),
                overwrite: false,
            },
        )
        .unwrap();
    assert_eq!(batch.total_files, 3);
    assert_eq!(batch.succeeded, 2);
    assert_eq!(batch.failed, 1);
    assert_ne!(
        batch.files[0].output_name.as_deref().unwrap().to_lowercase(),
        batch.files[1].output_name.as_deref().unwrap().to_lowercase()
    );

    // Re-running with overwrite=false must protect existing outputs.
    let batch2 = ws
        .run_recipe_batch(
            &[f1],
            &out_dir,
            &recipe,
            &BatchOptions {
                format: "csv".into(),
                bom: false,
                suffix: "_ok".into(),
                overwrite: false,
            },
        )
        .unwrap();
    assert_eq!(batch2.failed, 1);

    // Audit: reject batch overwriting another input in the same batch (even with overwrite=true).
    let mix_dir = dir.path().join("mix");
    std::fs::create_dir_all(&mix_dir).unwrap();
    let m1 = mix_dir.join("rep.tsv");
    let m2 = mix_dir.join("rep.csv");
    std::fs::write(&m1, "Nombre\tValor\nana\t1\n").unwrap();
    std::fs::write(&m2, "Nombre,Valor\nORIGINAL,2\n").unwrap();
    let clash = ws
        .run_recipe_batch(
            &[m1, m2.clone()],
            &mix_dir,
            &recipe,
            &BatchOptions {
                format: "csv".into(),
                bom: false,
                suffix: String::new(),
                overwrite: true,
            },
        )
        .unwrap();
    assert_eq!(clash.failed, 1);
    assert!(std::fs::read_to_string(&m2).unwrap().contains("ORIGINAL"));

    // Audit: reject symlink out_dir & empty regex pattern in validate_recipe.
    #[cfg(unix)]
    {
        let sym_out = dir.path().join("sym_out");
        std::os::unix::fs::symlink(&out_dir, &sym_out).unwrap();
        assert!(ws
            .run_recipe_batch(
                &[f2],
                &sym_out,
                &recipe,
                &BatchOptions {
                    format: "csv".into(),
                    bom: false,
                    suffix: "_sym".into(),
                    overwrite: true,
                },
            )
            .is_err());
    }
    let bad_re = Recipe {
        version: RECIPE_VERSION,
        name: "bad".into(),
        description: String::new(),
        steps: vec![RecipeStep::RegexExtract {
            column: "Nombre".into(),
            pattern: String::new(),
            group: 0,
            new_name: "Out".into(),
            fallback: String::new(),
        }],
    };
    let doc_id = ws
        .dispatch(Action::Open {
            path: Some(m2),
            format: Format::default(),
            replace: None,
        })
        .unwrap()["id"]
        .as_u64()
        .unwrap() as u32;
    assert!(ws
        .dispatch(Action::ValidateRecipe {
            id: doc_id,
            recipe: bad_re,
        })
        .is_err());
}
