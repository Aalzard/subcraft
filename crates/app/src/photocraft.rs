//! Edit in PhotoCraft (ADR-0040): write the selected texture set's layer stack as one PSD per
//! channel, open them in PhotoCraft, and bring every save back as one undo step.
//!
//! The exchange is owned by the caller (the UI keeps it next to the session) and polled once a
//! frame; [`Exchange::poll`] only touches the disk every [`POLL_INTERVAL`] seconds.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use subcraft_core::{ChannelKind, TextureSetId};
use subcraft_export::psd::{self, ChannelBaseline};

use crate::{Command, Session};

/// Seconds between file checks.
pub const POLL_INTERVAL: f64 = 0.5;

/// Environment variable naming the PhotoCraft executable.
pub const EXECUTABLE_ENV: &str = "SUBCRAFT_PHOTOCRAFT";

/// A file's modification time and size: a save is applied once two checks agree.
type Stamp = (SystemTime, u64);

struct ChannelFile {
    channel: ChannelKind,
    path: PathBuf,
    baseline: ChannelBaseline,
    applied: Option<Stamp>,
    pending: Option<Stamp>,
}

/// A running exchange for one texture set.
pub struct Exchange {
    texture_set: TextureSetId,
    set_name: String,
    dir: PathBuf,
    files: Vec<ChannelFile>,
    last_poll: f64,
}

