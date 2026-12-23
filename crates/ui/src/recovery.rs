//! Autosave in the UI: the "didn't close properly" prompt and the Preferences window.

use crate::i18n::tr;
use std::time::Duration;

use egui::RichText;
use serde::{Deserialize, Serialize};
use subcraft_app::recovery::{self, Autosaver, RecoveryStore, SessionInfo};
use subcraft_app::{AutosaveEvent, CrashedSession, Session};

use crate::state::UiState;
use crate::theme::{self, TEXT_DIM};
use crate::widgets::{primary_button, secondary_button};

/// eframe storage key of [`Preferences`].
pub const PREFS_KEY: &str = "subcraft_prefs_v1";
pub const DEFAULT_UI_SIZE: u32 = 85;
/// History steps kept by default, and the range Preferences offers.
pub const DEFAULT_HISTORY_STEPS: u32 = 200;
pub const HISTORY_STEPS_RANGE: std::ops::RangeInclusive<u32> = 20..=1000;
/// The default before 85%: preferences still on it move to the new default once.
const OLD_DEFAULT_UI_SIZE: u32 = 95;
pub const UI_SIZE_RANGE: std::ops::RangeInclusive<u32> = 75..=150;
/// The 3D view's plain background (linear RGB), as before the setting existed.
pub const DEFAULT_BACKGROUND: [f32; 3] = [0.018, 0.019, 0.022];

/// The pages of the Settings window (Painter: General, Shortcuts, Libraries).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    General,
    Shortcuts,
    Libraries,
}

/// User settings kept between runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// Scales all text, icons and widgets together, independently of native display DPI.
    pub ui_size_percent: u32,
    /// Display sizes only; independent of source images and document texture resolution.
    pub shelf_preview_size: u32,
    pub layer_preview_size: u32,
    /// Painter's automatic updates of the Assets panel, and how often (minutes, 0 = every few
    /// seconds).
    pub auto_update_assets: bool,
    pub auto_update_minutes: u32,
    /// Painter's "Use simplified thumbnails" (Settings > General > Layer stack).
    pub simplified_layer_thumbnails: bool,
    /// Panel tabs that don't fit their panel's width wrap onto more rows instead of
    /// scrolling (issue #637, "stacked tabs").
    pub stacked_tabs: bool,
    /// Assets panel in List view (one row per asset) instead of thumbnails.
    pub shelf_list_view: bool,
    /// Assets panel saved searches (Painter keeps them in Shelf.ini).
    pub shelf_saved_searches: Vec<crate::panels::shelf::SavedSearch>,
    /// Settings > Libraries: library folders added besides your_assets.
    pub extra_libraries: Vec<crate::libraries::LibraryPath>,
    /// The library new presets and imports go to (`your_assets` or an extra library's name).
    pub default_library: String,
    /// Ids of the plugins switched off in the Plugins window (plugins are on when installed).
    pub disabled_plugins: Vec<String>,
    /// Minutes between autosaves; 0 turns the timer off.
    pub autosave_minutes: u32,
    /// Recovery copies kept.
    pub autosave_keep: usize,
    /// Earlier saves kept next to the project file (File > Version history); 0 turns it off.
    pub keep_versions: usize,
    /// Painter's maximum number of history (undo) steps.
    pub history_steps: u32,
    pub show_welcome: bool,
    /// Desktop: look for a newer release in the background at startup and point at the update
    /// button when there is one.
    pub check_updates_on_start: bool,
    /// Bake ambient occlusion and thickness on the graphics card when one is available (the
    /// processor is the fallback and the reference).
    pub use_gpu_baking: bool,
    /// Further graphics cards that bake at the same time as the main one (multi-GPU baking,
    /// `subcraft_render::ray_bake::BakeDevice::key`). Empty: the main card only.
    pub extra_bake_gpus: Vec<String>,
    /// Painter's "Only display the selected material when painting": the other texture sets are
    /// hidden in the 3D view while a stroke is in progress.
    pub only_selected_set_painting: bool,
    /// A stroke while a fill layer, folder, path or text layer is selected paints on a new paint
    /// layer above it. Off: the stroke is refused.
    pub auto_paint_layer: bool,
    /// Mouse navigation of the 3D view.
    pub nav_scheme: crate::nav::NavScheme,
    /// Windows: which pen API gives the pressure (Windows Ink, Wintab, or Automatic).
    pub tablet_api: crate::tablet::TabletApi,
    /// What a finger on a touchscreen does: move the camera (default) or act as a mouse.
    pub touch_mode: crate::touch::TouchMode,
    /// Touch-friendly controls: larger buttons, sliders, scroll bars and spacing.
    pub touch_friendly: bool,
    /// Which window buttons the top bar shows, or the system's title bar (issue #822).
    pub title_bar: crate::window_frame::TitleBar,
    /// Orbit around the point of the model under the cursor (as Painter does) instead of the
    /// centre of the view.
    pub orbit_around_cursor: bool,
    /// Settings > General > Camera: rotation, zoom and wheel speeds and directions.
    pub camera_speed: crate::nav::CameraSpeed,
    /// Folder of a "SubCraft Materials" pack (Settings > Libraries); empty = none. Its materials
    /// show in the Assets panel's Materials tab.
    pub materials_pack: String,
    /// Window > Toolbars: the tool rail and the status bar.
    pub show_tools_toolbar: bool,
    pub show_status_bar: bool,
    /// Window > Toolbars > Docks: the closed panels' buttons in the header.
    pub show_docks_toolbar: bool,
    /// The tool rail docked on the right edge of the window instead of the left (Painter lets
    /// the tool bar be dragged to either edge).
    pub tools_on_right: bool,
    /// Which keyboard shortcut table is active (SubCraft default or Substance Painter).
    pub keymap: subcraft_app::KeymapPreset,
    /// Keys the user rebound in Settings > Shortcuts, on top of `keymap`.
    pub custom_keys: subcraft_app::CustomKeys,
    /// Camera mouse gestures the user rebound (Painter navigation).
    pub custom_mouse: crate::nav::MouseBindings,
    /// Background of the 3D view, linear RGB: a vertical gradient from bottom to top.
    pub background_bottom: [f32; 3],
    pub background_top: [f32; 3],
    /// UV tiling of new fill layers.
    pub default_uv_scale: f32,
    /// Folder for re-creatable files (empty = SubCraft's data folder).
    pub cache_dir: String,
    /// Blend layers on the graphics card when one is available and the edit is big (the
    /// processor is the fallback and the reference).
    pub use_gpu_compositing: bool,
    /// 3D view toolbar settings.
    pub viewport: crate::viewport_bar::ViewportPrefs,
    /// The choices made in the New Project window last time.
    pub new_project: subcraft_app::new_project::NewProjectSettings,
    /// Interface language (English when absent from an older settings file).
    pub language: crate::i18n::Language,
    /// Interface colours (Dark when absent from an older settings file).
    pub theme: crate::theme::ThemeKind,
    /// Accent colour picked by the user (sRGB), used by every theme; `None` keeps each theme's
    /// own (orange, or grey in Monochrome).
    pub accent_color: Option<[u8; 3]>,
    /// Last brush colours picked (linear RGB, newest first, at most
    /// [`crate::color_picker::MAX_RECENT`]).
    pub recent_colors: Vec<[f32; 3]>,
    /// The colour pickers' "Pick a colour" reads the colour shown on screen in the 3D and 2D
    /// views too (lit, as displayed) instead of the material's own value, which is what the
    /// Eyedropper tool takes (issue #804). Off by default.
    pub picker_reads_screen: bool,
    /// The PhotoCraft program picked by the user for Edit in PhotoCraft, when it was not found
    /// where PhotoCraft installs itself (empty = search for it).
    pub photocraft_path: String,
    /// The 85% default has been applied (settings saved before it were on 95%; they load
    /// with this false).
    #[serde(default)]
    pub ui_size_85: bool,
    /// Launch count and the answer to the Discord invitation.
    pub community: crate::community::CommunityPrefs,
}

