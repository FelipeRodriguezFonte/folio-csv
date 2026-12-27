// Streaming JSON (array of objects, API wrappers, single object) and JSON Lines
// (NDJSON) reader, bounded-depth flattener (max 3 levels), and typed JSON exporter.
use super::*;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::io::{BufRead, BufReader};

pub(super) const MAX_FLATTEN_DEPTH: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum JsonKind {
    Array,
    Root,
    Lines,
}

impl JsonKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Array => "json",
            Self::Root => "json_root",
            Self::Lines => "jsonl",
        }
    }
    pub(super) fn from_label(s: &str) -> Option<Self> {
        match s {
            "json" => Some(Self::Array),
            "json_root" => Some(Self::Root),
            "jsonl" | "ndjson" => Some(Self::Lines),
            _ => None,
        }
    }
}

pub(super) fn detect_json(
    path: Option<&Path>,
    bytes: &[u8],
    format: &Format,
    encoding: Encoding,
) -> Option<JsonKind> {
    if let Some(kind) = format.kind.as_deref() {
        return JsonKind::from_label(kind);
    }
    let decoded;
    let bytes =
        if encoding.is_latin() && matches!(trim_ascii_start(bytes).first(), Some(b'{' | b'[')) {
            decoded = WINDOWS_1252.decode_without_bom_handling(bytes).0;
            decoded.as_bytes()
        } else {
            bytes
        };
    let slice = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let trimmed = trim_ascii_start(slice);
    let ext = path
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    let has_json_ext = matches!(ext.as_deref(), Some("json" | "jsonl" | "ndjson"));

    let first = *trimmed.first()?;
    if first != b'[' && first != b'{' {
        return None;
    }
    if matches!(ext.as_deref(), Some("jsonl" | "ndjson")) {
        return Some(JsonKind::Lines);
    }
    if first == b'[' {
        let inner = trim_ascii_start(&trimmed[1..]);
        if inner.is_empty() {
            return has_json_ext.then_some(JsonKind::Array);
        }
        // Avoid treating CSV headers like `[ID];Nombre` as JSON.
        if matches!(inner[0], b'{' | b']' | b'"' | b'[' | b'-' | b't' | b'f' | b'n')
            || inner[0].is_ascii_digit()
        {
            if inner[0] == b']' {
                return Some(JsonKind::Array);
            }
            let mut probe = Vec::new();
            let ok = stream_array_prefix(trimmed, 1, |v| {
                probe.push(v);
                Ok(())
            })
            .is_ok();
            if ok && !probe.is_empty() {
                return Some(JsonKind::Array);
            }
            if has_json_ext {
                return Some(JsonKind::Array);
            }
        }
        return None;
    }

    // Starts with `{`: distinguish NDJSON (multiple root values) vs single JSON object/wrapper.
    let mut stream = serde_json::Deserializer::from_slice(trimmed).into_iter::<Value>();
    match stream.next() {
        Some(Ok(Value::Object(_))) => {
            let consumed = stream.byte_offset();
            let rest = trim_ascii_start(&trimmed[consumed..]);
            if rest.first() == Some(&b'{') {
                return Some(JsonKind::Lines);
            }
            if rest.is_empty() || has_json_ext {
                return Some(JsonKind::Array);
            }
            None
        }
        Some(Err(_)) => {
            // Possibly a large root object/wrapper truncated at the 128 KiB sample boundary.
            if has_json_ext || looks_like_json_object_prefix(trimmed) {
                return Some(JsonKind::Array);
            }
            None
        }
        _ => None,
    }
}

fn looks_like_json_object_prefix(trimmed: &[u8]) -> bool {
    let inner = trim_ascii_start(trimmed.strip_prefix(b"{").unwrap_or_default());
    if inner.first() != Some(&b'"') {
        return false;
    }
    // Check `"key":` pattern inside the first 256 bytes.
    let mut i = 1;
    let mut escaped = false;
    while i < inner.len().min(256) {
        let b = inner[i];
        if escaped {
            escaped = false;
        } else if b == b'\\' {
            escaped = true;
        } else if b == b'"' {
            let after = trim_ascii_start(&inner[i + 1..]);
            return after.first() == Some(&b':');
        }
        i += 1;
    }
    false
}

