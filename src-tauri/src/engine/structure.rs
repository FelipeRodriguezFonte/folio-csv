// Logical row numbers refer to the current document, before filtering or sorting.
// A span describes consecutive source IDs. Only insertions and deletions split it.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Span {
    start: u64,
    source: u64,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Slot {
    pub(super) key: usize,
    pub(super) column: Column,
    pub(super) initial: String,
}
#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct Layout {
    spans: Vec<Span>,
    inserted: HashMap<u64, Arc<BTreeMap<usize, String>>>,
    columns: Vec<Slot>,
    pub(super) original: u64,
    pub(super) total: u64,
    base_width: usize,
    next_row: u64,
    pub(super) next_col: usize,
}
impl Layout {
    pub(super) fn valid_snapshot(&self, rows: u64, width: usize, edits: &Edits) -> bool {
        let (max_row, max_col) = if self.live() {
            if self.next_col > isize::MAX as usize
                || self.next_row > i64::MAX as u64
                || self.original != rows
                || self.base_width != width
                || self.next_row < rows
                || self.next_col < width
                || self.total > self.next_row
                || self.columns.iter().any(|c| c.key >= self.next_col)
                || (self.total > 0 && self.spans.first().map(|s| s.start) != Some(0))
                || self.inserted.iter().any(|(r, v)| *r < rows || *r >= self.next_row
                    || v.keys().any(|k| *k >= self.next_col))
            {
                return false;
            }
            let mut keys = std::collections::HashSet::new();
            if self.columns.iter().any(|c| !keys.insert(c.key)) {
                return false;
            }
            let mut ranges = Vec::new();
            for (i, span) in self.spans.iter().enumerate() {
                let end = self.spans.get(i + 1).map_or(self.total, |s| s.start);
                if end <= span.start || end > self.total
                    || span.source.checked_add(end - span.start).is_none_or(|n| n > self.next_row)
                {
                    return false;
                }
                let stop = span.source + (end - span.start);
                if stop > rows
                    && (stop - span.source.max(rows) > self.inserted.len() as u64
                        || !(span.source.max(rows)..stop).all(|k| self.inserted.contains_key(&k)))
                {
                    return false;
                }
                ranges.push((span.source, stop));
            }
            ranges.sort_unstable();
            if ranges.windows(2).any(|w| w[0].1 > w[1].0) {
                return false;
            }
            (self.next_row, self.next_col)
        } else {
            if !self.spans.is_empty() || !self.inserted.is_empty() || self.original != 0
                || self.total != 0 || self.base_width != 0 || self.next_row != 0 || self.next_col != 0 {
                return false;
            }
            (rows, width)
        };
        edits.iter().all(|(r, values)| *r < max_row && values.keys().all(|k| *k < max_col))
    }