impl Preferences {
    /// Read stored preferences, keeping every setting that still parses. One value this build does
    /// not know (a language or keymap written by a newer version, a `null` number) used to fail
    /// the whole parse and silently reset all preferences.
    pub fn from_json_lenient(json: &str) -> Self {
        // Only an object is a preferences file (serde would also take an array as the fields in order).
        let Ok(serde_json::Value::Object(stored)) = serde_json::from_str::<serde_json::Value>(json) else { return Self::default() };
        if let Ok(p) = serde_json::from_str(json) {
            return p;
        }
        let Ok(serde_json::Value::Object(mut merged)) = serde_json::to_value(Self::default()) else { return Self::default() };
        for (key, value) in stored {
            let Some(slot) = merged.get_mut(&key) else { continue };
            let default = std::mem::replace(slot, value);
            if serde_json::from_value::<Self>(serde_json::Value::Object(merged.clone())).is_err() {
                log::warn!("preference \"{key}\" has a value this version does not understand; using the default");
                merged.insert(key, default);
            }
        }
        serde_json::from_value(serde_json::Value::Object(merged)).unwrap_or_default()
    }
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            ui_size_percent: DEFAULT_UI_SIZE,
            shelf_preview_size: 88,
            layer_preview_size: 36,
            auto_update_assets: false,
            auto_update_minutes: 5,
            simplified_layer_thumbnails: false,
            stacked_tabs: true,
            shelf_list_view: false,
            shelf_saved_searches: Vec::new(),
            extra_libraries: Vec::new(),
            default_library: crate::panels::shelf_filter::YOURS.to_string(),
            disabled_plugins: Vec::new(),
            autosave_minutes: (recovery::DEFAULT_INTERVAL.as_secs() / 60) as u32,
            autosave_keep: recovery::DEFAULT_KEEP,
            keep_versions: subcraft_app::versions::DEFAULT_KEEP,
            history_steps: DEFAULT_HISTORY_STEPS,
            show_welcome: true,
            check_updates_on_start: true,
            use_gpu_baking: true,
            extra_bake_gpus: Vec::new(),
            only_selected_set_painting: false,
            auto_paint_layer: true,
            nav_scheme: Default::default(),
            tablet_api: Default::default(),
            touch_mode: Default::default(),
            touch_friendly: false,
            title_bar: Default::default(),
            orbit_around_cursor: true,
            camera_speed: Default::default(),
            materials_pack: String::new(),
            show_tools_toolbar: true,
            show_docks_toolbar: true,
            tools_on_right: false,
            show_status_bar: true,
            keymap: Default::default(),
            custom_keys: Default::default(),
            custom_mouse: Default::default(),
            background_bottom: DEFAULT_BACKGROUND,
            background_top: DEFAULT_BACKGROUND,
            default_uv_scale: 1.0,
            cache_dir: String::new(),
            use_gpu_compositing: true,
            viewport: Default::default(),
            new_project: Default::default(),
            language: Default::default(),
            theme: Default::default(),
            accent_color: None,
            recent_colors: Vec::new(),
            picker_reads_screen: false,
            photocraft_path: String::new(),
            ui_size_85: true,
            community: Default::default(),
        }
    }
}

impl Preferences {
    /// The key bindings in force: the chosen key set plus the user's rebinds.
    pub fn keys(&self) -> subcraft_app::Keymap {
        subcraft_app::Keymap::new(self.keymap, self.custom_keys.clone())
    }
    pub fn apply_ui_size(&mut self, ctx: &egui::Context) {
        if !self.ui_size_85 {
            if self.ui_size_percent == OLD_DEFAULT_UI_SIZE {
                self.ui_size_percent = DEFAULT_UI_SIZE;
            }
            self.ui_size_85 = true;
        }
        self.ui_size_percent = self.ui_size_percent.clamp(*UI_SIZE_RANGE.start(), *UI_SIZE_RANGE.end());
        let zoom = self.ui_size_percent as f32 / 100.0;
        if (ctx.zoom_factor() - zoom).abs() > 0.0001 {
            ctx.set_zoom_factor(zoom);
        }
    }
    pub fn interval(&self) -> Duration {
        Duration::from_secs(u64::from(self.autosave_minutes) * 60)
    }
}

/// Autosave + recovery state of the window.
pub struct RecoveryUi {
    pub autosaver: Autosaver,
    /// Crashed sessions still to ask about (newest first).
    pub crashed: Vec<CrashedSession>,
    pub store: Option<RecoveryStore>,
    pub prefs: Preferences,
    pub show_prefs: bool,
    /// The page shown in the Settings window.
    pub prefs_tab: SettingsTab,
    /// Settings > Shortcuts is waiting for a key or a click (global shortcuts are off meanwhile).
    pub capture: Option<crate::shortcut_editor::Capture>,
    /// Time of the last finished autosave (for the status bar).
    pub last_saved: Option<std::time::SystemTime>,
}