fn trim_ascii_start(mut b: &[u8]) -> &[u8] {
    while let Some(&first) = b.first() {
        if first.is_ascii_whitespace() {
            b = &b[1..];
        } else {
            break;
        }
    }
    b
}

pub(super) fn flatten_record(value: &Value, flatten: bool) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let max_depth = if flatten { MAX_FLATTEN_DEPTH } else { 1 };
    flatten_into(value, "", 0, max_depth, &mut out);
    out
}

fn flatten_into(
    value: &Value,
    prefix: &str,
    depth: usize,
    max_depth: usize,
    out: &mut BTreeMap<String, String>,
) {
    match value {
        Value::Object(map) => {
            if map.is_empty() {
                if !prefix.is_empty() {
                    out.insert(prefix.to_owned(), "{}".into());
                }
            } else if depth < max_depth {
                for (k, v) in map {
                    // Escape path components before joining, even when a literal
                    // dotted key and its nested counterpart occur in different rows.
                    let component = if k.is_empty() {
                        r"\0".to_owned()
                    } else {
                        k.replace('\\', r"\\").replace('.', r"\.")
                    };
                    let key = if prefix.is_empty() {
                        component
                    } else {
                        format!("{prefix}.{component}")
                    };
                    flatten_into(v, &key, depth + 1, max_depth, out);
                }
            } else {
                out.insert(
                    prefix.to_owned(),
                    serde_json::to_string(value).unwrap_or_default(),
                );
            }
        }
        _ => {
            let key = if prefix.is_empty() {
                "valor".to_owned()
            } else {
                prefix.to_owned()
            };
            out.insert(key, value_to_cell(value));
        }
    }
}

// Keep familiar names (including literal dots) when they identify a single
// path. If two paths would become identical, retain the escaped schema.
fn display_columns(columns: &[String]) -> std::borrow::Cow<'_, [String]> {
    if !columns.iter().any(|name| name.contains('\\')) {
        return std::borrow::Cow::Borrowed(columns);
    }
    let names: Vec<_> = columns
        .iter()
        .map(|name| {
            let mut chars = name.chars().peekable();
            let mut shown = String::new();
            while let Some(c) = chars.next() {
                if c == '\\' && matches!(chars.peek(), Some('.' | '\\')) {
                    shown.push(chars.next().unwrap());
                } else {
                    shown.push(c);
                }
            }
            shown
        })
        .collect();
    if names.iter().collect::<HashSet<_>>().len() == columns.len() {
        std::borrow::Cow::Owned(names)
    } else {
        std::borrow::Cow::Borrowed(columns)
    }
}

fn value_to_cell(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(_) | Value::Object(_) => serde_json::to_string(value).unwrap_or_default(),
    }
}

// Parse a table cell back into a typed JSON value when exporting to JSON/JSONL.
// Preserves leading-zero codes (e.g. "08001") and non-RFC numbers as strings,
// and restores valid JSON objects/arrays without double-encoding.
pub(super) fn cell_to_json_value(raw: &str) -> Value {
    if raw.is_empty() {
        return Value::Null;
    }
    if raw == "true" {
        return Value::Bool(true);
    }
    if raw == "false" {
        return Value::Bool(false);
    }
    if is_rfc_json_number(raw) {
        if let Ok(n) = raw.parse::<i64>() {
            return Value::Number(n.into());
        }
        if let Ok(n) = raw.parse::<u64>() {
            return Value::Number(n.into());
        }
        if !raw.contains(['.', 'e', 'E']) {
            return Value::String(raw.to_owned());
        }
        if let Ok(f) = raw.parse::<f64>() {
            if let Some(n) = serde_json::Number::from_f64(f) {
                return Value::Number(n);
            }
        }
    }
    if (raw.starts_with('{') && raw.ends_with('}'))
        || (raw.starts_with('[') && raw.ends_with(']'))
    {
        if let Ok(parsed) = serde_json::from_str::<Value>(raw) {
            return parsed;
        }
    }
    Value::String(raw.to_owned())
}

