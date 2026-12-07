// The main window: drop or paste images to upload them, then copy their links from
// the list of everything in the bucket.

use crate::library::{
    HistoryEntry, LibraryItem, human_size, load_history, merge, push_history, save_history,
    short_time,
};
use crate::links::{LinkFormat, alt_from_name, format_link, format_links};
use crate::menus::{ISSUES_URL, MenuState, PROJECT_HOME_URL, apply_menus};
use crate::settings::{AppPaths, AppSettings, Profile};
use crate::settings_view::SettingsView;
use crate::thumbs::{thumb_path, write_thumb};
use crate::ui::{self, ButtonKind};
use gpui_kit::{
    App, AppContext, ClipboardEntry, ClipboardItem, Context, Entity, ExternalPaths, FocusHandle,
    Focusable, InteractiveElement, IntoElement, KeyBinding, KeyBindingContextPredicate,
    MouseButton, ObjectFit, ParentElement, PathPromptOptions, PromptLevel, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Subscription, Task,
    TestSupportExt, Window,
    component::{
        input::{self as kit_input, InputEvent, InputState},
        menu::AppMenuBar,
    },
    div, img,
    prelude::FluentBuilder,
    px, uniform_list,
};
use naoi_s3::{CredentialVault, RemoteObject, S3Uploader, UploadOutcome};
use naoi_theme::{NaoiTheme, ResolvedPalette, ThemeMode};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

pub const TITLEBAR_HEIGHT_PX: f32 = 40.0;
pub const ROW_HEIGHT_PX: f32 = 60.0;
const THUMB_PX: f32 = 44.0;
const MAX_THUMB_SOURCE_BYTES: u64 = 25 * 1024 * 1024;
const MAX_THUMBS_IN_FLIGHT: usize = 4;
const NOTICE_MS: u64 = 3500;
const KEY_CONTEXT: &str = "NaoiUploader";

/// Extensions accepted from drops, the file picker and copied files.
pub const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "svg", "avif", "bmp", "ico", "tif", "tiff",
];

pub mod actions {
    gpui_kit::actions!(
        naoi_app,
        [
            PasteImage,
            PickFiles,
            RefreshList,
            FocusSearch,
            ToggleTheme,
            OpenSettings,
            CloseSettings,
            HandleEscape,
            About,
            CheckForUpdates,
            CloseWindow,
            Quit,
            HideApp,
            HideOtherApps,
            ShowAllApps,
            MinimizeWindow,
            ZoomWindow,
            OpenProjectHome,
            ReportIssue,
        ]
    );

    /// Makes profile `index` the bucket uploads go to.
    #[derive(Clone, PartialEq, Debug, gpui_kit::Action)]
    #[action(namespace = naoi_app, no_json)]
    pub struct SwitchProfile {
        pub index: usize,
    }
}

pub fn register_keybindings(cx: &mut App) {
    let root = Rc::new(KeyBindingContextPredicate::parse(KEY_CONTEXT).expect("valid key context"));
    let settings =
        Rc::new(KeyBindingContextPredicate::parse("NaoiSettings").expect("valid key context"));
    let bindings = vec![
        bind("secondary-v", actions::PasteImage, Some(root.clone()), cx),
        bind("secondary-o", actions::PickFiles, None, cx),
        bind("secondary-r", actions::RefreshList, None, cx),
        bind("secondary-f", actions::FocusSearch, None, cx),
        bind("secondary-,", actions::OpenSettings, None, cx),
        bind("secondary-w", actions::CloseWindow, None, cx),
        bind("escape", actions::HandleEscape, Some(root), cx),
        bind("escape", actions::CloseSettings, Some(settings), cx),
        #[cfg(target_os = "macos")]
        bind("cmd-q", actions::Quit, None, cx),
        #[cfg(not(target_os = "macos"))]
        bind("ctrl-q", actions::Quit, None, cx),
        #[cfg(target_os = "macos")]
        bind("cmd-h", actions::HideApp, None, cx),
        #[cfg(target_os = "macos")]
        bind("alt-cmd-h", actions::HideOtherApps, None, cx),
        #[cfg(target_os = "macos")]
        bind("cmd-m", actions::MinimizeWindow, None, cx),
    ];
    cx.bind_keys(bindings);
}

fn bind<A: gpui_kit::Action>(
    keys: &str,
    action: A,
    predicate: Option<Rc<KeyBindingContextPredicate>>,
    cx: &App,
) -> KeyBinding {
    KeyBinding::load(keys, action.boxed_clone(), predicate, false, None, cx)
        .expect("valid app keybinding")
}

/// An image waiting to be uploaded or being uploaded.
#[derive(Debug, Clone)]
pub struct UploadJob {
    pub id: u64,
    batch: u64,
    /// File name as dropped, empty for a pasted screenshot.
    pub name: String,
    ext: String,
    bytes: Arc<Vec<u8>>,
    pub failed: Option<String>,
}

#[derive(Debug, Default)]
struct Batch {
    /// Jobs of the batch, in the order they were added.
    jobs: Vec<u64>,
    /// Finished uploads: job id, url, alt.
    done: HashMap<u64, (String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub error: bool,
}

pub struct NaoiApp {
    focus_handle: FocusHandle,
    pub(crate) paths: AppPaths,
    pub(crate) vault: Arc<dyn CredentialVault>,
    pub(crate) settings: AppSettings,
    pub(crate) theme: NaoiTheme,
    pub(crate) dir_input: Entity<InputState>,
    search_input: Entity<InputState>,
    pub(crate) settings_view: SettingsView,
    menu_bar: Entity<AppMenuBar>,

