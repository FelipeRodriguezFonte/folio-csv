// Persist only the sparse working state. Never write into the source directory.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl Stamp {
    pub(super) fn new(meta: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            created: meta.created().ok(),
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
        }
    }
}

pub(super) fn destination_stamp(path: &Path) -> Result<Option<Stamp>> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => Ok(Some(Stamp::new(&meta))),
        Ok(_) => Err("Elige un archivo de destino normal, sin enlaces simbólicos.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(err(e)),
    }
}

pub(super) fn publish(
    tmp: tempfile::NamedTempFile,
    path: &Path,
    before: Option<Stamp>,
) -> Result<()> {
    if destination_stamp(path)? != before {
        return Err("El destino ha cambiado durante el guardado. Se ha conservado la versión de disco. Elige otro nombre.".into());
    }
    if before.is_none() {
        tmp.persist_noclobber(path).map_err(err)?;
    } else {
        tmp.persist(path).map_err(err)?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u8,
    path: PathBuf,
    stamp: Stamp,
    format: Format,
    edits: Arc<Edits>,
    layout: Arc<Layout>,
    structural: usize,
}

pub(crate) fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(())
        }
        Err(e) => Err(err(e)),
    }
}

impl Document {
    pub(crate) fn checkpoint(&self, dest: &Path) -> Result<()> {
        let Some(path) = self.path.clone() else {
            return Ok(());
        };
        let (edits, layout, structural) = {
            let h = self.history.lock().unwrap();
            if h.changes == 0 && h.structural == 0 {
                return remove(dest);
            }
            (h.edits.clone(), h.layout.clone(), h.structural)
        };
        let snapshot = Snapshot {
            version: 1,
            path,
            stamp: self.stamp.clone().ok_or("Falta la identidad del archivo")?,
            format: self.info().format,
            edits,
            layout,
            structural,
        };
        let dir = dest.parent().ok_or("Carpeta de recuperación no válida")?;
        std::fs::create_dir_all(dir).map_err(err)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(err)?;
        {
            let mut writer = BufWriter::new(tmp.as_file_mut());
            serde_json::to_writer(&mut writer, &snapshot).map_err(err)?;
            writer.flush().map_err(err)?;
        }
        tmp.as_file().sync_all().map_err(err)?;
        tmp.persist(dest).map_err(err)?;
        Ok(())
    }

    pub(crate) fn restore_checkpoint(&self, src: &Path) -> Result<()> {
        let f = match File::open(src) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(err(e)),
        };
        let saved: Snapshot = serde_json::from_reader(std::io::BufReader::new(f)).map_err(err)?;
        if saved.version != 1
            || self.path.as_ref() != Some(&saved.path)
            || self.stamp.as_ref() != Some(&saved.stamp)
            || serde_json::to_value(self.info().format).map_err(err)?
                != serde_json::to_value(saved.format).map_err(err)?
        {
            return Err(
                "El original o su formato ha cambiado. No se aplicaron las ediciones.".into(),
            );
        }
        while !self.status().ready {
            if let Some(e) = self.status().error {
                return Err(e);
            }
            if self.closed.load(Relaxed) {
                return Err("Apertura cancelada.".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mut h = self.history.lock().unwrap();
        let (rows, width) = self.ready(&h)?;
        let mut v = self.view.write().unwrap();
        if v.revision != 0
            || !h.undo.is_empty()
            || !h.redo.is_empty()
            || !saved.layout.valid_snapshot(rows, width, &saved.edits)
        {
            return Err("La copia de recuperación no es compatible con el documento.".into());
        }
        self.check_source()?;
        self.generation.fetch_add(1, Relaxed);
        *h = History {
            changes: saved.edits.values().map(|row| row.len()).sum(),
            edits: saved.edits,
            layout: saved.layout,
            structural: saved.structural,
            ..Default::default()
        };
        *v = View {
            revision: 1,
            ..Default::default()
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn concurrent_destination_change_does_not_get_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.csv");
        for old in [None, Some("old")] {
            if let Some(value) = old {
                std::fs::write(&path, value).unwrap();
            }
            let stamp = destination_stamp(&path).unwrap();
            let temp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            std::fs::write(&path, "other program").unwrap();
            assert!(publish(temp, &path, stamp).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "other program");
        }
    }
}
