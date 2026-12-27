//! Shared destination checks for the desktop, batch exporters and CLI.
use super::*;

#[cfg(target_os = "macos")]
fn system_alias(path: &Path) -> bool {
    let target = match path.to_str() {
        Some("/tmp") => "/private/tmp",
        Some("/var") => "/private/var",
        Some("/etc") => "/private/etc",
        _ => return false,
    };
    path.canonicalize().is_ok_and(|p| p == Path::new(target))
}

pub fn validate_output_dir(dir: &Path) -> Result<()> {
    for ancestor in dir.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let meta = ancestor.symlink_metadata().map_err(|e| {
            format!(
                "No se puede acceder a la carpeta de destino «{}»: {e}",
                ancestor.display()
            )
        })?;
        #[cfg(windows)]
        let link = {
            use std::os::windows::fs::MetadataExt;
            meta.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let link = meta.is_symlink();
        if link {
            #[cfg(target_os = "macos")]
            if system_alias(ancestor) {
                continue;
            }
            return Err("La carpeta de destino no puede ser un enlace simbólico.".into());
        }
        if !meta.is_dir() {
            return Err("La carpeta de destino no es un directorio.".into());
        }
    }
    Ok(())
}

pub fn output_parent(path: &Path) -> Result<&Path> {
    if path.file_name().is_none() {
        return Err("Ruta de destino no válida.".into());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    validate_output_dir(parent)?;
    match path.symlink_metadata() {
        Ok(m) if m.is_symlink() => Err("El destino no puede ser un enlace simbólico.".into()),
        Ok(m) if !m.is_file() => Err("El destino debe ser un archivo normal.".into()),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(err(e)),
        _ => Ok(parent),
    }
}

pub(super) fn filename_key(name: &str) -> String {
    use icu_normalizer::DecomposingNormalizerBorrowed;
    DecomposingNormalizerBorrowed::new_nfd()
        .normalize_iter(name.chars().flat_map(char::to_uppercase))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn robust_bare_output_names_use_current_directory() {
        assert_eq!(output_parent(Path::new("out.csv")).unwrap(), Path::new("."));
        assert!(output_parent(Path::new("")).is_err());
        assert!(output_parent(Path::new("..")).is_err());
        assert_eq!(sanitize_filename_segment("CON .txt"), "_CON .txt");
    }
}