impl RecoveryUi {
    /// Look for crashed sessions, then claim a folder for this one. `interval` overrides the
    /// preference (command line).
    pub fn start(session: &Session, prefs: Preferences, interval: Option<Duration>) -> Self {
        let store = RecoveryStore::default_store();
        let crashed = store.as_ref().map(RecoveryStore::crashed).unwrap_or_default();
        let live = store.as_ref().and_then(|s| match s.begin_session(&SessionInfo::for_session(session), prefs.autosave_keep) {
            Ok(l) => Some(l),
            Err(e) => {
                log::warn!("autosave disabled: could not create the recovery folder in {}: {e}", s.root().display());
                None
            }
        });
        if let Some(l) = &live {
            log::info!("recovery copies go to {}", l.dir().display());
        }
        let autosaver = Autosaver::new(live, interval.unwrap_or(prefs.interval()));
        Self { autosaver, crashed, store, prefs, show_prefs: false, prefs_tab: SettingsTab::General, capture: None, last_saved: None }
    }

    /// No autosave, no prompt (tests, scripted runs without a data folder).
    pub fn disabled() -> Self {
        Self {
            autosaver: Autosaver::disabled(),
            crashed: Vec::new(),
            store: None,
            prefs: Preferences::default(),
            show_prefs: false,
            prefs_tab: SettingsTab::General,
            capture: None,
            last_saved: None,
        }
    }
}

/// Recover the newest crashed session into `state` (prompt button or `--recover`).
pub fn recover(state: &mut UiState, crashed: CrashedSession, now: f64) {
    match Session::recover(&crashed) {
        Ok(session) => {
            let name = crashed.info.name.clone();
            state.set_session(session);
            if let Some(live) = state.recovery.autosaver.live()
                && let Err(e) = live.adopt(crashed)
            {
                log::warn!("recovery copies not moved: {e}");
            }
            state.set_status(format!("Recovered \"{name}\". Save it to keep it."), now);
        }
        Err(e) => state.set_status(format!("Could not recover: {e}"), now),
    }
}

/// Per frame: autosave tick and status.
pub fn tick(state: &mut UiState, ctx: &egui::Context, now: f64) {
    let rec = &mut state.recovery;
    if let Some(event) = rec.autosaver.tick(&state.session, web_time::Instant::now()) {
        match event {
            AutosaveEvent::Saved(path) => {
                log::info!("autosaved to {}", path.display());
                rec.last_saved = Some(std::time::SystemTime::now());
            }
            AutosaveEvent::Failed(e) => {
                log::warn!("autosave failed: {e}");
                state.set_status(format!("Autosave failed: {e}"), now);
            }
        }
    }
    let rec = &mut state.recovery;
    if rec.autosaver.is_saving() {
        ctx.request_repaint_after(Duration::from_millis(200));
    } else if state.session.is_modified() && rec.autosaver.is_enabled() {
        // Wake up now and then so the timer fires even while the user is idle.
        ctx.request_repaint_after(Duration::from_secs(15));
    }
}


/// "SubCraft didn't close properly" modal, one crashed session at a time.
pub fn prompt(state: &mut UiState, ctx: &egui::Context, now: f64) {
    let Some(crashed) = state.recovery.crashed.first().cloned() else { return };
    enum Choice {
        Recover,
        Discard,
        Folder,
    }
    let mut choice = None;
    egui::Modal::new(egui::Id::new("recover_prompt")).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.label(RichText::new(tr("SubCraft didn't close properly")).font(theme::font_strong(15.0)));
        ui.add_space(4.0);
        ui.label(RichText::new(tr("Recover your last session?")).color(TEXT_DIM()));
        ui.add_space(10.0);
        egui::Grid::new("recover_grid").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
            let dim = |t: &str| RichText::new(t).color(theme::TEXT_FAINT());
            ui.label(dim("Project"));
            ui.add(egui::Label::new(&crashed.info.name).wrap());
            ui.end_row();
            if let Some(p) = &crashed.info.project_path {
                ui.label(dim("File"));
                let name = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
                ui.label(name).on_hover_text(format!("{}

Saving the recovered project writes back to this file.", p.display()));
                ui.end_row();
            }
            ui.label(dim("Last autosave"));
            ui.label(ago(crashed.saved_at));
            ui.end_row();
        });
        if state.recovery.crashed.len() > 1 {
            ui.add_space(6.0);
            ui.label(RichText::new(format!("{} more session(s) to recover after this one.", state.recovery.crashed.len() - 1)).color(theme::TEXT_FAINT()));
        }
        ui.add_space(14.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if primary_button(ui, tr("Recover")).clicked() {
                choice = Some(Choice::Recover);
            }
            if secondary_button(ui, tr("Discard")).on_hover_text(tr("Delete the recovery copies")).clicked() {
                choice = Some(Choice::Discard);
            }
            if secondary_button(ui, tr("Show folder")).clicked() {
                choice = Some(Choice::Folder);
            }
        });
    });
    match choice {
        Some(Choice::Recover) => {
            let c = state.recovery.crashed.remove(0);
            recover(state, c, now);
        }
        Some(Choice::Discard) => {
            let c = state.recovery.crashed.remove(0);
            if let Err(e) = c.discard() {
                state.set_status(format!("Could not delete the recovery copies: {e}"), now);
            }
        }
        Some(Choice::Folder) => crate::panels::shelf::show_in_folder(crashed.latest()),
        None => {}
    }
}

/// "3 min ago" style age of a file time.
fn ago(t: std::time::SystemTime) -> String {
    let secs = t.elapsed().map_or(0, |d| d.as_secs());
    match secs {
        0..60 => "less than a minute ago".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => format!("{} days ago", secs / 86400),
    }
}