    pub(super) fn live(&self) -> bool {
        !self.columns.is_empty()
    }
    pub(super) fn width(&self, base: usize) -> usize {
        if self.live() {
            self.columns.len()
        } else {
            base
        }
    }
    pub(super) fn count(&self, base: u64) -> u64 {
        if self.live() {
            self.total
        } else {
            base
        }
    }
    pub(super) fn key(&self, col: usize) -> usize {
        self.columns.get(col).map_or(col, |c| c.key)
    }
    pub(super) fn default_at(&self, col: usize) -> Option<&[u8]> {
        self.columns
            .get(col)
            .filter(|s| s.key >= self.base_width)
            .map(|s| s.initial.as_bytes())
    }
    pub(super) fn has_inserted_override(&self, key: usize) -> bool {
        self.inserted.values().any(|row| row.contains_key(&key))
    }
    pub(super) fn metadata(&self) -> Vec<Column> {
        self.columns.iter().map(|s| s.column.clone()).collect()
    }
    pub(super) fn source(&self, id: u64) -> u64 {
        if !self.live() {
            return id;
        }
        let Some(index) = self.spans.partition_point(|s| s.start <= id).checked_sub(1) else {
            return id;
        };
        let span = &self.spans[index];
        span.source + (id - span.start)
    }
    pub(super) fn contiguous(&self, start: u64, end: u64) -> Option<u64> {
        if !self.live() {
            return Some(start);
        }
        let n = self.spans.partition_point(|s| s.start <= start);
        let s = self.spans.get(n.checked_sub(1)?)?;
        let first = s.source + (start - s.start);
        (first < self.original && self.spans.get(n).is_none_or(|next| next.start >= end))
            .then_some(first)
    }
    fn splice(&mut self, at: u64, source: u64, insert: bool) {
        let mut spans: Vec<Span> = Vec::with_capacity(self.spans.len() + 2);
        let mut push = |start: u64, source: u64| {
            if spans
                .last()
                .is_none_or(|p| p.source + (start - p.start) != source)
            {
                spans.push(Span { start, source });
            }
        };
        for s in &self.spans {
            if s.start < at {
                push(s.start, s.source);
            }
        }
        let resume = at + u64::from(!insert);
        if insert {
            push(at, source);
        }
        if resume < self.total {
            push(at + u64::from(insert), self.source(resume));
        }
        for s in &self.spans {
            if s.start > resume {
                push(if insert { s.start + 1 } else { s.start - 1 }, s.source);
            }
        }
        self.total = if insert {
            self.total + 1
        } else {
            self.total - 1
        };
        self.spans = spans;
    }
    /// Removes a sorted-ascending batch of `(logical_at, source)` rows in O(spans + R).
    fn remove_rows_batch(&mut self, rows: &[(u64, u64)]) {
        if rows.is_empty() {
            return;
        }
        let mut new_spans: Vec<Span> = Vec::with_capacity(self.spans.len() + rows.len().min(64));
        let mut push = |start: u64, source: u64| {
            if new_spans
                .last()
                .is_none_or(|p| p.source + (start - p.start) != source)
            {
                new_spans.push(Span { start, source });
            }
        };
        // Work in original coordinates. Emit only nonempty surviving ranges,
        // so a deletion at a span boundary never re-emits the deleted source.
        let mut removed = 0;
        for (i, span) in self.spans.iter().enumerate() {
            let end = self.spans.get(i + 1).map_or(self.total, |next| next.start);
            let mut cursor = span.start;
            while let Some(&(at, _)) = rows.get(removed) {
                if at >= end {
                    break;
                }
                debug_assert!(at >= cursor);
                if cursor < at {
                    push(cursor - removed as u64, span.source + (cursor - span.start));
                }
                cursor = at + 1;
                removed += 1;
            }
            if cursor < end {
                push(cursor - removed as u64, span.source + (cursor - span.start));
            }
        }
        debug_assert_eq!(removed, rows.len());
        self.total -= removed as u64;
        self.spans = new_spans;
    }
    /// Re-inserts a sorted-ascending batch of `(target_logical_at, source)` rows in O(spans + R).
    fn insert_rows_batch(&mut self, rows: &[(u64, u64)]) {
        if rows.is_empty() {
            return;
        }
        let mut new_spans: Vec<Span> = Vec::with_capacity(self.spans.len() + rows.len().min(64));
        let mut push = |start: u64, source: u64| {
            if new_spans
                .last()
                .is_none_or(|p| p.source + (start - p.start) != source)
            {
                new_spans.push(Span { start, source });
            }
        };
        let n_spans = self.spans.len();
        let mut si = 0usize;
        let mut added = 0u64;
        for (i, &(target, src)) in rows.iter().enumerate() {
            let need_old = target.saturating_sub(added);
            while si < n_spans && self.spans[si].start < need_old {
                let s = &self.spans[si];
                push(s.start + added, s.source);
                si += 1;
            }
            push(target, src);
            added += 1;
            if need_old < self.total
                && (si >= n_spans || self.spans[si].start > need_old)
                && rows.get(i + 1).is_none_or(|r| r.0 != target + 1)
            {
                let span = &self.spans[si - 1];
                push(target + 1, span.source + (need_old - span.start));
            }
        }
        while si < n_spans {
            let s = &self.spans[si];
            push(s.start + added, s.source);
            si += 1;
        }
        self.total += added;
        self.spans = new_spans;
    }
    pub(super) fn base_value<'a>(
        &'a self,
        raw: &'a ByteRecord,
        col: usize,
        source: u64,
    ) -> &'a [u8] {
        let Some(slot) = self.columns.get(col) else {
            return raw.get(col).unwrap_or_default();
        };
        if source >= self.original {
            if let Some(value) = self
                .inserted
                .get(&source)
                .and_then(|row| row.get(&slot.key))
            {
                return value.as_bytes();
            }
        }
        if slot.key >= self.base_width {
            slot.initial.as_bytes()
        } else {
            raw.get(slot.key).unwrap_or_default()
        }
    }
    pub(super) fn header(&self, header: &ByteRecord) -> ByteRecord {
        let mut result = ByteRecord::new();
        for slot in &self.columns {
            result.push_field(header.get(slot.key).unwrap_or(slot.column.name.as_bytes()));
        }
        result
    }
    pub(super) fn column_changed(&self) -> bool {
        self.live()
            && (self.columns.len() != self.base_width
                || self.columns.iter().enumerate().any(|(i, c)| i != c.key))
    }
    pub(super) fn is_numeric(&self, col: usize, base: &[Column]) -> bool {
        self.columns
            .get(col)
            .map(|s| &s.column)
            .or_else(|| base.get(col))
            .is_some_and(|c| c.kind == "number")
    }
}