fn is_rfc_json_number(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    if b.get(i) == Some(&b'-') {
        i += 1;
    }
    let Some(&first) = b.get(i) else {
        return false;
    };
    if first == b'0' {
        i += 1;
    } else if first.is_ascii_digit() {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    } else {
        return false;
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    i == b.len()
}

// Streaming helpers for preview (bounded 128 KiB prefix) and full transcode.
fn read_json_value_slice(slice: &[u8]) -> Result<(Value, usize)> {
    let mut stream = serde_json::Deserializer::from_slice(slice).into_iter::<Value>();
    let Some(res) = stream.next() else {
        return Err("JSON vacío.".into());
    };
    let val = res.map_err(|e| format!("JSON no válido: {e}"))?;
    Ok((val, stream.byte_offset()))
}

fn stream_array_prefix(
    bytes: &[u8],
    limit: usize,
    mut on_item: impl FnMut(Value) -> Result<()>,
) -> Result<bool> {
    let mut slice = trim_ascii_start(bytes);
    if !slice.starts_with(b"[") {
        return Err("Se esperaba '[' al inicio del array JSON.".into());
    }
    slice = &slice[1..];
    let mut count = 0usize;
    loop {
        slice = trim_ascii_start(slice);
        let Some(&next) = slice.first() else {
            return Ok(true); // Truncated before closing `]`
        };
        if next == b']' {
            return Ok(false);
        }
        if count > 0 {
            if next != b',' {
                return Err("JSON no válido: se esperaba ',' o ']' en el array.".into());
            }
            slice = trim_ascii_start(&slice[1..]);
            if slice.is_empty() {
                return Ok(true);
            }
        }
        let Ok((value, consumed)) = read_json_value_slice(slice) else {
            return Ok(true);
        };
        slice = &slice[consumed..];
        on_item(value)?;
        count += 1;
        if count >= limit {
            return Ok(false);
        }
    }
}

fn stream_root_object_or_wrapper_prefix(
    bytes: &[u8],
    limit: usize,
    mut on_item: impl FnMut(Value) -> Result<()>,
) -> Result<bool> {
    let mut slice = trim_ascii_start(bytes);
    if !slice.starts_with(b"{") {
        return Err("Se esperaba '{' al inicio del objeto JSON.".into());
    }
    slice = &slice[1..];
    let mut root = Map::new();
    let mut first_field = true;
    loop {
        slice = trim_ascii_start(slice);
        let Some(&next) = slice.first() else {
            return Ok(true);
        };
        if next == b'}' {
            if root.is_empty() {
                return Err("El objeto JSON está vacío.".into());
            }
            on_item(Value::Object(root))?;
            return Ok(false);
        }
        if !first_field {
            if next != b',' {
                return Err("JSON no válido: se esperaba ',' o '}' en el objeto.".into());
            }
            slice = trim_ascii_start(&slice[1..]);
        }
        first_field = false;
        let Ok((key_val, consumed)) = read_json_value_slice(slice) else {
            return Ok(true);
        };
        let Value::String(key) = key_val else {
            return Err("JSON no válido: la clave del objeto debe ser texto.".into());
        };
        slice = trim_ascii_start(&slice[consumed..]);
        if !slice.starts_with(b":") {
            return Ok(true);
        }
        slice = trim_ascii_start(&slice[1..]);
        let Some(&val_start) = slice.first() else {
            return Ok(true);
        };
        if val_start == b'[' {
            let mut arr_slice = &slice[1..];
            let mut buffered = Vec::new();
            let mut is_object_array = false;
            let mut saw_any = false;
            let mut emitted = 0usize;
            let mut count = 0usize;
            let mut incomplete = false;
            loop {
                arr_slice = trim_ascii_start(arr_slice);
                let Some(&b) = arr_slice.first() else {
                    incomplete = true;
                    break;
                };
                if b == b']' {
                    arr_slice = &arr_slice[1..];
                    break;
                }
                if count > 0 {
                    if b != b',' {
                        incomplete = true;
                        break;
                    }
                    arr_slice = trim_ascii_start(&arr_slice[1..]);
                    if arr_slice.is_empty() {
                        incomplete = true;
                        break;
                    }
                }
                let Ok((item, used)) = read_json_value_slice(arr_slice) else {
                    incomplete = true;
                    break;
                };
                arr_slice = &arr_slice[used..];
                if !saw_any {
                    saw_any = true;
                    is_object_array = item.is_object();
                }
                if is_object_array {
                    on_item(item)?;
                    emitted += 1;
                } else {
                    buffered.push(item);
                }
                count += 1;
                if is_object_array && count >= limit {
                    break;
                }
            }
            if is_object_array {
                // If we stopped at `limit` before `]`, let caller know sample may be truncated.
                return Ok(incomplete || emitted == 0);
            }
            if incomplete {
                return Ok(true);
            }
            slice = arr_slice;
            root.insert(key, Value::Array(buffered));
        } else {
            let Ok((value, consumed)) = read_json_value_slice(slice) else {
                return Ok(true);
            };
            slice = &slice[consumed..];
            root.insert(key, value);
        }
    }
}

fn stream_json_prefix(
    bytes: &[u8],
    kind: JsonKind,
    limit: usize,
    mut on_item: impl FnMut(Value) -> Result<()>,
) -> Result<bool> {
    // Only the last code point may be incomplete at the sample boundary.
    let bytes = match std::str::from_utf8(bytes) {
        Err(e) if e.error_len().is_none() => &bytes[..e.valid_up_to()],
        _ => bytes,
    };
    let slice = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    match kind {
        JsonKind::Root => match serde_json::from_slice::<Value>(slice) {
            Ok(v @ Value::Object(_)) => {
                on_item(v)?;
                Ok(false)
            }
            Ok(_) => Err("Se esperaba un objeto JSON en la raíz.".into()),
            Err(e) if e.is_eof() => Ok(true),
            Err(e) => Err(format!("JSON no válido: {e}")),
        },
        JsonKind::Lines => {
            let mut cursor = std::io::Cursor::new(slice);
            let mut line = String::new();
            let mut count = 0usize;
            loop {
                line.clear();
                let n = cursor.read_line(&mut line).map_err(err)?;
                if n == 0 {
                    return Ok(false);
                }
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(trimmed) {
                    Ok(v) => {
                        on_item(v)?;
                        count += 1;
                        if count >= limit {
                            return Ok(false);
                        }
                    }
                    Err(e) => {
                        if !line.ends_with('\n') {
                            return Ok(true);
                        }
                        return Err(format!("Línea JSON no válida: {e}"));
                    }
                }
            }
        }
        JsonKind::Array => {
            let trimmed = trim_ascii_start(slice);
            let Some(&first) = trimmed.first() else {
                return Err("El archivo está vacío.".into());
            };
            if first == b'[' {
                return stream_array_prefix(trimmed, limit, on_item);
            }
            if first != b'{' {
                return Err("El archivo JSON debe contener un array de objetos o un objeto.".into());
            }
            stream_root_object_or_wrapper_prefix(trimmed, limit, on_item)
        }
    }
}

// Single-invocation serde Visitor for full streaming transcode (zero byte loss).
struct RecordStreamSeed<'a> {
    on_item: &'a mut dyn FnMut(Value) -> Result<()>,
}

