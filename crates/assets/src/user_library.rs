//! The user's asset library on disk: imported brush alphas and HDRI environments survive restarts.
//!
//! Layout: `<root>/alphas/*` and `<root>/environments/*`, plain image files the user can also drop
//! in by hand. The root is `Documents/SubCraft/Library`, or `$SUBCRAFT_LIBRARY` when set.

use std::path::{Path, PathBuf};

use subcraft_core::AssetId;

use crate::alphas::BrushAlpha;
use crate::environment::Environment;

/// Environment variable overriding the library location (portable installs, tests).
pub const ENV_VAR: &str = "SUBCRAFT_LIBRARY";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserAssetKind {
    Alpha,
    Environment,
    SmartMaterial,
    SmartMask,
    BrushPreset,
    /// Image textures (base color, normal, roughness maps, ...).
    Texture,
    /// Export Textures presets (`subcraft_export::preset` JSON files).
    ExportPreset,
    /// Bake window presets (`subcraft_app::bake_presets` JSON files).
    BakePreset,
    /// Substance archives (`.sbsar`): materials become fill layers, generators mask effects.
    Substance,
}

impl UserAssetKind {
    fn folder(self) -> &'static str {
        match self {
            UserAssetKind::Alpha => "alphas",
            UserAssetKind::Environment => "environments",
            UserAssetKind::SmartMaterial => "smart-materials",
            UserAssetKind::SmartMask => "smart-masks",
            UserAssetKind::BrushPreset => "brush-presets",
            UserAssetKind::Texture => "textures",
            UserAssetKind::ExportPreset => "export-presets",
            UserAssetKind::BakePreset => "bake-presets",
            UserAssetKind::Substance => "substances",
        }
    }

    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            UserAssetKind::Alpha => &subcraft_image::IMAGE_EXTENSIONS,
            UserAssetKind::Environment => &["hdr", "exr", "png", "jpg", "jpeg"],
            UserAssetKind::SmartMaterial => &["scsmart"],
            UserAssetKind::SmartMask => &["scmask"],
            UserAssetKind::BrushPreset => &["scbrush"],
            UserAssetKind::Texture => &subcraft_image::IMAGE_EXTENSIONS,
            UserAssetKind::ExportPreset | UserAssetKind::BakePreset => &["json"],
            UserAssetKind::Substance => &["sbsar"],
        }
    }
}

#[derive(Clone, Debug)]
pub struct UserLibrary {
    root: PathBuf,
}

impl UserLibrary {
    /// `$SUBCRAFT_LIBRARY`, else `Documents/SubCraft/Library`. On a Linux account without
    /// `xdg-user-dirs` there is no Documents folder; the library then lives in the data folder
    /// (`~/.local/share/SubCraft/Library`) instead of not existing at all. In portable mode
    /// (issue #759) it is `portable/Library` next to the executable.
    pub fn default_root() -> Option<PathBuf> {
        let override_var = std::env::var_os(ENV_VAR).filter(|p| !p.is_empty());
        if override_var.is_none() {
            if let Some(p) = subcraft_core::portable::dir() {
                return Some(p.join("Library"));
            }
        }
        resolve_root(override_var, dirs::document_dir(), dirs::data_local_dir())
    }

    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn folder(&self, kind: UserAssetKind) -> PathBuf {
        self.root.join(kind.folder())
    }

    /// Supported files of `kind`, sorted by path, sub-folders included (they are the asset's
    /// category, Painter's "prefix"). A missing folder is simply empty.
    pub fn list(&self, kind: UserAssetKind) -> Vec<PathBuf> {
        let mut out = Vec::new();
        collect_files(&self.folder(kind), kind, 0, &mut out);
        out.sort();
        out
    }

    /// Sub-folder of a library file inside its kind's folder (`grunge/old` for
    /// `<root>/textures/grunge/old/a.png`); `None` directly in the folder or outside the library.
    pub fn subfolder(&self, kind: UserAssetKind, path: &Path) -> Option<String> {
        let rel = path.parent()?.strip_prefix(self.folder(kind)).ok()?;
        let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        (!parts.is_empty()).then(|| parts.join("/"))
    }