/// What a poll brought back.
#[derive(Debug, Clone, PartialEq)]
pub enum PollEvent {
    /// A save was applied (status text for the user).
    Applied(String),
    /// A save could not be applied; the exchange keeps running.
    Failed(String),
    /// The texture set is gone; the exchange has to stop.
    Ended(String),
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl Exchange {
    /// Writes the PSDs of the selected texture set into `dir` and hands their paths to `open`.
    pub fn start(session: &Session, dir: &Path, open: impl FnOnce(&[PathBuf]) -> Result<(), String>) -> Result<Self, String> {
        let set = session.selected_texture_set();
        if !has_paint_layer(&set.layers) {
            return Err("this texture set has no paint layers to edit (fill layers stay in SubCraft)".into());
        }
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let mut files = Vec::new();
        for channel in set.channel_kinds() {
            let out = psd::write_channel(set, channel).map_err(|e| format!("{}: {e}", channel.display_name()))?;
            let name = format!("{}_{}.psd", subcraft_export::sanitize(&set.name), subcraft_export::sanitize(channel.display_name()));
            let path = dir.join(name);
            std::fs::write(&path, &out.bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            files.push(ChannelFile { channel, applied: stamp(&path), pending: None, path, baseline: out.baseline });
        }
        let paths: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
        open(&paths)?;
        log::info!("photocraft: editing {} ({} files in {})", set.name, files.len(), dir.display());
        Ok(Self { texture_set: set.id, set_name: set.name.clone(), dir: dir.to_path_buf(), files, last_poll: f64::NEG_INFINITY })
    }

    pub fn texture_set(&self) -> TextureSetId {
        self.texture_set
    }

    pub fn set_name(&self) -> &str {
        &self.set_name
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.files.iter().map(|f| f.path.as_path())
    }

    /// Checks the files (at most every [`POLL_INTERVAL`] seconds of `now`) and applies each save
    /// that has settled.
    pub fn poll(&mut self, session: &mut Session, now: f64) -> Vec<PollEvent> {
        if now - self.last_poll < POLL_INTERVAL {
            return Vec::new();
        }
        self.last_poll = now;
        self.check(session)
    }

    /// One check, regardless of time.
    pub fn check(&mut self, session: &mut Session) -> Vec<PollEvent> {
        let mut events = Vec::new();
        // Replacing the layers would commit a partially drawn stroke, and the save would then be
        // marked applied although it was refused; it is picked up once the stroke is over.
        if session.is_stroking() {
            return events;
        }
        for i in 0..self.files.len() {
            let current = stamp(&self.files[i].path);
            let file = &mut self.files[i];
            if current.is_none() || current == file.applied {
                file.pending = None;
                continue;
            }
            // Wait until the editor has finished writing (two checks see the same file).
            if file.pending != current {
                file.pending = current;
                continue;
            }
            file.pending = None;
            file.applied = current;
            match self.apply(i, session) {
                Ok(Some(text)) => events.push(PollEvent::Applied(text)),
                Ok(None) => {}
                Err(PollEvent::Ended(text)) => return vec![PollEvent::Ended(text)],
                Err(e) => events.push(e),
            }
        }
        events
    }

    fn apply(&mut self, index: usize, session: &mut Session) -> Result<Option<String>, PollEvent> {
        let Some(set) = session.document().texture_set(self.texture_set) else {
            return Err(PollEvent::Ended(format!("{} was removed; stopped editing in PhotoCraft", self.set_name)));
        };
        let file = &mut self.files[index];
        let label = file.channel.display_name();
        let bytes = std::fs::read(&file.path).map_err(|e| PollEvent::Failed(format!("{label}: cannot read {}: {e}", file.path.display())))?;
        let edit = psd::apply_channel(set, file.channel, &bytes, &file.baseline).map_err(|e| PollEvent::Failed(format!("{label}: {e}")))?;
        file.baseline = edit.baseline;
        let r = edit.report;
        if r.is_empty() {
            return Ok((r.missing > 0).then(|| missing_text(label, r.missing)));
        }
        session
            .execute(Command::ReplaceTextureSetLayers { texture_set: self.texture_set, layers: edit.layers, label: format!("Edit in PhotoCraft ({label})") })
            .map_err(|e| PollEvent::Failed(format!("{label}: {e}")))?;
        let mut parts = Vec::new();
        if r.changed_tiles > 0 { parts.push(format!("{} tile(s) repainted", r.changed_tiles)); }
        if !r.added.is_empty() { parts.push(format!("{} layer(s) added", r.added.len())); }
        if r.renamed > 0 { parts.push(format!("{} renamed", r.renamed)); }
        if r.visibility > 0 { parts.push(format!("{} visibility change(s)", r.visibility)); }
        let mut text = format!("PhotoCraft → {label}: {}", parts.join(", "));
        if r.missing > 0 { text = format!("{text}. {}", missing_text(label, r.missing)); }
        log::info!("photocraft: {text}");
        Ok(Some(text))
    }
}

fn missing_text(label: &str, n: usize) -> String {
    format!("{n} layer(s) deleted in the {label} file were kept; delete them in SubCraft")
}

fn has_paint_layer(layers: &[std::sync::Arc<subcraft_doc::Layer>]) -> bool {
    layers.iter().any(|l| matches!(l.content, subcraft_doc::LayerContent::Paint(_)) || has_paint_layer(l.children()))
}

/// Session folder for a texture set's exchange files.
pub fn exchange_dir(texture_set: TextureSetId) -> PathBuf {
    std::env::temp_dir().join("subcraft-photocraft").join(texture_set.0.simple().to_string())
}

/// File name of the PhotoCraft program on this OS (`photocraft`, `photocraft.exe`).
fn exe_name() -> String {
    format!("photocraft{}", std::env::consts::EXE_SUFFIX)
}

/// Whether `path` looks like the PhotoCraft program (`photocraft`, `photocraft.exe`, or the
/// `PhotoCraft` binary inside a macOS app bundle, or a PhotoCraft AppImage).
pub fn looks_like_photocraft(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.to_ascii_lowercase().starts_with("photocraft"))
}

/// Where PhotoCraft's own installers put it, in the order they are tried. `var` reads an
/// environment variable, `home` is the user's home folder and `here` this program's path; they
/// are parameters so the list can be tested on every OS.
///
/// * Windows MSI (ADR-0040 does not ship it on `PATH`): `%LOCALAPPDATA%\Programs\ArtCraft\PhotoCraft`
///   for "just me" (the default) and `%ProgramFiles%\ArtCraft\PhotoCraft` for all users, plus
///   a `PhotoCraft` folder next to SubCraft's own (both apps in one ArtCraft folder) and a
///   portable zip unpacked next to SubCraft.
/// * macOS: `PhotoCraft.app` in `/Applications` or `~/Applications`.
/// * Linux: `.deb`/`.rpm` put it in `/usr/bin` (on `PATH`); an AppImage registers
///   `ai.storyteller.photocraft.desktop`, whose `Exec=` names the AppImage.
pub fn install_candidates(var: &dyn Fn(&str) -> Option<std::ffi::OsString>, home: Option<&Path>, here: Option<&Path>) -> Vec<PathBuf> {
    let exe = exe_name();
    let mut out = Vec::new();
    if cfg!(windows) {
        for root in ["LOCALAPPDATA"].iter().filter_map(|v| var(v)).map(|r| PathBuf::from(r).join("Programs")).chain(["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(|v| var(v)).map(PathBuf::from)) {
            out.push(root.join("ArtCraft").join("PhotoCraft").join(&exe));
            out.push(root.join("PhotoCraft").join(&exe));
        }
    }
    if cfg!(target_os = "macos") {
        let bundle = Path::new("PhotoCraft.app").join("Contents").join("MacOS").join("PhotoCraft");
        out.push(Path::new("/Applications").join(&bundle));
        if let Some(home) = home { out.push(home.join("Applications").join(&bundle)); }
    }
    if cfg!(all(unix, not(target_os = "macos"))) {
        let data = var("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home.map(|h| h.join(".local").join("share")));
        if let Some(desktop) = data.map(|d| d.join("applications").join("ai.storyteller.photocraft.desktop"))
            && let Some(p) = std::fs::read_to_string(desktop).ok().and_then(|text| desktop_exec(&text)) {
            out.push(p);
        }
        out.extend(["/usr/bin", "/usr/local/bin", "/opt/photocraft"].iter().map(|d| Path::new(d).join(&exe)));
        if let Some(home) = home {
            out.push(home.join(".local").join("bin").join(&exe));
            out.push(home.join("Applications").join(&exe));
        }
    }
    // Next to SubCraft: a sibling app folder in one suite folder, or the same folder.
    if let Some(dir) = here.and_then(Path::parent) {
        out.push(dir.join(&exe));
        if let Some(parent) = dir.parent() {
            out.push(parent.join("PhotoCraft").join(&exe));
            out.push(parent.join("photocraft").join(&exe));
        }
    }
    out
}

/// The program an AppImage's `.desktop` entry starts: the first word of `Exec=`, quotes removed
/// (PhotoCraft's AppRun writes `Exec="/path/to/PhotoCraft.AppImage" %F`).
fn desktop_exec(text: &str) -> Option<PathBuf> {
    let line = text.lines().map(str::trim).find_map(|l| l.strip_prefix("Exec="))?.trim();
    let prog = match line.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => line.split_whitespace().next()?,
    };
    let path = PathBuf::from(prog);
    path.is_absolute().then_some(path)
}

/// Windows: the MSI writes `App Paths\photocraft.exe` and `Software\PhotoCraft\InstallDir` in the
/// hive it installed for (HKCU for "just me", HKLM for everyone).
#[cfg(windows)]
fn registry_candidates() -> Vec<PathBuf> {
    use winreg::{RegKey, enums::*};
    let mut out = Vec::new();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let root = RegKey::predef(hive);
            if let Ok(key) = root.open_subkey_with_flags(r"Software\Microsoft\Windows\CurrentVersion\App Paths\photocraft.exe", KEY_READ | view)
                && let Ok(p) = key.get_value::<String, _>("") {
                out.push(PathBuf::from(p.trim_matches('"')));
            }
            if let Ok(key) = root.open_subkey_with_flags(r"Software\PhotoCraft", KEY_READ | view)
                && let Ok(dir) = key.get_value::<String, _>("InstallDir") {
                out.push(PathBuf::from(dir.trim_matches('"')).join("photocraft.exe"));
            }
        }
    }
    out
}