impl<'de> serde::de::DeserializeSeed<'de> for RecordStreamSeed<'_> {
    type Value = ();

    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<(), D::Error> {
        deserializer.deserialize_any(RecordStreamVisitor {
            on_item: self.on_item,
        })
    }
}

struct RecordStreamVisitor<'a> {
    on_item: &'a mut dyn FnMut(Value) -> Result<()>,
}

impl<'de> serde::de::Visitor<'de> for RecordStreamVisitor<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a JSON array of objects, a wrapper object, or a JSON object")
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<(), A::Error> {
        while let Some(item) = seq.next_element::<Value>()? {
            (self.on_item)(item).map_err(serde::de::Error::custom)?;
        }
        Ok(())
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<(), A::Error> {
        let mut root = Map::new();
        let mut unwrapped = false;
        while let Some(key) = map.next_key::<String>()? {
            if unwrapped {
                let _ = map.next_value::<serde::de::IgnoredAny>()?;
                continue;
            }
            struct FieldValue {
                first_object: bool,
                items: Vec<Value>,
                other: Option<Value>,
            }
            struct FieldVisitor<'b> {
                on_item: &'b mut dyn FnMut(Value) -> Result<()>,
            }
            impl<'de> serde::de::Visitor<'de> for FieldVisitor<'_> {
                type Value = FieldValue;

                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a JSON value")
                }

                fn visit_seq<S: serde::de::SeqAccess<'de>>(
                    self,
                    mut seq: S,
                ) -> std::result::Result<FieldValue, S::Error> {
                    let Some(first) = seq.next_element::<Value>()? else {
                        return Ok(FieldValue {
                            first_object: false,
                            items: Vec::new(),
                            other: Some(Value::Array(Vec::new())),
                        });
                    };
                    if first.is_object() {
                        (self.on_item)(first).map_err(serde::de::Error::custom)?;
                        while let Some(item) = seq.next_element::<Value>()? {
                            (self.on_item)(item).map_err(serde::de::Error::custom)?;
                        }
                        Ok(FieldValue {
                            first_object: true,
                            items: Vec::new(),
                            other: None,
                        })
                    } else {
                        let mut items = vec![first];
                        while let Some(item) = seq.next_element::<Value>()? {
                            items.push(item);
                        }
                        Ok(FieldValue {
                            first_object: false,
                            items,
                            other: None,
                        })
                    }
                }

                fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<FieldValue, E> {
                    Ok(FieldValue { first_object: false, items: Vec::new(), other: Some(Value::Bool(v)) })
                }
                fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<FieldValue, E> {
                    Ok(FieldValue { first_object: false, items: Vec::new(), other: Some(Value::Number(v.into())) })
                }
                fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<FieldValue, E> {
                    Ok(FieldValue { first_object: false, items: Vec::new(), other: Some(Value::Number(v.into())) })
                }
                fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<FieldValue, E> {
                    Ok(FieldValue {
                        first_object: false,
                        items: Vec::new(),
                        other: Some(serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number)),
                    })
                }
                fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<FieldValue, E> {
                    Ok(FieldValue { first_object: false, items: Vec::new(), other: Some(Value::String(v.to_owned())) })
                }
                fn visit_string<E: serde::de::Error>(self, v: String) -> std::result::Result<FieldValue, E> {
                    Ok(FieldValue { first_object: false, items: Vec::new(), other: Some(Value::String(v)) })
                }
                fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<FieldValue, E> {
                    Ok(FieldValue { first_object: false, items: Vec::new(), other: Some(Value::Null) })
                }
                fn visit_none<E: serde::de::Error>(self) -> std::result::Result<FieldValue, E> {
                    Ok(FieldValue { first_object: false, items: Vec::new(), other: Some(Value::Null) })
                }
                fn visit_map<M: serde::de::MapAccess<'de>>(
                    self,
                    m: M,
                ) -> std::result::Result<FieldValue, M::Error> {
                    let obj = serde::de::value::MapAccessDeserializer::new(m);
                    let v = <Value as serde::Deserialize>::deserialize(obj)?;
                    Ok(FieldValue { first_object: false, items: Vec::new(), other: Some(v) })
                }
            }
            struct FieldSeed<'b> {
                on_item: &'b mut dyn FnMut(Value) -> Result<()>,
            }
            impl<'de> serde::de::DeserializeSeed<'de> for FieldSeed<'_> {
                type Value = FieldValue;
                fn deserialize<D: serde::Deserializer<'de>>(
                    self,
                    d: D,
                ) -> std::result::Result<FieldValue, D::Error> {
                    d.deserialize_any(FieldVisitor { on_item: self.on_item })
                }
            }

            let field = map.next_value_seed(FieldSeed { on_item: self.on_item })?;
            if field.first_object {
                unwrapped = true;
            } else if let Some(v) = field.other {
                root.insert(key, v);
            } else {
                root.insert(key, Value::Array(field.items));
            }
        }
        if !unwrapped && !root.is_empty() {
            (self.on_item)(Value::Object(root)).map_err(serde::de::Error::custom)?;
        }
        Ok(())
    }
}

