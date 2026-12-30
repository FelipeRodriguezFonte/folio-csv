use super::*;
use std::collections::HashSet;

enum Scan {
    Invalid,
    Unordered,
    Matches(u64),
}

// A strict increase proves uniqueness. Keep just the last key from each input.
// If either stream goes backwards, restart with the external merge.
fn match_streams(
    mut next_a: impl FnMut(&mut Vec<u8>) -> Result<bool>,
    mut next_b: impl FnMut(&mut Vec<u8>) -> Result<bool>,
    job: &Job,
) -> Result<Scan> {
    let (mut a, mut b, mut prev_a, mut prev_b) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut has_a = next_a(&mut a)?;
    let mut has_b = next_b(&mut b)?;
    let mut matches = 0;
    let mut steps = 0u64;
    while has_a || has_b {
        if steps.is_multiple_of(2048) {
            job.check()?;
        }
        steps += 1;
        let take_a = has_a && (!has_b || a <= b);
        let take_b = has_b && (!has_a || b <= a);
        if take_a && take_b {
            matches += 1;
        }
        for (take, key, prev) in [(take_a, &mut a, &mut prev_a), (take_b, &mut b, &mut prev_b)] {
            if !take {
                continue;
            }
            if key.is_empty() || key == prev {
                return Ok(Scan::Invalid);
            }
            if key < prev {
                return Ok(Scan::Unordered);
            }
            std::mem::swap(key, prev);
        }
        if take_a {
            has_a = next_a(&mut a)?;
        }
        if take_b {
            has_b = next_b(&mut b)?;
        }
    }
    Ok(Scan::Matches(matches))
}

fn source<'a, 'd: 'a>(
    input: &'a mut Input<'d>,
) -> impl FnMut(&mut Vec<u8>) -> Result<bool> + 'a + use<'a, 'd> {
    let mut id = 0;
    let mut row = ByteRecord::new();
    move |key| {
        if id == input.total {
            return Ok(false);
        }
        input.read(id, true, &mut row)?;
        key.clear();
        let value = text(&row, 0);
        if !value.trim().is_empty() {
            key.extend_from_slice(value.as_bytes());
        }
        id += 1;
        Ok(true)
    }
}

fn sorted_source(mut merge: runs::Merge) -> impl FnMut(&mut Vec<u8>) -> Result<bool> {
    move |key| {
        let Some(row) = merge.peek() else {
            return Ok(false);
        };
        key.clear();
        let value = text(row, 0);
        if !value.trim().is_empty() {
            key.extend_from_slice(value.as_bytes());
        }
        merge.advance()?;
        Ok(true)
    }
}

fn candidate<'a>(a: &mut Input<'a>, b: &mut Input<'a>, job: &Job) -> Result<Scan> {
    // Reject low-cardinality columns before committing to a full sort.
    for input in [&mut *a, &mut *b] {
        let mut sample = HashSet::new();
        let mut bytes = 0;
        let mut row = ByteRecord::new();
        for id in 0..input.total.min(2048) {
            input.read(id, true, &mut row)?;
            let value = text(&row, 0);
            bytes += value.len();
            if bytes > 1024 * 1024 {
                break;
            }
            if value.trim().is_empty() || !sample.insert(value.to_owned()) {
                return Ok(Scan::Invalid);
            }
        }
        job.check()?;
    }
    if aligned::verify(a, b, job, false)?.is_some() {
        return Ok(Scan::Matches(a.total));
    }
    if permutation::detect(a, b, job)? {
        return Ok(Scan::Matches(a.total));
    }
    match match_streams(source(a), source(b), job)? {
        Scan::Unordered => {
            let left = runs::sorted(a, true, job, 0)?;
            let right = runs::sorted(b, true, job, a.total)?;
            match_streams(sorted_source(left), sorted_source(right), job)
        }
        other => Ok(other),
    }
}

impl Document {
    pub fn detect_diff_key(&self, other: &Document) -> Result<Option<usize>> {
        permutation::invalidate(self);
        let job = Job {
            a: self,
            b: other,
            token: self.generation.load(Relaxed),
            other_token: other.generation.load(Relaxed),
        };
        let mut a = Input::open(self)?;
        let mut b = Input::open(other)?;
        let size = a.total.max(b.total);
        // No key can meet the 80% overlap threshold for such different sizes.
        if size == 0 || a.total.min(b.total) < size - size / 5 {
            return Ok(None);
        }
        let mut pairs = Vec::new();
        let mut names = HashMap::new();
        for (j, name) in b.names.iter().enumerate() {
            names
                .entry(name.to_lowercase())
                .or_insert_with(VecDeque::new)
                .push_back(j);
        }
        for (i, name) in a.names.iter().enumerate() {
            if let Some(j) = names
                .get_mut(&name.to_lowercase())
                .and_then(VecDeque::pop_front)
            {
                let name = name.trim().to_lowercase();
                let rank = if name == "id" || name.starts_with("id_") || name.ends_with("_id") {
                    0
                } else if matches!(
                    name.as_str(),
                    "pedido" | "identificador" | "código" | "codigo" | "uuid" | "sku"
                ) {
                    1
                } else {
                    2
                };
                pairs.push((rank, i, j));
            }
        }
        pairs.sort_unstable();
        for (rank, i, j) in pairs.into_iter().take(12) {
            if rank == 2 && a.total != b.total {
                continue;
            }
            a.keys = vec![i];
            b.keys = vec![j];
            if let Scan::Matches(matches) = candidate(&mut a, &mut b, &job)? {
                if matches == size || (rank < 2 && matches >= size - size / 5) {
                    job.check()?;
                    self.check_source()?;
                    other.check_source()?;
                    return Ok(Some(i));
                }
            }
        }
        Ok(None)
    }
}