#[cfg(not(windows))]
fn registry_candidates() -> Vec<PathBuf> {
    Vec::new()
}

/// The PhotoCraft executable: [`EXECUTABLE_ENV`], then `chosen` (the path the user picked in
/// SubCraft), then `photocraft` on `PATH`, then where PhotoCraft's installers put it (Windows
/// registry and install folders, macOS app bundle, Linux AppImage entry; see
/// [`install_candidates`]), then a sibling development checkout (`…/photocraft/target/{release,debug}`).
pub fn find_executable(chosen: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(EXECUTABLE_ENV).map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    if let Some(p) = chosen.filter(|p| p.is_file()) {
        return Some(p.to_path_buf());
    }
    let exe = exe_name();
    if let Some(p) = std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(&exe)).find(|p| p.is_file())) {
        return Some(p);
    }
    let here = std::env::current_exe().ok();
    let var = |name: &str| std::env::var_os(name);
    if let Some(p) = registry_candidates().into_iter().chain(install_candidates(&var, dirs::home_dir().as_deref(), here.as_deref()))
        .find(|p| p.is_file() && here.as_deref() != Some(p.as_path())) {
        return Some(p);
    }
    here?.ancestors().skip(1).find_map(|dir| {
        ["release", "debug"].iter().map(|profile| dir.join("photocraft").join("target").join(profile).join(&exe)).find(|p| p.is_file())
    })
}

/// The program inside a picked path: a macOS `PhotoCraft.app` bundle becomes its binary.
pub fn resolve_choice(picked: &Path) -> PathBuf {
    if picked.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")) {
        return picked.join("Contents").join("MacOS").join("PhotoCraft");
    }
    picked.to_path_buf()
}

/// Message when PhotoCraft cannot be found; the UI then offers to locate it.
pub const NOT_FOUND: &str = "PhotoCraft was not found";

