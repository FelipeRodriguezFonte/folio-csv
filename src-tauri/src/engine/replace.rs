// Atomic, single-pass find-and-replace over the whole file or active view.
// Produces one undoable `Mutation::Cells` delta with an explicit memory cap.
use super::*;
use regex::Regex;
use std::collections::BTreeSet;

pub(super) const REPLACE_CELL_CAP: usize = 200_000;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReplaceRequest {
    pub find: String,
    pub replace: String,
    pub column: Option<usize>,
    pub case_sensitive: bool,
    pub regex: bool,
    pub filtered_only: bool,
    pub dry_run: bool,
}

#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ReplaceResult {
    pub matches: u64,
    pub cells: u64,
    pub rows: u64,
    pub capped: bool,
    pub status: Option<Status>,
}

impl Document {
    pub fn replace_all(&self, req: ReplaceRequest) -> Result<ReplaceResult> {
        if req.find.is_empty() {
            return Err("Escribe el texto que quieres buscar.".into());
        }
        let token = self.start();
        let (total, width, layout, edits, ids, start_rev) = {
            let h = self.history.lock().unwrap();
            let (total, width) = self.ready(&h)?;
            let v = self.view.read().unwrap();
            (
                total,
                width,
                h.layout.clone(),
                h.edits.clone(),
                v.ids.clone(),
                v.revision,
            )
        };
        if req.column.is_some_and(|c| c >= width) {
            return Err("Columna no válida.".into());
        }
        self.check_source()?;
        let pattern = if req.regex {
            req.find.clone()
        } else {
            regex::escape(&req.find)
        };
        let compiled = if req.case_sensitive {
            pattern
        } else {
            format!("(?i){pattern}")
        };
        let re = Regex::new(&compiled).map_err(|e| format!("Expresión regular no válida: {e}"))?;

        let scoped_ids = if req.filtered_only { ids } else { None };
        let len = scoped_ids.as_ref().map_or(total, |v| v.len() as u64);
        let col_start = req.column.unwrap_or(0);
        let col_end = req.column.map_or(width, |c| c + 1);

        let mut reader = self.new_reader()?;
        let mut row = ByteRecord::new();
        let mut next = None;
        let mut matches = 0u64;
        let mut cells = 0u64;
        let mut touched_rows = BTreeSet::new();
        let mut changes = Vec::new();
        let mut capped = false;

        for k in 0..len {
            if k.is_multiple_of(4096) {
                self.active(token)?;
                self.work.store(
                    (u128::from(k) * u128::from(total) / u128::from(len.max(1))) as u64,
                    Relaxed,
                );
            }
            let id = scoped_ids.as_ref().map_or(k, |v| v[k as usize]);
            self.read_logical(&mut reader, &mut next, id, &mut row, &layout, &edits)?;
            let source = layout.source(id);
            for col in col_start..col_end {
                let current = text(&row, col);
                let count = re.find_iter(current).count() as u64;
                if count == 0 {
                    continue;
                }
                let replaced = if req.regex {
                    re.replace_all(current, req.replace.as_str()).into_owned()
                } else {
                    // Use NoExpand so literal "$1" / "$0" in plain replacement text
                    // is never interpreted as a regex capture group.
                    re.replace_all(current, regex::NoExpand(&req.replace))
                        .into_owned()
                };
                if replaced == current {
                    continue;
                }
                matches += count;
                cells += 1;
                touched_rows.insert(id);
                if cells > REPLACE_CELL_CAP as u64 {
                    capped = true;
                    break;
                }
                if !req.dry_run {
                    let key = layout.key(col);
                    let before = edits.get(&source).and_then(|m| m.get(&key)).cloned();
                    let base = layout.base_value(&row, col, source);
                    // Wait: row is already materialized; only keep `after` when different from base.
                    // Check exact base directly from edits when overriding an already-edited cell.
                    let after = if before.is_none() && replaced.as_bytes() == base {
                        None
                    } else {
                        Some(replaced)
                    };
                    if before != after {
                        changes.push(Change {
                            id,
                            source,
                            column: key,
                            before,
                            after,
                        });
                    }
                }
            }
            if capped {
                break;
            }
        }
        self.active(token)?;
        self.work.store(total, Relaxed);

        if req.dry_run {
            return Ok(ReplaceResult {
                matches,
                cells: cells.min(REPLACE_CELL_CAP as u64),
                rows: touched_rows.len() as u64,
                capped,
                status: None,
            });
        }
        if capped {
            return Err(format!(
                "El reemplazo supera el límite de {} celdas en memoria. Filtra primero la tabla para acotarlo.",
                REPLACE_CELL_CAP
            ));
        }
        if changes.is_empty() {
            return Ok(ReplaceResult {
                matches,
                cells: 0,
                rows: 0,
                capped: false,
                status: Some(self.status()),
            });
        }

        let mut h = self.history.lock().unwrap();
        if self.view.read().unwrap().revision != start_rev {
            return Err(
                "El archivo o la vista cambió durante el reemplazo. Vuelve a intentarlo.".into(),
            );
        }
        // Recompute `after` accurately against the unmaterialized raw base for edited cells
        // so reverting a cell back to its original value clears the edit marker.
        let mut raw_reader = self.new_reader()?;
        let mut raw_row = ByteRecord::new();
        let mut raw_next = None;
        for c in &mut changes {
            if c.before.is_some() {
                let col_pos = (0..width).find(|&i| h.layout.key(i) == c.column);
                if let Some(col_pos) = col_pos {
                    let is_virtual = h.layout.live() && c.source >= h.layout.original;
                    if is_virtual {
                        raw_row.clear();
                    } else {
                        self.record(&mut raw_reader, &mut raw_next, c.source, &mut raw_row)?;
                    }
                    let base = h.layout.base_value(&raw_row, col_pos, c.source);
                    if c.after.as_deref().map(str::as_bytes) == Some(base) {
                        c.after = None;
                    }
                }
            }
        }
        changes.retain(|c| c.before != c.after);
        if changes.is_empty() {
            drop(h);
            return Ok(ReplaceResult {
                matches,
                cells: 0,
                rows: 0,
                capped: false,
                status: Some(self.status()),
            });
        }
        let final_cells = changes.len() as u64;
        let final_rows = changes
            .iter()
            .map(|c| c.id)
            .collect::<BTreeSet<_>>()
            .len() as u64;
        let mutation = Mutation::Cells(changes);
        self.apply_change(&mut h, &mutation, true)?;
        h.undo.push(mutation);
        h.redo.clear();
        drop(h);
        Ok(ReplaceResult {
            matches,
            cells: final_cells,
            rows: final_rows,
            capped: false,
            status: Some(self.status()),
        })
    }
}