// Store deltas, never a cloned file or a copy of a filtered list per undo step.
#[derive(Clone)]
pub(super) enum Mutation {
    Cells(Vec<Change>),
    Row {
        at: u64,
        source: u64,
        insert: bool,
        values: Arc<BTreeMap<usize, String>>,
    },
    // Pairs of (logical_row_id, source_id) sorted in strictly ascending logical_row_id order.
    RemoveRows(Vec<(u64, u64)>),
    Column {
        at: usize,
        slot: Slot,
        insert: bool,
    },
    Batch(Vec<Mutation>),
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Structure {
    AddRow {
        at: u64,
        #[serde(default)]
        values: Vec<String>,
    },
    RemoveRow {
        at: u64,
    },
    AddColumn {
        at: usize,
        name: String,
        #[serde(default)]
        initial: String,
    },
    RemoveColumn {
        at: usize,
    },
}

impl Document {
    pub(super) fn ensure_live_layout(&self, h: &mut History, ix: &Index) {
        if !h.layout.live() {
            let columns = self
                .base_columns(ix.width)
                .into_iter()
                .enumerate()
                .map(|(key, column)| Slot {
                    key,
                    column,
                    initial: String::new(),
                })
                .collect();
            h.layout = Arc::new(Layout {
                inserted: HashMap::new(),
                spans: if ix.total == 0 {
                    vec![]
                } else {
                    vec![Span {
                        start: 0,
                        source: 0,
                    }]
                },
                columns,
                original: ix.total,
                total: ix.total,
                base_width: ix.width,
                next_row: ix.total,
                next_col: ix.width,
            });
        }
    }

    pub fn structure(&self, action: Structure) -> Result<Info> {
        self.check_source()?;
        let mut h = self.history.lock().unwrap();
        let ix = self.index.read().unwrap();
        if !ix.ready || ix.error.is_some() {
            return Err("Espera a que termine la lectura del archivo.".into());
        }
        self.ensure_live_layout(&mut h, &ix);
        drop(ix);
        let l = Arc::make_mut(&mut h.layout);
        let mutation = match action {
            Structure::AddRow { at, values } => {
                if at > l.total || values.len() > l.columns.len() {
                    return Err("Posición o número de campos no válido.".into());
                }
                let source = l.next_row;
                l.next_row += 1;
                let values = values
                    .into_iter()
                    .enumerate()
                    .filter(|(i, v)| *v != l.columns[*i].initial)
                    .map(|(i, v)| (l.key(i), v))
                    .collect();
                Mutation::Row {
                    at,
                    source,
                    insert: true,
                    values: Arc::new(values),
                }
            }
            Structure::RemoveRow { at } => {
                if at >= l.total {
                    return Err("Fila no válida.".into());
                }
                Mutation::Row {
                    at,
                    source: l.source(at),
                    insert: false,
                    values: Arc::default(),
                }
            }
            Structure::AddColumn { at, name, initial } => {
                let name = name.trim().to_owned();
                if at > l.columns.len() || name.is_empty() {
                    return Err("Indica un nombre y una posición válidos.".into());
                }
                if l.columns
                    .iter()
                    .any(|s| s.column.name.to_lowercase() == name.to_lowercase())
                {
                    return Err("Ya hay una columna con ese nombre.".into());
                }
                let key = l.next_col;
                l.next_col += 1;
                let column = Column {
                    width: (name.chars().count() * 8 + 68).clamp(150, 340),
                    name,
                    kind: "text".into(),
                };
                Mutation::Column {
                    at,
                    slot: Slot {
                        key,
                        column,
                        initial,
                    },
                    insert: true,
                }
            }
            Structure::RemoveColumn { at } => {
                if l.columns.len() == 1 {
                    return Err("El archivo necesita al menos una columna.".into());
                }
                let slot = l.columns.get(at).ok_or("Columna no válida.")?.clone();
                Mutation::Column {
                    at,
                    slot,
                    insert: false,
                }
            }
        };
        self.apply_change(&mut h, &mutation, true)?;
        h.undo.push(mutation);
        h.redo.clear();
        drop(h);
        Ok(self.info())
    }