    /// True when `path` is inside this library's folder.
    pub fn contains(&self, path: &Path) -> bool {
        path.starts_with(&self.root)
    }

    /// Copy `src` into the library. An identical file already there is reused; a different file
    /// with the same name gets a numbered name (`wood (2).png`). Returns the library path.
    pub fn add_file(&self, kind: UserAssetKind, src: &Path) -> Result<PathBuf, String> {
        self.add_file_to(kind, "", src)
    }

    /// [`Self::add_file`] into sub-folder `prefix` of the kind's folder (`"grunge/old"`; empty for
    /// none). Each folder name is cleaned like a file name; `..` and empty parts are dropped.
    pub fn add_file_to(&self, kind: UserAssetKind, prefix: &str, src: &Path) -> Result<PathBuf, String> {
        let bytes = std::fs::read(src).map_err(|e| format!("{}: {e}", src.display()))?;
        let mut dir = self.folder(kind);
        for part in prefix.split(['/', '\\']).map(clean_name).filter(|p| !p.is_empty() && p != "." && p != "..") {
            dir.push(part);
        }
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("asset");
        let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
        for n in 1.. {
            let name = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({n}).{ext}") };
            let dest = dir.join(name);
            match std::fs::read(&dest) {
                Ok(existing) if existing == bytes => return Ok(dest),
                Ok(_) => continue,
                Err(_) => {
                    std::fs::write(&dest, &bytes).map_err(|e| format!("{}: {e}", dest.display()))?;
                    return Ok(dest);
                }
            }
        }
        unreachable!("the loop returns")
    }

    /// A new file path `<folder>/<name>.<ext>` that doesn't exist yet (`name (2).ext`, ...).
    /// Characters not allowed in file names are replaced.
    /// The file a library item named `name` gets when the name is free (no " (2)" numbering).
    pub fn unnumbered_file_path(&self, kind: UserAssetKind, name: &str) -> PathBuf {
        let clean: String = name
            .chars()
            .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
            .collect();
        let clean = clean.trim().trim_end_matches('.');
        let stem = if clean.is_empty() { "Untitled" } else { clean };
        self.folder(kind).join(format!("{stem}.{}", kind.extensions()[0]))
    }

    pub fn new_file_path(&self, kind: UserAssetKind, name: &str) -> PathBuf {
        let clean: String = name
            .chars()
            .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
            .collect();
        let clean = clean.trim().trim_end_matches('.');
        let stem = if clean.is_empty() { "Untitled" } else { clean };
        let ext = kind.extensions()[0];
        let dir = self.folder(kind);
        (1..)
            .map(|n| if n == 1 { dir.join(format!("{stem}.{ext}")) } else { dir.join(format!("{stem} ({n}).{ext}")) })
            .find(|p| !p.exists())
            .expect("an unused name exists")
    }