/// File / Edit → Preferences. UI size is the first setting and applies without a restart.
pub fn preferences_window(state: &mut UiState, ctx: &egui::Context) {
    let graphics = &mut state.graphics;
    let tablet_status = state.tablet.status();
    let rec = &mut state.recovery;
    if !rec.show_prefs {
        return;
    }
    if rec.prefs_tab == SettingsTab::Shortcuts {
        shortcuts_page(state, ctx);
        return;
    }
    if rec.prefs_tab == SettingsTab::Libraries {
        libraries_page(state, ctx);
        return;
    }
    let mut open = true;
    let mut tab = SettingsTab::General;
    crate::widgets::window(ctx, RichText::new(tr("Settings")).font(theme::font_strong(14.0))).id(egui::Id::new("settings_window")).open(&mut open).collapsible(false).resizable(false).default_height(620.0).show(ctx, |ui| {
        settings_tabs(ui, &mut tab);
        ui.set_width(380.0);
        egui::ScrollArea::vertical().max_height((ctx.content_rect().height() - 140.0).max(200.0)).show(ui, |ui| {
        ui.label(RichText::new(tr("Interface")).font(theme::font_strong(12.5)));
        ui.horizontal(|ui| {
            ui.label(tr("Language"));
            let combo = egui::ComboBox::from_id_salt("ui_language").selected_text(rec.prefs.language.native_name()).show_ui(ui, |ui| {
                for language in crate::i18n::Language::ALL {
                    ui.selectable_value(&mut rec.prefs.language, language, language.native_name());
                }
            });
            // `--capture-tool language-picker` opens the dropdown (egui's combo popup id is the button id + "popup").
            if ui.ctx().data_mut(|d| d.remove_temp::<bool>(egui::Id::new("capture_language_picker"))).unwrap_or(false) {
                egui::Popup::open_id(ui.ctx(), combo.response.id.with("popup"));
            }
        });
        if !crate::i18n::font_available(rec.prefs.language) {
            ui.label(RichText::new(tr("No system font with these characters was found, so text may show as boxes. Set SUBCRAFT_CJK_FONT to a .ttf or .ttc file.")).small().color(theme::WARNING()));
        }
        ui.horizontal(|ui| {
            ui.label(tr("Theme"));
            let name = |kind: crate::theme::ThemeKind| match kind {
                crate::theme::ThemeKind::Dark => tr("Dark"),
                crate::theme::ThemeKind::Light => tr("Light"),
                crate::theme::ThemeKind::Painter => tr("Painter-style"),
                crate::theme::ThemeKind::Monochrome => tr("Monochrome"),
            };
            egui::ComboBox::from_id_salt("ui_theme").selected_text(name(rec.prefs.theme)).show_ui(ui, |ui| {
                for kind in crate::theme::ThemeKind::ALL {
                    ui.selectable_value(&mut rec.prefs.theme, kind, name(kind));
                }
            })
            .response
            .on_hover_text(tr("Colours of the panels and controls. The 3D view background is set under Background color."));
        });
        accent_color_row(ui, &mut rec.prefs.accent_color, theme::current());
        title_bar_row(ui, &mut rec.prefs);
        ui.horizontal(|ui| {
            let l = crate::reset_row::label(ui, tr("UI size"));
            ui.spacing_mut().slider_width = 155.0;
            let r = ui.add(egui::Slider::new(&mut rec.prefs.ui_size_percent, UI_SIZE_RANGE).step_by(5.0).suffix("%"));
            crate::reset_row::reset(ui, &l, &r, &mut rec.prefs.ui_size_percent, &DEFAULT_UI_SIZE);
            if secondary_button(ui, tr("Reset")).on_hover_text(tr("Reset UI size to 85%")).clicked() {
                rec.prefs.ui_size_percent = DEFAULT_UI_SIZE;
            }
        });
        ui.label(RichText::new(tr("Scale text, icons and controls together. Default: 85%.")).small().color(TEXT_DIM()));
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);
        crate::graphics::controls(graphics, ui);
        pref_check(ui, &mut rec.prefs.show_welcome, PREF_DEFAULTS.show_welcome, tr("Show welcome screen on startup"));
        pref_check(ui, &mut rec.prefs.check_updates_on_start, PREF_DEFAULTS.check_updates_on_start, tr("Check for updates when SubCraft starts"))
            .on_hover_text(tr("Asks GitHub for the latest release in the background and points at the update button when there is a new one."));
        pref_check(ui, &mut rec.prefs.use_gpu_baking, PREF_DEFAULTS.use_gpu_baking, tr("Use GPU for baking"))
            .on_hover_text("Bakes ambient occlusion and thickness on the graphics card, much faster on big meshes. If it is off or fails, the processor bakes them instead. The Bake window shows which one ran.");
        if rec.prefs.use_gpu_baking {
            bake_gpu_list(ui, &mut rec.prefs);
        }
        pref_check(ui, &mut rec.prefs.simplified_layer_thumbnails, PREF_DEFAULTS.simplified_layer_thumbnails, "Use simplified thumbnails")
            .on_hover_text("The layer stack shows a plain icon instead of rendering each layer, mask and effect preview: faster with heavy stacks.");
        pref_check(ui, &mut rec.prefs.stacked_tabs, PREF_DEFAULTS.stacked_tabs, "Stack panel tabs on more rows")
            .on_hover_text("When a panel has more tabs than fit its width, they wrap onto a second row (and more) so every tab stays visible. Off: one row that scrolls with the mouse wheel.");
        pref_check(ui, &mut rec.prefs.only_selected_set_painting, PREF_DEFAULTS.only_selected_set_painting, "Only display the selected material when painting")
            .on_hover_text("While a stroke is in progress the 3D view shows only the texture set being painted, so nothing in front of it gets in the way.");
        pref_check(ui, &mut rec.prefs.auto_paint_layer, PREF_DEFAULTS.auto_paint_layer, tr("Add a paint layer when the selected layer can't be painted"))
            .on_hover_text(tr("On: a stroke on a fill layer or a folder goes on a new paint layer above it. Off: no layer is added, and the brush cursor shows that you need to select a paint layer."));
        ui.horizontal(|ui| {
            let l = crate::reset_row::label(ui, tr("3D navigation"));
            let r = egui::ComboBox::from_id_salt("nav_scheme").selected_text(rec.prefs.nav_scheme.label()).show_ui(ui, |ui| {
                for scheme in crate::nav::NavScheme::ALL {
                    ui.selectable_value(&mut rec.prefs.nav_scheme, scheme, scheme.label());
                }
            }).response;
            crate::reset_row::reset(ui, &l, &r, &mut rec.prefs.nav_scheme, &PREF_DEFAULTS.nav_scheme);
        });
        for (what, how) in rec.prefs.nav_scheme.help() {
            ui.label(RichText::new(format!("{what}: {how}")).small().color(TEXT_DIM()));
        }
        if cfg!(windows) {
            tablet_api_row(ui, &mut rec.prefs, tablet_status.as_deref());
        }
        touch_rows(ui, &mut rec.prefs);
        general_view_settings(ui, &mut rec.prefs);
        pref_check(ui, &mut rec.prefs.orbit_around_cursor, PREF_DEFAULTS.orbit_around_cursor, "Orbit around the point under the cursor")
            .on_hover_text("Starting an orbit over the model turns the view around that point of the surface, as Substance Painter does. Over the background the last point is kept. Off: the view always turns around its centre. F frames the model and forgets the point.");
        let speed = &mut rec.prefs.camera_speed;
        let ds = PREF_DEFAULTS.camera_speed;
        egui::Grid::new("camera_speed").num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
            use crate::reset_row::{label, reset};
            let l = label(ui, tr("Rotation speed"));
            let r = ui.add(egui::Slider::new(&mut speed.rotation, crate::nav::CAMERA_SPEED_RANGE).logarithmic(true));
            reset(ui, &l, &r, &mut speed.rotation, &ds.rotation);
            ui.label("");
            ui.end_row();
            let l = label(ui, tr("Zoom speed"));
            let r = ui.add(egui::Slider::new(&mut speed.zoom, crate::nav::CAMERA_SPEED_RANGE).logarithmic(true));
            reset(ui, &l, &r, &mut speed.zoom, &ds.zoom);
            pref_check(ui, &mut speed.zoom_invert, ds.zoom_invert, tr("Inverse direction"));
            ui.end_row();
            let l = label(ui, tr("Zoom axis"));
            let r = egui::ComboBox::from_id_salt("zoom_axis").selected_text(tr(speed.zoom_axis.label())).show_ui(ui, |ui| {
                for axis in crate::nav::ZoomAxis::ALL {
                    ui.selectable_value(&mut speed.zoom_axis, axis, tr(axis.label()));
                }
            }).response.on_hover_text(tr("Which way a zoom drag (Alt+RMB) moves the camera: Vertical, down zooms out; Horizontal, right zooms in."));
            reset(ui, &l, &r, &mut speed.zoom_axis, &ds.zoom_axis);
            ui.label("");
            ui.end_row();
            let l = label(ui, tr("Wheel speed"));
            let r = ui.add(egui::Slider::new(&mut speed.wheel, crate::nav::CAMERA_SPEED_RANGE).logarithmic(true));
            reset(ui, &l, &r, &mut speed.wheel, &ds.wheel);
            pref_check(ui, &mut speed.wheel_invert, ds.wheel_invert, tr("Invert zoom"))
                .on_hover_text(tr("Off: turning the wheel forward zooms in, as in Painter. On: forward zooms out. Applies to the 3D and 2D views."));
            ui.end_row();
        });
        ui.horizontal(|ui| {
            ui.label(tr("Keyboard shortcuts"));
            ui.label(RichText::new(rec.prefs.keymap.label()).color(theme::ACCENT()));
            if ui.button(tr("Edit…")).clicked() {
                tab = SettingsTab::Shortcuts;
            }
        });
        if pref_check(ui, &mut rec.prefs.use_gpu_compositing, PREF_DEFAULTS.use_gpu_compositing, tr("Use GPU for compositing"))
            .on_hover_text("Blends layers on the graphics card for big edits (opening a project, changing a layer under many others) on texture sets of 2048 and larger. Procedural fills, generator masks and blur-type filters are still computed by the processor, and sets with blur-type filters use the processor entirely. Small edits such as brush strokes always use the processor.")
            .changed()
        {
            subcraft_compositor::gpu::set_gpu_compositing_enabled(rec.prefs.use_gpu_compositing && !subcraft_app::safe_mode::is_active());
        }
        ui.add_space(10.0);
        ui.label(RichText::new(tr("Rendering mode")).font(theme::font_strong(12.5)));
        ui.add_space(4.0);
        ui.label(RichText::new(tr("Path-traced preview of the 3D view (F10 or Render in its toolbar).")).color(TEXT_DIM()));
        crate::viewport_bar::rendering_settings(ui, &mut rec.prefs.viewport);
        ui.add_space(10.0);
        ui.label(RichText::new(tr("Autosave")).font(theme::font_strong(12.5)));
        ui.add_space(4.0);
        ui.label(RichText::new(tr("Recovery copies of the open project are written in the background to SubCraft's data folder, never over your own file.")).color(TEXT_DIM()));
        ui.add_space(8.0);
        egui::Grid::new("prefs_grid").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            let dim_label = |ui: &mut egui::Ui, text: &str| ui.add(egui::Label::new(RichText::new(text).color(TEXT_DIM())).sense(egui::Sense::click()));
            let d = &*PREF_DEFAULTS;
            let l = dim_label(ui, tr("Every"));
            let r = ui.add(egui::Slider::new(&mut rec.prefs.autosave_minutes, 0..=30).suffix(" min").custom_formatter(|v, _| if v == 0.0 { "off".into() } else { format!("{v}") }));
            crate::reset_row::reset(ui, &l, &r, &mut rec.prefs.autosave_minutes, &d.autosave_minutes);
            ui.end_row();
            let l = dim_label(ui, tr("Keep"));
            let r = ui.add(egui::Slider::new(&mut rec.prefs.autosave_keep, 1..=10).suffix(" copies"));
            crate::reset_row::reset(ui, &l, &r, &mut rec.prefs.autosave_keep, &d.autosave_keep);
            ui.end_row();
            let l = dim_label(ui, tr("Versions"));
            let r = ui.add(egui::Slider::new(&mut rec.prefs.keep_versions, 0..=50).suffix(" saves").custom_formatter(|v, _| if v == 0.0 { "off".into() } else { format!("{v}") }))
                .on_hover_text(tr("Each Save keeps the file it replaces in a folder next to the project (File > Version history)."));
            crate::reset_row::reset(ui, &l, &r, &mut rec.prefs.keep_versions, &d.keep_versions);
            ui.end_row();
            let l = dim_label(ui, "History");
            let r = ui.add(egui::Slider::new(&mut rec.prefs.history_steps, HISTORY_STEPS_RANGE).suffix(" steps"))
                .on_hover_text("How many undo steps are kept (Painter's maximum number of history steps). More steps use more memory.");
            crate::reset_row::reset(ui, &l, &r, &mut rec.prefs.history_steps, &d.history_steps);
            ui.end_row();
        });
        rec.autosaver.interval = rec.prefs.interval();
        rec.autosaver.set_keep(rec.prefs.autosave_keep);
        if let Some(store) = &rec.store {
            ui.add_space(8.0);
            if secondary_button(ui, tr("Open recovery folder")).clicked() {
                let _ = std::fs::create_dir_all(store.root());
                crate::panels::shelf::show_in_folder(store.root());
            }
        }
        });
    });
    rec.prefs.apply_ui_size(ctx);
    rec.prefs_tab = tab;
    rec.show_prefs = open;
}