    history: Vec<HistoryEntry>,
    remote: Option<Vec<RemoteObject>>,
    items: Vec<LibraryItem>,
    visible: Vec<usize>,
    search_query: String,
    listing: bool,
    list_error: Option<String>,
    list_generation: u64,

    jobs: Vec<UploadJob>,
    batches: HashMap<u64, Batch>,
    next_id: u64,

    thumbs_ready: HashSet<String>,
    thumbs_failed: HashSet<String>,
    thumb_queue: VecDeque<(String, String)>,
    thumbs_in_flight: usize,

    notice: Option<Notice>,
    notice_epoch: u64,
    confirm_delete: Option<String>,
    update_busy: bool,
    file_prompt_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl NaoiApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let paths = AppPaths::system()
            .unwrap_or_else(|_| AppPaths::from_base(std::env::temp_dir().join("naoi")));
        let vault: Arc<dyn CredentialVault> = Arc::new(naoi_s3::SystemCredentialVault::new());
        Self::new_with_services(window, paths, vault, cx)
    }

    pub fn new_with_services(
        window: &mut Window,
        paths: AppPaths,
        vault: Arc<dyn CredentialVault>,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = AppSettings::load(&paths).unwrap_or_default();
        let theme = NaoiTheme::for_mode(settings.theme_mode);
        theme.apply(cx);

        let dir_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("posts/my-article");
            state.set_value(settings.upload_dir.clone(), window, cx);
            state
        });
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索文件名或路径"));
        let settings_view = SettingsView::new(window, cx);

        let mut subs = vec![
            cx.subscribe(
                &dir_input,
                |this: &mut Self, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.settings.upload_dir = input.read(cx).value().trim().to_string();
                        let _ = this.settings.save(&this.paths);
                        cx.notify();
                    }
                },
            ),
            cx.subscribe(
                &search_input,
                |this: &mut Self, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.apply_filter(cx);
                        cx.notify();
                    }
                },
            ),
        ];
        subs.extend(settings_view.subscribe(cx));

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let mut app = Self {
            focus_handle,
            paths,
            vault,
            settings,
            theme,
            dir_input,
            search_input,
            settings_view,
            menu_bar: AppMenuBar::new(cx),
            history: Vec::new(),
            remote: None,
            items: Vec::new(),
            visible: Vec::new(),
            search_query: String::new(),
            listing: false,
            list_error: None,
            list_generation: 0,
            jobs: Vec::new(),
            batches: HashMap::new(),
            next_id: 1,
            thumbs_ready: HashSet::new(),
            thumbs_failed: HashSet::new(),
            thumb_queue: VecDeque::new(),
            thumbs_in_flight: 0,
            notice: None,
            notice_epoch: 0,
            confirm_delete: None,
            update_busy: false,
            file_prompt_task: None,
            _subscriptions: subs,
        };
        app.load_profile(cx);
        app.refresh_menus(cx);
        if cfg!(target_os = "macos") && !cfg!(test) {
            app.check_for_updates(false, window, cx);
        }
        app
    }

    // ---- state -------------------------------------------------------------------------

    pub fn active_profile(&self) -> Option<&Profile> {
        self.settings.active()
    }

    pub fn items(&self) -> &[LibraryItem] {
        &self.items
    }

    pub fn visible_items(&self) -> Vec<&LibraryItem> {
        self.visible
            .iter()
            .filter_map(|&i| self.items.get(i))
            .collect()
    }

    pub fn jobs(&self) -> &[UploadJob] {
        &self.jobs
    }

    pub fn notice(&self) -> Option<&Notice> {
        self.notice.as_ref()
    }

    pub fn is_listing(&self) -> bool {
        self.listing
    }

    pub fn list_error(&self) -> Option<&str> {
        self.list_error.as_deref()
    }

    pub fn settings(&self) -> &AppSettings {
        &self.settings
    }

    pub fn palette(&self) -> ResolvedPalette {
        self.theme.palette()
    }

    fn uploader_for(&self, profile: &Profile) -> anyhow::Result<S3Uploader> {
        S3Uploader::new(profile.s3.clone(), self.vault.store_for(&profile.id))
    }

    /// Loads history for the active profile and lists its bucket.
    pub(crate) fn load_profile(&mut self, cx: &mut Context<Self>) {
        self.history = match self.active_profile() {
            Some(p) => load_history(&self.paths.history_file(&p.id)),
            None => Vec::new(),
        };
        self.remote = None;
        self.list_error = None;
        self.confirm_delete = None;
        self.rebuild_items();
        self.refresh_list(cx);
    }

    fn rebuild_items(&mut self) {
        let profile = self.active_profile().cloned();
        let url_for = |key: &str| {
            profile
                .as_ref()
                .and_then(|p| p.s3.public_url(key).ok())
                .unwrap_or_default()
        };
        self.items = merge(&self.history, self.remote.as_deref(), url_for);
        self.filter_items();
    }

    fn filter_items(&mut self) {
        let query = self.search_query.clone();
        self.visible = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.matches(&query))
            .map(|(i, _)| i)
            .collect();
    }

    fn apply_filter(&mut self, cx: &mut Context<Self>) {
        self.search_query = self.search_input.read(cx).value().to_string();
        self.filter_items();
    }

    pub fn refresh_list(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.active_profile().cloned() else {
            self.listing = false;
            cx.notify();
            return;
        };
        let uploader = match self.uploader_for(&profile) {
            Ok(u) => u,
            Err(err) => {
                self.list_error = Some(format!("{err:#}"));
                cx.notify();
                return;
            }
        };
        self.list_generation += 1;
        let generation = self.list_generation;
        self.listing = true;
        self.list_error = None;
        cx.notify();
        let prefix = profile.s3.static_key_prefix();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { uploader.list_objects(&prefix) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.list_generation != generation {
                    return;
                }
                this.listing = false;
                match result {
                    Ok(objects) => {
                        this.remote = Some(objects);
                        this.list_error = None;
                        this.rebuild_items();
                    }
                    Err(err) => this.list_error = Some(short_error(&err)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn switch_profile(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(id) = self.settings.profiles.get(index).map(|p| p.id.clone()) else {
            return;
        };
        if id == self.settings.active_profile {
            return;
        }
        self.settings.active_profile = id;
        let _ = self.settings.save(&self.paths);
        self.load_profile(cx);
        self.refresh_menus(cx);
    }

    pub fn set_theme(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.settings.theme_mode = mode;
        self.theme = NaoiTheme::for_mode(mode);
        self.theme.apply(cx);
        let _ = self.settings.save(&self.paths);
        cx.notify();
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let next = match self.settings.theme_mode {
            ThemeMode::Day => ThemeMode::Night,
            ThemeMode::Night => ThemeMode::Day,
        };
        self.set_theme(next, cx);
    }

    pub fn set_copy_format(&mut self, format: LinkFormat, cx: &mut Context<Self>) {
        self.settings.copy_format = format;
        let _ = self.settings.save(&self.paths);
        cx.notify();
    }

    pub(crate) fn refresh_menus(&self, cx: &mut Context<Self>) {
        let state = MenuState {
            profiles: self.settings.profiles.iter().map(Profile::label).collect(),
            active: self
                .settings
                .profiles
                .iter()
                .position(|p| p.id == self.settings.active_profile),
        };
        apply_menus(&state, cx);
    }

    pub fn show_notice(&mut self, text: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        self.notice = Some(Notice {
            text: text.into(),
            error,
        });
        self.notice_epoch += 1;
        let epoch = self.notice_epoch;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(NOTICE_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.notice_epoch == epoch {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ---- uploading ---------------------------------------------------------------------

    /// Queues images for upload. Each entry is (file name, extension, bytes).
    pub fn upload_images(
        &mut self,
        images: Vec<(String, String, Vec<u8>)>,
        cx: &mut Context<Self>,
    ) {
        if images.is_empty() {
            return;
        }
        let Some(profile) = self.active_profile().cloned() else {
            self.show_notice("先在设置里添加一个存储", true, cx);
            return;
        };
        let batch_id = self.next_id;
        self.next_id += 1;
        let mut batch = Batch::default();
        let mut new_jobs = Vec::new();
        for (name, ext, bytes) in images {
            let id = self.next_id;
            self.next_id += 1;
            batch.jobs.push(id);
            let job = UploadJob {
                id,
                batch: batch_id,
                name,
                ext,
                bytes: Arc::new(bytes),
                failed: None,
            };
            new_jobs.push(job.clone());
            self.jobs.push(job);
        }
        self.batches.insert(batch_id, batch);
        for job in new_jobs {
            self.run_job(job, profile.clone(), cx);
        }
        cx.notify();
    }

    pub fn upload_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let mut images = Vec::new();
        let mut skipped = 0;
        for path in paths {
            match read_image_file(path) {
                Some(image) => images.push(image),
                None => skipped += 1,
            }
        }
        if images.is_empty() {
            self.show_notice("没有可上传的图片", true, cx);
            return;
        }
        if skipped > 0 {
            self.show_notice(format!("跳过了 {skipped} 个不是图片的文件"), true, cx);
        }
        self.upload_images(images, cx);
    }

    fn run_job(&mut self, job: UploadJob, profile: Profile, cx: &mut Context<Self>) {
        let uploader = match self.uploader_for(&profile) {
            Ok(u) => u,
            Err(err) => {
                self.finish_job(job.id, &profile.id, Err(err), cx);
                return;
            }
        };
        let dir = self.dir_input.read(cx).value().trim().to_string();
        let thumbs_dir = self.paths.thumbs_dir();
        let profile_id = profile.id.clone();
        cx.spawn(async move |this, cx| {
            let bytes = job.bytes.clone();
            let stem = alt_from_name(&job.name);
            let ext = job.ext.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let outcome = uploader.upload_image(&bytes, &ext, &stem, &dir, |_| {})?;
                    let _ = write_thumb(&bytes, &thumb_path(&thumbs_dir, &outcome.url));
                    Ok(outcome)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.finish_job(job.id, &profile_id, result, cx)
            });
        })
        .detach();
    }

    fn finish_job(
        &mut self,
        job_id: u64,
        profile_id: &str,
        result: anyhow::Result<UploadOutcome>,
        cx: &mut Context<Self>,
    ) {
        let Some(pos) = self.jobs.iter().position(|j| j.id == job_id) else {
            return;
        };
        match result {
            Err(err) => {
                self.jobs[pos].failed = Some(short_error(&err));
                let name = display_job_name(&self.jobs[pos].name);
                self.show_notice(format!("{name} 上传失败"), true, cx);
            }
            Ok(outcome) => {
                let job = self.jobs.remove(pos);
                let entry = HistoryEntry {
                    key: outcome.object_key.clone(),
                    url: outcome.url.clone(),
                    original_name: job.name.clone(),
                    size_bytes: outcome.size_bytes as u64,
                    width: outcome.width,
                    height: outcome.height,
                    uploaded_at: jiff::Timestamp::now().to_string(),
                };
                self.thumbs_ready.insert(outcome.url.clone());
                self.record_upload(profile_id, entry);
                if let Some(batch) = self.batches.get_mut(&job.batch) {
                    batch
                        .done
                        .insert(job.id, (outcome.url.clone(), alt_from_name(&job.name)));
                }
                self.finish_batch_if_done(job.batch, cx);
            }
        }
        cx.notify();
    }

    fn record_upload(&mut self, profile_id: &str, entry: HistoryEntry) {
        if self.settings.active_profile == profile_id {
            if let Some(remote) = self.remote.as_mut()
                && !remote.iter().any(|o| o.key == entry.key)
            {
                remote.insert(
                    0,
                    RemoteObject {
                        key: entry.key.clone(),
                        size_bytes: entry.size_bytes,
                        last_modified: entry.uploaded_at.clone(),
                    },
                );
            }
            push_history(&mut self.history, entry);
            let _ = save_history(&self.paths.history_file(profile_id), &self.history);
            self.rebuild_items();
        } else {
            let path = self.paths.history_file(profile_id);
            let mut other = load_history(&path);
            push_history(&mut other, entry);
            let _ = save_history(&path, &other);
        }
    }

    /// Copies the links of a batch once none of its uploads is still running.
    fn finish_batch_if_done(&mut self, batch_id: u64, cx: &mut Context<Self>) {
        let running = self
            .jobs
            .iter()
            .any(|j| j.batch == batch_id && j.failed.is_none());
        if running {
            return;
        }
        let failed = self.jobs.iter().filter(|j| j.batch == batch_id).count();
        let Some(batch) = self.batches.remove(&batch_id) else {
            return;
        };
        let links: Vec<(&str, &str)> = batch
            .jobs
            .iter()
            .filter_map(|id| batch.done.get(id))
            .map(|(url, alt)| (url.as_str(), alt.as_str()))
            .collect();
        if links.is_empty() {
            return;
        }
        let format = self.settings.copy_format;
        cx.write_to_clipboard(ClipboardItem::new_string(format_links(
            format,
            links.iter().copied(),
        )));
        let what = if links.len() == 1 {
            format!("已上传，{} 链接已复制", format.label())
        } else {
            format!("已上传 {} 张，{} 链接已复制", links.len(), format.label())
        };
        if failed > 0 {
            self.show_notice(format!("{what}，{failed} 张失败"), true, cx);
        } else {
            self.show_notice(what, false, cx);
        }
    }

    pub fn retry_job(&mut self, job_id: u64, cx: &mut Context<Self>) {
        let Some(profile) = self.active_profile().cloned() else {
            return;
        };
        let Some(job) = self.jobs.iter_mut().find(|j| j.id == job_id) else {
            return;
        };
        job.failed = None;
        let batch_id = self.next_id;
        self.next_id += 1;
        job.batch = batch_id;
        let job = job.clone();
        self.batches.insert(
            batch_id,
            Batch {
                jobs: vec![job.id],
                done: HashMap::new(),
            },
        );
        self.run_job(job, profile, cx);
        cx.notify();
    }

    pub fn dismiss_job(&mut self, job_id: u64, cx: &mut Context<Self>) {
        self.jobs.retain(|j| j.id != job_id);
        cx.notify();
    }

    /// Uploads what is on the clipboard: an image, or copied image files.
    pub fn paste_from_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            self.show_notice("剪贴板里没有图片", true, cx);
            return;
        };
        let mut images = Vec::new();
        let mut paths = Vec::new();
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    images.push((
                        String::new(),
                        image.format.extension().to_string(),
                        image.bytes.clone(),
                    ));
                }
                ClipboardEntry::ExternalPaths(p) => paths.extend(p.paths().iter().cloned()),
                ClipboardEntry::String(s) => {
                    // A copied file path, as some apps put it.
                    let path = PathBuf::from(s.text().trim());
                    if path.is_absolute() && path.is_file() {
                        paths.push(path);
                    }
                }
            }
        }
        if !images.is_empty() {
            self.upload_images(images, cx);
        } else if !paths.is_empty() {
            self.upload_paths(&paths, cx);
        } else {
            self.show_notice("剪贴板里没有图片", true, cx);
        }
    }

    pub fn pick_files(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(SharedString::new_static("上传")),
        });
        self.file_prompt_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |this, cx| this.upload_paths(&paths, cx));
            }
        }));
    }

    // ---- list actions ------------------------------------------------------------------

    pub fn copy_item(&mut self, key: &str, format: LinkFormat, cx: &mut Context<Self>) {
        let Some(item) = self.items.iter().find(|i| i.key == key) else {
            return;
        };
        let text = format_link(format, &item.url, &alt_from_name(item.display_name()));
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show_notice(format!("{} 链接已复制", format.label()), false, cx);
    }

    pub fn ask_delete(&mut self, key: &str, cx: &mut Context<Self>) {
        self.confirm_delete = Some(key.to_string());
        cx.notify();
    }

    pub fn cancel_delete(&mut self, cx: &mut Context<Self>) {
        self.confirm_delete = None;
        cx.notify();
    }

    pub fn delete_item(&mut self, key: &str, cx: &mut Context<Self>) {
        self.confirm_delete = None;
        let Some(profile) = self.active_profile().cloned() else {
            return;
        };
        let uploader = match self.uploader_for(&profile) {
            Ok(u) => u,
            Err(err) => {
                self.show_notice(short_error(&err), true, cx);
                return;
            }
        };
        let key = key.to_string();
        let thumbs_dir = self.paths.thumbs_dir();
        let url = self
            .items
            .iter()
            .find(|i| i.key == key)
            .map(|i| i.url.clone())
            .unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let k = key.clone();
            let result = cx
                .background_executor()
                .spawn(async move { uploader.delete_object(&k) })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => {
                    let _ = std::fs::remove_file(thumb_path(&thumbs_dir, &url));
                    if this.settings.active_profile == profile.id {
                        this.history.retain(|h| h.key != key);
                        if let Some(remote) = this.remote.as_mut() {
                            remote.retain(|o| o.key != key);
                        }
                        let _ = save_history(&this.paths.history_file(&profile.id), &this.history);
                        this.rebuild_items();
                    }
                    this.show_notice("已删除", false, cx);
                }
                Err(err) => this.show_notice(format!("删除失败：{}", short_error(&err)), true, cx),
            });
        })
        .detach();
        cx.notify();
    }

    // ---- thumbnails --------------------------------------------------------------------

    /// Path of a ready thumbnail, or queues one and returns `None`.
    fn thumb_for(&mut self, item: &LibraryItem, cx: &mut Context<Self>) -> Option<PathBuf> {
        let path = thumb_path(&self.paths.thumbs_dir(), &item.url);
        if self.thumbs_ready.contains(&item.url) {
            return Some(path);
        }
        if self.thumbs_failed.contains(&item.url) {
            return None;
        }
        if path.is_file() {
            self.thumbs_ready.insert(item.url.clone());
            return Some(path);
        }
        if !self.thumb_queue.iter().any(|(url, _)| url == &item.url) {
            self.thumb_queue
                .push_back((item.url.clone(), item.key.clone()));
            self.pump_thumbs(cx);
        }
        None
    }

    fn pump_thumbs(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.active_profile().cloned() else {
            self.thumb_queue.clear();
            return;
        };
        while self.thumbs_in_flight < MAX_THUMBS_IN_FLIGHT {
            let Some((url, key)) = self.thumb_queue.pop_front() else {
                break;
            };
            let Ok(uploader) = self.uploader_for(&profile) else {
                self.thumbs_failed.insert(url);
                continue;
            };
            self.thumbs_in_flight += 1;
            let path = thumb_path(&self.paths.thumbs_dir(), &url);
            cx.spawn(async move |this, cx| {
                let ok = cx
                    .background_executor()
                    .spawn(async move {
                        uploader
                            .get_object(&key, MAX_THUMB_SOURCE_BYTES)
                            .and_then(|bytes| write_thumb(&bytes, &path))
                            .is_ok()
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.thumbs_in_flight = this.thumbs_in_flight.saturating_sub(1);
                    if ok {
                        this.thumbs_ready.insert(url);
                    } else {
                        this.thumbs_failed.insert(url);
                    }
                    this.pump_thumbs(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    // ---- app commands ------------------------------------------------------------------

    pub fn show_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let detail = format!(
            "版本 {}\n写博客时用的 S3 图床\nMIT 许可",
            env!("CARGO_PKG_VERSION")
        );
        let rx = window.prompt(PromptLevel::Info, "NAoi", Some(&detail), &["好"], cx);
        cx.spawn(async move |_, _| {
            let _ = rx.await;
        })
        .detach();
    }

    /// Looks up the latest release. `manual` reports "up to date" and errors too;
    /// the startup check only speaks up when a newer version exists.
    pub fn check_for_updates(&mut self, manual: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.update_busy {
            return;
        }
        self.update_busy = true;
        if manual {
            self.show_notice("正在检查更新…", false, cx);
        }
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { crate::updater::latest_version() })
                .await;
            let _ = this.update(cx, |this, _| this.update_busy = false);
            let current = env!("CARGO_PKG_VERSION");
            match result {
                Ok(latest) if crate::updater::is_newer(&latest, current) => {
                    let can_install =
                        cfg!(target_os = "macos") && crate::updater::app_bundle().is_some();
                    let detail = format!("NAoi {latest} 已发布，当前是 {current}。");
                    let answers: &[&str] = if can_install {
                        &["安装并重启", "以后"]
                    } else {
                        &["打开下载页", "以后"]
                    };
                    let rx = cx.prompt(PromptLevel::Info, "有新版本", Some(&detail), answers);
                    if rx.await == Ok(0) {
                        let _ = this.update_in(cx, |this, window, cx| {
                            if can_install {
                                this.install_update(latest, window, cx);
                            } else {
                                cx.open_url(crate::updater::LATEST_RELEASE_URL);
                            }
                        });
                    }
                }
                Ok(_) => {
                    if manual {
                        let detail = format!("当前版本 {current}");
                        let _ = cx
                            .prompt(PromptLevel::Info, "已是最新版本", Some(&detail), &["好"])
                            .await;
                    }
                }
                Err(err) => {
                    if manual {
                        let detail = format!("{err:#}");
                        let _ = cx
                            .prompt(PromptLevel::Warning, "检查更新失败", Some(&detail), &["好"])
                            .await;
                    }
                }
            }
        })
        .detach();
    }

    /// Downloads and verifies `version`, then quits so the installer can swap the bundle.
    fn install_update(&mut self, version: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bundle) = crate::updater::app_bundle() else {
            return;
        };
        if self.update_busy {
            return;
        }
        self.update_busy = true;
        self.show_notice(format!("正在下载 NAoi {version}…"), false, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::updater::download_and_verify(&version, &bundle) })
                .await;
            match result {
                Ok(()) => {
                    let _ = this.update(cx, |_, cx| cx.quit());
                }
                Err(err) => {
                    let _ = this.update(cx, |this, cx| {
                        this.update_busy = false;
                        this.notice = None;
                        cx.notify();
                    });
                    let detail = format!(
                        "{err:#}\n\n日志：{}",
                        crate::updater::update_log_path().display()
                    );
                    let _ = cx
                        .prompt(PromptLevel::Warning, "更新失败", Some(&detail), &["好"])
                        .await;
                }
            }
        })
        .detach();
    }

    fn handle_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_view.open {
            self.close_settings(window, cx);
        } else if self.confirm_delete.is_some() {
            self.cancel_delete(cx);
        } else if !self.search_input.read(cx).value().is_empty() {
            self.search_input
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.apply_filter(cx);
            window.focus(&self.focus_handle, cx);
            cx.notify();
        } else {
            window.focus(&self.focus_handle, cx);
        }
    }

    // ---- rendering ---------------------------------------------------------------------

    fn render_titlebar(&self, p: &ResolvedPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut tabs = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .min_w_0();
        for (index, profile) in self.settings.profiles.iter().enumerate() {
            let active = profile.id == self.settings.active_profile;
            tabs = tabs.child(
                ui::tab(
                    SharedString::from(format!("profile-tab-{index}")),
                    profile.label(),
                    active,
                    p,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.switch_profile(index, cx))),
            );
        }

        div()
            .id("titlebar")
            .test_support()
            .h(px(TITLEBAR_HEIGHT_PX))
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .pr(px(12.0))
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .min_w_0()
                    .h_full()
                    .child(if cfg!(target_os = "macos") {
                        div().w(px(76.0)).h_full().flex_shrink_0()
                    } else {
                        div().w(px(4.0)).h_full().flex_shrink_0()
                    })
                    .when(!cfg!(target_os = "macos"), |row| {
                        row.child(div().h_full().flex_shrink_0().child(self.menu_bar.clone()))
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(13.0))
                            .text_color(p.text)
                            .child("NAoi"),
                    )
                    .child(ui::vrule(p))
                    .child(tabs),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        ui::button(
                            "theme-toggle",
                            match self.settings.theme_mode {
                                ThemeMode::Day => "夜间",
                                ThemeMode::Night => "日间",
                            },
                            ButtonKind::Ghost,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_theme(cx))),
                    )
                    .child(
                        ui::button("open-settings", "设置", ButtonKind::Ghost, p).on_click(
                            cx.listener(|this, _, window, cx| this.open_settings(window, cx)),
                        ),
                    ),
            )
    }

    fn render_empty_profiles(
        &self,
        p: &ResolvedPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id("no-profile")
            .test_support()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(px(14.0))
                    .text_color(p.text)
                    .child("还没有存储"),
            )
            .child(div().text_size(px(12.0)).text_color(p.text_muted).child(
                "添加一个 S3 兼容的存储（AWS S3、Cloudflare R2、阿里云 OSS、MinIO 等）后就能上传。",
            ))
            .child(
                ui::button("add-first-profile", "添加存储", ButtonKind::Primary, p)
                    .h(px(28.0))
                    .px(px(14.0))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_settings(window, cx);
                        this.settings_view.add_profile(window, cx);
                    })),
            )
    }

    fn render_drop_zone(&self, p: &ResolvedPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let accent = p.accent;
        let selection = p.selection;
        let paste_key = if cfg!(target_os = "macos") {
            "⌘V"
        } else {
            "Ctrl+V"
        };
        let format = self.settings.copy_format;
        let mut formats = div().flex().flex_row().items_center().gap(px(4.0));
        for f in LinkFormat::ALL {
            formats = formats.child(
                ui::toggle_button(
                    SharedString::from(format!("copy-format-{}", f.label())),
                    f.label(),
                    f == format,
                    p,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_copy_format(f, cx))),
            );
        }

        div()
            .id("drop-zone")
            .test_support()
            .aria_label("上传图片")
            .mx(px(16.0))
            .mt(px(14.0))
            .flex_shrink_0()
            .rounded(px(8.0))
            .border_1()
            .border_dashed()
            .border_color(p.border)
            .bg(p.bg_surface)
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style.border_color(accent).bg(selection)
            })
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.upload_paths(paths.paths(), cx);
            }))
            .flex()
            .flex_col()
            .child(
                div()
                    .id("drop-target")
                    .test_support()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| window.focus(&this.focus_handle, cx)),
                    )
                    .py(px(22.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .text_color(p.text)
                            .child("把图片拖到这里"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(12.0))
                            .text_color(p.text_muted)
                            .child("或按")
                            .child(ui::kbd(paste_key, p))
                            .child("粘贴截图，或")
                            .child(
                                ui::button("pick-files", "选择文件", ButtonKind::Secondary, p)
                                    .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .px(px(14.0))
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(p.border)
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .text_size(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .flex_1()
                            .min_w(px(220.0))
                            .child(div().flex_shrink_0().text_color(p.text_muted).child("目录"))
                            .child(
                                ui::input_box(p).flex_1().min_w_0().child(
                                    ui::input(&self.dir_input)
                                        .id("upload-dir")
                                        .aria_label("上传目录"),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().text_color(p.text_muted).child("上传后复制"))
                            .child(formats),
                    ),
            )
    }

    fn render_jobs(&self, p: &ResolvedPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div()
            .id("upload-jobs")
            .test_support()
            .mx(px(16.0))
            .mt(px(8.0))
            .flex()
            .flex_col()
            .gap(px(4.0));
        for job in &self.jobs {
            let id = job.id;
            let name = display_job_name(&job.name);
            let row = div()
                .id(SharedString::from(format!("job-{id}")))
                .test_support()
                .aria_label(name.clone())
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .bg(p.bg_surface)
                .border_1()
                .border_color(if job.failed.is_some() {
                    p.danger.alpha(0.5)
                } else {
                    p.border
                })
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .text_size(px(12.0))
                .child(div().flex_shrink_0().text_color(p.text).child(name));
            let row = match &job.failed {
                None => row.child(div().flex_1().text_color(p.text_muted).child("上传中…")),
                Some(err) => row
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_color(p.danger)
                            .child(err.clone()),
                    )
                    .child(
                        ui::button(
                            SharedString::from(format!("job-retry-{id}")),
                            "重试",
                            ButtonKind::Secondary,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.retry_job(id, cx))),
                    )
                    .child(
                        ui::button(
                            SharedString::from(format!("job-dismiss-{id}")),
                            "移除",
                            ButtonKind::Ghost,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.dismiss_job(id, cx))),
                    ),
            };
            list = list.child(row);
        }
        list
    }

    fn render_list_toolbar(&self, p: &ResolvedPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let count = if self.search_query.trim().is_empty() {
            format!("{} 张", self.items.len())
        } else {
            format!("{} / {} 张", self.visible.len(), self.items.len())
        };
        div()
            .mx(px(16.0))
            .mt(px(14.0))
            .mb(px(6.0))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .text_size(px(12.0))
            .child(
                ui::input_box(p).flex_1().min_w_0().h(px(28.0)).child(
                    ui::input(&self.search_input)
                        .id("search")
                        .aria_label("搜索"),
                ),
            )
            .child(
                div()
                    .id("item-count")
                    .test_support()
                    .aria_label(count.clone())
                    .flex_shrink_0()
                    .text_color(p.text_muted)
                    .child(count),
            )
            .child(
                ui::button(
                    "refresh-list",
                    if self.listing {
                        "刷新中…"
                    } else {
                        "刷新"
                    },
                    ButtonKind::Secondary,
                    p,
                )
                .h(px(28.0))
                .on_click(cx.listener(|this, _, _, cx| this.refresh_list(cx))),
            )
    }

    fn render_row(
        &mut self,
        index: usize,
        p: &ResolvedPalette,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let Some(item) = self
            .visible
            .get(index)
            .and_then(|&i| self.items.get(i))
            .cloned()
        else {
            return div().into_any_element();
        };
        let thumb = self.thumb_for(&item, cx);
        let key = item.key.clone();
        let confirming = self.confirm_delete.as_deref() == Some(key.as_str());
        let ext = item
            .key
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_uppercase())
            .unwrap_or_default();
        let meta = [human_size(item.size_bytes), short_time(&item.modified)]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let hover_bg = p.bg_hover;
        let default_format = self.settings.copy_format;

        let thumb_el = div()
            .size(px(THUMB_PX))
            .flex_shrink_0()
            .rounded(px(4.0))
            .overflow_hidden()
            .bg(p.bg_hover)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(9.0))
            .text_color(p.text_muted)
            .map(|el| match thumb {
                Some(path) => el.child(img(path).size(px(THUMB_PX)).object_fit(ObjectFit::Cover)),
                None => el.child(ext),
            });

        let k_copy = key.clone();
        let mut meta_row = div()
            .flex()
            .flex_row()
            .gap(px(12.0))
            .text_size(px(11.0))
            .text_color(p.text_muted);
        for m in meta {
            meta_row = meta_row.child(m);
        }

        let actions = if confirming {
            let k1 = key.clone();
            div()
                .flex()
                .flex_row()
                .gap(px(4.0))
                .child(
                    ui::button(
                        SharedString::from(format!("confirm-delete-{index}")),
                        "确认删除",
                        ButtonKind::Danger,
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.delete_item(&k1, cx);
                    })),
                )
                .child(
                    ui::button(
                        SharedString::from(format!("cancel-delete-{index}")),
                        "取消",
                        ButtonKind::Ghost,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.cancel_delete(cx);
                    })),
                )
        } else {
            let (k1, k2, k3) = (key.clone(), key.clone(), key.clone());
            div()
                .flex()
                .flex_row()
                .gap(px(4.0))
                .child(
                    ui::button(
                        SharedString::from(format!("copy-md-{index}")),
                        "Markdown",
                        ButtonKind::Secondary,
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.copy_item(&k1, LinkFormat::Markdown, cx);
                    })),
                )
                .child(
                    ui::button(
                        SharedString::from(format!("copy-url-{index}")),
                        "URL",
                        ButtonKind::Secondary,
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.copy_item(&k2, LinkFormat::Url, cx);
                    })),
                )
                .child(
                    ui::button(
                        SharedString::from(format!("delete-{index}")),
                        "删除",
                        ButtonKind::Ghost,
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.ask_delete(&k3, cx);
                    })),
                )
        };

        div()
            .id(SharedString::from(format!("item-{index}")))
            .role(Role::Button)
            .test_support()
            .aria_label(SharedString::from(item.key.clone()))
            .w_full()
            .h(px(ROW_HEIGHT_PX))
            .px(px(16.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_click(
                cx.listener(move |this, _, _, cx| this.copy_item(&k_copy, default_format, cx)),
            )
            .child(thumb_el)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(p.text)
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(item.display_name().to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(p.text_muted)
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(item.key.clone()),
                    )
                    .child(meta_row),
            )
            .child(actions)
            .into_any_element()
    }

    fn render_list(&self, p: &ResolvedPalette, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        if self.visible.is_empty() {
            let text = if let Some(err) = &self.list_error {
                format!("无法列出 bucket 里的文件：{err}")
            } else if self.listing && self.items.is_empty() {
                "正在读取…".to_string()
            } else if !self.search_query.trim().is_empty() {
                "没有匹配的图片".to_string()
            } else {
                "还没有图片".to_string()
            };
            let color = if self.list_error.is_some() {
                p.danger
            } else {
                p.text_muted
            };
            return div()
                .id("list-empty")
                .test_support()
                .aria_label(text.clone())
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px(px(24.0))
                .text_size(px(12.0))
                .text_color(color)
                .child(text)
                .into_any_element();
        }
        let palette = p.clone();
        let list = uniform_list(
            "image-list",
            self.visible.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                range
                    .map(|i| this.render_row(i, &palette, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .w_full()
        .min_h_0();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(p.border)
            .when_some(self.list_error.clone(), |el, err| {
                el.child(
                    div()
                        .px(px(16.0))
                        .py(px(6.0))
                        .text_size(px(11.0))
                        .text_color(p.danger)
                        .child(format!("无法刷新列表：{err}")),
                )
            })
            .child(list)
            .into_any_element()
    }

    fn render_status(&self, p: &ResolvedPalette) -> impl IntoElement {
        let (text, color) = match &self.notice {
            Some(n) => (n.text.clone(), if n.error { p.danger } else { p.success }),
            None => {
                let hint = match self.active_profile() {
                    Some(profile) => {
                        let target = if profile.s3.public_url_prefix.trim().is_empty() {
                            profile.s3.bucket.clone()
                        } else {
                            profile.s3.public_url_prefix.clone()
                        };
                        format!("上传到 {target}")
                    }
                    None => String::new(),
                };
                (hint, p.text_muted)
            }
        };
        div()
            .id("status")
            .test_support()
            .aria_label(text.clone())
            .h(px(28.0))
            .flex_shrink_0()
            .px(px(16.0))
            .flex()
            .items_center()
            .border_t_1()
            .border_color(p.border)
            .text_size(px(11.5))
            .text_color(color)
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(text)
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.settings.clone();
        let vault = self.vault.clone();
        self.settings_view.open(&settings, vault, window, cx);
        cx.notify();
    }
}

/// Reads an image file into (name, extension, bytes), or `None` if it is not an image.
pub fn read_image_file(path: &Path) -> Option<(String, String, Vec<u8>)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !IMAGE_EXTENSIONS.contains(&ext.as_str()) || !path.is_file() {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let name = path.file_name()?.to_string_lossy().into_owned();
    Some((name, ext, bytes))
}

/// True when the clipboard holds image data or copied files rather than text.
fn clipboard_has_images(cx: &App) -> bool {
    cx.read_from_clipboard().is_some_and(|item| {
        item.entries().iter().any(|e| {
            matches!(
                e,
                ClipboardEntry::Image(_) | ClipboardEntry::ExternalPaths(_)
            )
        })
    })
}

fn display_job_name(name: &str) -> String {
    if name.is_empty() {
        "截图".to_string()
    } else {
        name.to_string()
    }
}

/// First line of an error chain, short enough for one row.
fn short_error(err: &anyhow::Error) -> String {
    let text = format!("{err:#}");
    let line = text.lines().next().unwrap_or_default();
    line.chars().take(160).collect()
}

impl Focusable for NaoiApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for NaoiApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let has_profile = self.active_profile().is_some();
        let settings_overlay = self.render_settings(&p, window, cx);

        div()
            .id("naoi-root")
            .test_support()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .font_family(p.font_family.clone())
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.upload_paths(paths.paths(), cx);
            }))
            .on_action(
                cx.listener(|this, _: &actions::PasteImage, _, cx| this.paste_from_clipboard(cx)),
            )
            // Paste in a text box still uploads when the clipboard holds an image or files.
            .capture_action(cx.listener(|this, _: &kit_input::Paste, _, cx| {
                if clipboard_has_images(cx) {
                    cx.stop_propagation();
                    this.paste_from_clipboard(cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &kit_input::Paste, _, cx| this.paste_from_clipboard(cx)),
            )
            .on_action(cx.listener(|this, _: &actions::PickFiles, _, cx| this.pick_files(cx)))
            .on_action(cx.listener(|this, _: &actions::RefreshList, _, cx| this.refresh_list(cx)))
            .on_action(cx.listener(|this, _: &actions::FocusSearch, window, cx| {
                window.focus(&this.search_input.focus_handle(cx), cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleTheme, _, cx| this.toggle_theme(cx)))
            .on_action(cx.listener(|this, _: &actions::OpenSettings, window, cx| {
                this.open_settings(window, cx)
            }))
            .on_action(cx.listener(|this, _: &actions::CloseSettings, window, cx| {
                this.close_settings(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::HandleEscape, window, cx| {
                this.handle_escape(window, cx)
            }))
            .on_action(cx.listener(|this, a: &actions::SwitchProfile, _, cx| {
                this.switch_profile(a.index, cx)
            }))
            .on_action(
                cx.listener(|this, _: &actions::About, window, cx| this.show_about(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &actions::CheckForUpdates, window, cx| {
                    this.check_for_updates(true, window, cx);
                }),
            )
            .on_action(cx.listener(|_, _: &actions::CloseWindow, window, _| window.remove_window()))
            .on_action(cx.listener(|_, _: &actions::Quit, _, cx| cx.quit()))
            .on_action(cx.listener(|_, _: &actions::HideApp, _, cx| cx.hide()))
            .on_action(cx.listener(|_, _: &actions::HideOtherApps, _, cx| cx.hide_other_apps()))
            .on_action(cx.listener(|_, _: &actions::ShowAllApps, _, cx| cx.unhide_other_apps()))
            .on_action(
                cx.listener(|_, _: &actions::MinimizeWindow, window, _| window.minimize_window()),
            )
            .on_action(cx.listener(|_, _: &actions::ZoomWindow, window, _| window.zoom_window()))
            .on_action(
                cx.listener(|_, _: &actions::OpenProjectHome, _, cx| cx.open_url(PROJECT_HOME_URL)),
            )
            .on_action(cx.listener(|_, _: &actions::ReportIssue, _, cx| cx.open_url(ISSUES_URL)))
            .child(self.render_titlebar(&p, cx))
            .map(|el| {
                if has_profile {
                    el.child(self.render_drop_zone(&p, cx))
                        .when(!self.jobs.is_empty(), |el| {
                            el.child(self.render_jobs(&p, cx))
                        })
                        .child(self.render_list_toolbar(&p, cx))
                        .child(self.render_list(&p, cx))
                } else {
                    el.child(self.render_empty_profiles(&p, cx))
                }
            })
            .child(self.render_status(&p))
            .when_some(settings_overlay, |el, overlay| el.child(overlay))
    }
}