fn stream_json<R: BufRead>(
    r: &mut R,
    kind: JsonKind,
    mut on_item: impl FnMut(Value) -> Result<()>,
) -> Result<()> {
    let buf = r.fill_buf().map_err(err)?;
    if buf.starts_with(b"\xef\xbb\xbf") {
        r.consume(3);
    }
    match kind {
        JsonKind::Root => {
            let value: Value =
                serde_json::from_reader(r).map_err(|e| format!("JSON no válido: {e}"))?;
            if !value.is_object() {
                return Err("Se esperaba un objeto JSON en la raíz.".into());
            }
            on_item(value)
        }
        JsonKind::Lines => {
            let mut line = String::new();
            loop {
                line.clear();
                let n = r.read_line(&mut line).map_err(err)?;
                if n == 0 {
                    return Ok(());
                }
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let v = serde_json::from_str::<Value>(trimmed)
                    .map_err(|e| format!("Línea JSON no válida: {e}"))?;
                on_item(v)?;
            }
        }
        JsonKind::Array => {
            let mut de = serde_json::Deserializer::from_reader(r);
            use serde::de::DeserializeSeed;
            RecordStreamSeed {
                on_item: &mut on_item,
            }
            .deserialize(&mut de)
            .and_then(|_| de.end())
            .map_err(|e| format!("JSON no válido: {e}"))?;
            Ok(())
        }
    }
}