/// Settings > General: interface, layer stack, camera and temporary-files options from Painter's list.
/// The default preferences, which Ctrl+click and the right-click menu of a row put back.
static PREF_DEFAULTS: std::sync::LazyLock<Preferences> = std::sync::LazyLock::new(Preferences::default);

/// A preference checkbox with the reset gestures of [`crate::reset_row`].
fn pref_check(ui: &mut egui::Ui, value: &mut bool, default: bool, text: &str) -> egui::Response {
    let r = ui.checkbox(value, text);
    crate::widgets::reset_on(ui, r, value, default)
}

/// The graphics cards bakes can use, listed once per run (enumerating adapters is not free).
fn bake_devices() -> &'static [subcraft_render::ray_bake::BakeDevice] {
    static DEVICES: std::sync::OnceLock<Vec<subcraft_render::ray_bake::BakeDevice>> = std::sync::OnceLock::new();
    DEVICES.get_or_init(subcraft_render::ray_bake::bake_devices)
}

/// Multi-GPU baking (issue #731): one toggle per further graphics card. Shown only when the
/// machine has more than one.
fn bake_gpu_list(ui: &mut egui::Ui, p: &mut Preferences) {
    let devices = bake_devices();
    if devices.len() < 2 {
        return;
    }
    ui.indent("bake_gpus", |ui| {
        ui.label(tr("Bake on these graphics cards:")).on_hover_text(tr("Ambient occlusion, bent normal, thickness and curvature are shared out one map per free card while the processor bakes the other maps. A map is never split, so the slowest card still finishes its own map last."));
        let mut changed = false;
        for d in devices {
            let label = format!("{} ({})", d.name, d.kind);
            if d.main {
                ui.add_enabled(false, egui::Checkbox::new(&mut true, label)).on_disabled_hover_text(tr("The main graphics card always bakes."));
                continue;
            }
            let mut on = p.extra_bake_gpus.contains(&d.key);
            if ui.checkbox(&mut on, label).changed() {
                p.extra_bake_gpus.retain(|k| *k != d.key);
                if on {
                    p.extra_bake_gpus.push(d.key.clone());
                }
                changed = true;
            }
        }
        if changed {
            subcraft_mesh::ray_batch::set_extra_ray_devices(p.extra_bake_gpus.clone());
        }
    });
}