/// Opens `paths` in PhotoCraft (one process; it shows each file as a document). `chosen` is the
/// program the user picked in SubCraft, if any.
pub fn launch(chosen: Option<&Path>, paths: &[PathBuf]) -> Result<(), String> {
    let exe = find_executable(chosen).ok_or_else(|| NOT_FOUND.to_string())?;
    std::process::Command::new(&exe).args(paths).spawn().map(|_| ()).map_err(|e| format!("cannot start {}: {e}", exe.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Linux only: Unix paths are not absolute on Windows.
    #[cfg(unix)]
    #[test]
    fn appimage_desktop_entry_names_the_appimage() {
        let text = "[Desktop Entry]\nName=PhotoCraft\nExec=\"/home/me/Apps/PhotoCraft 0.6.AppImage\" %F\nIcon=x\n";
        assert_eq!(desktop_exec(text), Some(PathBuf::from("/home/me/Apps/PhotoCraft 0.6.AppImage")));
        assert_eq!(desktop_exec("Exec=/opt/pc/photocraft %F"), Some(PathBuf::from("/opt/pc/photocraft")));
        // A bare command is found through PATH, not here.
        assert_eq!(desktop_exec("Exec=photocraft %F"), None);
        assert_eq!(desktop_exec("Name=PhotoCraft"), None);
    }

    #[test]
    fn a_picked_mac_bundle_means_its_program() {
        assert_eq!(resolve_choice(Path::new("/Applications/PhotoCraft.app")), Path::new("/Applications/PhotoCraft.app/Contents/MacOS/PhotoCraft"));
        assert_eq!(resolve_choice(Path::new("D:/Tools/photocraft.exe")), Path::new("D:/Tools/photocraft.exe"));
        assert!(looks_like_photocraft(Path::new("C:/x/PhotoCraft.exe")));
        assert!(looks_like_photocraft(Path::new("/a/PhotoCraft.app/Contents/MacOS/PhotoCraft")));
        assert!(looks_like_photocraft(Path::new("/a/photocraft-0.6.0-linux-x86_64.AppImage")));
        assert!(!looks_like_photocraft(Path::new("C:/x/notepad.exe")));
    }

    /// The folders PhotoCraft's installers use are searched (issue: "Send to PhotoCraft says it is
    /// not installed, but it is": the MSI does not put PhotoCraft on PATH).
    #[test]
    fn installer_folders_are_candidates() {
        let root = std::env::temp_dir().join(format!("subcraft-photocraft-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let local = root.join("Local");
        let pf = root.join("ProgramFiles");
        let home = root.join("home");
        std::fs::create_dir_all(home.join(".local/share/applications")).unwrap();
        std::fs::write(home.join(".local/share/applications/ai.storyteller.photocraft.desktop"), "Exec=\"/apps/PhotoCraft.AppImage\" %F\n").unwrap();
        let vars = |name: &str| match name {
            "LOCALAPPDATA" => Some(local.clone().into_os_string()),
            "ProgramFiles" => Some(pf.clone().into_os_string()),
            _ => None,
        };
        let here = root.join("Suite").join("SubCraft").join(format!("subcraft{}", std::env::consts::EXE_SUFFIX));
        let list = install_candidates(&vars, Some(&home), Some(&here));
        let exe = exe_name();
        let has = |p: PathBuf| assert!(list.contains(&p), "{} missing from {list:#?}", p.display());
        if cfg!(windows) {
            has(local.join("Programs").join("ArtCraft").join("PhotoCraft").join(&exe));
            has(pf.join("ArtCraft").join("PhotoCraft").join(&exe));
        } else {
            assert!(!list.iter().any(|p| p.starts_with(&local) || p.starts_with(&pf)), "Windows folders only on Windows");
        }
        if cfg!(target_os = "macos") {
            has(PathBuf::from("/Applications/PhotoCraft.app/Contents/MacOS/PhotoCraft"));
            has(home.join("Applications/PhotoCraft.app/Contents/MacOS/PhotoCraft"));
        }
        if cfg!(all(unix, not(target_os = "macos"))) {
            has(PathBuf::from("/apps/PhotoCraft.AppImage"));
            has(PathBuf::from("/usr/bin").join(&exe));
        }
        // Both apps in one suite folder.
        has(root.join("Suite").join("PhotoCraft").join(&exe));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_chosen_program_is_used_and_a_missing_one_is_skipped() {
        let dir = std::env::temp_dir().join(format!("subcraft-photocraft-chosen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let picked = dir.join(exe_name());
        std::fs::write(&picked, b"").unwrap();
        if std::env::var_os(EXECUTABLE_ENV).is_none() {
            assert_eq!(find_executable(Some(&picked)), Some(picked.clone()));
        }
        let gone = dir.join("gone").join(exe_name());
        assert_ne!(find_executable(Some(&gone)), Some(gone));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