pub(super) fn preview_json(
    bytes: &[u8],
    kind: JsonKind,
    encoding: Encoding,
    format: &Format,
    more: bool,
) -> Result<Preview> {
    const ROWS: usize = 6;
    const COLUMNS: usize = 48;
    const CELL: usize = 180;
    let flatten = format.flatten.unwrap_or(true);
    let mut records = Vec::new();
    let mut col_names = Vec::new();
    let mut seen = HashSet::new();
    let decoded;
    let bytes = if encoding.is_latin() {
        decoded = WINDOWS_1252.decode_without_bom_handling(bytes).0;
        decoded.as_bytes()
    } else {
        bytes
    };
    let mut collect = |val| {
        if records.len() >= ROWS {
            return Ok(());
        }
        let flat = flatten_record(&val, flatten);
        for k in flat.keys() {
            if seen.insert(k.clone()) {
                col_names.push(k.clone());
            }
        }
        records.push(flat);
        Ok(())
    };
    let incomplete = if more {
        stream_json_prefix(bytes, kind, ROWS, collect)?
    } else {
        stream_json(&mut std::io::Cursor::new(bytes), kind, &mut collect)?;
        false
    };
    if records.is_empty() && !incomplete {
        return Err("El archivo JSON no contiene registros.".into());
    }
    let compact = |value: &str| {
        if value.len() > CELL {
            format!("{}…", &value[..value.floor_char_boundary(CELL)])
        } else {
            value.to_owned()
        }
    };
    let width = col_names.len();
    let shown_cols: Vec<String> = display_columns(&col_names)
        .iter()
        .take(COLUMNS)
        .map(|c| compact(c))
        .collect();
    let rows = records
        .iter()
        .map(|rec| {
            col_names
                .iter()
                .take(COLUMNS)
                .map(|c| compact(rec.get(c).map_or("", String::as_str)))
                .collect()
        })
        .collect();
    Ok(Preview {
        format: Format {
            separator: Some(",".into()),
            collapse_spaces: false,
            encoding: Some(encoding.label().into()),
            no_header: false,
            kind: Some(kind.label().into()),
            flatten: Some(flatten),
            sheet: None,
            compressed: false,
        },
        columns: shown_cols,
        rows,
        width,
        uneven: false,
        incomplete,
        sheets: Vec::new(),
    })
}