/// Windows: Tablet input (which pen API gives the pressure) and whether Wintab is open.
fn tablet_api_row(ui: &mut egui::Ui, p: &mut Preferences, status: Option<&str>) {
    ui.horizontal(|ui| {
        let l = crate::reset_row::label(ui, tr("Tablet input"));
        let r = egui::ComboBox::from_id_salt("tablet_api").selected_text(tr(p.tablet_api.label())).show_ui(ui, |ui| {
            for api in crate::tablet::TabletApi::ALL {
                ui.selectable_value(&mut p.tablet_api, api, tr(api.label())).on_hover_text(tr(api.tip()));
            }
        }).response.on_hover_text(tr(p.tablet_api.tip()));
        crate::reset_row::reset(ui, &l, &r, &mut p.tablet_api, &PREF_DEFAULTS.tablet_api);
    });
    if let Some(status) = status {
        ui.label(RichText::new(status).small().color(TEXT_DIM()));
    }
}

/// Title bar (issue #822): all window buttons, the close button only (GNOME style) or the system's
/// own title bar. Disabled while `SUBCRAFT_NATIVE_TITLE_BAR=1` forces the system one.
fn title_bar_row(ui: &mut egui::Ui, p: &mut Preferences) {
    let forced = std::env::var("SUBCRAFT_NATIVE_TITLE_BAR").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    ui.horizontal(|ui| {
        let l = crate::reset_row::label(ui, tr("Title bar"));
        ui.add_enabled_ui(!forced, |ui| {
            let r = egui::ComboBox::from_id_salt("title_bar").selected_text(tr(p.title_bar.label())).show_ui(ui, |ui| {
                for bar in crate::window_frame::TitleBar::ALL {
                    ui.selectable_value(&mut p.title_bar, bar, tr(bar.label())).on_hover_text(tr(bar.tip()));
                }
            }).response.on_hover_text(tr(p.title_bar.tip()));
            crate::reset_row::reset(ui, &l, &r, &mut p.title_bar, &PREF_DEFAULTS.title_bar);
        }).response.on_disabled_hover_text(tr("SUBCRAFT_NATIVE_TITLE_BAR is set, so the system title bar is used."));
    });
}

/// Touch input (what fingers do) and Touch-friendly controls (issue #805).
fn touch_rows(ui: &mut egui::Ui, p: &mut Preferences) {
    ui.horizontal(|ui| {
        let l = crate::reset_row::label(ui, tr("Touch input"));
        let r = egui::ComboBox::from_id_salt("touch_mode").selected_text(tr(p.touch_mode.label())).show_ui(ui, |ui| {
            for mode in crate::touch::TouchMode::ALL {
                ui.selectable_value(&mut p.touch_mode, mode, tr(mode.label())).on_hover_text(tr(mode.tip()));
            }
        }).response.on_hover_text(tr(p.touch_mode.tip()));
        crate::reset_row::reset(ui, &l, &r, &mut p.touch_mode, &PREF_DEFAULTS.touch_mode);
    });
    pref_check(ui, &mut p.touch_friendly, PREF_DEFAULTS.touch_friendly, tr("Touch-friendly controls"))
        .on_hover_text(tr("Larger buttons, sliders, checkboxes and scroll bars with more space between them, easier to hit with a finger."));
}