    pub(super) fn apply_change(
        &self,
        h: &mut History,
        change: &Mutation,
        forward: bool,
    ) -> Result<()> {
        self.check_source()?;
        let mut v = self.view.write().unwrap();
        // Invalidate readers without cancelling the recipe that owns this edit.
        self.generation.fetch_add(1, Relaxed);
        v.cache.clear();
        v.reusable = false;
        self.apply_mutation(h, &mut v, change, forward)?;
        v.duplicates = None;
        v.revision += 1;
        Ok(())
    }

    fn apply_mutation(
        &self,
        h: &mut History,
        v: &mut View,
        change: &Mutation,
        forward: bool,
    ) -> Result<()> {
        match change {
            Mutation::Batch(items) => {
                if forward {
                    for (i, item) in items.iter().enumerate() {
                        if let Err(e) = self.apply_mutation(h, v, item, true) {
                            for prev in items[..i].iter().rev() {
                                let _ = self.apply_mutation(h, v, prev, false);
                            }
                            return Err(e);
                        }
                    }
                } else {
                    for (rev_i, item) in items.iter().rev().enumerate() {
                        if let Err(e) = self.apply_mutation(h, v, item, false) {
                            let done_start = items.len() - rev_i;
                            for next in &items[done_start..] {
                                let _ = self.apply_mutation(h, v, next, true);
                            }
                            return Err(e);
                        }
                    }
                }
                return Ok(());
            }
            Mutation::Cells(changes) => {
                for c in changes {
                    h.apply(c, forward);
                }
                let unique_ids: std::collections::BTreeSet<u64> =
                    changes.iter().map(|c| c.id).collect();
                // All new keys are already visible. Binary search is valid only after
                // removing the whole batch from the previously sorted sequence.
                let batch = v.ids.is_some() && unique_ids.len() > 1;
                let before = if batch { v.ids.clone() } else { None };
                let res = if batch && unique_ids.len() > 256 {
                    self.rebuild_view(v, h)
                } else {
                    if batch && !v.sorts.is_empty() {
                        if let Some(ids) = &mut v.ids {
                            Arc::make_mut(ids).retain(|id| !unique_ids.contains(id));
                        }
                    }
                    unique_ids
                        .into_iter()
                        .try_for_each(|id| self.reposition(v, h, id))
                };
                if let Err(e) = res {
                    if batch {
                        v.ids = before;
                    }
                    for c in changes {
                        h.apply(c, !forward);
                    }
                    return Err(e);
                }
            }
            Mutation::Row {
                at,
                source,
                insert,
                values,
            } => {
                let adding = *insert == forward;
                if adding && *insert && !values.is_empty() {
                    Arc::make_mut(&mut h.layout)
                        .inserted
                        .insert(*source, values.clone());
                }
                Arc::make_mut(&mut h.layout).splice(*at, *source, adding);
                if let Some(ids) = v.ids.as_mut() {
                    let ids = Arc::make_mut(ids);
                    if !adding {
                        ids.retain(|&id| id != *at);
                    }
                    for id in ids.iter_mut().filter(|id| **id >= *at) {
                        if adding {
                            *id += 1;
                        } else {
                            *id -= 1;
                        }
                    }
                }
                if adding {
                    if let Err(e) = self.reposition(v, h, *at) {
                        Arc::make_mut(&mut h.layout).splice(*at, *source, false);
                        if *insert {
                            Arc::make_mut(&mut h.layout).inserted.remove(source);
                        }
                        if let Some(ids) = &mut v.ids {
                            for id in Arc::make_mut(ids).iter_mut().filter(|id| **id > *at) {
                                *id -= 1;
                            }
                        }
                        return Err(e);
                    }
                } else if *insert {
                    Arc::make_mut(&mut h.layout).inserted.remove(source);
                }
            }
            Mutation::RemoveRows(rows) => {
                let layout = Arc::make_mut(&mut h.layout);
                if forward {
                    layout.remove_rows_batch(rows);
                } else {
                    layout.insert_rows_batch(rows);
                }
                if v.ids.is_some() {
                    if v.filter.is_some() || !v.sorts.is_empty() {
                        if let Err(e) = self.rebuild_view(v, h) {
                            let layout = Arc::make_mut(&mut h.layout);
                            if forward {
                                layout.insert_rows_batch(rows);
                            } else {
                                layout.remove_rows_batch(rows);
                            }
                            return Err(e);
                        }
                    } else {
                        v.ids = None;
                        v.execution = None;
                    }
                }
            }
            Mutation::Column { at, slot, insert } => {
                let adding = *insert == forward;
                let layout = Arc::make_mut(&mut h.layout);
                if adding {
                    layout.columns.insert(*at, slot.clone());
                } else {
                    layout.columns.remove(*at);
                }
                v.remap_columns(*at, adding, layout.columns.len());
            }
        }
        if !matches!(change, Mutation::Cells(_)) {
            if forward {
                h.structural += 1;
            } else {
                h.structural -= 1;
            }
        }
        Ok(())
    }