// Two-pass streaming transcode from JSON/JSONL to a private UTF-8 CSV backing
// file. Pass 1 discovers every column across all records (including late keys);
// Pass 2 writes a standard UTF-8 CSV so the full engine works unchanged.
pub(super) fn transcode_json(
    mut open_stream: impl FnMut() -> Result<Box<dyn Source>>,
    kind: JsonKind,
    encoding: Encoding,
    flatten: bool,
) -> Result<(tempfile::NamedTempFile, u64)> {
    // Both schema discovery and row conversion need a fresh UTF-8 reader.
    let converted = if encoding != Encoding::Utf8 {
        Some(delimited::transcode_to_utf8(open_stream()?, encoding)?.0)
    } else {
        None
    };
    let mut make_reader = || -> Result<BufReader<Box<dyn Source>>> {
        let input: Box<dyn Source> = if let Some(tmp) = &converted {
            Box::new(tmp.reopen().map_err(err)?)
        } else {
            open_stream()?
        };
        Ok(BufReader::with_capacity(128 * 1024, input))
    };

    // Pass 1: discover complete column schema in deterministic order.
    let mut columns = Vec::new();
    let mut seen = HashSet::new();
    let mut count = 0u64;
    {
        let mut r = make_reader()?;
        stream_json(&mut r, kind, |val| {
            let flat = flatten_record(&val, flatten);
            for k in flat.into_keys() {
                if seen.insert(k.clone()) {
                    columns.push(k);
                }
            }
            count += 1;
            Ok(())
        })?;
    }
    if count == 0 || columns.is_empty() {
        return Err("El archivo JSON no contiene registros.".into());
    }

    // Pass 2: stream records into a private UTF-8 CSV file.
    let mut tmp = tempfile::NamedTempFile::new().map_err(err)?;
    {
        let mut w = csv::WriterBuilder::new()
            .delimiter(b',')
            .flexible(true)
            .buffer_capacity(128 * 1024)
            .from_writer(tmp.as_file_mut());
        let mut row = ByteRecord::with_capacity(256, columns.len());
        for col in display_columns(&columns).iter() {
            row.push_field(col.as_bytes());
        }
        w.write_byte_record(&row).map_err(err)?;
        let mut r = make_reader()?;
        stream_json(&mut r, kind, |val| {
            let flat = flatten_record(&val, flatten);
            row.clear();
            for col in &columns {
                row.push_field(flat.get(col).map_or(&[][..], |s| s.as_bytes()));
            }
            w.write_byte_record(&row).map_err(err)?;
            Ok(())
        })?;
        w.flush().map_err(err)?;
    }
    let size = tmp.as_file().metadata().map_err(err)?.len();
    Ok((tmp, size))
}

// Reserve literal names first so e.g. id,id,id (2) never overwrites a column.
pub(super) fn disambiguate_headers(headers: &mut [String]) {
    let mut reserved: HashSet<String> = headers.iter().cloned().collect();
    let mut next = HashMap::new();
    for header in headers {
        let suffix = next.entry(header.clone()).or_insert(1usize);
        if *suffix == 1 {
            *suffix = 2;
            continue;
        }
        loop {
            let name = format!("{header} ({suffix})");
            *suffix += 1;
            if reserved.insert(name.clone()) {
                *header = name;
                break;
            }
        }
    }
}

pub(super) fn write_json_row<W: Write>(
    w: &mut W,
    headers: &[String],
    row: &ByteRecord,
    cols: Option<&[usize]>,
) -> Result<()> {
    let mut obj = Map::new();
    if let Some(indices) = cols {
        for &col in indices {
            let key = headers
                .get(col)
                .cloned()
                .unwrap_or_else(|| format!("Columna {}", col + 1));
            let val = cell_to_json_value(text(row, col));
            obj.insert(key, val);
        }
    } else {
        let len = headers.len().max(row.len());
        for col in 0..len {
            let key = headers
                .get(col)
                .cloned()
                .unwrap_or_else(|| format!("Columna {}", col + 1));
            let val = cell_to_json_value(text(row, col));
            obj.insert(key, val);
        }
    }
    serde_json::to_writer(w, &Value::Object(obj)).map_err(err)
}