fn general_view_settings(ui: &mut egui::Ui, p: &mut Preferences) {
    // The same setting as Display Settings > Axis indicator.
    pref_check(ui, &mut p.viewport.axis_indicator, PREF_DEFAULTS.viewport.axis_indicator, tr("Show world axes")).on_hover_text(tr("The X, Y and Z directions of the scene in the bottom-right corner of the 3D view"));
    ui.horizontal(|ui| {
        ui.label(tr("Background color"));
        crate::color_picker::swatch_srgb(ui, &mut p.background_top).on_hover_text(tr("Top of the 3D view"));
        crate::color_picker::swatch_srgb(ui, &mut p.background_bottom).on_hover_text(tr("Bottom of the 3D view"));
        if (p.background_top != DEFAULT_BACKGROUND || p.background_bottom != DEFAULT_BACKGROUND) && secondary_button(ui, tr("Reset")).clicked() {
            p.background_top = DEFAULT_BACKGROUND;
            p.background_bottom = DEFAULT_BACKGROUND;
        }
    });
    ui.horizontal(|ui| {
        let l = crate::reset_row::label(ui, tr("Default UV scale for materials"));
        let r = ui.add(egui::DragValue::new(&mut p.default_uv_scale).range(0.01..=100.0).speed(0.01).max_decimals(2))
            .on_hover_text(tr("UV tiling given to new fill layers"));
        crate::reset_row::reset(ui, &l, &r, &mut p.default_uv_scale, &PREF_DEFAULTS.default_uv_scale);
    });
    pref_check(ui, &mut p.picker_reads_screen, PREF_DEFAULTS.picker_reads_screen, tr("Colour picker reads the screen in the 3D and 2D views"))
        .on_hover_text(tr("Off: a colour picker's Pick a colour button takes the material's own value on the model and in the 2D view, the same value the Eyedropper tool takes. On: it takes the colour shown there, with lighting and display settings"));
    ui.add_space(6.0);
    ui.label(RichText::new(tr("Temporary files")).font(theme::font_strong(12.5)));
    let shown = subcraft_app::recovery::cache_dir().map(|d| d.display().to_string()).unwrap_or_else(|| tr("unavailable").to_string());
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Cache folder"));
        ui.label(RichText::new(shown).monospace().small().color(TEXT_DIM()));
    });
    ui.horizontal(|ui| {
        #[cfg(not(target_arch = "wasm32"))]
        if secondary_button(ui, tr("Choose…")).clicked()
            && let Some(dir) = rfd::FileDialog::new().set_title(tr("Cache folder")).pick_folder()
        {
            p.cache_dir = dir.display().to_string();
        }
        if !p.cache_dir.is_empty() && secondary_button(ui, tr("Default")).clicked() {
            p.cache_dir.clear();
        }
    });
    apply_cache_dir(p);
}

/// Point the app's cache at the folder chosen in Settings (called at startup and on change).
pub fn apply_cache_dir(p: &Preferences) {
    subcraft_app::recovery::set_cache_dir((!p.cache_dir.trim().is_empty()).then(|| std::path::PathBuf::from(p.cache_dir.trim())));
}

/// The page buttons at the top of the Settings window.
fn settings_tabs(ui: &mut egui::Ui, tab: &mut SettingsTab) {
    ui.horizontal(|ui| {
        for (t, name) in [(SettingsTab::General, tr("General")), (SettingsTab::Shortcuts, tr("Shortcuts")), (SettingsTab::Libraries, tr("Libraries"))] {
            ui.selectable_value(tab, t, RichText::new(name).font(theme::font_strong(12.5)));
        }
    });
    ui.separator();
}

/// Settings > Libraries: the library folders, the default one and Refresh.
fn libraries_page(state: &mut UiState, ctx: &egui::Context) {
    let mut open = true;
    let mut tab = SettingsTab::Libraries;
    let yours = state.libraries.iter().find(|l| l.id == crate::panels::shelf_filter::YOURS).map(|l| l.lib.root().to_path_buf());
    let mut change = None;
    let (prefs, form) = (&mut state.recovery.prefs, &mut state.libraries_form);
    crate::widgets::window(ctx, RichText::new(tr("Settings")).font(theme::font_strong(14.0))).id(egui::Id::new("settings_window")).open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
        settings_tabs(ui, &mut tab);
        ui.set_width(520.0);
        change = crate::libraries::settings(ui, prefs, yours.as_deref(), form);
    });
    state.recovery.prefs_tab = tab;
    state.recovery.show_prefs = open;
    match change {
        Some(crate::libraries::LibrariesChange::Changed) => {
            let (extra, default) = (state.recovery.prefs.extra_libraries.clone(), state.recovery.prefs.default_library.clone());
            state.set_libraries(&extra, &default);
        }
        Some(crate::libraries::LibrariesChange::Refresh) => state.refresh_libraries(),
        None => {}
    }
}

/// Settings > Shortcuts.
fn shortcuts_page(state: &mut UiState, ctx: &egui::Context) {
    let mut open = true;
    let mut tab = SettingsTab::Shortcuts;
    crate::widgets::window(ctx, RichText::new(tr("Settings")).font(theme::font_strong(14.0))).id(egui::Id::new("settings_window")).open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
        settings_tabs(ui, &mut tab);
        ui.set_width(560.0);
        crate::shortcut_editor::show(state, ui);
    });
    state.recovery.prefs_tab = tab;
    state.recovery.show_prefs = open;
    if !open || tab != SettingsTab::Shortcuts {
        state.recovery.capture = None;
    }
}