    fn rebuild_view(&self, view: &mut View, h: &History) -> Result<()> {
        let total = h.layout.count(self.index.read().unwrap().total);
        let mut r = self.new_reader()?;
        let mut row = ByteRecord::new();
        let mut next = None;
        let mut ids = Vec::new();
        let mut keys = Vec::new();
        for id in 0..total {
            self.read_logical(&mut r, &mut next, id, &mut row, &h.layout, &h.edits)?;
            if view.filter.as_ref().is_some_and(|f| !f.matches(&row)) {
                continue;
            }
            if !view.sorts.is_empty() {
                keys.push(self.sort_key(&row, id, &view.sorts, &h.layout));
            } else {
                ids.push(id);
            }
        }
        if !view.sorts.is_empty() {
            keys.sort_unstable();
            ids = keys.into_iter().map(|k| k.id).collect();
        }
        view.ids = Some(Arc::new(ids));
        Ok(())
    }
}
impl View {
    fn remap_columns(&mut self, at: usize, adding: bool, width: usize) {
        let mut sorts = self.sorts.clone();
        let mut sorts_valid = true;
        for col in sorts.iter_mut().map(|s| &mut s.column) {
            if !adding && *col == at {
                sorts_valid = false;
                break;
            }
            if *col >= at {
                *col = if adding { *col + 1 } else { *col - 1 };
            }
        }
        let Some(mut q) = self.query.clone() else {
            if sorts_valid {
                self.sorts = sorts;
            } else {
                self.sorts.clear();
                self.ids = None;
                self.execution = None;
            }
            return;
        };
        let mut valid = sorts_valid && q.search.is_empty();
        for col in q
            .groups
            .iter_mut()
            .flat_map(|g| &mut g.rules)
            .map(|r| &mut r.column)
        {
            if !adding && *col == at {
                valid = false;
                break;
            }
            if *col >= at {
                *col = if adding { *col + 1 } else { *col - 1 };
            }
        }
        if valid {
            if let Ok(filter) = filter::compile(&q, width) {
                self.filter = Some(filter);
                self.query = Some(q);
                self.sorts = sorts;
                return;
            }
        }
        self.filter = None;
        self.query = None;
        self.sorts.clear();
        self.ids = None;
        self.execution = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integrity_every_batch_on_fragmented_layout_round_trips() {
        let original = [0, 1, 10, 2, 3, 7, 8, 11, 9];
        let mut base = Layout::default();
        base.columns.push(Slot {
            key: 0,
            column: Column {
                name: "id".into(),
                kind: "text".into(),
                width: 10,
            },
            initial: String::new(),
        });
        for &source in &original {
            base.splice(base.total, source, true);
        }
        let check = |layout: &Layout, expected: &[u64]| {
            assert_eq!(layout.total as usize, expected.len());
            assert_eq!(
                layout.spans.first().map(|s| s.start),
                expected.first().map(|_| 0)
            );
            assert!(layout.spans.windows(2).all(|w| w[0].start < w[1].start));
            assert!(layout.spans.iter().all(|s| s.start < layout.total));
            let actual: Vec<_> = (0..layout.total).map(|id| layout.source(id)).collect();
            assert_eq!(actual, expected);
        };
        for mask in 0..(1 << original.len()) {
            let mut layout = base.clone();
            let mut removed = Vec::new();
            let mut kept = Vec::new();
            for (i, &source) in original.iter().enumerate() {
                if mask & (1 << i) != 0 {
                    removed.push((i as u64, source));
                } else {
                    kept.push(source);
                }
            }
            layout.remove_rows_batch(&removed);
            check(&layout, &kept);
            layout.insert_rows_batch(&removed);
            check(&layout, &original);
            layout.remove_rows_batch(&removed);
            check(&layout, &kept);
        }
    }
}