    /// Move a library file of `kind` into sub-folder `prefix` of the kind's folder (its shelf
    /// category; empty for none). A file of the same name already there gets a numbered name.
    /// A category folder left empty is removed. Returns the new path. Refuses paths outside the
    /// kind's folder.
    pub fn move_to(&self, kind: UserAssetKind, path: &Path, prefix: &str) -> Result<PathBuf, String> {
        let base = self.folder(kind);
        let inside = path
            .parent()
            .zip(base.canonicalize().ok())
            .and_then(|(parent, base)| parent.canonicalize().ok().map(|p| p.starts_with(base)))
            .unwrap_or(false);
        if !inside || !path.is_file() {
            return Err(format!("{} is not in the library", path.display()));
        }
        let mut dir = base.clone();
        for part in prefix.split(['/', '\\']).map(clean_name).filter(|p| !p.is_empty() && p != "." && p != "..") {
            dir.push(part);
        }
        let old_dir = path.parent().map(Path::to_path_buf);
        if old_dir.as_deref().and_then(|d| d.canonicalize().ok()) == dir.canonicalize().ok() {
            return Ok(path.to_path_buf());
        }
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("asset");
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or(kind.extensions()[0]);
        let dest = (1..)
            .map(|n| if n == 1 { dir.join(format!("{stem}.{ext}")) } else { dir.join(format!("{stem} ({n}).{ext}")) })
            .find(|p| !p.exists())
            .expect("an unused name exists");
        std::fs::rename(path, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        // Drop the emptied category folders (never the kind's folder itself).
        let mut d = old_dir;
        while let Some(cur) = d {
            if cur == base || !cur.starts_with(&base) || std::fs::remove_dir(&cur).is_err() {
                break;
            }
            d = cur.parent().map(Path::to_path_buf);
        }
        Ok(dest)
    }

    /// Delete a library file. Refuses paths outside the library.
    pub fn remove(&self, path: &Path) -> Result<(), String> {
        let inside = path
            .parent()
            .zip(self.root.canonicalize().ok())
            .and_then(|(parent, root)| parent.canonicalize().ok().map(|p| p.starts_with(root)))
            .unwrap_or(false);
        if !inside {
            return Err(format!("{} is not in the library", path.display()));
        }
        std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Load every alpha in the library; unreadable files are reported, not fatal.
    pub fn load_alphas(&self) -> (Vec<BrushAlpha>, Vec<String>) {
        let mut ok = Vec::new();
        let mut errors = Vec::new();
        for p in self.list(UserAssetKind::Alpha) {
            match load_alpha(&p) {
                Ok(a) => ok.push(a),
                Err(e) => errors.push(e),
            }
        }
        (ok, errors)
    }
}

/// Deepest sub-folder level read (a link loop must not hang the startup).
const MAX_DEPTH: usize = 8;

fn collect_files(dir: &Path, kind: UserAssetKind, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for p in entries.filter_map(|e| e.ok().map(|e| e.path())) {
        if p.is_dir() {
            if depth < MAX_DEPTH {
                collect_files(&p, kind, depth + 1, out);
            }
        } else if p.extension().and_then(|e| e.to_str()).is_some_and(|e| kind.extensions().contains(&e.to_ascii_lowercase().as_str())) {
            out.push(p);
        }
    }
}

/// A name with the characters file systems refuse replaced, trimmed.
fn clean_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    clean.trim().trim_end_matches('.').to_string()
}

/// Library root from the override variable's value, the Documents folder, and (when there is no
/// Documents folder) the platform's local data folder.
fn resolve_root(override_var: Option<std::ffi::OsString>, documents: Option<PathBuf>, data_local: Option<PathBuf>) -> Option<PathBuf> {
    match override_var.filter(|p| !p.is_empty()) {
        Some(p) => Some(PathBuf::from(p)),
        None => documents.or(data_local).map(|d| d.join("SubCraft").join("Library")),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string()
}

/// A brush alpha from a library file (stable id from the file name).
pub fn load_alpha(path: &Path) -> Result<BrushAlpha, String> {
    let mut a = crate::alphas::import(path).map_err(|e| format!("{}: {e}", file_name(path)))?;
    a.id = AssetId::from_name(&format!("alpha/user/{}", file_name(path)));
    a.user_file = Some(path.to_path_buf());
    Ok(a)
}

/// An HDRI environment from a library file (prefiltering is slow: call off the UI thread).
pub fn load_environment(path: &Path) -> Result<Environment, String> {
    let mut e = crate::environment::import_hdri(path).map_err(|e| format!("{}: {e}", file_name(path)))?;
    e.id = AssetId::from_name(&format!("environment/user/{}", file_name(path)));
    e.user_file = Some(path.to_path_buf());
    Ok(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use subcraft_image::{FileFormat, save_image};

    fn temp_root(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("subcraft-userlib-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn png(path: &Path, v: f32) {
        save_image(path, 8, 8, 1, &[v; 64], FileFormat::Png8).unwrap();
    }

    #[test]
    fn moving_a_smart_material_sets_its_shelf_category() {
        let root = temp_root("category");
        let lib = UserLibrary::new(&root);
        let k = UserAssetKind::SmartMaterial;
        std::fs::create_dir_all(lib.folder(k)).unwrap();
        let file = lib.folder(k).join("Gun Metal.scsmart");
        std::fs::write(&file, "a").unwrap();
        assert_eq!(lib.subfolder(k, &file), None);

        let metal = lib.move_to(k, &file, "Metal").unwrap();
        assert!(!file.exists() && metal.exists());
        assert_eq!(lib.subfolder(k, &metal).as_deref(), Some("Metal"));
        assert_eq!(lib.list(k), vec![metal.clone()], "the shelf still finds it");
        assert_eq!(lib.move_to(k, &metal, "Metal").unwrap(), metal, "same category: nothing moves");

        // A name already taken in the category gets a number; the emptied folder goes away.
        std::fs::create_dir_all(lib.folder(k).join("Paint")).unwrap();
        std::fs::write(lib.folder(k).join("Paint/Gun Metal.scsmart"), "b").unwrap();
        let paint = lib.move_to(k, &metal, "Paint").unwrap();
        assert_eq!(paint.file_name().unwrap(), "Gun Metal (2).scsmart");
        assert_eq!(std::fs::read_to_string(&paint).unwrap(), "a");
        assert!(!lib.folder(k).join("Metal").exists(), "empty category folder removed");

        // No category: back to the top folder. Bad folder names are cleaned.
        let top = lib.move_to(k, &paint, "").unwrap();
        assert_eq!(lib.subfolder(k, &top), None);
        let odd = lib.move_to(k, &top, "../Wo:od").unwrap();
        assert_eq!(lib.subfolder(k, &odd).as_deref(), Some("Wo_od"));

        // Files outside the kind's folder are refused.
        let outside = root.join("x.scsmart");
        std::fs::write(&outside, "c").unwrap();
        assert!(lib.move_to(k, &outside, "Metal").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn imported_alphas_come_back_after_restart() {
        let root = temp_root("alphas");
        let src_dir = root.with_extension("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        png(&src_dir.join("dots.png"), 0.7);
        std::fs::write(src_dir.join("notes.txt"), "x").unwrap();

        let lib = UserLibrary::new(&root);
        assert!(lib.list(UserAssetKind::Alpha).is_empty(), "missing folder = empty");
        let stored = lib.add_file(UserAssetKind::Alpha, &src_dir.join("dots.png")).unwrap();
        assert!(stored.starts_with(lib.folder(UserAssetKind::Alpha)));
        std::fs::remove_dir_all(&src_dir).unwrap(); // the original may disappear

        // "Restart": a fresh library object reads the folder.
        let (alphas, errors) = UserLibrary::new(&root).load_alphas();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(alphas.len(), 1);
        assert_eq!(alphas[0].name, "dots");
        assert_eq!(alphas[0].user_file.as_deref(), Some(stored.as_path()));
        assert_eq!(alphas[0].id, load_alpha(&stored).unwrap().id, "stable id across loads");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn same_file_is_reused_and_name_clashes_get_numbers() {
        let root = temp_root("dedup");
        let src = root.with_extension("src");
        std::fs::create_dir_all(src.join("a")).unwrap();
        std::fs::create_dir_all(src.join("b")).unwrap();
        png(&src.join("a/tip.png"), 0.2);
        png(&src.join("b/tip.png"), 0.9);
        let lib = UserLibrary::new(&root);
        let first = lib.add_file(UserAssetKind::Alpha, &src.join("a/tip.png")).unwrap();
        assert_eq!(lib.add_file(UserAssetKind::Alpha, &src.join("a/tip.png")).unwrap(), first, "identical file reused");
        let second = lib.add_file(UserAssetKind::Alpha, &src.join("b/tip.png")).unwrap();
        assert_eq!(second.file_name().unwrap(), "tip (2).png");
        assert_eq!(lib.list(UserAssetKind::Alpha).len(), 2);
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&src).ok();
    }

    #[test]
    fn broken_files_are_reported_and_remove_stays_inside_the_library() {
        let root = temp_root("broken");
        let lib = UserLibrary::new(&root);
        std::fs::create_dir_all(lib.folder(UserAssetKind::Alpha)).unwrap();
        std::fs::write(lib.folder(UserAssetKind::Alpha).join("bad.png"), b"nope").unwrap();
        png(&lib.folder(UserAssetKind::Alpha).join("good.png"), 0.5);
        let (alphas, errors) = lib.load_alphas();
        assert_eq!(alphas.len(), 1);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("bad.png"));

        let outside = root.with_extension("outside.png");
        png(&outside, 0.5);
        assert!(lib.remove(&outside).is_err(), "never deletes outside the library");
        assert!(outside.exists());
        lib.remove(&lib.folder(UserAssetKind::Alpha).join("good.png")).unwrap();
        assert_eq!(lib.list(UserAssetKind::Alpha).len(), 1);
        std::fs::remove_file(&outside).ok();
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn hdri_environment_loads_from_the_library() {
        let root = temp_root("env");
        let lib = UserLibrary::new(&root);
        let dir = lib.folder(UserAssetKind::Environment);
        std::fs::create_dir_all(&dir).unwrap();
        // Tiny 2:1 float panorama: bright top half.
        let data: Vec<f32> = (0..16 * 8).flat_map(|i| if i < 64 { [4.0, 4.0, 3.5] } else { [0.1, 0.1, 0.1] }).collect();
        save_image(&dir.join("sky.exr"), 16, 8, 3, &data, FileFormat::Exr32).unwrap();
        let files = lib.list(UserAssetKind::Environment);
        assert_eq!(files.len(), 1);
        let env = load_environment(&files[0]).unwrap();
        assert_eq!(env.name, "sky");
        assert!(env.user_file.is_some());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn new_file_paths_are_unique_and_safe() {
        let root = temp_root("names");
        let lib = UserLibrary::new(&root);
        let p = lib.new_file_path(UserAssetKind::SmartMaterial, "Rusty: Iron/Old?");
        assert_eq!(p.file_name().unwrap(), "Rusty_ Iron_Old_.scsmart");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"x").unwrap();
        let q = lib.new_file_path(UserAssetKind::SmartMaterial, "Rusty: Iron/Old?");
        assert_eq!(q.file_name().unwrap(), "Rusty_ Iron_Old_ (2).scsmart");
        assert_eq!(lib.new_file_path(UserAssetKind::SmartMask, "  ").file_name().unwrap(), "Untitled.scmask");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn prefixes_are_sub_folders_that_listing_finds() {
        let root = temp_root("prefix");
        let src = root.with_extension("src");
        std::fs::create_dir_all(&src).unwrap();
        png(&src.join("rust.png"), 0.4);
        let lib = UserLibrary::new(&root);
        let stored = lib.add_file_to(UserAssetKind::Texture, "Grunge/../Old: Metal", &src.join("rust.png")).unwrap();
        assert_eq!(stored, lib.folder(UserAssetKind::Texture).join("Grunge").join("Old_ Metal").join("rust.png"), "parent steps dropped, names cleaned");
        let plain = lib.add_file(UserAssetKind::Texture, &src.join("rust.png")).unwrap();
        assert_eq!(lib.list(UserAssetKind::Texture), {
            let mut v = vec![stored.clone(), plain.clone()];
            v.sort();
            v
        });
        assert_eq!(lib.subfolder(UserAssetKind::Texture, &stored).as_deref(), Some("Grunge/Old_ Metal"));
        assert_eq!(lib.subfolder(UserAssetKind::Texture, &plain), None);
        assert_eq!(lib.subfolder(UserAssetKind::Texture, &src.join("rust.png")), None, "outside the library");
        assert!(lib.contains(&stored) && !lib.contains(&src.join("rust.png")));
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&src).ok();
    }

    #[test]
    fn root_resolution() {
        let docs = Some(PathBuf::from("D:/Docs"));
        assert_eq!(resolve_root(None, docs.clone(), None), Some(PathBuf::from("D:/Docs").join("SubCraft").join("Library")));
        assert_eq!(resolve_root(Some("E:/Portable/Lib".into()), docs.clone(), None), Some(PathBuf::from("E:/Portable/Lib")));
        assert_eq!(resolve_root(Some("".into()), docs.clone(), None), Some(PathBuf::from("D:/Docs").join("SubCraft").join("Library")), "empty = unset");
        assert_eq!(resolve_root(None, None, None), None);
        assert_eq!(resolve_root(None, None, Some("/home/u/.local/share".into())), Some(PathBuf::from("/home/u/.local/share").join("SubCraft").join("Library")), "no Documents folder: data folder");
        assert_eq!(resolve_root(None, docs, Some("/home/u/.local/share".into())), Some(PathBuf::from("D:/Docs").join("SubCraft").join("Library")), "Documents wins over the data folder");
    }
}