/// Settings > General > Accent color: a colour button showing the accent in use (the theme's
/// own until one is picked) and Reset back to the theme's own.
fn accent_color_row(ui: &mut egui::Ui, accent: &mut Option<[u8; 3]>, kind: crate::theme::ThemeKind) {
    ui.horizontal(|ui| {
        ui.label(tr("Accent color"));
        let own = kind.palette().accent;
        let mut shown = accent.unwrap_or([own.r(), own.g(), own.b()]);
        let r = egui::color_picker::color_edit_button_srgb(ui, &mut shown)
            .on_hover_text(tr("Colour of selections, active controls and highlights, in every theme."));
        if r.changed() {
            *accent = Some(shown);
        }
        if accent.is_some() {
            if secondary_button(ui, tr("Reset")).on_hover_text(tr("Use the theme's own accent colour")).clicked() {
                *accent = None;
            }
        } else {
            ui.label(RichText::new(tr("Theme default")).small().color(TEXT_DIM()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The theme is saved with the other settings; older files and unknown names load as Dark.
    #[test]
    fn the_theme_is_a_saved_setting() {
        let mut p = Preferences::default();
        assert_eq!(p.theme, crate::theme::ThemeKind::Dark);
        p.theme = crate::theme::ThemeKind::Light;
        p.autosave_minutes = 7;
        let d = Preferences::default();
        assert!(d.show_docks_toolbar && !d.tools_on_right, "Docks shown, tools on the left by default");
        assert_eq!(Preferences::default().history_steps, DEFAULT_HISTORY_STEPS);
        assert!(HISTORY_STEPS_RANGE.contains(&DEFAULT_HISTORY_STEPS));
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains("\"theme\":\"light\""), "{json}");
        assert_eq!(Preferences::from_json_lenient(&json), p);
        let old = Preferences::from_json_lenient(r#"{"autosave_minutes":3}"#);
        assert_eq!((old.theme, old.autosave_minutes), (crate::theme::ThemeKind::Dark, 3));
        let future = Preferences::from_json_lenient(r#"{"theme":"neon","autosave_minutes":4}"#);
        assert_eq!((future.theme, future.autosave_minutes), (crate::theme::ThemeKind::Dark, 4), "an unknown theme keeps the rest");
        let painter = Preferences::from_json_lenient(r#"{"theme":"painter"}"#);
        assert_eq!(painter.theme, crate::theme::ThemeKind::Painter);
        let mono = Preferences::from_json_lenient(r#"{"theme":"monochrome"}"#);
        assert_eq!(mono.theme, crate::theme::ThemeKind::Monochrome);
    }

    /// The accent colour is saved; older files and broken values keep each theme's own.
    #[test]
    fn the_accent_color_is_a_saved_setting() {
        assert_eq!(Preferences::default().accent_color, None);
        assert_eq!(Preferences::from_json_lenient(r#"{"autosave_minutes":3}"#).accent_color, None, "older settings files");
        let p = Preferences { accent_color: Some([40, 120, 255]), ..Default::default() };
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains("\"accent_color\":[40,120,255]"), "{json}");
        assert_eq!(Preferences::from_json_lenient(&json).accent_color, Some([40, 120, 255]));
        let broken = Preferences::from_json_lenient(r#"{"accent_color":"blue","autosave_minutes":4}"#);
        assert_eq!((broken.accent_color, broken.autosave_minutes), (None, 4), "a broken value keeps the rest");
    }

    #[test]
    fn general_settings_default_to_the_old_behaviour_and_survive_a_save() {
        let d = Preferences::default();
        assert_eq!(d.camera_speed, crate::nav::CameraSpeed::default());
        assert_eq!((d.background_top, d.background_bottom), (DEFAULT_BACKGROUND, DEFAULT_BACKGROUND));
        assert_eq!(subcraft_render::ViewParams::new(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY).background, DEFAULT_BACKGROUND, "same plain background as the renderer's default");
        assert!(d.viewport.axis_indicator && d.default_uv_scale == 1.0 && d.cache_dir.is_empty());
        assert!(!d.picker_reads_screen, "the colour picker samples the material like the Eyedropper tool (issue #804)");
        assert!(d.auto_paint_layer, "a stroke on a fill layer still adds a paint layer by default");
        let mut p = d.clone();
        p.camera_speed.wheel_invert = true;
        p.background_top = [0.2, 0.3, 0.4];
        p.viewport.axis_indicator = false;
        p.default_uv_scale = 4.0;
        p.cache_dir = "D:/cache".into();
        p.picker_reads_screen = true;
        p.auto_paint_layer = false;
        assert_eq!(Preferences::from_json_lenient(&serde_json::to_string(&p).unwrap()), p);
        let old = Preferences::from_json_lenient(r#"{"ui_size_percent":100}"#);
        assert_eq!((old.camera_speed, old.background_top, old.viewport.axis_indicator), (d.camera_speed, d.background_top, true), "older files get the defaults");
    }

    /// QA 2026-11: one value this build does not know reset every preference to its default.
    #[test]
    fn one_unknown_value_does_not_reset_the_other_preferences() {
        let stored = r#"{"ui_size_percent":120,"autosave_minutes":2,"language":"ja","keymap":"from_the_future","show_welcome":false,"added_later":7}"#;
        assert!(serde_json::from_str::<Preferences>(stored).is_err(), "the strict parse rejects the file");
        let p = Preferences::from_json_lenient(stored);
        let d = Preferences::default();
        assert_eq!((p.ui_size_percent, p.autosave_minutes, p.show_welcome), (120, 2, false), "known settings are kept");
        assert_eq!((p.language, p.keymap), (d.language, d.keymap), "unknown values fall back to their defaults");

        let null = r#"{"ui_size_percent":110,"autosave_keep":null}"#;
        let p = Preferences::from_json_lenient(null);
        assert_eq!((p.ui_size_percent, p.autosave_keep), (110, d.autosave_keep));

        assert_eq!(Preferences::from_json_lenient("not json"), d);
        assert_eq!(Preferences::from_json_lenient("[1, 2]"), d);
        let mut custom = Preferences::default();
        custom.ui_size_percent = 130;
        custom.language = crate::i18n::Language::Ko;
        assert_eq!(Preferences::from_json_lenient(&serde_json::to_string(&custom).unwrap()), custom, "a valid file round-trips");
    }
}

#[cfg(test)]
mod ui_size_85_tests {
    use super::*;

    #[test]
    fn old_default_moves_to_85_once_and_chosen_sizes_stay() {
        assert_eq!(Preferences::default().ui_size_percent, 85);
        let ctx = egui::Context::default();
        let mut old: Preferences = serde_json::from_str(r#"{"ui_size_percent":95}"#).unwrap();
        assert!(!old.ui_size_85);
        old.apply_ui_size(&ctx);
        assert_eq!(old.ui_size_percent, 85, "the old default follows the new one");
        old.ui_size_percent = 95;
        old.apply_ui_size(&ctx);
        assert_eq!(old.ui_size_percent, 95, "a size picked afterwards is kept");
        let mut chosen: Preferences = serde_json::from_str(r#"{"ui_size_percent":110}"#).unwrap();
        chosen.apply_ui_size(&ctx);
        assert_eq!(chosen.ui_size_percent, 110, "a size the user chose is kept");
    }
}
