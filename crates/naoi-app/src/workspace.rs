use crate::backend::{
    Backend, BackendEvent, ConnectedRemote, LocalBackend, RemoteBackend, RemoteMsg,
    RemoteTransport, spawn_connect,
};
use crate::bars::{
    ArticleRemoteImage, ArticleSortMode, DisplayMonthSection, ExternalConflict,
    RightSidebarCallbacks, RightSidebarS3Data, RightSidebarTab, S3ItemStatus, S3PanelItem,
    render_conflict_bar, render_find_replace_bar, render_left_sidebar_opened,
    render_outline_popover, render_right_sidebar_content,
};
use crate::menus::{ISSUES_URL, MenuState, PROJECT_HOME_URL, apply_menus};
use crate::frontmatter_card::{FrontMatterCardCallbacks, FrontMatterCardState};
use crate::overlay::{CommandId, OverlayMode, OverlayState};
use crate::remote_dialog::{
    ConnectDialogState, DROPPED_CLOSE, DROPPED_LABEL, DROPPED_RECONNECT, STATUS_CONNECTING,
    failure_text, forgot_text,
};
use crate::remote_passwords::{
    MemoryPasswordStore, PasswordPlan, PasswordStore, connect_with_saved_password,
    default_password_store, password_key,
};
use crate::settings_modal::{SettingsCategory, SettingsModalState};
use crate::ui::{self, ButtonKind};
use gpui_kit::{
    Animation, AnimationExt, App, AppContext, ClipboardItem, Context, Entity, FocusHandle,
    Focusable, Font, FontFallbacks, PromptLevel, InteractiveElement, IntoElement, KeyBinding,
    KeyBindingContextPredicate, MouseMoveEvent, OperatingSystem, ParentElement, PathPromptOptions,
    Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    TestSupportExt, Window,
    component::{input::{InputEvent, InputState}, menu::AppMenuBar},
    div, ease_in_out, font, prelude::FluentBuilder, px,
};
use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
use naoi_editor::{EditorEvent, EditorStyle, FormatCommand, ImageUploadStatus, NaoiEditor};
use naoi_md::{
    ArticleMeta, DateSource, ExtractContext, FrontMatterEdits, Inline, TitleSource, export_html,
    export_rich_html, extract_meta, scaffold_new_article_with_filenames, update_front_matter,
};
use naoi_s3::{
    CredentialStore, PendingUpload, S3Settings as S3CrateSettings, S3Uploader, UploadOrQueued,
    UploadQueue, UploadState, default_credential_store, save_local_image,
};
use naoi_store::{
    AppDirs, AppSettings, AppState, ArticleEntry, ArticleQuery, DraftFilter, IDLE_SNAPSHOT_SECS,
    ImageMode, RecentLocation, RemoteFolder, S3Config, SnapshotTrigger, StorageMode, ThemeSetting,
    TimelineSection, VersionEntry, WorkspaceEvent, WorkspaceIndex, atomic_write, atomic_write_str,
    collect_categories, collect_tags, filter_articles, group_articles_by_month, load_cached_index,
    normalize_rel_path, scan_workspace, sort_articles,
};
use naoi_remote::{ConnectOptions, PortForward, RemoteClient, RemoteTarget, is_auth_failure};
use naoi_theme::{NaoiTheme, ResolvedPalette, ThemeMode};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{
    Arc,
    mpsc::{self, Receiver, Sender},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const TITLEBAR_HEIGHT_PX: f32 = 38.0;
pub const TITLEBAR_MENU_WIDTH_PX: f32 = 316.0;
pub const SIDEBAR_WIDTH_PX: f32 = 220.0;
pub const STATUSBAR_HEIGHT_PX: f32 = 26.0;
pub const FOCUS_EDITOR_MAX_WIDTH_PX: f32 = 680.0;
pub const EDGE_TRIGGER_PX: f32 = 12.0;
pub const SIDEBAR_TRANSITION_MS: u64 = 180;
pub const FOCUS_IDLE_DELAY_MS: u64 = 1500;
pub const FOCUS_IDLE_FADE_MS: u64 = 400;
pub const AUTOSAVE_DEBOUNCE_MS: u64 = 1000;
pub const BG_POLL_INTERVAL_MS: u64 = 80;

const WORKSPACE_KEY_CONTEXT: &str = "NaoiWorkspace";

pub mod actions {
    gpui_kit::actions!(
        naoi_app,
        [
            ToggleFocusMode,
            ToggleLeftSidebar,
            ToggleRightSidebar,
            OpenCommandPalette,
            OpenArticleSearch,
            ToggleSourceMode,
            ToggleTheme,
            ToggleEmptyArticleState,
            NewArticle,
            TagVersion,
            OpenFindReplace,
            OpenSettings,
            CloseFindReplace,
            CloseSettings,
            CancelInlinePrompt,
            CloseConnectDialog,
            HandleEscape,
            OverlaySelectUp,
            OverlaySelectDown,
            OverlayConfirm,
            OverlayCancel,
            About,
            CheckForUpdates,
            OpenFolder,
            ConnectRemote,
            DisconnectRemote,
            CloseWindow,
            Quit,
            HideApp,
            HideOtherApps,
            ShowAllApps,
            MinimizeWindow,
            ZoomWindow,
            ToggleVersionPanel,
            ToggleS3Panel,
            ToggleParagraphFocus,
            ToggleTypewriterMode,
            ToggleOutline,
            ExportHtml,
            CopyRichText,
            CommitToGit,
            OpenProjectHome,
            ReportIssue,
            InsertMathBlock,
            InsertFootnote,
            InsertHorizontalRule,
            ZoomInEditor,
            ZoomOutEditor,
            ResetEditorZoom,
        ]
    );

    /// Opens entry `index` of the recent locations list.
    #[derive(Clone, PartialEq, Debug, gpui_kit::Action)]
    #[action(namespace = naoi_app, no_json)]
    pub struct OpenRecent {
        pub index: usize,
    }
}

pub fn register_keybindings(cx: &mut App) {
    let workspace_pred = Rc::new(
        KeyBindingContextPredicate::parse(WORKSPACE_KEY_CONTEXT)
            .expect("valid workspace key context"),
    );
    let overlay_pred = Rc::new(
        KeyBindingContextPredicate::parse("NaoiOverlay").expect("valid overlay key context"),
    );
    let overlay_input_pred = Rc::new(
        KeyBindingContextPredicate::parse("NaoiOverlay > Input")
            .expect("valid overlay input key context"),
    );
    let settings_pred = Rc::new(
        KeyBindingContextPredicate::parse("NaoiSettingsModal")
            .expect("valid settings key context"),
    );
    let settings_input_pred = Rc::new(
        KeyBindingContextPredicate::parse("NaoiSettingsModal > Input")
            .expect("valid settings input key context"),
    );
    let find_pred = Rc::new(
        KeyBindingContextPredicate::parse("NaoiFindBar").expect("valid find bar key context"),
    );
    let find_input_pred = Rc::new(
        KeyBindingContextPredicate::parse("NaoiFindBar > Input")
            .expect("valid find bar input key context"),
    );
    let connect_pred = Rc::new(
        KeyBindingContextPredicate::parse("NaoiConnectDialog")
            .expect("valid connect dialog key context"),
    );
    let connect_input_pred = Rc::new(
        KeyBindingContextPredicate::parse("NaoiConnectDialog > Input")
            .expect("valid connect dialog input key context"),
    );
    let prompt_pred = Rc::new(
        KeyBindingContextPredicate::parse("NaoiInlinePrompt")
            .expect("valid inline prompt key context"),
    );
    let prompt_input_pred = Rc::new(
        KeyBindingContextPredicate::parse("NaoiInlinePrompt > Input")
            .expect("valid inline prompt input key context"),
    );

    let bindings = vec![
        bind("secondary-\\", actions::ToggleFocusMode, None, cx),
        bind("secondary-b", actions::ToggleLeftSidebar, None, cx),
        bind("secondary-shift-p", actions::OpenCommandPalette, None, cx),
        bind("secondary-p", actions::OpenArticleSearch, None, cx),
        bind("secondary-n", actions::NewArticle, None, cx),
        bind("secondary-s", actions::TagVersion, None, cx),
        bind("secondary-f", actions::OpenFindReplace, None, cx),
        bind("secondary-,", actions::OpenSettings, None, cx),
        bind("secondary-o", actions::OpenFolder, None, cx),
        bind("secondary-shift-o", actions::ConnectRemote, None, cx),
        bind("secondary-w", actions::CloseWindow, None, cx),
        bind("secondary-=", actions::ZoomInEditor, None, cx),
        bind("secondary-+", actions::ZoomInEditor, None, cx),
        bind("secondary--", actions::ZoomOutEditor, None, cx),
        bind("secondary-alt-0", actions::ResetEditorZoom, None, cx),
        bind("secondary-alt-m", actions::InsertMathBlock, None, cx),
        bind("secondary-alt-f", actions::InsertFootnote, None, cx),
        bind("secondary-alt--", actions::InsertHorizontalRule, None, cx),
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
        bind(
            "secondary-/",
            actions::ToggleSourceMode,
            Some(workspace_pred.clone()),
            cx,
        ),
        bind("escape", actions::HandleEscape, Some(workspace_pred), cx),
        bind(
            "up",
            actions::OverlaySelectUp,
            Some(overlay_input_pred.clone()),
            cx,
        ),
        bind(
            "down",
            actions::OverlaySelectDown,
            Some(overlay_input_pred.clone()),
            cx,
        ),
        bind(
            "enter",
            actions::OverlayConfirm,
            Some(overlay_input_pred.clone()),
            cx,
        ),
        bind(
            "escape",
            actions::OverlayCancel,
            Some(overlay_input_pred),
            cx,
        ),
        bind(
            "up",
            actions::OverlaySelectUp,
            Some(overlay_pred.clone()),
            cx,
        ),
        bind(
            "down",
            actions::OverlaySelectDown,
            Some(overlay_pred.clone()),
            cx,
        ),
        bind(
            "enter",
            actions::OverlayConfirm,
            Some(overlay_pred.clone()),
            cx,
        ),
        bind("escape", actions::OverlayCancel, Some(overlay_pred), cx),
        bind("escape", actions::CloseSettings, Some(settings_input_pred), cx),
        bind("escape", actions::CloseSettings, Some(settings_pred), cx),
        bind("escape", actions::CloseConnectDialog, Some(connect_input_pred), cx),
        bind("escape", actions::CloseConnectDialog, Some(connect_pred), cx),
        bind("escape", actions::CloseFindReplace, Some(find_input_pred), cx),
        bind("escape", actions::CloseFindReplace, Some(find_pred), cx),
        bind(
            "escape",
            actions::CancelInlinePrompt,
            Some(prompt_input_pred),
            cx,
        ),
        bind("escape", actions::CancelInlinePrompt, Some(prompt_pred), cx),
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

struct SidebarTransition {
    open: bool,
    animating: bool,
    anim_epoch: usize,
    timer_task: Option<Task<()>>,
}

impl SidebarTransition {
    fn new(open: bool) -> Self {
        Self {
            open,
            animating: false,
            anim_epoch: 0,
            timer_task: None,
        }
    }

    fn is_rendered(&self) -> bool {
        self.open || self.animating
    }

    fn set_immediate(&mut self, open: bool) {
        self.open = open;
        self.animating = false;
        self.timer_task = None;
    }

    fn set_open(
        &mut self,
        target: bool,
        on_finish: impl FnOnce(&mut NaoiApp, &mut Context<NaoiApp>) + 'static,
        cx: &mut Context<NaoiApp>,
    ) {
        if self.open == target {
            return;
        }
        self.open = target;
        self.animating = true;
        self.anim_epoch += 1;
        let epoch = self.anim_epoch;
        self.timer_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SIDEBAR_TRANSITION_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                on_finish(this, cx);
                cx.notify();
            });
            let _ = epoch;
        }));
    }

    fn finish_if_epoch(&mut self, epoch: usize) {
        if self.anim_epoch == epoch {
            self.animating = false;
            self.timer_task = None;
        }
    }
}

const MAX_S3_HISTORY_ENTRIES: usize = 50;
const S3_HISTORY_FILE_NAME: &str = "s3_history.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct S3HistoryEntry {
    id: String,
    file_name: String,
    url: String,
    object_key: String,
    deduplicated: bool,
    created_epoch_secs: i64,
}

enum ImageUploadMsg {
    Progress {
        article_rel: Option<String>,
        token: String,
        percent: u8,
    },
    Uploaded {
        article_rel: Option<String>,
        token: String,
        queue_id: Option<String>,
        file_name: String,
        url: String,
        object_key: String,
        deduplicated: bool,
    },
    QueuedOrFailed {
        article_rel: Option<String>,
        token: String,
        queue_id: String,
        error: String,
    },
    FailedNoQueue {
        article_rel: Option<String>,
        token: String,
        error: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingFocusTarget {
    Editor,
    TitleInput,
}

pub struct NaoiApp {
    focus_handle: FocusHandle,
    theme: NaoiTheme,
    editor: Entity<NaoiEditor>,
    overlay: OverlayState,
    fm_card: FrontMatterCardState,
    settings_modal: SettingsModalState,

    app_dirs: AppDirs,
    cred_store: Arc<dyn CredentialStore>,
    settings: AppSettings,
    state: AppState,

    focus_mode: bool,
    left_sidebar: SidebarTransition,
    right_sidebar: SidebarTransition,
    right_sidebar_tab: RightSidebarTab,
    focus_left_slideout: SidebarTransition,
    focus_right_slideout: SidebarTransition,

    article_selected: bool,
    title_segments: Vec<SharedString>,
    saving: bool,
    has_unsaved_edits: bool,
    clean_disk_content: Option<String>,
    char_count: usize,
    last_selection_count: usize,
    focus_idle_word_count_visible: bool,
    focus_idle_fade_epoch: usize,
    focus_idle_timer: Option<Task<()>>,

    folder_dialog_requests: usize,
    selected_folder: Option<PathBuf>,
    folder_prompt_task: Option<Task<()>>,
    export_prompt_task: Option<Task<()>>,
    s3_upload_dialog_requests: usize,
    s3_pick_prompt_task: Option<Task<()>>,

    workspace_index: Option<WorkspaceIndex>,
    all_tags: Vec<String>,
    all_categories: Vec<String>,
    draft_filter: DraftFilter,
    tag_filter: Option<String>,
    sort_mode: ArticleSortMode,

    current_article_rel_path: Option<String>,
    current_meta: Option<ArticleMeta>,
    pending_fm_sync: bool,
    pending_extra_subs_refresh: bool,
    pending_focus: Option<PendingFocusTarget>,

    backend: Backend,
    backend_tx: Sender<BackendEvent>,
    backend_rx: Receiver<BackendEvent>,
    backend_generation: u64,
    connect_attempt: u64,
    connecting: Option<PendingConnect>,
    connect_dialog: ConnectDialogState,
    connector: Connector,
    password_store: Arc<dyn PasswordStore>,
    remote_dropped: bool,
    dropped_dismissed: bool,
    remote_disk_content: Option<String>,
    pending_open_rel: Option<String>,
    pending_caret: Option<(String, usize, f32)>,
    connect_dialog_fill: Option<(String, String)>,
    pending_password_focus: bool,
    image_loader_active: bool,
    timeline_sections: Vec<TimelineSection>,
    previewing_version_id: Option<String>,
    external_conflict: Option<ExternalConflict>,

    autosave_epoch: usize,
    autosave_task: Option<Task<()>>,
    last_edit_epoch_secs: Option<i64>,
    last_prune_epoch_secs: i64,
    bg_poll_task: Option<Task<()>>,

    find_bar_open: bool,
    find_query_input: Entity<InputState>,
    find_replace_input: Entity<InputState>,

    outline_pinned: bool,
    outline_hover_open: bool,

    tag_prompt_open: bool,
    tag_name_input: Entity<InputState>,
    git_prompt_open: bool,
    git_commit_input: Entity<InputState>,
    prompt_error: Option<String>,

    upload_seq: u64,
    upload_tx: Sender<ImageUploadMsg>,
    upload_rx: Receiver<ImageUploadMsg>,
    upload_queue: Option<Arc<UploadQueue>>,
    failed_upload_queue_ids: HashMap<String, String>,
    s3_items: Vec<S3PanelItem>,

    status_notice_seen: Option<(String, std::time::Instant)>,
    status_notice: Option<String>,
    update_busy: bool,
    last_exported_html: Option<String>,
    last_copied_rich_html: Option<String>,
    exited: bool,

    menu_bar: Entity<AppMenuBar>,
    menu_state: Option<MenuState>,
    remote_connected: bool,

    extra_subscriptions: Vec<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl NaoiApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let app_dirs = AppDirs::system().unwrap_or_else(|_| {
            AppDirs::from_base(std::env::temp_dir().join("naoi-fallback-data"))
        });
        let cred_store = default_credential_store();
        Self::new_with_services(window, app_dirs, cred_store, cx)
    }

    pub fn new_with_services(
        window: &mut Window,
        app_dirs: AppDirs,
        cred_store: Arc<dyn CredentialStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_remote_services(
            window,
            app_dirs,
            cred_store,
            default_connector(),
            default_password_store(),
            cx,
        )
    }

    /// Like [`Self::new_with_services`] with a custom way to open ssh connections. A remote
    /// folder from the last session is reconnected through `connector`.
    pub fn new_with_connector(
        window: &mut Window,
        app_dirs: AppDirs,
        cred_store: Arc<dyn CredentialStore>,
        connector: Connector,
        cx: &mut Context<Self>,
    ) -> Self {
        let passwords: Arc<dyn PasswordStore> = Arc::new(MemoryPasswordStore::new());
        Self::new_with_remote_services(window, app_dirs, cred_store, connector, passwords, cx)
    }

    /// Like [`Self::new_with_connector`] with a custom place to remember ssh passwords.
    pub fn new_with_remote_services(
        window: &mut Window,
        app_dirs: AppDirs,
        cred_store: Arc<dyn CredentialStore>,
        connector: Connector,
        password_store: Arc<dyn PasswordStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = AppSettings::load(&app_dirs).unwrap_or_default();
        let state = AppState::load(&app_dirs).unwrap_or_default();

        let theme = match settings.theme_mode {
            ThemeSetting::Day => NaoiTheme::day(),
            ThemeSetting::Night => NaoiTheme::night(),
        };
        theme.apply(cx);
        let palette = theme.palette();

        let focus_mode = settings.focus_mode;
        let paragraph_focus = settings.focus_paragraph_mode;
        let typewriter_mode = settings.typewriter_mode;

        let editor = cx.new(|cx| {
            let mut ed = NaoiEditor::new(window, cx);
            ed.set_style(
                editor_style_for(&palette, focus_mode, settings.editor_font_size),
                cx,
            );
            ed.set_paragraph_focus(paragraph_focus, cx);
            ed.set_typewriter_mode(typewriter_mode, cx);
            ed
        });
        let overlay = OverlayState::new(window, cx);
        let fm_card = FrontMatterCardState::new(window, cx);
        let settings_modal = SettingsModalState::new(window, cx);
        let find_query_input = cx.new(|cx| InputState::new(window, cx).placeholder("查找"));
        let find_replace_input = cx.new(|cx| InputState::new(window, cx).placeholder("替换"));
        let tag_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("版本名称，如 初稿"));
        let git_commit_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("提交说明，留空自动生成"));

        let focus_handle = cx.focus_handle();

        let editor_sub = cx.subscribe(&editor, Self::on_editor_event);
        // The status bar shows the selection length, so redraw when it changes.
        let selection_sub = cx.observe(&editor, |this: &mut Self, editor, cx| {
            let selected = editor.read(cx).selection_char_count();
            if selected != this.last_selection_count {
                this.last_selection_count = selected;
                cx.notify();
            }
        });
        let overlay_input_sub = cx.subscribe(&overlay.input, Self::on_overlay_input_event);
        let title_sub = cx.subscribe(&fm_card.title_input, Self::on_fm_title_input_event);
        let date_sub = cx.subscribe(&fm_card.date_input, Self::on_fm_date_input_event);
        let tag_sub = cx.subscribe(&fm_card.tag_input, Self::on_fm_tag_input_event);
        let cat_sub = cx.subscribe(&fm_card.category_input, Self::on_fm_category_input_event);
        let fq_sub = cx.subscribe(&find_query_input, Self::on_find_query_input_event);
        let fr_sub = cx.subscribe(&find_replace_input, Self::on_find_replace_input_event);
        let tag_prompt_sub = cx.subscribe(&tag_name_input, Self::on_tag_prompt_input_event);
        let git_prompt_sub = cx.subscribe(&git_commit_input, Self::on_git_prompt_input_event);

        let weak_close = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = weak_close.update(cx, |this, cx| {
                this.flush_all_on_exit(cx);
            });
            true
        });

        let quit_sub = cx.on_app_quit(|this, cx| {
            this.flush_all_on_exit(cx);
            async {}
        });

        let release_sub = cx.on_release(|this, cx| {
            this.flush_all_on_exit_app(cx);
        });

        let (upload_tx, upload_rx) = mpsc::channel();
        let (backend_tx, backend_rx) = mpsc::channel();
        let connect_dialog = ConnectDialogState::new(window, cx);
        let host_sub = cx.subscribe(&connect_dialog.host_input, Self::on_connect_input_event);
        let folder_sub = cx.subscribe(&connect_dialog.folder_input, Self::on_connect_input_event);
        let password_sub =
            cx.subscribe(&connect_dialog.password_input, Self::on_connect_input_event);
        let upload_queue = UploadQueue::in_queue_dir(app_dirs.upload_queue_dir())
            .ok()
            .map(Arc::new);

        window.focus(&editor.focus_handle(cx), cx);

        let mut app = Self {
            focus_handle,
            theme,
            editor,
            overlay,
            fm_card,
            settings_modal,
            app_dirs,
            cred_store,
            settings,
            state: state.clone(),
            focus_mode,
            left_sidebar: SidebarTransition::new(state.left_sidebar_open),
            right_sidebar: SidebarTransition::new(state.right_sidebar_open),
            right_sidebar_tab: RightSidebarTab::Versions,
            focus_left_slideout: SidebarTransition::new(false),
            focus_right_slideout: SidebarTransition::new(false),
            article_selected: true,
            title_segments: vec![SharedString::new_static("NAoi")],
            saving: false,
            has_unsaved_edits: false,
            clean_disk_content: None,
            char_count: 0,
            last_selection_count: 0,
            focus_idle_word_count_visible: false,
            focus_idle_fade_epoch: 0,
            focus_idle_timer: None,
            folder_dialog_requests: 0,
            selected_folder: None,
            folder_prompt_task: None,
            export_prompt_task: None,
            s3_upload_dialog_requests: 0,
            s3_pick_prompt_task: None,
            workspace_index: None,
            all_tags: Vec::new(),
            all_categories: Vec::new(),
            draft_filter: DraftFilter::All,
            tag_filter: None,
            sort_mode: ArticleSortMode::PublishTime,
            current_article_rel_path: None,
            current_meta: None,
            pending_fm_sync: false,
            pending_extra_subs_refresh: false,
            pending_focus: None,
            backend: Backend::default(),
            backend_tx,
            backend_rx,
            backend_generation: 0,
            connect_attempt: 0,
            connecting: None,
            connect_dialog,
            connector,
            password_store,
            remote_dropped: false,
            dropped_dismissed: false,
            remote_disk_content: None,
            pending_open_rel: None,
            pending_caret: None,
            connect_dialog_fill: None,
            pending_password_focus: false,
            image_loader_active: false,
            timeline_sections: Vec::new(),
            previewing_version_id: None,
            external_conflict: None,
            autosave_epoch: 0,
            autosave_task: None,
            last_edit_epoch_secs: None,
            last_prune_epoch_secs: current_epoch_secs(),
            bg_poll_task: None,
            find_bar_open: false,
            find_query_input,
            find_replace_input,
            outline_pinned: false,
            outline_hover_open: false,
            tag_prompt_open: false,
            tag_name_input,
            git_prompt_open: false,
            git_commit_input,
            prompt_error: None,
            upload_seq: 0,
            upload_tx,
            upload_rx,
            upload_queue,
            failed_upload_queue_ids: HashMap::new(),
            s3_items: Vec::new(),
            status_notice: None,
            update_busy: false,
            status_notice_seen: None,
            last_exported_html: None,
            last_copied_rich_html: None,
            exited: false,
            menu_bar: AppMenuBar::new(cx),
            menu_state: None,
            remote_connected: false,
            extra_subscriptions: Vec::new(),
            _subscriptions: vec![
                editor_sub,
                selection_sub,
                overlay_input_sub,
                title_sub,
                date_sub,
                tag_sub,
                cat_sub,
                fq_sub,
                fr_sub,
                tag_prompt_sub,
                git_prompt_sub,
                quit_sub,
                release_sub,
                host_sub,
                folder_sub,
                password_sub,
            ],
        };

        if focus_mode {
            app.schedule_focus_idle_timer(cx);
        }

        if let Some(last_folder) = state.last_folder.clone()
            && last_folder.is_dir()
        {
            app.restore_session_folder(
                last_folder,
                state.last_article_rel_path.clone(),
                state.cursor_byte_offset,
                state.scroll_y_offset,
                Some(window),
                cx,
            );
        }

        if state.last_folder.is_none()
            && let Some(last) = state.last_remote.clone()
        {
            app.begin_remote_connect(
                last.target,
                last.folder,
                None,
                Some((
                    state.last_article_rel_path.clone(),
                    state.cursor_byte_offset,
                    state.scroll_y_offset,
                )),
                cx,
            );
        }

        app.hydrate_s3_panel(cx);
        app.start_background_poller(cx);
        app.refresh_menus(cx);
        if cfg!(target_os = "macos") && crate::updater::app_bundle().is_some() {
            app.check_for_updates(false, window, cx);
        }
        app
    }

    pub fn editor(&self) -> &Entity<NaoiEditor> {
        &self.editor
    }

    pub fn theme(&self) -> &NaoiTheme {
        &self.theme
    }

    pub fn palette(&self) -> ResolvedPalette {
        self.theme.palette()
    }

    pub fn app_dirs(&self) -> &AppDirs {
        &self.app_dirs
    }

    pub fn settings(&self) -> &AppSettings {
        &self.settings
    }

    pub fn credential_store(&self) -> &Arc<dyn CredentialStore> {
        &self.cred_store
    }

    pub fn is_focus_mode(&self) -> bool {
        self.focus_mode
    }

    pub fn is_left_sidebar_open(&self) -> bool {
        self.left_sidebar.open
    }

    pub fn is_right_sidebar_open(&self) -> bool {
        self.right_sidebar.open
    }

    pub fn right_sidebar_tab(&self) -> RightSidebarTab {
        self.right_sidebar_tab
    }

    pub fn s3_panel_items(&self) -> &[S3PanelItem] {
        &self.s3_items
    }

    pub fn s3_upload_dialog_requests(&self) -> usize {
        self.s3_upload_dialog_requests
    }

    pub fn status_notice(&self) -> Option<&str> {
        self.status_notice.as_deref()
    }

    pub fn is_focus_left_slideout_open(&self) -> bool {
        self.focus_left_slideout.open
    }

    pub fn is_focus_right_slideout_open(&self) -> bool {
        self.focus_right_slideout.open
    }

    pub fn is_article_selected(&self) -> bool {
        self.article_selected
    }

    pub fn is_overlay_open(&self) -> bool {
        self.overlay.is_open()
    }

    pub fn is_settings_open(&self) -> bool {
        self.settings_modal.open
    }

    pub fn is_find_bar_open(&self) -> bool {
        self.find_bar_open
    }

    pub fn is_outline_visible(&self) -> bool {
        self.article_selected && (self.outline_pinned || self.outline_hover_open)
    }

    pub fn has_external_conflict(&self) -> bool {
        self.external_conflict.is_some()
    }

    pub fn overlay_mode(&self) -> Option<OverlayMode> {
        self.overlay.mode
    }

    pub fn overlay_selected_command(&self) -> Option<CommandId> {
        self.overlay.selected_command()
    }

    pub fn is_focus_idle_word_count_visible(&self) -> bool {
        self.focus_idle_word_count_visible
    }

    pub fn char_count(&self) -> usize {
        self.char_count
    }

    pub fn folder_dialog_requests(&self) -> usize {
        self.folder_dialog_requests
    }

    pub fn selected_folder(&self) -> Option<&Path> {
        self.selected_folder.as_deref()
    }

    pub fn current_article_rel_path(&self) -> Option<&str> {
        self.current_article_rel_path.as_deref()
    }

    pub fn current_meta(&self) -> Option<&ArticleMeta> {
        self.current_meta.as_ref()
    }

    pub fn workspace_articles(&self) -> &[ArticleEntry] {
        self.workspace_index
            .as_ref()
            .map_or(&[], |idx| idx.articles.as_slice())
    }

    pub fn timeline_sections(&self) -> &[TimelineSection] {
        &self.timeline_sections
    }

    pub fn is_git_repo(&self) -> bool {
        self.backend.storage_mode() == Some(StorageMode::GitRepo)
    }

    pub fn last_exported_html(&self) -> Option<&str> {
        self.last_exported_html.as_deref()
    }

    pub fn last_copied_rich_html(&self) -> Option<&str> {
        self.last_copied_rich_html.as_deref()
    }

    pub fn set_title_segments(&mut self, segments: Vec<SharedString>, cx: &mut Context<Self>) {
        if segments.is_empty() {
            self.title_segments = vec![SharedString::new_static("NAoi")];
        } else {
            self.title_segments = segments;
        }
        cx.notify();
    }

    pub fn titlebar_path_text(&self) -> String {
        self.title_segments
            .iter()
            .map(SharedString::as_ref)
            .collect::<Vec<_>>()
            .join(" › ")
    }

    pub fn open_folder(&mut self, folder: PathBuf, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if !folder.is_dir() {
            return;
        }
        self.flush_before_folder_switch(cx);

        let canonical = fs::canonicalize(&folder).unwrap_or(folder);
        let index = scan_workspace(&canonical, &self.settings.custom_ignore_patterns, &self.app_dirs)
            .ok();
        self.setup_opened_folder(canonical, index, None, 0, 0.0, None, window, cx);
    }

    fn restore_session_folder(
        &mut self,
        folder: PathBuf,
        last_article: Option<String>,
        cursor_byte_offset: usize,
        scroll_y_offset: f32,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let canonical = fs::canonicalize(&folder).unwrap_or(folder);
        let index = match load_cached_index(&canonical, &self.app_dirs) {
            Ok(Some(cached)) => Some(cached),
            _ => scan_workspace(&canonical, &self.settings.custom_ignore_patterns, &self.app_dirs)
                .ok(),
        };
        self.setup_opened_folder(
            canonical,
            index,
            last_article,
            cursor_byte_offset,
            scroll_y_offset,
            None,
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn setup_opened_folder(
        &mut self,
        folder: PathBuf,
        index_opt: Option<WorkspaceIndex>,
        target_article: Option<String>,
        restore_cursor: usize,
        restore_scroll_y: f32,
        remote_backend: Option<RemoteBackend>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = index_opt else {
            return;
        };

        self.all_tags = collect_tags(&index.articles);
        self.all_categories = collect_categories(&index.articles);
        self.workspace_index = Some(index);
        self.selected_folder = Some(folder.clone());
        match &remote_backend {
            Some(r) => {
                self.state.push_recent(RecentLocation::Remote {
                    target: r.target().to_string(),
                    folder: r.folder_text().to_string(),
                });
            }
            None => self
                .state
                .push_recent(RecentLocation::Local { path: folder.clone() }),
        }
        self.draft_filter = DraftFilter::All;
        self.tag_filter = None;
        self.current_article_rel_path = None;
        self.current_meta = None;
        self.clean_disk_content = None;
        self.has_unsaved_edits = false;
        self.saving = false;
        self.external_conflict = None;
        self.previewing_version_id = None;
        self.timeline_sections.clear();

        if let Some(backend) = remote_backend {
            self.backend = Backend::Remote(backend);
            self.remote_connected = true;
            self.remote_dropped = false;
        } else {
            self.backend = Backend::Local(Box::new(LocalBackend::open(
                &folder,
                &self.app_dirs,
                &self.settings.custom_ignore_patterns,
            )));
            self.remote_connected = false;
            self.remote_dropped = false;
        }
        self.pending_open_rel = None;
        self.apply_image_loader(cx);

        let target_exists = target_article.as_ref().is_some_and(|rel| {
            let norm = normalize_rel_path(Path::new(rel));
            if self.backend.is_remote() {
                self.workspace_articles().iter().any(|a| a.rel_path == norm)
            } else {
                folder.join(&norm).is_file()
            }
        });

        if target_exists && let Some(rel) = target_article {
            let norm = normalize_rel_path(Path::new(&rel));
            if self.backend.is_remote() {
                self.pending_caret = Some((norm.clone(), restore_cursor, restore_scroll_y));
                self.article_selected = false;
                self.update_title_segments_from_state(cx);
                self.open_article(&norm, window, cx);
            } else {
                self.open_article(&norm, window, cx);
                self.editor.update(cx, |ed, cx| {
                    ed.set_caret_byte(restore_cursor, cx);
                    ed.set_scroll_offset_y(px(restore_scroll_y), cx);
                });
            }
        } else {
            self.article_selected = false;
            self.update_title_segments_from_state(cx);
        }

        self.persist_state(cx);
        cx.notify();
    }

    pub fn open_article(
        &mut self,
        rel_path: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.selected_folder.clone() else {
            return;
        };
        let norm_rel = normalize_rel_path(Path::new(rel_path));
        if self.current_article_rel_path.as_deref() == Some(norm_rel.as_str())
            && self.article_selected
        {
            return;
        }

        self.flush_before_article_switch(cx);

        if let Backend::Remote(remote) = &self.backend {
            if self.pending_open_rel.as_deref() != Some(norm_rel.as_str()) {
                self.pending_open_rel = Some(norm_rel.clone());
                remote.load_article(&norm_rel);
            }
            return;
        }

        let abs_path = folder.join(&norm_rel);
        let Ok(content) = fs::read_to_string(&abs_path) else {
            return;
        };

        let meta = compute_article_meta(&abs_path, &content);
        let diff_base = self
            .backend
            .local_mut()
            .and_then(|l| l.versions.as_mut())
            .and_then(|vs| vs.latest_tagged_content(&norm_rel).ok().flatten());

        self.backend.set_open_file(Some(&norm_rel), Some(&content));

        self.apply_opened_article(norm_rel, abs_path, content, meta, diff_base, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_opened_article(
        &mut self,
        norm_rel: String,
        abs_path: PathBuf,
        content: String,
        meta: ArticleMeta,
        diff_base: Option<String>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.current_article_rel_path = Some(norm_rel.clone());
        self.current_meta = Some(meta.clone());
        self.clean_disk_content = Some(content.clone());
        self.has_unsaved_edits = false;
        self.saving = false;
        self.autosave_task = None;
        self.external_conflict = None;
        self.previewing_version_id = None;
        self.tag_prompt_open = false;
        self.git_prompt_open = false;
        self.prompt_error = None;
        self.article_selected = true;

        self.editor.update(cx, |ed, cx| {
            ed.set_version_diff(None, cx);
            ed.set_article_dir(abs_path.parent().map(Path::to_path_buf), cx);
            ed.set_document(&content, cx);
            ed.set_diff_base(diff_base, cx);
        });
        self.char_count = self.editor.read(cx).char_count();

        if let Some(win) = window {
            let extra = self.fm_card.sync_from_meta(&meta, win, cx);
            self.rebuild_extra_subscriptions(&extra, cx);
            self.pending_fm_sync = false;
            self.pending_extra_subs_refresh = false;
            win.focus(&self.editor.focus_handle(cx), cx);
        } else {
            self.pending_fm_sync = true;
            self.pending_extra_subs_refresh = true;
        }

        self.timeline_sections.clear();
        self.refresh_timeline();
        self.update_title_segments_from_state(cx);
        self.persist_state(cx);
        cx.notify();
    }

    pub fn create_new_article_with_title(
        &mut self,
        title: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let Some(folder) = self.selected_folder.clone() else {
            self.trigger_open_folder(cx);
            return None;
        };

        self.flush_before_article_switch(cx);

        if let Backend::Remote(remote) = &self.backend {
            let recent: Vec<String> = self
                .workspace_articles()
                .iter()
                .take(6)
                .map(|a| a.rel_path.clone())
                .collect();
            remote.create_article(title, recent);
            return None;
        }

        let articles = self.workspace_articles().to_vec();
        let mut recent_loaded: Vec<(String, Option<String>)> = Vec::new();
        for entry in articles.iter().take(6) {
            if let Ok(text) = fs::read_to_string(&entry.abs_path) {
                let fname = entry
                    .abs_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(ToOwned::to_owned);
                recent_loaded.push((text, fname));
            }
        }
        let draft = build_new_article_draft(&recent_loaded, title);
        let unique_filename = unique_filename_in_folder(&folder, &draft.filename);
        let abs_path = folder.join(&unique_filename);

        self.backend.record_self_save(&unique_filename, &draft.content);
        if atomic_write_str(&abs_path, &draft.content).is_err() {
            return None;
        }

        if let Some(ref mut index) = self.workspace_index {
            let _ = index.refresh_article(
                &unique_filename,
                &self.settings.custom_ignore_patterns,
                &self.app_dirs,
            );
            self.all_tags = collect_tags(&index.articles);
            self.all_categories = collect_categories(&index.articles);
        }

        let norm = normalize_rel_path(Path::new(&unique_filename));
        self.open_article(&norm, window, cx);
        Some(norm)
    }

    pub fn create_new_article(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if self.create_new_article_with_title("新文章", window, cx).is_some() {
            self.pending_focus = Some(PendingFocusTarget::TitleInput);
            cx.notify();
        }
    }

    pub fn tag_current_article(
        &mut self,
        tag_name: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let Some(rel) = self.current_article_rel_path.clone() else {
            anyhow::bail!("未选择文章");
        };
        self.flush_current_article_save(cx);
        let content = self.editor.read(cx).text();
        if let Backend::Remote(remote) = &self.backend {
            let name = naoi_store::validate_tag_name(tag_name)?;
            remote.tag_version(&rel, &content, &name);
            return Ok(());
        }
        let Some(vs) = self.backend.local_mut().and_then(|l| l.versions.as_mut()) else {
            anyhow::bail!("版本库未打开");
        };
        vs.tag_version(&rel, &content, tag_name)?;
        self.editor.update(cx, |ed, cx| {
            ed.set_diff_base(Some(content), cx);
        });
        self.tag_prompt_open = false;
        self.prompt_error = None;
        self.refresh_timeline();
        if let Some(win) = window {
            win.focus(&self.editor.focus_handle(cx), cx);
        } else {
            self.pending_focus = Some(PendingFocusTarget::Editor);
        }
        cx.notify();
        Ok(())
    }

    pub fn commit_current_article_to_git(
        &mut self,
        message: Option<&str>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let Some(rel) = self.current_article_rel_path.clone() else {
            anyhow::bail!("未选择文章");
        };
        self.flush_current_article_save(cx);
        if let Backend::Remote(remote) = &self.backend {
            remote.commit_to_git(&rel, message);
            return Ok(());
        }
        let Some(vs) = self.backend.local_mut().and_then(|l| l.versions.as_mut()) else {
            anyhow::bail!("版本库未打开");
        };
        vs.commit_article_to_git(&rel, message)?;
        self.git_prompt_open = false;
        self.prompt_error = None;
        self.refresh_timeline();
        if let Some(win) = window {
            win.focus(&self.editor.focus_handle(cx), cx);
        } else {
            self.pending_focus = Some(PendingFocusTarget::Editor);
        }
        cx.notify();
        Ok(())
    }

    pub fn preview_version(&mut self, entry: &VersionEntry, cx: &mut Context<Self>) {
        let Some(rel) = self.current_article_rel_path.clone() else {
            return;
        };
        if let Backend::Remote(remote) = &self.backend {
            remote.read_version(&entry.version_id, &rel);
            return;
        }
        let Some(vs) = self.backend.local_mut().and_then(|l| l.versions.as_ref()) else {
            return;
        };
        let Ok(old_md) = vs.read_version_content(&entry.version_id, &rel) else {
            return;
        };
        let current_md = self.editor.read(cx).text();
        self.previewing_version_id = Some(entry.version_id.clone());
        self.editor.update(cx, |ed, cx| {
            ed.set_version_diff(Some((old_md, current_md)), cx);
        });
        cx.notify();
    }

    pub fn restore_previewed_version(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(version_id) = self.previewing_version_id.clone() else {
            return;
        };
        let Some(rel) = self.current_article_rel_path.clone() else {
            return;
        };
        let Some(folder) = self.selected_folder.clone() else {
            return;
        };
        let current_md = self.editor.read(cx).text();
        if let Backend::Remote(remote) = &self.backend {
            remote.restore_version(&rel, &version_id, &current_md);
            return;
        }
        let Some(vs) = self.backend.local_mut().and_then(|l| l.versions.as_mut()) else {
            return;
        };
        let Ok(restored) = vs.restore_version(&rel, &version_id, &current_md, true) else {
            return;
        };

        self.backend.set_open_file(Some(&rel), Some(&restored));

        let abs_path = folder.join(&rel);
        let meta = compute_article_meta(&abs_path, &restored);
        self.apply_restored(rel, restored, meta, window, cx);
    }

    fn apply_restored(
        &mut self,
        rel: String,
        restored: String,
        meta: ArticleMeta,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.current_meta = Some(meta.clone());
        self.clean_disk_content = Some(restored.clone());
        self.has_unsaved_edits = false;
        self.saving = false;
        self.autosave_task = None;
        self.external_conflict = None;
        self.previewing_version_id = None;

        self.editor.update(cx, |ed, cx| {
            ed.set_version_diff(None, cx);
            ed.set_document(&restored, cx);
        });
        self.char_count = self.editor.read(cx).char_count();

        self.refresh_index_article(&rel);

        if let Some(win) = window {
            let extra = self.fm_card.sync_from_meta(&meta, win, cx);
            self.rebuild_extra_subscriptions(&extra, cx);
            win.focus(&self.editor.focus_handle(cx), cx);
        } else {
            self.pending_fm_sync = true;
            self.pending_extra_subs_refresh = true;
        }

        self.refresh_timeline();
        self.update_title_segments_from_state(cx);
        self.persist_state(cx);
        cx.notify();
    }

    pub fn resolve_conflict_reload(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(conflict) = self.external_conflict.take() else {
            return;
        };
        let Some(folder) = self.selected_folder.clone() else {
            return;
        };
        let abs_path = folder.join(&conflict.rel_path);
        let meta = self.article_meta(
            &conflict.rel_path,
            &abs_path,
            &conflict.new_disk_content,
            true,
        );

        self.backend
            .set_open_file(Some(&conflict.rel_path), Some(&conflict.new_disk_content));

        self.current_meta = Some(meta.clone());
        if self.backend.is_remote() {
            self.remote_disk_content = Some(conflict.new_disk_content.clone());
        }
        self.clean_disk_content = Some(conflict.new_disk_content.clone());
        self.has_unsaved_edits = false;
        self.saving = false;
        self.autosave_task = None;

        self.editor.update(cx, |ed, cx| {
            ed.set_document(&conflict.new_disk_content, cx);
        });
        self.char_count = self.editor.read(cx).char_count();

        self.refresh_index_article(&conflict.rel_path);

        if let Some(win) = window {
            let extra = self.fm_card.sync_from_meta(&meta, win, cx);
            self.rebuild_extra_subscriptions(&extra, cx);
            win.focus(&self.editor.focus_handle(cx), cx);
        } else {
            self.pending_fm_sync = true;
            self.pending_extra_subs_refresh = true;
        }

        self.update_title_segments_from_state(cx);
        cx.notify();
    }

    pub fn resolve_conflict_keep_local(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.external_conflict = None;
        self.flush_current_article_save(cx);
        if let Some(win) = window {
            win.focus(&self.editor.focus_handle(cx), cx);
        }
        cx.notify();
    }

    pub fn simulate_external_event_for_test(
        &mut self,
        event: WorkspaceEvent,
        cx: &mut Context<Self>,
    ) {
        self.handle_workspace_event(event, cx);
        cx.notify();
    }

    pub fn flush_current_article_save(&mut self, cx: &mut Context<Self>) {
        self.autosave_task = None;
        let (Some(folder), Some(rel)) = (
            self.selected_folder.clone(),
            self.current_article_rel_path.clone(),
        ) else {
            self.has_unsaved_edits = false;
            self.saving = false;
            return;
        };

        let content = self.editor.read(cx).text();
        let abs_path = folder.join(&rel);

        if let Some(remote) = self.backend.remote()
            && !remote.is_connected()
        {
            // Keep the buffer; it is written after reconnecting.
            self.has_unsaved_edits = true;
            self.saving = false;
            cx.notify();
            return;
        }

        if self.backend.is_remote() {
            // The write runs on the worker thread; failures come back as `SaveFailed`.
            self.clean_disk_content = Some(content.clone());
            self.has_unsaved_edits = false;
            self.saving = false;
            let new_meta = self.article_meta(&rel, &abs_path, &content, true);
            let meta_changed = self.current_meta.as_ref() != Some(&new_meta);
            self.current_meta = Some(new_meta);
            if let Some(remote) = self.backend.remote() {
                remote.save_article(&rel, &content, meta_changed);
            }
            self.persist_state(cx);
            cx.notify();
            return;
        }

        self.backend.record_self_save(&rel, &content);
        if atomic_write_str(&abs_path, &content).is_err() {
            return;
        }

        self.clean_disk_content = Some(content.clone());
        self.has_unsaved_edits = false;
        self.saving = false;

        self.backend.record_edit_activity(&rel, &content);

        let new_meta = compute_article_meta(&abs_path, &content);
        let meta_changed = self.current_meta.as_ref() != Some(&new_meta);
        self.current_meta = Some(new_meta);
        if meta_changed {
            self.refresh_index_article(&rel);
        }

        self.persist_state(cx);
        cx.notify();
    }

    /// Refreshes one article of the index. Remote folders answer later through
    /// `RemoteMsg::ArticleRescanned`.
    fn refresh_index_article(&mut self, rel: &str) {
        if let Some(remote) = self.backend.remote() {
            remote.rescan_article(rel);
            return;
        }
        if let Some(ref mut index) = self.workspace_index {
            let _ = index.refresh_article(
                rel,
                &self.settings.custom_ignore_patterns,
                &self.app_dirs,
            );
            self.all_tags = collect_tags(&index.articles);
            self.all_categories = collect_categories(&index.articles);
        }
    }

    /// Replaces or removes one index entry with the answer of a remote rescan.
    fn apply_rescanned_article(&mut self, rel: &str, entry: Option<ArticleEntry>) {
        let Some(index) = self.workspace_index.as_mut() else {
            return;
        };
        index.articles.retain(|a| a.rel_path != rel);
        if let Some(entry) = entry {
            index.articles.push(entry);
        }
        sort_articles(&mut index.articles);
        self.all_tags = collect_tags(&index.articles);
        self.all_categories = collect_categories(&index.articles);
    }

    /// Metadata of an article. On remote folders the modification time comes from the index
    /// (or the current time right after a save) because the file is not on this machine.
    fn article_meta(&self, rel: &str, abs_path: &Path, content: &str, fresh: bool) -> ArticleMeta {
        if !self.backend.is_remote() {
            return compute_article_meta(abs_path, content);
        }
        let from_index = self
            .workspace_index
            .as_ref()
            .and_then(|i| i.articles.iter().find(|a| a.rel_path == rel))
            .map(|a| a.modified_epoch_secs);
        let mtime = from_index.unwrap_or_else(current_epoch_secs);
        let mut meta = compute_article_meta_at(abs_path, content, Some(mtime));
        // After a save keep the inferred date, so saving does not change it every time.
        if fresh
            && self.current_article_rel_path.as_deref() == Some(rel)
            && let Some(old) = self.current_meta.as_ref()
            && old.date_source == Some(DateSource::ModifiedTime)
            && meta.date_source == Some(DateSource::ModifiedTime)
        {
            meta.date = old.date.clone();
        }
        meta
    }

    pub fn flush_all_on_exit(&mut self, cx: &mut Context<Self>) {
        if self.exited {
            return;
        }
        self.exited = true;
        if self.has_unsaved_edits {
            self.flush_current_article_save(cx);
        }
        self.backend.flush_all_pending();
        self.persist_state(cx);
    }

    fn flush_all_on_exit_app(&mut self, cx: &mut App) {
        if self.exited {
            return;
        }
        self.exited = true;
        if self.has_unsaved_edits
            && let (Some(folder), Some(rel)) = (
                self.selected_folder.clone(),
                self.current_article_rel_path.clone(),
            )
        {
            let content = self.editor.read(cx).text();
            let abs_path = folder.join(&rel);
            if let Some(remote) = self.backend.remote() {
                remote.save_article(&rel, &content, false);
                self.clean_disk_content = Some(content.clone());
                self.has_unsaved_edits = false;
                self.saving = false;
            } else {
                self.backend.record_self_save(&rel, &content);
                if atomic_write_str(&abs_path, &content).is_ok() {
                    self.clean_disk_content = Some(content.clone());
                    self.has_unsaved_edits = false;
                    self.saving = false;
                    self.backend.record_edit_activity(&rel, &content);
                }
            }
        }
        self.backend.flush_all_pending();
        let cursor = self.editor.read(cx).caret_byte();
        let scroll_y: f32 = self.editor.read(cx).scroll_offset_y().into();
        self.set_last_location();
        self.state.last_article_rel_path = self.current_article_rel_path.clone();
        self.state.cursor_byte_offset = cursor;
        self.state.scroll_y_offset = scroll_y;
        self.state.left_sidebar_open = self.left_sidebar.open;
        self.state.right_sidebar_open = self.right_sidebar.open;
        let _ = self.state.save(&self.app_dirs);
    }

    pub fn toggle_focus_mode(&mut self, cx: &mut Context<Self>) {
        self.focus_mode = !self.focus_mode;
        self.settings.focus_mode = self.focus_mode;
        let _ = self.settings.save(&self.app_dirs);

        self.focus_left_slideout.set_immediate(false);
        self.focus_right_slideout.set_immediate(false);
        self.focus_idle_word_count_visible = false;

        if self.focus_mode {
            self.schedule_focus_idle_timer(cx);
        } else {
            self.focus_idle_timer = None;
        }

        self.apply_editor_style(cx);
        cx.notify();
    }

    fn apply_editor_style(&mut self, cx: &mut Context<Self>) {
        let style = editor_style_for(
            &self.theme.palette(),
            self.focus_mode,
            self.settings.editor_font_size,
        );
        self.editor.update(cx, |editor, cx| editor.set_style(style, cx));
    }

    /// Changes the body text size by `delta` px; `None` goes back to the theme size.
    pub fn zoom_editor(&mut self, delta: Option<f32>, cx: &mut Context<Self>) {
        let base = self.theme.palette().editor_font_size_px;
        self.settings.editor_font_size = delta.and_then(|d| {
            let current = self.settings.editor_font_size.unwrap_or(base);
            let next = (current + d).clamp(EDITOR_FONT_MIN_PX, EDITOR_FONT_MAX_PX);
            ((next - base).abs() > f32::EPSILON).then_some(next)
        });
        let _ = self.settings.save(&self.app_dirs);
        self.apply_editor_style(cx);
        let size = self.settings.editor_font_size.unwrap_or(base);
        self.status_notice = Some(format!("正文字号 {size:.0}px"));
        cx.notify();
    }

    pub fn editor_font_size(&self) -> f32 {
        self.settings
            .editor_font_size
            .unwrap_or_else(|| self.theme.palette().editor_font_size_px)
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let next = match self.theme.mode {
            ThemeMode::Day => ThemeSetting::Night,
            ThemeMode::Night => ThemeSetting::Day,
        };
        self.set_theme_setting(next, true, cx);
    }

    fn set_theme_setting(&mut self, mode: ThemeSetting, save_settings: bool, cx: &mut Context<Self>) {
        self.theme = match mode {
            ThemeSetting::Day => NaoiTheme::day(),
            ThemeSetting::Night => NaoiTheme::night(),
        };
        self.settings.theme_mode = mode;
        if save_settings {
            let _ = self.settings.save(&self.app_dirs);
        }
        self.theme.apply(cx);
        self.apply_editor_style(cx);
        cx.notify();
    }

    pub fn toggle_left_sidebar(&mut self, cx: &mut Context<Self>) {
        let target = !self.left_sidebar.open;
        let expected_epoch = self.left_sidebar.anim_epoch + 1;
        self.left_sidebar.set_open(
            target,
            move |this, _| {
                this.left_sidebar.finish_if_epoch(expected_epoch);
            },
            cx,
        );
        self.persist_state(cx);
        cx.notify();
    }

    pub fn toggle_right_sidebar(&mut self, cx: &mut Context<Self>) {
        let target = !self.right_sidebar.open;
        let expected_epoch = self.right_sidebar.anim_epoch + 1;
        self.right_sidebar.set_open(
            target,
            move |this, _| {
                this.right_sidebar.finish_if_epoch(expected_epoch);
            },
            cx,
        );
        self.persist_state(cx);
        cx.notify();
    }

    pub fn set_right_sidebar_tab(&mut self, tab: RightSidebarTab, cx: &mut Context<Self>) {
        if self.right_sidebar_tab == tab {
            return;
        }
        self.right_sidebar_tab = tab;
        cx.notify();
    }

    pub fn toggle_s3_panel(&mut self, cx: &mut Context<Self>) {
        self.toggle_right_panel(RightSidebarTab::S3, cx);
    }

    pub fn toggle_versions_panel(&mut self, cx: &mut Context<Self>) {
        self.toggle_right_panel(RightSidebarTab::Versions, cx);
    }

    fn toggle_right_panel(&mut self, tab: RightSidebarTab, cx: &mut Context<Self>) {
        if self.focus_mode {
            if !self.focus_right_slideout.open {
                self.right_sidebar_tab = tab;
                self.set_focus_right_slideout(true, cx);
            } else if self.right_sidebar_tab != tab {
                self.right_sidebar_tab = tab;
                cx.notify();
            } else {
                self.set_focus_right_slideout(false, cx);
            }
            return;
        }

        if !self.right_sidebar.open {
            self.right_sidebar_tab = tab;
            self.toggle_right_sidebar(cx);
        } else if self.right_sidebar_tab != tab {
            self.right_sidebar_tab = tab;
            cx.notify();
        } else {
            self.toggle_right_sidebar(cx);
        }
    }

    pub fn toggle_empty_article_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.article_selected = !self.article_selected;
        if !self.overlay.is_open() {
            self.restore_main_focus(window, cx);
        }
        cx.notify();
    }

    pub fn toggle_source_mode(&mut self, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            editor.toggle_source_mode(cx);
        });
    }

    pub fn toggle_paragraph_focus(&mut self, cx: &mut Context<Self>) {
        self.settings.focus_paragraph_mode = !self.settings.focus_paragraph_mode;
        let enabled = self.settings.focus_paragraph_mode;
        let _ = self.settings.save(&self.app_dirs);
        self.editor.update(cx, |ed, cx| {
            ed.set_paragraph_focus(enabled, cx);
        });
        cx.notify();
    }

    pub fn toggle_typewriter_mode(&mut self, cx: &mut Context<Self>) {
        self.settings.typewriter_mode = !self.settings.typewriter_mode;
        let enabled = self.settings.typewriter_mode;
        let _ = self.settings.save(&self.app_dirs);
        self.editor.update(cx, |ed, cx| {
            ed.set_typewriter_mode(enabled, cx);
        });
        cx.notify();
    }

    pub fn toggle_outline(&mut self, cx: &mut Context<Self>) {
        self.outline_pinned = !self.outline_pinned;
        if !self.outline_pinned {
            self.outline_hover_open = false;
        }
        cx.notify();
    }

    pub fn open_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_bar_open = true;
        self.editor.update(cx, |ed, cx| {
            ed.open_find(cx);
        });
        let cur_query = self.editor.read(cx).find_state().query.clone();
        self.find_query_input
            .update(cx, |s, cx| {
                if s.value().as_ref() != cur_query {
                    s.set_value(cur_query, window, cx);
                }
                s.focus(window, cx);
            });
        cx.notify();
    }

    pub fn close_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find_bar_open {
            return;
        }
        self.find_bar_open = false;
        self.editor.update(cx, |ed, cx| {
            ed.close_find(cx);
        });
        self.restore_main_focus(window, cx);
        cx.notify();
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_modal.open {
            self.close_settings(window, cx);
            return;
        }
        self.open_settings_at(SettingsCategory::General, window, cx);
    }

    pub fn open_settings_at(
        &mut self,
        category: SettingsCategory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay.close();
        self.settings_modal
            .open_with(&self.settings, &self.cred_store, category, window, cx);
        window.focus(&self.settings_modal.first_input().focus_handle(cx), cx);
        cx.notify();
    }

    pub fn select_settings_category(
        &mut self,
        category: SettingsCategory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings_modal.open || self.settings_modal.category == category {
            return;
        }
        self.settings_modal.category = category;
        window.focus(&self.settings_modal.first_input().focus_handle(cx), cx);
        cx.notify();
    }

    pub fn settings_category(&self) -> Option<SettingsCategory> {
        self.settings_modal.open.then_some(self.settings_modal.category)
    }

    pub fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_modal.open {
            return;
        }
        self.settings_modal.close();
        self.restore_main_focus(window, cx);
        cx.notify();
    }

    pub fn save_settings_from_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let output = match self.settings_modal.collect_output(&self.settings, cx) {
            Ok(out) => out,
            Err(err) => {
                // 目前只有 S3 的字段会校验失败，切过去让用户看到出错的输入框
                self.settings_modal.category = SettingsCategory::S3;
                self.settings_modal.error_message = Some(err);
                cx.notify();
                return;
            }
        };

        if let Some(creds) = output.credentials {
            if let Err(err) = self.cred_store.save(&creds) {
                self.settings_modal.error_message = Some(format!("保存密钥失败: {err}"));
                cx.notify();
                return;
            }
        } else if output.clear_credentials {
            let _ = self.cred_store.delete();
        }

        let ignores_changed =
            self.settings.custom_ignore_patterns != output.settings.custom_ignore_patterns;
        let theme_changed = self.settings.theme_mode != output.settings.theme_mode;
        let para_focus = output.settings.focus_paragraph_mode;
        let typewriter = output.settings.typewriter_mode;

        self.settings = output.settings;
        if let Err(err) = self.settings.save(&self.app_dirs) {
            self.settings_modal.error_message = Some(format!("保存配置失败: {err}"));
            cx.notify();
            return;
        }

        if theme_changed {
            self.set_theme_setting(self.settings.theme_mode, false, cx);
        }
        self.editor.update(cx, |ed, cx| {
            ed.set_paragraph_focus(para_focus, cx);
            ed.set_typewriter_mode(typewriter, cx);
        });

        if ignores_changed {
            self.backend
                .update_ignore_patterns(self.settings.custom_ignore_patterns.clone());
            if let Some(remote) = self.backend.remote() {
                remote.rescan_all();
            } else if let Some(ref folder) = self.selected_folder
                && let Ok(idx) = scan_workspace(
                    folder,
                    &self.settings.custom_ignore_patterns,
                    &self.app_dirs,
                )
            {
                self.all_tags = collect_tags(&idx.articles);
                self.all_categories = collect_categories(&idx.articles);
                self.workspace_index = Some(idx);
            }
        }

        self.settings_modal.close();
        self.restore_main_focus(window, cx);
        cx.notify();
    }

    pub fn open_tag_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current_article_rel_path.is_none() {
            self.status_notice = Some("未选择文章".to_string());
            cx.notify();
            return;
        }
        if !self.right_sidebar.open {
            self.right_sidebar.set_immediate(true);
        }
        self.git_prompt_open = false;
        self.tag_prompt_open = true;
        self.prompt_error = None;
        self.tag_name_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub fn open_git_commit_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current_article_rel_path.is_none() || !self.is_git_repo() {
            return;
        }
        if !self.right_sidebar.open {
            self.right_sidebar.set_immediate(true);
        }
        self.tag_prompt_open = false;
        self.git_prompt_open = true;
        self.prompt_error = None;
        self.git_commit_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub fn export_html_to_path(&mut self, path: &Path, cx: &mut Context<Self>) -> anyhow::Result<String> {
        let doc = self.editor.read(cx).text();
        let mode = match self.theme.mode {
            ThemeMode::Day => "day",
            ThemeMode::Night => "night",
        };
        let html = export_html(&doc, mode);
        atomic_write_str(path, &html)?;
        self.last_exported_html = Some(html.clone());
        self.status_notice = Some("已导出 HTML".to_string());
        cx.notify();
        Ok(html)
    }

    pub fn trigger_export_html(&mut self, cx: &mut Context<Self>) {
        let doc = self.editor.read(cx).text();
        let mode = match self.theme.mode {
            ThemeMode::Day => "day",
            ThemeMode::Night => "night",
        };
        let html = export_html(&doc, mode);
        self.last_exported_html = Some(html.clone());

        let base_dir = if self.backend.is_remote() {
            // The folder is on the remote host; offer a place on this machine.
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| self.app_dirs.naoi_data_dir())
        } else {
            self.current_article_rel_path
                .as_ref()
                .and_then(|rel| self.selected_folder.as_ref().map(|f| f.join(rel)))
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .or_else(|| self.selected_folder.clone())
                .unwrap_or_else(|| self.app_dirs.naoi_data_dir())
        };
        let suggested = self
            .current_article_rel_path
            .as_ref()
            .and_then(|r| Path::new(r).file_stem())
            .and_then(|s| s.to_str())
            .map(|stem| format!("{stem}.html"))
            .unwrap_or_else(|| "article.html".to_string());

        let rx = cx.prompt_for_new_path(&base_dir, Some(&suggested));
        self.export_prompt_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                let _ = atomic_write_str(&path, &html);
                let _ = this.update(cx, |this, cx| {
                    this.status_notice = Some("已导出 HTML".to_string());
                    cx.notify();
                });
            }
        }));
        self.status_notice = Some("已生成 HTML".to_string());
        cx.notify();
    }

    pub fn copy_rich_text(&mut self, cx: &mut Context<Self>) -> String {
        let doc = self.editor.read(cx).text();
        let rich = export_rich_html(&doc);
        self.last_copied_rich_html = Some(rich.clone());
        if let Ok(mut cb) = arboard::Clipboard::new() {
            let _ = cb.set_html(&rich, Some(&doc));
        }
        self.status_notice = Some("已复制富文本".to_string());
        cx.notify();
        rich
    }

    pub fn open_overlay(&mut self, mode: OverlayMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.mode == Some(mode) {
            self.close_overlay(window, cx);
            return;
        }
        self.settings_modal.close();
        self.focus_left_slideout.set_immediate(false);
        self.focus_right_slideout.set_immediate(false);
        let articles = self.workspace_articles().to_vec();
        self.overlay.open(mode, &articles, window, cx);
        cx.notify();
    }

    pub fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.overlay.is_open() {
            return;
        }
        self.overlay.close();
        self.restore_main_focus(window, cx);
        cx.notify();
    }

    pub fn trigger_open_folder(&mut self, cx: &mut Context<Self>) {
        self.folder_dialog_requests += 1;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(SharedString::new_static("打开文件夹")),
        });
        self.folder_prompt_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    this.open_folder(path, None, cx);
                });
            }
        }));
        cx.notify();
    }

    pub fn poll_background_events(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        self.expire_status_notice(cx);

        let watcher_events: Vec<WorkspaceEvent> = self.backend.drain_local_events();

        for ev in watcher_events {
            self.handle_workspace_event(ev, cx);
            changed = true;
        }

        let backend_events: Vec<BackendEvent> =
            std::iter::from_fn(|| self.backend_rx.try_recv().ok()).collect();
        for ev in backend_events {
            self.handle_backend_event(ev, cx);
            changed = true;
        }

        if let Some(remote) = self.backend.remote()
            && !remote.is_connected()
            && !self.remote_dropped
        {
            self.remote_dropped = true;
            changed = true;
        }

        let upload_msgs: Vec<ImageUploadMsg> =
            std::iter::from_fn(|| self.upload_rx.try_recv().ok()).collect();

        for msg in upload_msgs {
            self.handle_upload_message(msg, cx);
            changed = true;
        }

        let now = current_epoch_secs();
        if let Some(last_edit) = self.last_edit_epoch_secs
            && now.saturating_sub(last_edit) >= IDLE_SNAPSHOT_SECS
        {
            if let Some(remote) = self.backend.remote() {
                self.last_edit_epoch_secs = None;
                remote.flush_idle_snapshots();
            } else if let Some(vs) = self.backend.local_mut().and_then(|l| l.versions.as_mut())
                && let Ok(created) = vs.flush_idle_snapshots_at(now)
                && !created.is_empty()
            {
                self.last_edit_epoch_secs = None;
                self.refresh_timeline();
                changed = true;
            }
        }

        if now.saturating_sub(self.last_prune_epoch_secs) >= 3600 {
            self.last_prune_epoch_secs = now;
            if let Some(remote) = self.backend.remote() {
                remote.prune_snapshots();
            } else if let Some(vs) = self.backend.local_mut().and_then(|l| l.versions.as_mut())
                && let Ok(pruned) = vs.prune_snapshots_at(now)
                && pruned > 0
            {
                self.refresh_timeline();
                changed = true;
            }
        }

        if changed {
            cx.notify();
        }
    }

    /// Short confirmations ("已复制链接") leave the status bar after a few seconds.
    /// Failures stay until something replaces them.
    fn expire_status_notice(&mut self, cx: &mut Context<Self>) {
        let now = std::time::Instant::now();
        match (&self.status_notice, &self.status_notice_seen) {
            (None, _) => self.status_notice_seen = None,
            (Some(msg), Some((seen, at))) if msg == seen => {
                if !msg.contains("失败") && now.duration_since(*at) >= STATUS_NOTICE_TTL {
                    self.status_notice = None;
                    self.status_notice_seen = None;
                    cx.notify();
                }
            }
            (Some(msg), _) => self.status_notice_seen = Some((msg.clone(), now)),
        }
    }

    fn start_background_poller(&mut self, cx: &mut Context<Self>) {
        self.bg_poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(BG_POLL_INTERVAL_MS))
                    .await;
                let ok = this.update(cx, |this, cx| {
                    this.poll_background_events(cx);
                });
                if ok.is_err() {
                    break;
                }
            }
        }));
    }

    fn handle_workspace_event(&mut self, event: WorkspaceEvent, cx: &mut Context<Self>) {
        match event {
            WorkspaceEvent::FilesChanged { rel_paths } => {
                if let Some(remote) = self.backend.remote() {
                    for rel in &rel_paths {
                        if rel == ".naoiignore" {
                            remote.rescan_all();
                            break;
                        }
                        remote.rescan_article(rel);
                    }
                } else if let Some(ref mut index) = self.workspace_index {
                    for rel in &rel_paths {
                        if rel == ".naoiignore" {
                            if let Some(ref folder) = self.selected_folder
                                && let Ok(rescanned) = scan_workspace(
                                    folder,
                                    &self.settings.custom_ignore_patterns,
                                    &self.app_dirs,
                                )
                            {
                                *index = rescanned;
                            }
                            break;
                        }
                        let _ = index.refresh_article(
                            rel,
                            &self.settings.custom_ignore_patterns,
                            &self.app_dirs,
                        );
                    }
                    self.all_tags = collect_tags(&index.articles);
                    self.all_categories = collect_categories(&index.articles);
                }
            }
            WorkspaceEvent::OpenFileModifiedExternally {
                rel_path,
                new_disk_content,
            } => {
                let norm = normalize_rel_path(Path::new(&rel_path));
                if self.current_article_rel_path.as_deref() != Some(norm.as_str()) {
                    return;
                }
                if !self.has_unsaved_edits {
                    let Some(folder) = self.selected_folder.clone() else {
                        return;
                    };
                    let abs_path = folder.join(&norm);
                    let meta = self.article_meta(&norm, &abs_path, &new_disk_content, true);
                    self.backend
                        .set_open_file(Some(&norm), Some(&new_disk_content));
                    self.current_meta = Some(meta);
                    if self.backend.is_remote() {
                        self.remote_disk_content = Some(new_disk_content.clone());
                    }
                    self.clean_disk_content = Some(new_disk_content.clone());
                    self.has_unsaved_edits = false;
                    self.saving = false;
                    self.external_conflict = None;
                    self.editor.update(cx, |ed, cx| {
                        ed.set_document(&new_disk_content, cx);
                    });
                    self.char_count = self.editor.read(cx).char_count();
                    self.pending_fm_sync = true;
                    self.pending_extra_subs_refresh = true;
                    self.refresh_index_article(&norm);
                    self.update_title_segments_from_state(cx);
                } else {
                    self.autosave_task = None;
                    self.saving = false;
                    self.external_conflict = Some(ExternalConflict {
                        rel_path: norm,
                        new_disk_content,
                    });
                }
            }
        }
    }

    fn s3_history_path(&self) -> PathBuf {
        self.app_dirs.naoi_data_dir().join(S3_HISTORY_FILE_NAME)
    }

    fn next_s3_seq(&mut self) -> u64 {
        self.upload_seq = self.upload_seq.saturating_add(1);
        self.upload_seq
    }

    fn resolve_article_rel(&self, article_path: &Path) -> Option<String> {
        let folder = self.selected_folder.as_ref()?;
        let rel = article_path.strip_prefix(folder).ok()?;
        Some(normalize_rel_path(rel))
    }

    fn ensure_upload_queue(&mut self) -> anyhow::Result<Arc<UploadQueue>> {
        if let Some(ref queue) = self.upload_queue {
            return Ok(Arc::clone(queue));
        }
        let queue = Arc::new(UploadQueue::in_queue_dir(
            self.app_dirs.upload_queue_dir(),
        )?);
        self.upload_queue = Some(Arc::clone(&queue));
        Ok(queue)
    }

    fn hydrate_s3_panel(&mut self, cx: &mut Context<Self>) {
        self.s3_items.clear();

        if let Ok(queue) = self.ensure_upload_queue()
            && let Ok(mut pending) = queue.list_pending()
        {
            pending.sort_by_key(|item| Reverse(item.created_epoch_millis));
            let count = pending.len() as u64;
            let base_seq = self.upload_seq;
            self.upload_seq = base_seq.saturating_add(count);

            for (idx, item) in pending.into_iter().enumerate() {
                let seq = base_seq + count - (idx as u64);
                let file_name = extract_file_name_from_pending(&item);
                let article_rel = self.resolve_article_rel(&item.article_path);
                let err = item
                    .last_error
                    .clone()
                    .unwrap_or_else(|| "等待重试".to_string());
                self.failed_upload_queue_ids
                    .insert(item.placeholder_token.clone(), item.id.clone());

                if item.placeholder_token.starts_with("naoi-upload://")
                    && self.current_article_rel_path == article_rel
                    && self.editor.read(cx).text().contains(&item.placeholder_token)
                {
                    let tok = item.placeholder_token.clone();
                    let err_msg = err.clone();
                    self.editor.update(cx, |ed, cx| {
                        ed.set_image_upload_status(
                            tok,
                            Some(ImageUploadStatus::Failed { error: err_msg }),
                            cx,
                        );
                    });
                }

                self.s3_items.push(S3PanelItem {
                    id: item.id.clone(),
                    token: item.placeholder_token,
                    file_name,
                    article_rel,
                    source_path: None,
                    seq,
                    created_epoch_secs: item.created_epoch_millis / 1000,
                    status: S3ItemStatus::Failed {
                        queue_id: Some(item.id),
                        error: err,
                    },
                });
            }
        }

        let history_path = self.s3_history_path();
        if history_path.is_file()
            && let Ok(raw) = fs::read_to_string(&history_path)
            && let Ok(entries) = serde_json::from_str::<Vec<S3HistoryEntry>>(&raw)
        {
            let entries: Vec<S3HistoryEntry> =
                entries.into_iter().take(MAX_S3_HISTORY_ENTRIES).collect();
            let count = entries.len() as u64;
            let base_seq = self.upload_seq;
            self.upload_seq = base_seq.saturating_add(count);

            for (idx, entry) in entries.into_iter().enumerate() {
                let seq = base_seq + count - (idx as u64);
                let token = format!("s3-history://{}", entry.id);
                self.s3_items.push(S3PanelItem {
                    id: entry.id,
                    token,
                    file_name: entry.file_name,
                    article_rel: None,
                    source_path: None,
                    seq,
                    created_epoch_secs: entry.created_epoch_secs,
                    status: S3ItemStatus::Uploaded {
                        url: entry.url,
                        object_key: entry.object_key,
                        deduplicated: entry.deduplicated,
                    },
                });
            }
        }

        self.sort_and_trim_s3_items();
    }

    fn sort_and_trim_s3_items(&mut self) {
        self.s3_items.sort_by_key(|item| {
            let is_uploaded = matches!(item.status, S3ItemStatus::Uploaded { .. });
            (
                is_uploaded,
                Reverse(item.created_epoch_secs),
                Reverse(item.seq),
            )
        });

        let mut uploaded_kept = 0usize;
        self.s3_items.retain(|item| {
            if matches!(item.status, S3ItemStatus::Uploaded { .. }) {
                uploaded_kept += 1;
                uploaded_kept <= MAX_S3_HISTORY_ENTRIES
            } else {
                true
            }
        });
    }

    fn persist_s3_history(&self) {
        let entries: Vec<S3HistoryEntry> = self
            .s3_items
            .iter()
            .filter_map(|item| match &item.status {
                S3ItemStatus::Uploaded {
                    url,
                    object_key,
                    deduplicated,
                } => Some(S3HistoryEntry {
                    id: item.id.clone(),
                    file_name: item.file_name.clone(),
                    url: url.clone(),
                    object_key: object_key.clone(),
                    deduplicated: *deduplicated,
                    created_epoch_secs: item.created_epoch_secs,
                }),
                _ => None,
            })
            .take(MAX_S3_HISTORY_ENTRIES)
            .collect();

        if let Ok(json) = serde_json::to_string_pretty(&entries) {
            let _ = atomic_write_str(&self.s3_history_path(), &json);
        }
    }

    pub fn trigger_s3_pick_upload(&mut self, cx: &mut Context<Self>) {
        self.s3_upload_dialog_requests += 1;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(SharedString::new_static("上传图片")),
        });
        self.s3_pick_prompt_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |this, cx| {
                    this.upload_paths_to_s3(paths, cx);
                });
            }
        }));
        cx.notify();
    }

    pub fn upload_paths_to_s3(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }

        let mut valid_paths: Vec<(PathBuf, String)> = Vec::new();
        for path in paths {
            if path.is_file()
                && let Some(ext) = supported_image_ext(&path)
            {
                valid_paths.push((path, ext));
            }
        }

        if valid_paths.is_empty() {
            self.status_notice = Some("仅支持 png、jpg、jpeg、gif、webp 图片".to_string());
            cx.notify();
            return;
        }

        let article_abs_path = match (&self.selected_folder, &self.current_article_rel_path) {
            (Some(folder), Some(rel)) => folder.join(rel),
            _ => self.app_dirs.naoi_data_dir().join("scratch.md"),
        };

        for (path, ext) in valid_paths {
            let file_name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("image.png")
                .to_string();
            let seq = self.next_s3_seq();
            let token = format!("naoi-panel://{seq}/{file_name}");
            let now_secs = current_epoch_secs();

            let bytes = match fs::read(&path) {
                Ok(data) => data,
                Err(err) => {
                    self.s3_items.push(S3PanelItem {
                        id: token.clone(),
                        token,
                        file_name,
                        article_rel: self.current_article_rel_path.clone(),
                        source_path: Some(path),
                        seq,
                        created_epoch_secs: now_secs,
                        status: S3ItemStatus::Failed {
                            queue_id: None,
                            error: err.to_string(),
                        },
                    });
                    continue;
                }
            };

            self.s3_items.push(S3PanelItem {
                id: token.clone(),
                token: token.clone(),
                file_name: file_name.clone(),
                article_rel: self.current_article_rel_path.clone(),
                source_path: Some(path),
                seq,
                created_epoch_secs: now_secs,
                status: S3ItemStatus::Uploading { percent: 0 },
            });

            self.spawn_s3_upload_job(
                token,
                file_name,
                article_abs_path.clone(),
                self.current_article_rel_path.clone(),
                bytes,
                ext,
            );
        }

        self.sort_and_trim_s3_items();
        cx.notify();
    }

    fn spawn_s3_upload_job(
        &mut self,
        token: String,
        file_name: String,
        article_abs_path: PathBuf,
        article_rel: Option<String>,
        bytes: Vec<u8>,
        ext: String,
    ) {
        let s3_settings = to_s3_settings(&self.settings.s3);
        let cred_store = Arc::clone(&self.cred_store);
        let queue_res = self.ensure_upload_queue();
        let tx = self.upload_tx.clone();

        std::thread::spawn(move || {
            let queue = match queue_res {
                Ok(q) => q,
                Err(err) => {
                    let _ = tx.send(ImageUploadMsg::FailedNoQueue {
                        article_rel,
                        token,
                        error: err.to_string(),
                    });
                    return;
                }
            };
            let uploader = match S3Uploader::new(s3_settings, cred_store) {
                Ok(u) => u,
                Err(err) => {
                    let _ = tx.send(ImageUploadMsg::FailedNoQueue {
                        article_rel,
                        token,
                        error: err.to_string(),
                    });
                    return;
                }
            };

            let tx_prog = tx.clone();
            let rel_prog = article_rel.clone();
            let tok_prog = token.clone();
            match queue.upload_or_enqueue(
                &uploader,
                &article_abs_path,
                token.clone(),
                &bytes,
                &ext,
                move |state| {
                    if let UploadState::Uploading { percent } = state {
                        let _ = tx_prog.send(ImageUploadMsg::Progress {
                            article_rel: rel_prog.clone(),
                            token: tok_prog.clone(),
                            percent,
                        });
                    }
                },
            ) {
                Ok(UploadOrQueued::Uploaded(outcome)) => {
                    let _ = tx.send(ImageUploadMsg::Uploaded {
                        article_rel,
                        token,
                        queue_id: None,
                        file_name,
                        url: outcome.url,
                        object_key: outcome.object_key,
                        deduplicated: outcome.deduplicated,
                    });
                }
                Ok(UploadOrQueued::Queued { item, error }) => {
                    let _ = tx.send(ImageUploadMsg::QueuedOrFailed {
                        article_rel,
                        token,
                        queue_id: item.id,
                        error,
                    });
                }
                Err(err) => {
                    let _ = tx.send(ImageUploadMsg::FailedNoQueue {
                        article_rel,
                        token,
                        error: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn insert_s3_url_into_article(
        &mut self,
        idx: usize,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if !self.article_selected {
            self.status_notice = Some("未选择文章".to_string());
            cx.notify();
            return;
        }
        let Some(item) = self.s3_items.get(idx) else {
            return;
        };
        let S3ItemStatus::Uploaded { url, .. } = &item.status else {
            return;
        };
        let stem = Path::new(&item.file_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("图片");
        let snippet = format!("![{stem}]({url})");

        self.editor.update(cx, |ed, cx| {
            let caret = ed.caret_byte();
            ed.insert_markdown_at(caret, &snippet, cx);
        });
        if let Some(win) = window {
            win.focus(&self.editor.focus_handle(cx), cx);
        }
        cx.notify();
    }

    pub fn copy_url_to_clipboard(&mut self, url: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
        if let Ok(mut cb) = arboard::Clipboard::new() {
            let _ = cb.set_text(url);
        }
        self.status_notice = Some("已复制链接".to_string());
        cx.notify();
    }

    /// Path of the open article: an absolute path locally, `host:path` when remote.
    pub fn current_article_path_text(&self) -> Option<String> {
        let folder = self.selected_folder.as_ref()?;
        let rel = self.current_article_rel_path.as_ref()?;
        let path = folder.join(rel).display().to_string();
        Some(match self.backend.remote() {
            Some(remote) => format!("{}:{path}", remote.target()),
            None => path,
        })
    }

    pub fn copy_article_path(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.current_article_path_text() else {
            self.status_notice = Some("未选择文章".to_string());
            cx.notify();
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
        if let Ok(mut cb) = arboard::Clipboard::new() {
            let _ = cb.set_text(path);
        }
        self.status_notice = Some("已复制文章路径".to_string());
        cx.notify();
    }

    pub fn reveal_article(&mut self, cx: &mut Context<Self>) {
        if self.backend.remote().is_some() {
            self.status_notice = Some("远程文章无法在本机显示".to_string());
        } else if let (Some(folder), Some(rel)) =
            (&self.selected_folder, &self.current_article_rel_path)
        {
            cx.reveal_path(&folder.join(rel));
        } else {
            self.status_notice = Some("未选择文章".to_string());
        }
        cx.notify();
    }

    pub fn retry_s3_item(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(item) = self.s3_items.get(idx).cloned() else {
            return;
        };
        match item.status {
            S3ItemStatus::Failed {
                queue_id: Some(queue_id),
                ..
            } => {
                self.retry_queued_upload(
                    queue_id,
                    item.token,
                    item.file_name,
                    item.article_rel,
                    cx,
                );
            }
            S3ItemStatus::Failed { queue_id: None, .. } => {
                if let Some(source_path) = item.source_path {
                    self.s3_items.remove(idx);
                    self.upload_paths_to_s3(vec![source_path], cx);
                }
            }
            _ => {}
        }
    }

    pub fn retry_all_s3_items(&mut self, cx: &mut Context<Self>) {
        let mut to_retry: Vec<(String, String, String, Option<String>)> = Vec::new();
        let mut unqueued_paths: Vec<PathBuf> = Vec::new();
        let mut unqueued_tokens: Vec<String> = Vec::new();

        for item in &mut self.s3_items {
            if let S3ItemStatus::Failed { queue_id, .. } = &item.status {
                if let Some(qid) = queue_id.clone() {
                    to_retry.push((
                        qid,
                        item.token.clone(),
                        item.file_name.clone(),
                        item.article_rel.clone(),
                    ));
                    item.status = S3ItemStatus::Uploading { percent: 0 };
                } else if let Some(path) = item.source_path.clone() {
                    unqueued_paths.push(path);
                    unqueued_tokens.push(item.token.clone());
                }
            }
        }

        if !unqueued_tokens.is_empty() {
            self.s3_items
                .retain(|item| !unqueued_tokens.contains(&item.token));
        }

        for (_, token, _, article_rel) in &to_retry {
            if token.starts_with("naoi-upload://") && self.current_article_rel_path == *article_rel
            {
                let tok = token.clone();
                self.editor.update(cx, |ed, cx| {
                    ed.set_image_upload_status(
                        tok,
                        Some(ImageUploadStatus::Uploading { percent: 0 }),
                        cx,
                    );
                });
            }
        }

        if !to_retry.is_empty() {
            let queue_res = self.ensure_upload_queue();
            let s3_settings = to_s3_settings(&self.settings.s3);
            let cred_store = Arc::clone(&self.cred_store);
            let tx = self.upload_tx.clone();
            let meta_map: HashMap<String, (String, String, Option<String>)> = to_retry
                .iter()
                .map(|(qid, tok, fname, rel)| {
                    (qid.clone(), (tok.clone(), fname.clone(), rel.clone()))
                })
                .collect();

            std::thread::spawn(move || {
                let queue = match queue_res {
                    Ok(q) => q,
                    Err(err) => {
                        let msg = err.to_string();
                        for (qid, tok, _, rel) in to_retry {
                            let _ = tx.send(ImageUploadMsg::QueuedOrFailed {
                                article_rel: rel,
                                token: tok,
                                queue_id: qid,
                                error: msg.clone(),
                            });
                        }
                        return;
                    }
                };
                let uploader = match S3Uploader::new(s3_settings, cred_store) {
                    Ok(u) => u,
                    Err(err) => {
                        let msg = err.to_string();
                        for (qid, tok, _, rel) in to_retry {
                            let _ = tx.send(ImageUploadMsg::QueuedOrFailed {
                                article_rel: rel,
                                token: tok,
                                queue_id: qid,
                                error: msg.clone(),
                            });
                        }
                        return;
                    }
                };

                let tx_prog = tx.clone();
                let meta_prog = meta_map.clone();
                match queue.retry_all_pending(&uploader, move |pending, state| {
                    if let UploadState::Uploading { percent } = state {
                        let article_rel = meta_prog
                            .get(&pending.id)
                            .and_then(|(_, _, rel)| rel.clone());
                        let _ = tx_prog.send(ImageUploadMsg::Progress {
                            article_rel,
                            token: pending.placeholder_token.clone(),
                            percent,
                        });
                    }
                }) {
                    Ok(reports) => {
                        for report in reports {
                            let (file_name, article_rel) = match meta_map.get(&report.id) {
                                Some((_, fname, rel)) => (fname.clone(), rel.clone()),
                                None => ("图片".to_string(), None),
                            };
                            match report.result {
                                Ok(outcome) => {
                                    let _ = tx.send(ImageUploadMsg::Uploaded {
                                        article_rel,
                                        token: report.placeholder_token,
                                        queue_id: Some(report.id),
                                        file_name,
                                        url: outcome.url,
                                        object_key: outcome.object_key,
                                        deduplicated: outcome.deduplicated,
                                    });
                                }
                                Err(error) => {
                                    let _ = tx.send(ImageUploadMsg::QueuedOrFailed {
                                        article_rel,
                                        token: report.placeholder_token,
                                        queue_id: report.id,
                                        error,
                                    });
                                }
                            }
                        }
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        for (qid, tok, _, rel) in to_retry {
                            let _ = tx.send(ImageUploadMsg::QueuedOrFailed {
                                article_rel: rel,
                                token: tok,
                                queue_id: qid,
                                error: msg.clone(),
                            });
                        }
                    }
                }
            });
        }

        if !unqueued_paths.is_empty() {
            self.upload_paths_to_s3(unqueued_paths, cx);
        }

        cx.notify();
    }

    pub fn remove_s3_item(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.s3_items.len() {
            return;
        }
        let item = self.s3_items.remove(idx);
        self.failed_upload_queue_ids.remove(&item.token);
        if let S3ItemStatus::Failed {
            queue_id: Some(qid),
            ..
        } = &item.status
            && let Ok(queue) = self.ensure_upload_queue()
        {
            let _ = queue.remove_item(qid);
        }
        if item.token.starts_with("naoi-upload://")
            && self.current_article_rel_path == item.article_rel
        {
            let tok = item.token;
            self.editor.update(cx, |ed, cx| {
                ed.set_image_upload_status(tok, None, cx);
            });
        }
        cx.notify();
    }

    pub fn jump_to_article_image(
        &mut self,
        byte_offset: usize,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.editor.update(cx, |ed, cx| {
            ed.scroll_to_byte(byte_offset, cx);
        });
        if let Some(win) = window {
            win.focus(&self.editor.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn collect_article_remote_images(&self, cx: &App) -> Vec<ArticleRemoteImage> {
        if !self.article_selected {
            return Vec::new();
        }
        self.editor
            .read(cx)
            .parsed_document()
            .inlines
            .iter()
            .filter_map(|inline| match inline {
                Inline::Image {
                    full_range,
                    alt,
                    src,
                    ..
                } if src.starts_with("http://")
                    || src.starts_with("https://")
                    || src.starts_with("naoi-upload://") =>
                {
                    Some(ArticleRemoteImage {
                        alt_or_name: remote_image_label(alt, src),
                        src: src.clone(),
                        byte_offset: full_range.start,
                    })
                }
                _ => None,
            })
            .collect()
    }

    fn handle_upload_message(&mut self, msg: ImageUploadMsg, cx: &mut Context<Self>) {
        match msg {
            ImageUploadMsg::Progress {
                article_rel,
                token,
                percent,
            } => {
                if let Some(item) = self.s3_items.iter_mut().find(|it| it.token == token)
                    && matches!(item.status, S3ItemStatus::Uploading { .. })
                {
                    item.status = S3ItemStatus::Uploading { percent };
                }
                if token.starts_with("naoi-upload://") && self.current_article_rel_path == article_rel
                {
                    self.editor.update(cx, |ed, cx| {
                        ed.set_image_upload_status(
                            token,
                            Some(ImageUploadStatus::Uploading { percent }),
                            cx,
                        );
                    });
                }
            }
            ImageUploadMsg::Uploaded {
                article_rel,
                token,
                queue_id,
                file_name,
                url,
                object_key,
                deduplicated,
            } => {
                self.failed_upload_queue_ids.remove(&token);
                let new_seq = self.next_s3_seq();
                let now_secs = current_epoch_secs();
                let now_ms = current_epoch_millis();

                if let Some(item) = self.s3_items.iter_mut().find(|it| {
                    it.token == token
                        || queue_id.as_ref().is_some_and(|qid| {
                            it.id == *qid
                                || matches!(
                                    &it.status,
                                    S3ItemStatus::Failed { queue_id: Some(iq), .. } if iq == qid
                                )
                        })
                }) {
                    if let Some(ref qid) = queue_id {
                        item.id = qid.clone();
                    } else if item.id.starts_with("naoi-panel://")
                        || item.id.starts_with("naoi-upload://")
                    {
                        item.id = format!("s3-{now_ms}-{new_seq}");
                    }
                    item.seq = new_seq;
                    item.created_epoch_secs = now_secs;
                    item.status = S3ItemStatus::Uploaded {
                        url: url.clone(),
                        object_key,
                        deduplicated,
                    };
                } else {
                    self.s3_items.push(S3PanelItem {
                        id: queue_id.unwrap_or_else(|| format!("s3-{now_ms}-{new_seq}")),
                        token: token.clone(),
                        file_name,
                        article_rel: article_rel.clone(),
                        source_path: None,
                        seq: new_seq,
                        created_epoch_secs: now_secs,
                        status: S3ItemStatus::Uploaded {
                            url: url.clone(),
                            object_key,
                            deduplicated,
                        },
                    });
                }
                self.sort_and_trim_s3_items();
                self.persist_s3_history();

                if token.starts_with("naoi-upload://") {
                    if self.current_article_rel_path == article_rel {
                        self.editor.update(cx, |ed, cx| {
                            ed.replace_image_token(&token, &url, cx);
                        });
                    } else if let (Some(folder), Some(rel)) =
                        (self.selected_folder.as_ref(), article_rel.as_ref())
                    {
                        let abs = folder.join(rel);
                        if let Some(remote) = self.backend.remote() {
                            remote.replace_in_article(rel, &token, &url);
                        } else if let Ok(text) = fs::read_to_string(&abs)
                            && text.contains(&token)
                        {
                            let updated = text.replace(&token, &url);
                            self.backend.record_self_save(rel, &updated);
                            let _ = atomic_write_str(&abs, &updated);
                        }
                    }
                }
            }
            ImageUploadMsg::QueuedOrFailed {
                article_rel,
                token,
                queue_id,
                error,
            } => {
                self.failed_upload_queue_ids
                    .insert(token.clone(), queue_id.clone());
                if let Some(item) = self.s3_items.iter_mut().find(|it| {
                    it.token == token
                        || it.id == queue_id
                        || matches!(
                            &it.status,
                            S3ItemStatus::Failed { queue_id: Some(iq), .. } if *iq == queue_id
                        )
                }) {
                    item.id = queue_id.clone();
                    item.status = S3ItemStatus::Failed {
                        queue_id: Some(queue_id),
                        error: error.clone(),
                    };
                }
                self.sort_and_trim_s3_items();

                if token.starts_with("naoi-upload://") && self.current_article_rel_path == article_rel
                {
                    self.editor.update(cx, |ed, cx| {
                        ed.set_image_upload_status(
                            token,
                            Some(ImageUploadStatus::Failed { error }),
                            cx,
                        );
                    });
                }
            }
            ImageUploadMsg::FailedNoQueue {
                article_rel,
                token,
                error,
            } => {
                if let Some(item) = self.s3_items.iter_mut().find(|it| it.token == token) {
                    item.status = S3ItemStatus::Failed {
                        queue_id: None,
                        error: error.clone(),
                    };
                }
                self.sort_and_trim_s3_items();

                if token.starts_with("naoi-upload://") && self.current_article_rel_path == article_rel
                {
                    self.editor.update(cx, |ed, cx| {
                        ed.set_image_upload_status(
                            token,
                            Some(ImageUploadStatus::Failed { error }),
                            cx,
                        );
                    });
                }
            }
        }
    }

    fn handle_image_paste(
        &mut self,
        bytes: Vec<u8>,
        ext: String,
        insert_byte_offset: usize,
        cx: &mut Context<Self>,
    ) {
        let article_abs_path = match (&self.selected_folder, &self.current_article_rel_path) {
            (Some(folder), Some(rel)) => folder.join(rel),
            _ => self.app_dirs.naoi_data_dir().join("scratch.md"),
        };

        if self.settings.image_mode == ImageMode::Local {
            if let Some(remote) = self.backend.remote() {
                if let Some(rel) = self.current_article_rel_path.clone() {
                    remote.save_local_image(
                        &rel,
                        &self.settings.local_image_dir_template,
                        bytes,
                        &ext,
                        insert_byte_offset,
                    );
                }
                return;
            }
            if let Ok(saved) = save_local_image(
                &article_abs_path,
                &self.settings.local_image_dir_template,
                &bytes,
                &ext,
            ) {
                let snippet = format!("![图片]({})", saved.markdown_link);
                self.editor.update(cx, |ed, cx| {
                    if ed.article_dir().is_none() {
                        ed.set_article_dir(article_abs_path.parent().map(Path::to_path_buf), cx);
                    }
                    ed.insert_markdown_at(insert_byte_offset, &snippet, cx);
                });
            }
            return;
        }

        // S3 upload flow
        let seq = self.next_s3_seq();
        let token = format!("naoi-upload://{seq}");
        let file_name = format!("粘贴图片.{ext}");
        let preview_path = self
            .app_dirs
            .upload_queue_dir()
            .join("previews")
            .join(format!("preview-{seq}.{ext}"));
        let has_preview = atomic_write(&preview_path, &bytes).is_ok();

        let snippet = format!("![图片]({token})");
        self.editor.update(cx, |ed, cx| {
            if has_preview {
                ed.set_image_preview_path(token.clone(), Some(preview_path), cx);
            }
            ed.set_image_upload_status(
                token.clone(),
                Some(ImageUploadStatus::Uploading { percent: 0 }),
                cx,
            );
            ed.insert_markdown_at(insert_byte_offset, &snippet, cx);
        });

        self.s3_items.push(S3PanelItem {
            id: token.clone(),
            token: token.clone(),
            file_name: file_name.clone(),
            article_rel: self.current_article_rel_path.clone(),
            source_path: None,
            seq,
            created_epoch_secs: current_epoch_secs(),
            status: S3ItemStatus::Uploading { percent: 0 },
        });
        self.sort_and_trim_s3_items();

        self.spawn_s3_upload_job(
            token,
            file_name,
            article_abs_path,
            self.current_article_rel_path.clone(),
            bytes,
            ext,
        );
        cx.notify();
    }

    fn handle_retry_image_upload(&mut self, token: String, cx: &mut Context<Self>) {
        let queue_id = self.failed_upload_queue_ids.get(&token).cloned().or_else(|| {
            self.ensure_upload_queue()
                .ok()
                .and_then(|q| q.list_pending().ok())
                .and_then(|items| {
                    items
                        .into_iter()
                        .find(|item| item.placeholder_token == token)
                        .map(|item| item.id)
                })
        });

        let Some(queue_id) = queue_id else {
            return;
        };

        let (file_name, article_rel) = self
            .s3_items
            .iter()
            .find(|it| it.token == token || it.id == queue_id)
            .map(|it| (it.file_name.clone(), it.article_rel.clone()))
            .unwrap_or_else(|| {
                (
                    "粘贴图片.png".to_string(),
                    self.current_article_rel_path.clone(),
                )
            });

        self.retry_queued_upload(queue_id, token, file_name, article_rel, cx);
    }

    fn retry_queued_upload(
        &mut self,
        queue_id: String,
        token: String,
        file_name: String,
        article_rel: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(item) = self.s3_items.iter_mut().find(|it| {
            it.token == token
                || it.id == queue_id
                || matches!(
                    &it.status,
                    S3ItemStatus::Failed { queue_id: Some(iq), .. } if *iq == queue_id
                )
        }) {
            item.status = S3ItemStatus::Uploading { percent: 0 };
        }

        if token.starts_with("naoi-upload://") && self.current_article_rel_path == article_rel {
            self.editor.update(cx, |ed, cx| {
                ed.set_image_upload_status(
                    token.clone(),
                    Some(ImageUploadStatus::Uploading { percent: 0 }),
                    cx,
                );
            });
        }

        let queue_res = self.ensure_upload_queue();
        let s3_settings = to_s3_settings(&self.settings.s3);
        let cred_store = Arc::clone(&self.cred_store);
        let tx = self.upload_tx.clone();

        std::thread::spawn(move || {
            let queue = match queue_res {
                Ok(q) => q,
                Err(err) => {
                    let _ = tx.send(ImageUploadMsg::QueuedOrFailed {
                        article_rel,
                        token,
                        queue_id,
                        error: err.to_string(),
                    });
                    return;
                }
            };
            let uploader = match S3Uploader::new(s3_settings, cred_store) {
                Ok(u) => u,
                Err(err) => {
                    let _ = tx.send(ImageUploadMsg::QueuedOrFailed {
                        article_rel,
                        token,
                        queue_id,
                        error: err.to_string(),
                    });
                    return;
                }
            };

            let tx_prog = tx.clone();
            let rel_prog = article_rel.clone();
            let tok_prog = token.clone();
            match queue.retry_item(&queue_id, &uploader, move |state| {
                if let UploadState::Uploading { percent } = state {
                    let _ = tx_prog.send(ImageUploadMsg::Progress {
                        article_rel: rel_prog.clone(),
                        token: tok_prog.clone(),
                        percent,
                    });
                }
            }) {
                Ok(outcome) => {
                    let _ = tx.send(ImageUploadMsg::Uploaded {
                        article_rel,
                        token,
                        queue_id: Some(queue_id),
                        file_name,
                        url: outcome.url,
                        object_key: outcome.object_key,
                        deduplicated: outcome.deduplicated,
                    });
                }
                Err(err) => {
                    let _ = tx.send(ImageUploadMsg::QueuedOrFailed {
                        article_rel,
                        token,
                        queue_id,
                        error: err.to_string(),
                    });
                }
            }
        });
        cx.notify();
    }

    fn apply_front_matter_edit(&mut self, edits: FrontMatterEdits, cx: &mut Context<Self>) {
        if edits.is_empty() || self.current_article_rel_path.is_none() {
            return;
        }
        let current_doc = self.editor.read(cx).text();
        let Ok(updated_doc) = update_front_matter(&current_doc, &edits) else {
            return;
        };
        if updated_doc == current_doc {
            return;
        }

        self.editor.update(cx, |ed, cx| {
            ed.update_front_matter_prefix(&updated_doc, cx);
        });

        if let (Some(folder), Some(rel)) = (
            self.selected_folder.as_ref(),
            self.current_article_rel_path.as_ref(),
        ) {
            let abs = folder.join(rel);
            let meta = self.article_meta(rel, &abs, &updated_doc, true);
            self.current_meta = Some(meta.clone());
            if let Some(ref mut index) = self.workspace_index
                && let Some(entry) = index.articles.iter_mut().find(|a| a.rel_path == *rel)
            {
                entry.title = meta.title.clone().unwrap_or_else(|| entry.title.clone());
                entry.tags = meta.tags.clone();
                entry.categories = meta.categories.clone();
                entry.draft = meta.draft;
                entry.publish_date_display = meta.date.clone();
                self.all_tags = collect_tags(&index.articles);
                self.all_categories = collect_categories(&index.articles);
            }
        }
        cx.notify();
    }

    fn flush_before_article_switch(&mut self, cx: &mut Context<Self>) {
        if self.has_unsaved_edits {
            self.flush_current_article_save(cx);
        }
        if let Some(prev_rel) = self.current_article_rel_path.clone() {
            let content = self.editor.read(cx).text();
            self.backend
                .flush_snapshot_now(&prev_rel, &content, SnapshotTrigger::ArticleSwitch);
        }
    }

    fn flush_before_folder_switch(&mut self, cx: &mut Context<Self>) {
        self.flush_before_article_switch(cx);
        self.backend.flush_all_pending();
    }

    fn schedule_autosave(&mut self, cx: &mut Context<Self>) {
        if self.external_conflict.is_some() {
            return;
        }
        self.autosave_epoch += 1;
        let epoch = self.autosave_epoch;
        self.autosave_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(AUTOSAVE_DEBOUNCE_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.autosave_epoch == epoch
                    && this.has_unsaved_edits
                    && this.external_conflict.is_none()
                {
                    this.flush_current_article_save(cx);
                }
            });
        }));
    }

    fn schedule_focus_idle_timer(&mut self, cx: &mut Context<Self>) {
        self.focus_idle_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(FOCUS_IDLE_DELAY_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.focus_mode {
                    this.focus_idle_word_count_visible = true;
                    this.focus_idle_fade_epoch += 1;
                    cx.notify();
                }
            });
        }));
    }

    fn refresh_timeline(&mut self) {
        let Some(rel) = self.current_article_rel_path.as_deref() else {
            self.timeline_sections.clear();
            return;
        };
        if let Some(remote) = self.backend.remote() {
            remote.load_timeline(rel);
            return;
        }
        let Some(vs) = self.backend.local_mut().and_then(|l| l.versions.as_mut()) else {
            self.timeline_sections.clear();
            return;
        };
        self.timeline_sections = vs.article_timeline_grouped(rel).unwrap_or_default();
    }

    fn update_title_segments_from_state(&mut self, cx: &mut Context<Self>) {
        let Some(ref folder) = self.selected_folder else {
            self.title_segments = vec![SharedString::new_static("NAoi")];
            return;
        };
        let folder_name = folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "NAoi".to_string());
        let mut segs = Vec::new();
        if let Some(remote) = self.backend.remote() {
            segs.push(SharedString::from(remote.host().to_string()));
        }
        segs.push(SharedString::from(folder_name));
        if self.article_selected
            && let Some(ref rel) = self.current_article_rel_path
        {
            for part in rel.split('/').filter(|s| !s.is_empty()) {
                segs.push(SharedString::from(part.to_string()));
            }
        }
        self.title_segments = segs;
        cx.notify();
    }

    fn persist_state(&mut self, cx: &App) {
        let cursor = self.editor.read(cx).caret_byte();
        let scroll_y: f32 = self.editor.read(cx).scroll_offset_y().into();
        self.set_last_location();
        self.state.last_article_rel_path = self.current_article_rel_path.clone();
        self.state.cursor_byte_offset = cursor;
        self.state.scroll_y_offset = scroll_y;
        self.state.left_sidebar_open = self.left_sidebar.open;
        self.state.right_sidebar_open = self.right_sidebar.open;
        let _ = self.state.save(&self.app_dirs);
    }

    /// Records the open folder in the state: a local path, or a remote target and folder.
    fn set_last_location(&mut self) {
        match self.backend.remote() {
            Some(r) => {
                self.state.last_folder = None;
                self.state.last_remote = Some(RemoteFolder {
                    target: r.target().to_string(),
                    folder: r.folder_text().to_string(),
                });
            }
            None => {
                self.state.last_folder = self.selected_folder.clone();
                self.state.last_remote = None;
            }
        }
    }

    fn rebuild_extra_subscriptions(
        &mut self,
        extra: &[(String, Entity<InputState>)],
        cx: &mut Context<Self>,
    ) {
        self.extra_subscriptions.clear();
        for (key, entity) in extra {
            let key_owned = key.clone();
            let sub = cx.subscribe(entity, move |this, ent, event: &InputEvent, cx| {
                if this.fm_card.syncing {
                    return;
                }
                if matches!(event, InputEvent::Change) {
                    let val = ent.read(cx).value().to_string();
                    this.apply_front_matter_edit(
                        FrontMatterEdits {
                            extra: vec![(key_owned.clone(), Some(val))],
                            ..Default::default()
                        },
                        cx,
                    );
                }
            });
            self.extra_subscriptions.push(sub);
        }
    }

    fn restore_main_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.article_selected {
            window.focus(&self.editor.focus_handle(cx), cx);
        } else {
            window.focus(&self.focus_handle, cx);
        }
    }

    fn on_editor_event(
        &mut self,
        editor: Entity<NaoiEditor>,
        event: &EditorEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            EditorEvent::BufferChanged => {
                self.char_count = editor.read(cx).char_count();
                self.focus_idle_word_count_visible = false;
                if self.focus_mode {
                    self.schedule_focus_idle_timer(cx);
                }

                if self.current_article_rel_path.is_some() {
                    let cur_text = editor.read(cx).text();
                    if self.clean_disk_content.as_deref() == Some(cur_text.as_str()) {
                        self.has_unsaved_edits = false;
                        self.saving = false;
                        self.autosave_task = None;
                    } else {
                        self.has_unsaved_edits = true;
                        self.saving = true;
                        self.last_edit_epoch_secs = Some(current_epoch_secs());
                        self.schedule_autosave(cx);
                    }
                }
                cx.notify();
            }
            EditorEvent::SavedStateChanged { saving } => {
                self.saving = *saving;
                cx.notify();
            }
            EditorEvent::SourceModeToggled { .. } => {
                if !editor.read(cx).is_source_mode() && self.current_meta.is_some() {
                    self.pending_fm_sync = true;
                }
                cx.notify();
            }
            EditorEvent::LinkClicked { .. } => {}
            EditorEvent::ImagePasteRequested {
                bytes,
                ext,
                insert_byte_offset,
            } => {
                self.handle_image_paste(bytes.clone(), ext.clone(), *insert_byte_offset, cx);
            }
            EditorEvent::RetryImageUpload { token } => {
                self.handle_retry_image_upload(token.clone(), cx);
            }
            EditorEvent::ExitVersionDiff => {
                self.previewing_version_id = None;
                cx.notify();
            }
        }
    }

    fn on_overlay_input_event(
        &mut self,
        _input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Change) && self.overlay.is_open() {
            let articles = self.workspace_articles().to_vec();
            self.overlay.refresh_filter(&articles, cx);
            cx.notify();
        }
    }

    fn on_fm_title_input_event(
        &mut self,
        input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if self.fm_card.syncing || !matches!(event, InputEvent::Change) {
            return;
        }
        let val = input.read(cx).value().to_string();
        self.apply_front_matter_edit(
            FrontMatterEdits {
                title: Some(val),
                ..Default::default()
            },
            cx,
        );
    }

    fn on_fm_date_input_event(
        &mut self,
        input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if self.fm_card.syncing || !matches!(event, InputEvent::Change) {
            return;
        }
        let val = input.read(cx).value().to_string();
        self.apply_front_matter_edit(
            FrontMatterEdits {
                date: Some(val),
                ..Default::default()
            },
            cx,
        );
    }

    fn on_fm_tag_input_event(
        &mut self,
        input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if self.fm_card.syncing {
            return;
        }
        match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => {
                let raw = input.read(cx).value().trim().to_string();
                self.add_tag_value(raw, None, cx);
            }
            _ => {}
        }
    }

    fn on_fm_category_input_event(
        &mut self,
        input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if self.fm_card.syncing {
            return;
        }
        match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => {
                let raw = input.read(cx).value().trim().to_string();
                self.add_category_value(raw, None, cx);
            }
            _ => {}
        }
    }

    fn on_find_query_input_event(
        &mut self,
        input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let q = input.read(cx).value().to_string();
                self.editor.update(cx, |ed, cx| {
                    ed.set_find_query(q, cx);
                });
                cx.notify();
            }
            InputEvent::PressEnter { shift, .. } => {
                self.editor.update(cx, |ed, cx| {
                    if *shift {
                        ed.find_prev(cx);
                    } else {
                        ed.find_next(cx);
                    }
                });
                cx.notify();
            }
            _ => {}
        }
    }

    fn on_find_replace_input_event(
        &mut self,
        input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Change) {
            let r = input.read(cx).value().to_string();
            self.editor.update(cx, |ed, cx| {
                ed.set_replace_text(r, cx);
            });
            cx.notify();
        }
    }

    fn on_tag_prompt_input_event(
        &mut self,
        input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::PressEnter { .. }) {
            let name = input.read(cx).value().to_string();
            if let Err(err) = self.tag_current_article(&name, None, cx) {
                self.prompt_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    fn on_git_prompt_input_event(
        &mut self,
        input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::PressEnter { .. }) {
            let msg = input.read(cx).value().to_string();
            let msg_opt = if msg.trim().is_empty() {
                None
            } else {
                Some(msg.as_str())
            };
            if let Err(err) = self.commit_current_article_to_git(msg_opt, None, cx) {
                self.prompt_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    fn add_tag_value(
        &mut self,
        raw: String,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let val = if raw.trim().is_empty() {
            self.fm_card.tag_input.read(cx).value().trim().to_string()
        } else {
            raw.trim().to_string()
        };
        if val.is_empty() {
            return;
        }
        let mut tags = self
            .current_meta
            .as_ref()
            .map(|m| m.tags.clone())
            .unwrap_or_default();
        if !tags.iter().any(|t| t.eq_ignore_ascii_case(&val)) {
            tags.push(val);
            self.apply_front_matter_edit(
                FrontMatterEdits {
                    tags: Some(tags),
                    ..Default::default()
                },
                cx,
            );
        }
        if let Some(win) = window {
            self.fm_card.syncing = true;
            self.fm_card
                .tag_input
                .update(cx, |s, cx| s.set_value("", win, cx));
            self.fm_card.syncing = false;
        } else {
            self.pending_fm_sync = true;
        }
    }

    fn add_category_value(
        &mut self,
        raw: String,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let val = if raw.trim().is_empty() {
            self.fm_card
                .category_input
                .read(cx)
                .value()
                .trim()
                .to_string()
        } else {
            raw.trim().to_string()
        };
        if val.is_empty() {
            return;
        }
        let mut cats = self
            .current_meta
            .as_ref()
            .map(|m| m.categories.clone())
            .unwrap_or_default();
        if !cats.iter().any(|c| c.eq_ignore_ascii_case(&val)) {
            cats.push(val);
            self.apply_front_matter_edit(
                FrontMatterEdits {
                    categories: Some(cats),
                    ..Default::default()
                },
                cx,
            );
        }
        if let Some(win) = window {
            self.fm_card.syncing = true;
            self.fm_card
                .category_input
                .update(cx, |s, cx| s.set_value("", win, cx));
            self.fm_card.syncing = false;
        } else {
            self.pending_fm_sync = true;
        }
    }

    fn current_menu_state(&self, cx: &App) -> MenuState {
        let (versions_panel_open, s3_panel_open) =
            MenuState::right_panel(self.right_sidebar.open, self.right_sidebar_tab);
        MenuState {
            focus_mode: self.focus_mode,
            left_sidebar_open: self.left_sidebar.open,
            versions_panel_open,
            s3_panel_open,
            right_sidebar_open: self.right_sidebar.open,
            source_mode: self.editor.read(cx).is_source_mode(),
            paragraph_focus: self.settings.focus_paragraph_mode,
            typewriter_mode: self.settings.typewriter_mode,
            outline_visible: self.outline_pinned,
            remote_connected: self.remote_connected,
            recent: self.state.recent.clone(),
        }
    }

    /// Rebuilds the application menu if anything it shows has changed.
    fn refresh_menus(&mut self, cx: &mut Context<Self>) {
        let next = self.current_menu_state(cx);
        if self.menu_state.as_ref() == Some(&next) {
            return;
        }
        apply_menus(&next, cx);
        self.menu_state = Some(next);
        self.menu_bar.update(cx, |bar, cx| bar.reload(cx));
    }

    pub fn open_recent(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(location) = self.state.recent.get(index).cloned() else {
            return;
        };
        match location {
            RecentLocation::Local { path } => self.open_folder(path, Some(window), cx),
            RecentLocation::Remote { target, folder } => {
                self.begin_remote_connect(target, folder, None, None, cx);
            }
        }
    }

    /// Opens the connect dialog.
    pub fn open_connect_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay.close();
        self.settings_modal.close();
        self.connect_dialog.open_with("", "", window, cx);
        cx.notify();
    }

    pub fn is_connect_dialog_open(&self) -> bool {
        self.connect_dialog.open
    }

    pub fn connect_dialog_error(&self) -> Option<&str> {
        self.connect_dialog.error.as_deref()
    }

    pub fn connect_dialog_needs_password(&self) -> bool {
        self.connect_dialog.password_needed
    }

    pub fn is_remote_connecting(&self) -> bool {
        self.connecting.is_some()
    }

    pub fn is_remote_connected(&self) -> bool {
        self.backend.remote().is_some_and(RemoteBackend::is_connected)
    }

    /// Date of the open article as shown in the front matter card.
    pub fn current_meta_date(&self) -> Option<String> {
        self.current_meta.as_ref().and_then(|m| m.date.clone())
    }

    pub fn is_remote_dropped(&self) -> bool {
        self.remote_dropped
    }

    /// Replaces how ssh connections are made. Tests use this to avoid the network.
    pub fn set_remote_connector(&mut self, connector: Connector) {
        self.connector = connector;
    }

    fn close_connect_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.connect_dialog.close();
        self.connecting = None;
        self.connect_attempt += 1;
        self.restore_main_focus(window, cx);
        cx.notify();
    }

    fn submit_connect_dialog(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.submit_connect(cx);
    }

    /// Reads the dialog fields and starts connecting.
    pub fn submit_connect(&mut self, cx: &mut Context<Self>) {
        if self.connecting.is_some() {
            return;
        }
        let host = self.connect_dialog.host(cx);
        let folder = self.connect_dialog.folder(cx);
        let password = self.connect_dialog.password(cx);
        self.begin_remote_connect(host, folder, password, None, cx);
    }

    fn on_connect_input_event(
        &mut self,
        _input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::PressEnter { .. }) && self.connect_dialog.open {
            self.submit_connect(cx);
        }
    }

    fn toggle_remember_password(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.connect_dialog.remember_password = !self.connect_dialog.remember_password;
        cx.notify();
    }

    fn forget_connect_password(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let host = self.connect_dialog.host(cx);
        self.forget_remote_password(&host, cx);
    }

    /// Removes the remembered password for `target_text` from the keychain.
    pub fn forget_remote_password(&mut self, target_text: &str, cx: &mut Context<Self>) {
        let Some(key) = password_key(target_text) else {
            self.connect_dialog.notice = None;
            self.connect_dialog.error = Some(failure_text("请先填写主机"));
            cx.notify();
            return;
        };
        let store = Arc::clone(&self.password_store);
        let key_for_thread = key.clone();
        // The keychain can take a moment (or show a prompt); keep it off the UI thread.
        std::thread::spawn(move || {
            if let Err(err) = store.delete(&key_for_thread) {
                eprintln!("naoi: forget password for {key_for_thread}: {err:#}");
            }
        });
        self.connect_dialog.error = None;
        self.connect_dialog.notice = Some(forgot_text(&key));
        cx.notify();
    }

    /// True when a password for `target_text` is in the password store. Reads the keychain.
    pub fn has_saved_remote_password(&self, target_text: &str) -> bool {
        password_key(target_text)
            .is_some_and(|key| matches!(self.password_store.get(&key), Ok(Some(_))))
    }

    pub fn connect_dialog_notice(&self) -> Option<&str> {
        self.connect_dialog.notice.as_deref()
    }

    fn pick_recent_connect(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_recent(index, window, cx);
    }

    /// Starts connecting in the background. The answer arrives as `BackendEvent::Connected`.
    /// `restore` is the article, caret and scroll position to return to once the folder is open.
    pub fn begin_remote_connect(
        &mut self,
        target_text: String,
        folder: String,
        password: Option<String>,
        restore: Option<(Option<String>, usize, f32)>,
        cx: &mut Context<Self>,
    ) {
        let target = match RemoteTarget::parse(&target_text) {
            Ok(t) => t,
            Err(err) => {
                self.connect_dialog.open = true;
                self.connect_dialog.error = Some(failure_text(&format!("{err:#}")));
                self.connect_dialog_fill = Some((target_text, folder));
                cx.notify();
                return;
            }
        };
        let folder = if folder.trim().is_empty() {
            "~".to_string()
        } else {
            folder
        };
        let host_settings = self
            .settings
            .remote_host(&target_text)
            .or_else(|| {
                let shown = target.display();
                self.settings
                    .remote_hosts
                    .iter()
                    .find(|h| RemoteTarget::parse(&h.target).is_ok_and(|t| t.display() == shown))
            })
            .cloned();
        let mut opts = ConnectOptions::new(target);
        if let Some(h) = host_settings {
            opts.server_path = h.server_path.clone();
            opts.port_forwards = h
                .port_forwards
                .iter()
                .map(|f| PortForward {
                    remote_port: f.remote_port,
                    local_port: f.local_port,
                    remote_host: f.remote_host.clone(),
                })
                .collect();
        }
        let plan = PasswordPlan {
            key: password_key(&target_text),
            typed: password.is_some(),
            remember: self.connect_dialog.remember_password,
        };
        opts.password = password;

        self.connect_attempt += 1;
        let attempt = self.connect_attempt;
        self.connect_dialog.error = None;
        self.connecting = Some(PendingConnect {
            target: target_text,
            folder: folder.clone(),
            restore,
        });
        let connector = Arc::clone(&self.connector);
        let passwords = Arc::clone(&self.password_store);
        spawn_connect(
            attempt,
            self.backend_tx.clone(),
            folder,
            self.settings.custom_ignore_patterns.clone(),
            true,
            move || connect_with_saved_password(&*passwords, plan, opts, |o| connector(o)),
        );
        cx.notify();
    }

    fn handle_backend_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::Connected { attempt, result } => {
                self.finish_remote_connect(attempt, result, cx);
            }
            BackendEvent::Remote { generation, msg } => {
                if generation == self.backend_generation && self.backend.is_remote() {
                    self.handle_remote_msg(msg, cx);
                }
            }
        }
    }

    fn finish_remote_connect(
        &mut self,
        attempt: u64,
        result: anyhow::Result<ConnectedRemote>,
        cx: &mut Context<Self>,
    ) {
        if attempt != self.connect_attempt || self.connecting.is_none() {
            if let Ok(connected) = result {
                std::thread::spawn(move || connected.transport.disconnect());
            }
            return;
        }
        let Some(pending) = self.connecting.take() else {
            return;
        };
        let connected = match result {
            Ok(c) => c,
            Err(err) => {
                if is_auth_failure(&err) {
                    self.connect_dialog.password_needed = true;
                    self.pending_password_focus = true;
                }
                self.connect_dialog.error = Some(failure_text(&format!("{err:#}")));
                self.connect_dialog.open = true;
                self.connect_dialog_fill = Some((pending.target, pending.folder));
                cx.notify();
                return;
            }
        };

        let resume = self
            .backend
            .remote()
            .is_some_and(|r| r.target() == pending.target && r.folder_text() == pending.folder)
            && self.current_article_rel_path.is_some()
            && self.selected_folder.as_deref() == Some(Path::new(&connected.root));
        if !resume {
            self.flush_before_folder_switch(cx);
        }
        self.backend_generation += 1;
        let host = RemoteTarget::parse(&pending.target)
            .map(|t| t.host)
            .unwrap_or_else(|_| pending.target.clone());
        let remote = RemoteBackend::new(
            Arc::clone(&connected.transport),
            &connected,
            &pending.target,
            &pending.folder,
            &host,
            self.backend_generation,
            self.backend_tx.clone(),
        );
        self.connect_dialog.close();
        if resume {
            // Same folder again: keep the editor and its unsaved text, then compare with
            // what is on the remote disk now.
            self.all_tags = collect_tags(&connected.index.articles);
            self.all_categories = collect_categories(&connected.index.articles);
            self.workspace_index = Some(connected.index);
            self.backend = Backend::Remote(remote);
            self.remote_connected = true;
            self.remote_dropped = false;
            self.dropped_dismissed = false;
            self.image_loader_active = false;
            self.apply_image_loader(cx);
            if let (Some(rel), Some(r)) =
                (self.current_article_rel_path.clone(), self.backend.remote())
            {
                r.read_text(&rel);
            }
            cx.notify();
            return;
        }
        let (article, cursor, scroll) = match pending.restore {
            Some((article, cursor, scroll)) => (article, cursor, scroll),
            None => (None, 0, 0.0),
        };
        self.setup_opened_folder(
            PathBuf::from(&connected.root),
            Some(connected.index),
            article,
            cursor,
            scroll,
            Some(remote),
            None,
            cx,
        );
    }

    /// Closes the remote connection and returns to the empty state.
    pub fn disconnect_remote(&mut self, cx: &mut Context<Self>) {
        self.connecting = None;
        self.connect_attempt += 1;
        if !self.backend.is_remote() {
            cx.notify();
            return;
        }
        if self.has_unsaved_edits && !self.is_remote_connected() {
            // Nothing can be saved now; keep the buffer instead of dropping it.
            self.dropped_dismissed = true;
            cx.notify();
            return;
        }
        if self.has_unsaved_edits {
            self.flush_current_article_save(cx);
        }
        self.flush_before_folder_switch(cx);
        if let Some(remote) = self.backend.remote() {
            remote.disconnect();
        }
        self.backend = Backend::default();
        self.backend_generation += 1;
        self.remote_connected = false;
        self.remote_dropped = false;
        self.dropped_dismissed = false;
        self.remote_disk_content = None;
        self.pending_open_rel = None;
        self.pending_caret = None;
        self.selected_folder = None;
        self.workspace_index = None;
        self.all_tags.clear();
        self.all_categories.clear();
        self.current_article_rel_path = None;
        self.current_meta = None;
        self.clean_disk_content = None;
        self.has_unsaved_edits = false;
        self.saving = false;
        self.external_conflict = None;
        self.previewing_version_id = None;
        self.timeline_sections.clear();
        self.article_selected = false;
        self.apply_image_loader(cx);
        self.editor.update(cx, |ed, cx| {
            ed.set_version_diff(None, cx);
            ed.set_article_dir(None, cx);
            ed.set_document("", cx);
        });
        self.char_count = 0;
        self.title_segments = vec![SharedString::new_static("NAoi")];
        self.persist_state(cx);
        cx.notify();
    }

    /// Hides the dropped connection bar. The open article and its buffer stay as they are.
    pub fn dismiss_dropped_bar(&mut self, cx: &mut Context<Self>) {
        self.dropped_dismissed = true;
        cx.notify();
    }

    /// Reconnects to the host and folder of the dropped connection.
    pub fn reconnect_remote(&mut self, cx: &mut Context<Self>) {
        let Some(remote) = self.backend.remote() else {
            return;
        };
        let target = remote.target().to_string();
        let folder = remote.folder_text().to_string();
        let restore = Some((
            self.current_article_rel_path.clone(),
            self.editor.read(cx).caret_byte(),
            self.editor.read(cx).scroll_offset_y().into(),
        ));
        self.begin_remote_connect(target, folder, None, restore, cx);
    }

    fn apply_image_loader(&mut self, cx: &mut Context<Self>) {
        let loader = self.backend.remote().map(RemoteBackend::image_loader);
        if loader.is_none() && !self.image_loader_active {
            return;
        }
        self.image_loader_active = loader.is_some();
        self.editor
            .update(cx, |ed, cx| ed.set_image_loader(loader, cx));
    }

    fn handle_remote_msg(&mut self, msg: RemoteMsg, cx: &mut Context<Self>) {
        match msg {
            RemoteMsg::Workspace(ev) => self.handle_workspace_event(ev, cx),
            RemoteMsg::ArticleLoaded { rel, result } => {
                if self.pending_open_rel.as_deref() != Some(rel.as_str()) {
                    return;
                }
                self.pending_open_rel = None;
                let Some(folder) = self.selected_folder.clone() else {
                    return;
                };
                match result {
                    Ok(loaded) => {
                        let abs_path = folder.join(&rel);
                        let meta = self.article_meta(&rel, &abs_path, &loaded.text, false);
                        self.remote_disk_content = Some(loaded.text.clone());
                        self.apply_opened_article(
                            rel.clone(),
                            abs_path,
                            loaded.text,
                            meta,
                            loaded.diff_base,
                            None,
                            cx,
                        );
                        if let Some((want, cursor, scroll)) = self.pending_caret.take()
                            && want == rel
                        {
                            self.editor.update(cx, |ed, cx| {
                                ed.set_caret_byte(cursor, cx);
                                ed.set_scroll_offset_y(px(scroll), cx);
                            });
                        }
                    }
                    Err(err) => {
                        self.pending_caret = None;
                        self.status_notice = Some(err);
                    }
                }
            }
            RemoteMsg::Saved { rel, content, entry } => {
                if self.current_article_rel_path.as_deref() == Some(rel.as_str()) {
                    self.remote_disk_content = Some(content);
                }
                if let Some(entry) = entry {
                    self.apply_rescanned_article(&rel, entry);
                }
            }
            RemoteMsg::DiskText { rel, result } => {
                if self.current_article_rel_path.as_deref() != Some(rel.as_str()) {
                    return;
                }
                match result {
                    Ok(text) if self.remote_disk_content.as_deref() == Some(text.as_str()) => {
                        self.backend.set_open_file(Some(&rel), Some(&text));
                        if self.has_unsaved_edits {
                            self.flush_current_article_save(cx);
                        }
                    }
                    Ok(text) => {
                        // Changed on the remote side too: reload, or show the conflict bar
                        // when there are unsaved edits.
                        self.handle_workspace_event(
                            WorkspaceEvent::OpenFileModifiedExternally {
                                rel_path: rel,
                                new_disk_content: text,
                            },
                            cx,
                        );
                    }
                    Err(_) => {
                        if self.has_unsaved_edits {
                            self.flush_current_article_save(cx);
                        }
                    }
                }
            }
            RemoteMsg::SaveFailed { rel, error } => {
                if self.current_article_rel_path.as_deref() == Some(rel.as_str()) {
                    self.has_unsaved_edits = true;
                    self.clean_disk_content = None;
                }
                self.status_notice = Some(format!("保存失败：{error}"));
            }
            RemoteMsg::ArticleRescanned { rel, entry } => self.apply_rescanned_article(&rel, entry),
            RemoteMsg::IndexReplaced(index) => {
                self.all_tags = collect_tags(&index.articles);
                self.all_categories = collect_categories(&index.articles);
                self.workspace_index = Some(index);
            }
            RemoteMsg::Timeline { rel, sections } => {
                if self.current_article_rel_path.as_deref() == Some(rel.as_str()) {
                    self.timeline_sections = sections;
                }
            }
            RemoteMsg::Tagged { content, result } => match result {
                Ok(()) => {
                    self.editor.update(cx, |ed, cx| {
                        ed.set_diff_base(Some(content), cx);
                    });
                    self.tag_prompt_open = false;
                    self.prompt_error = None;
                    self.refresh_timeline();
                    self.pending_focus = Some(PendingFocusTarget::Editor);
                }
                Err(err) => self.prompt_error = Some(err),
            },
            RemoteMsg::Committed { result } => match result {
                Ok(()) => {
                    self.git_prompt_open = false;
                    self.prompt_error = None;
                    self.refresh_timeline();
                    self.pending_focus = Some(PendingFocusTarget::Editor);
                }
                Err(err) => self.prompt_error = Some(err),
            },
            RemoteMsg::VersionContent {
                version_id,
                rel,
                result,
            } => {
                if self.current_article_rel_path.as_deref() == Some(rel.as_str())
                    && let Ok(old_md) = result
                {
                    let current_md = self.editor.read(cx).text();
                    self.previewing_version_id = Some(version_id);
                    self.editor.update(cx, |ed, cx| {
                        ed.set_version_diff(Some((old_md, current_md)), cx);
                    });
                }
            }
            RemoteMsg::Restored { rel, result } => match result {
                Ok((text, entry)) => {
                    self.apply_rescanned_article(&rel, entry);
                    self.remote_disk_content = Some(text.clone());
                    if self.current_article_rel_path.as_deref() == Some(rel.as_str())
                        && let Some(folder) = self.selected_folder.clone()
                    {
                        let abs_path = folder.join(&rel);
                        let meta = self.article_meta(&rel, &abs_path, &text, true);
                        self.apply_restored(rel, text, meta, None, cx);
                    }
                }
                Err(err) => self.status_notice = Some(err),
            },
            RemoteMsg::Created { result } => match result {
                Ok((rel, entry)) => {
                    self.apply_rescanned_article(&rel, entry);
                    self.open_article(&rel, None, cx);
                    self.pending_focus = Some(PendingFocusTarget::TitleInput);
                }
                Err(err) => self.status_notice = Some(err),
            },
            RemoteMsg::SnapshotsChanged => self.refresh_timeline(),
            RemoteMsg::JobFailed(err) => self.status_notice = Some(err),
            RemoteMsg::ImageSaved {
                article_rel,
                offset,
                result,
            } => {
                if self.current_article_rel_path.as_deref() != Some(article_rel.as_str()) {
                    return;
                }
                match result {
                    Ok(saved) => {
                        let snippet = format!("![图片]({})", saved.markdown_link);
                        let article_dir = self
                            .selected_folder
                            .as_ref()
                            .map(|f| f.join(&article_rel))
                            .and_then(|p| p.parent().map(Path::to_path_buf));
                        self.editor.update(cx, |ed, cx| {
                            if ed.article_dir().is_none() {
                                ed.set_article_dir(article_dir, cx);
                            }
                            let text = ed.text();
                            let at = if offset <= text.len() && text.is_char_boundary(offset) {
                                offset
                            } else {
                                ed.caret_byte()
                            };
                            ed.insert_markdown_at(at, &snippet, cx);
                        });
                    }
                    Err(err) => self.status_notice = Some(err),
                }
            }
            RemoteMsg::ImageFetched => {
                self.editor.update(cx, |ed, cx| ed.invalidate_image_cache(cx));
            }
        }
    }

    pub fn show_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let detail = format!("版本 {}\nMIT 许可", env!("CARGO_PKG_VERSION"));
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
            self.status_notice = Some("正在检查更新…".to_string());
            cx.notify();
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
        self.status_notice = Some(format!("正在下载 NAoi {version}…"));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::updater::download_and_verify(&version, &bundle) })
                .await;
            match result {
                Ok(()) => {
                    let _ = this.update(cx, |this, cx| this.quit_app(cx));
                }
                Err(err) => {
                    let _ = this.update(cx, |this, cx| {
                        this.update_busy = false;
                        this.status_notice = None;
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

    pub fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_all_on_exit(cx);
        window.remove_window();
    }

    pub fn quit_app(&mut self, cx: &mut Context<Self>) {
        self.flush_all_on_exit(cx);
        cx.quit();
    }

    fn execute_command(&mut self, cmd: CommandId, window: &mut Window, cx: &mut Context<Self>) {
        match cmd {
            CommandId::SearchArticles => {
                let articles = self.workspace_articles().to_vec();
                self.overlay
                    .open(OverlayMode::ArticleSearch, &articles, window, cx);
                cx.notify();
            }
            CommandId::ToggleFocusMode => {
                self.close_overlay(window, cx);
                self.toggle_focus_mode(cx);
            }
            CommandId::ToggleTheme => {
                self.close_overlay(window, cx);
                self.toggle_theme(cx);
            }
            CommandId::ToggleLeftSidebar => {
                self.close_overlay(window, cx);
                self.toggle_left_sidebar(cx);
            }
            CommandId::ToggleRightSidebar => {
                self.close_overlay(window, cx);
                self.toggle_right_sidebar(cx);
            }
            CommandId::ToggleS3Panel => {
                self.close_overlay(window, cx);
                self.toggle_s3_panel(cx);
            }
            CommandId::ToggleSourceMode => {
                self.close_overlay(window, cx);
                self.toggle_source_mode(cx);
            }
            CommandId::ToggleEmptyArticleState => {
                self.close_overlay(window, cx);
                self.toggle_empty_article_state(window, cx);
            }
            CommandId::NewArticle => {
                self.close_overlay(window, cx);
                self.create_new_article(Some(window), cx);
            }
            CommandId::TagVersion => {
                self.close_overlay(window, cx);
                self.open_tag_prompt(window, cx);
            }
            CommandId::FindReplace => {
                self.close_overlay(window, cx);
                self.open_find_bar(window, cx);
            }
            CommandId::OpenSettings => {
                self.close_overlay(window, cx);
                self.open_settings(window, cx);
            }
            CommandId::ToggleParagraphFocus => {
                self.close_overlay(window, cx);
                self.toggle_paragraph_focus(cx);
            }
            CommandId::ToggleTypewriterMode => {
                self.close_overlay(window, cx);
                self.toggle_typewriter_mode(cx);
            }
            CommandId::ToggleOutline => {
                self.close_overlay(window, cx);
                self.toggle_outline(cx);
            }
            CommandId::ExportHtml => {
                self.close_overlay(window, cx);
                self.trigger_export_html(cx);
            }
            CommandId::CopyRichText => {
                self.close_overlay(window, cx);
                self.copy_rich_text(cx);
            }
            CommandId::CommitToGit => {
                self.close_overlay(window, cx);
                self.open_git_commit_prompt(window, cx);
            }
            CommandId::ConnectRemote => {
                self.close_overlay(window, cx);
                self.open_connect_remote(window, cx);
            }
            CommandId::DisconnectRemote => {
                self.close_overlay(window, cx);
                self.disconnect_remote(cx);
            }
            CommandId::Format(format) => {
                self.close_overlay(window, cx);
                self.run_format(format, window, cx);
            }
            CommandId::RevealArticle => {
                self.close_overlay(window, cx);
                self.reveal_article(cx);
            }
            CommandId::CopyArticlePath => {
                self.close_overlay(window, cx);
                self.copy_article_path(cx);
            }
            CommandId::ZoomIn => {
                self.close_overlay(window, cx);
                self.zoom_editor(Some(1.0), cx);
            }
            CommandId::ZoomOut => {
                self.close_overlay(window, cx);
                self.zoom_editor(Some(-1.0), cx);
            }
            CommandId::ZoomReset => {
                self.close_overlay(window, cx);
                self.zoom_editor(None, cx);
            }
        }
    }

    /// Runs a formatting command on the open article and puts the caret back in the editor.
    pub fn run_format(&mut self, format: FormatCommand, window: &mut Window, cx: &mut Context<Self>) {
        if !self.article_selected {
            return;
        }
        self.editor.update(cx, |ed, cx| {
            ed.apply_format(format, cx);
        });
        window.focus(&self.editor.focus_handle(cx), cx);
        cx.notify();
    }

    fn filtered_grouped_articles(&self) -> Vec<DisplayMonthSection> {
        let articles = self.workspace_articles();
        let query = ArticleQuery {
            status: self.draft_filter,
            tag: self.tag_filter.clone(),
            category: None,
            search: String::new(),
        };
        let mut owned: Vec<ArticleEntry> =
            filter_articles(articles, &query).into_iter().cloned().collect();

        match self.sort_mode {
            ArticleSortMode::PublishTime => group_articles_by_month(&owned)
                .into_iter()
                .map(|g| DisplayMonthSection {
                    label: g.label,
                    articles: g.articles,
                })
                .collect(),
            ArticleSortMode::ModifiedTime => {
                owned.sort_by(|a, b| {
                    b.modified_epoch_secs
                        .cmp(&a.modified_epoch_secs)
                        .then_with(|| a.rel_path.cmp(&b.rel_path))
                });
                let mut groups: Vec<DisplayMonthSection> = Vec::new();
                let tz = TimeZone::system();
                for entry in owned {
                    let label = Timestamp::from_second(entry.modified_epoch_secs)
                        .map(|ts| {
                            let z = ts.to_zoned_datetime(tz.clone());
                            format!("{:04} 年 {:02} 月", z.year(), z.month())
                        })
                        .unwrap_or_else(|_| "1970 年 01 月".to_string());
                    if let Some(last) = groups.last_mut()
                        && last.label == label
                    {
                        last.articles.push(entry);
                    } else {
                        groups.push(DisplayMonthSection {
                            label,
                            articles: vec![entry],
                        });
                    }
                }
                groups
            }
        }
    }

    fn set_focus_left_slideout(&mut self, target: bool, cx: &mut Context<Self>) {
        if self.focus_left_slideout.open == target {
            return;
        }
        let expected_epoch = self.focus_left_slideout.anim_epoch + 1;
        self.focus_left_slideout.set_open(
            target,
            move |this, _| {
                this.focus_left_slideout.finish_if_epoch(expected_epoch);
            },
            cx,
        );
        cx.notify();
    }

    fn set_focus_right_slideout(&mut self, target: bool, cx: &mut Context<Self>) {
        if self.focus_right_slideout.open == target {
            return;
        }
        let expected_epoch = self.focus_right_slideout.anim_epoch + 1;
        self.focus_right_slideout.set_open(
            target,
            move |this, _| {
                this.focus_right_slideout.finish_if_epoch(expected_epoch);
            },
            cx,
        );
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay.is_open() || self.settings_modal.open {
            return;
        }

        let viewport = window.viewport_size();
        let x = event.position.x;
        let y = event.position.y;
        let in_window = x >= px(0.0) && x <= viewport.width && y >= px(0.0) && y <= viewport.height;

        if self.focus_mode {
            if !in_window {
                self.set_focus_left_slideout(false, cx);
                self.set_focus_right_slideout(false, cx);
                return;
            }

            let left_next = if self.focus_left_slideout.open {
                x <= px(SIDEBAR_WIDTH_PX)
            } else {
                x <= px(EDGE_TRIGGER_PX)
            };
            self.set_focus_left_slideout(left_next, cx);

            let right_next = if self.focus_right_slideout.open {
                x >= viewport.width - px(SIDEBAR_WIDTH_PX)
            } else {
                x >= viewport.width - px(EDGE_TRIGGER_PX)
            };
            self.set_focus_right_slideout(right_next, cx);
            return;
        }

        if self.outline_hover_open && !self.outline_pinned {
            let left_offset = if self.left_sidebar.is_rendered() {
                px(SIDEBAR_WIDTH_PX)
            } else {
                px(0.0)
            };
            if x > left_offset + px(260.0) || x < left_offset {
                self.outline_hover_open = false;
                cx.notify();
            }
        }
    }

    fn render_titlebar(&self, palette: &ResolvedPalette) -> impl IntoElement {
        if self.focus_mode {
            return div()
                .id("focus-titlebar-spacer")
                .test_support()
                .h(px(TITLEBAR_HEIGHT_PX))
                .w_full()
                .flex_shrink_0()
                .bg(palette.bg_editor)
                .into_any_element();
        }

        let path_text = self.titlebar_path_text();
        let save_text = if self.connecting.is_some() {
            STATUS_CONNECTING
        } else if self.saving {
            "保存中"
        } else {
            "已保存"
        };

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
            .bg(palette.bg_surface)
            .border_b_1()
            .border_color(palette.border)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .h_full()
                    .child({
                        #[cfg(target_os = "macos")]
                        {
                            div()
                                .id("titlebar-traffic-lights-safe-area")
                                .test_support()
                                .w(px(76.0))
                                .h_full()
                                .flex_shrink_0()
                        }
                        #[cfg(not(target_os = "macos"))]
                        {
                            div().w(px(12.0)).h_full().flex_shrink_0()
                        }
                    })
                    .when(!cfg!(target_os = "macos"), |row| {
                        row.child(
                            div()
                                .id("titlebar-menu-bar")
                                .h_full()
                                .flex_shrink_0()
                                .w(px(TITLEBAR_MENU_WIDTH_PX))
                                .mr(px(8.0))
                                .child(self.menu_bar.clone()),
                        )
                    })
                    .child(
                        div()
                            .id("titlebar-path")
                            .test_support()
                            .aria_label(path_text.clone())
                            .text_color(palette.text)
                            .child(path_text),
                    ),
            )
            .child(
                div()
                    .id("titlebar-save-status")
                    .test_support()
                    .aria_label(save_text)
                    .pr(px(12.0))
                    .text_color(palette.text_muted)
                    .child(save_text),
            )
            .into_any_element()
    }

    /// Bar below the title bar shown when the ssh connection is gone. Same look as the
    /// external conflict bar.
    fn render_dropped_bar(
        &self,
        palette: &ResolvedPalette,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        div()
            .id("remote-dropped-bar")
            .test_support()
            .w_full()
            .flex_shrink_0()
            .px(px(14.0))
            .py(px(7.0))
            .bg(palette.bg_overlay)
            .border_b_1()
            .border_color(palette.alert_warning)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .text_size(px(12.0))
            .child(
                div()
                    .id("remote-dropped-label")
                    .test_support()
                    .aria_label(DROPPED_LABEL)
                    .text_color(palette.text)
                    .child(DROPPED_LABEL),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("remote-reconnect-btn")
                            .role(Role::Button)
                            .test_support()
                            .aria_label(DROPPED_RECONNECT)
                            .cursor_pointer()
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(palette.accent)
                            .text_color(palette.bg_editor)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reconnect_remote(cx);
                            }))
                            .child(DROPPED_RECONNECT),
                    )
                    .child(
                        div()
                            .id("remote-dropped-close-btn")
                            .role(Role::Button)
                            .test_support()
                            .aria_label(DROPPED_CLOSE)
                            .cursor_pointer()
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(palette.border)
                            .bg(palette.bg_surface)
                            .text_color(palette.text)
                            .hover(|s| s.bg(palette.bg_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dismiss_dropped_bar(cx);
                            }))
                            .child(DROPPED_CLOSE),
                    ),
            )
            .into_any_element()
    }

    fn render_left_sidebar_inner(
        &self,
        palette: &ResolvedPalette,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        if self.selected_folder.is_none() {
            return div()
                .w(px(SIDEBAR_WIDTH_PX))
                .h_full()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .bg(palette.bg_surface)
                .border_r_1()
                .border_color(palette.border)
                .child(
                    ui::panel_header(palette).child(
                        div()
                            .id("left-sidebar-header")
                            .test_support()
                            .aria_label("文章")
                            .text_size(px(13.0))
                            .text_color(palette.text)
                            .child("文章"),
                    ),
                )
                .child(
                    div()
                        .flex_1()
                        .px(px(ui::PANEL_PX))
                        .py(px(16.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("left-sidebar-empty")
                                .test_support()
                                .aria_label("尚未打开文件夹")
                                .pb(px(4.0))
                                .text_size(px(12.0))
                                .text_color(palette.text_muted)
                                .child("尚未打开文件夹"),
                        )
                        .child(
                            ui::button("open-folder-button", "打开文件夹", ButtonKind::Primary, palette)
                                .w_full()
                                .h(px(28.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.trigger_open_folder(cx);
                                })),
                        )
                        .child(
                            ui::button(
                                "connect-remote-button",
                                "连接远程主机",
                                ButtonKind::Secondary,
                                palette,
                            )
                            .w_full()
                            .h(px(28.0))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_connect_remote(window, cx);
                            })),
                        ),
                )
                .into_any_element();
        }

        let groups = self.filtered_grouped_articles();
        render_left_sidebar_opened(
            self.draft_filter,
            self.tag_filter.as_deref(),
            &self.all_tags,
            self.sort_mode,
            &groups,
            self.current_article_rel_path.as_deref(),
            palette,
            |this, window, cx| {
                this.create_new_article(Some(window), cx);
            },
            |this, _, cx| {
                this.trigger_open_folder(cx);
            },
            |this, filter, _, cx| {
                this.draft_filter = filter;
                cx.notify();
            },
            |this, _, cx| {
                this.sort_mode = match this.sort_mode {
                    ArticleSortMode::PublishTime => ArticleSortMode::ModifiedTime,
                    ArticleSortMode::ModifiedTime => ArticleSortMode::PublishTime,
                };
                cx.notify();
            },
            |this, tag, _, cx| {
                this.tag_filter = tag;
                cx.notify();
            },
            |this, rel, window, cx| {
                this.open_article(&rel, Some(window), cx);
            },
            cx,
        )
        .into_any_element()
    }

    fn render_right_sidebar_inner(
        &self,
        palette: &ResolvedPalette,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let has_active_article = self.current_article_rel_path.is_some();
        let storage_mode = self.backend.storage_mode();
        let diff_active = self.editor.read(cx).is_version_diff_active();
        let s3_configured = to_s3_settings(&self.settings.s3).is_configured();
        let article_images = self.collect_article_remote_images(cx);

        render_right_sidebar_content(
            self.right_sidebar_tab,
            has_active_article,
            storage_mode,
            &self.timeline_sections,
            self.previewing_version_id.as_deref(),
            diff_active,
            self.tag_prompt_open,
            &self.tag_name_input,
            self.git_prompt_open,
            &self.git_commit_input,
            self.prompt_error.as_deref(),
            RightSidebarS3Data {
                s3_configured,
                items: &self.s3_items,
                article_images: &article_images,
            },
            palette,
            RightSidebarCallbacks {
                on_select_tab: Box::new(|this: &mut Self, tab, _, cx| {
                    this.set_right_sidebar_tab(tab, cx);
                }),
                on_open_tag_prompt: Box::new(|this, window, cx| {
                    this.open_tag_prompt(window, cx);
                }),
                on_confirm_tag: Box::new(|this, window, cx| {
                    let name = this.tag_name_input.read(cx).value().to_string();
                    if let Err(err) = this.tag_current_article(&name, Some(window), cx) {
                        this.prompt_error = Some(err.to_string());
                        cx.notify();
                    }
                }),
                on_cancel_prompts: Box::new(|this, window, cx| {
                    this.tag_prompt_open = false;
                    this.git_prompt_open = false;
                    this.prompt_error = None;
                    this.restore_main_focus(window, cx);
                    cx.notify();
                }),
                on_open_git_prompt: Box::new(|this, window, cx| {
                    this.open_git_commit_prompt(window, cx);
                }),
                on_confirm_git: Box::new(|this, window, cx| {
                    let msg = this.git_commit_input.read(cx).value().to_string();
                    let msg_opt = if msg.trim().is_empty() {
                        None
                    } else {
                        Some(msg.as_str())
                    };
                    if let Err(err) = this.commit_current_article_to_git(msg_opt, Some(window), cx)
                    {
                        this.prompt_error = Some(err.to_string());
                        cx.notify();
                    }
                }),
                on_preview_version: Box::new(|this, entry, _, cx| {
                    this.preview_version(&entry, cx);
                }),
                on_restore_version: Box::new(|this, window, cx| {
                    this.restore_previewed_version(Some(window), cx);
                }),
                on_exit_diff: Box::new(|this, window, cx| {
                    this.previewing_version_id = None;
                    this.editor.update(cx, |ed, cx| ed.exit_version_diff(cx));
                    this.restore_main_focus(window, cx);
                    cx.notify();
                }),
                on_open_s3_settings: Box::new(|this, window, cx| {
                    this.open_settings_at(SettingsCategory::S3, window, cx);
                }),
                on_pick_s3_upload: Box::new(|this, _, cx| {
                    this.trigger_s3_pick_upload(cx);
                }),
                on_drop_s3_paths: Box::new(|this, paths, _, cx| {
                    this.upload_paths_to_s3(paths, cx);
                }),
                on_retry_all_s3: Box::new(|this, _, cx| {
                    this.retry_all_s3_items(cx);
                }),
                on_insert_s3_item: Box::new(|this, idx, window, cx| {
                    this.insert_s3_url_into_article(idx, Some(window), cx);
                }),
                on_copy_url: Box::new(|this, url, _, cx| {
                    this.copy_url_to_clipboard(url, cx);
                }),
                on_retry_s3_item: Box::new(|this, idx, _, cx| {
                    this.retry_s3_item(idx, cx);
                }),
                on_remove_s3_item: Box::new(|this, idx, _, cx| {
                    this.remove_s3_item(idx, cx);
                }),
                on_jump_to_image: Box::new(|this, byte_offset, window, cx| {
                    this.jump_to_article_image(byte_offset, Some(window), cx);
                }),
            },
            cx,
        )
        .into_any_element()
    }

    fn render_animated_sidebar(
        &self,
        id: &'static str,
        anim_id: &'static str,
        transition: &SidebarTransition,
        inner: impl IntoElement,
    ) -> gpui_kit::AnyElement {
        let base = div()
            .id(id)
            .test_support()
            .h_full()
            .flex_shrink_0()
            .overflow_hidden()
            .child(inner);

        if transition.animating {
            let target_open = transition.open;
            base.with_animation(
                (anim_id, transition.anim_epoch),
                Animation::new(Duration::from_millis(SIDEBAR_TRANSITION_MS))
                    .with_easing(ease_in_out),
                move |el, delta| {
                    let width = if target_open {
                        SIDEBAR_WIDTH_PX * delta
                    } else {
                        SIDEBAR_WIDTH_PX * (1.0 - delta)
                    };
                    el.w(px(width.max(0.0)))
                },
            )
            .into_any_element()
        } else {
            base.w(px(SIDEBAR_WIDTH_PX)).into_any_element()
        }
    }

    fn render_center_area(
        &self,
        palette: &ResolvedPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let container = div()
            .id("editor-area")
            .test_support()
            .relative()
            .flex_1()
            .h_full()
            .min_w_0()
            .bg(palette.bg_editor)
            .overflow_hidden()
            .flex()
            .flex_col();

        if !self.article_selected {
            let is_mac = cfg!(target_os = "macos");
            // `None` opens the command palette.
            let hints: [(&'static str, &'static str, &'static str, Option<CommandId>); 5] = [
                ("新建文章", "Cmd+N", "Ctrl+N", Some(CommandId::NewArticle)),
                ("搜索文章", "Cmd+P", "Ctrl+P", Some(CommandId::SearchArticles)),
                ("命令面板", "Cmd+Shift+P", "Ctrl+Shift+P", None),
                ("专注状态", "Cmd+\\", "Ctrl+\\", Some(CommandId::ToggleFocusMode)),
                ("打开设置", "Cmd+,", "Ctrl+,", Some(CommandId::OpenSettings)),
            ];
            return container
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(280.0))
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        .child(
                            div()
                                .id("empty-article-state")
                                .test_support()
                                .aria_label("选择或新建一篇文章")
                                .text_size(px(15.0))
                                .text_color(palette.text)
                                .child("选择或新建一篇文章"),
                        )
                        .when(self.selected_folder.is_some(), |col| {
                            col.child(div().flex().flex_col().gap(px(2.0)).children(
                                hints.into_iter().enumerate().map(|(ix, (label, mac, other, cmd))| {
                                    div()
                                        .id(("empty-hint", ix))
                                        .role(Role::Button)
                                        .test_support()
                                        .aria_label(label)
                                        .cursor_pointer()
                                        .h(px(30.0))
                                        .px(px(8.0))
                                        .mx(px(-8.0))
                                        .rounded(px(ui::RADIUS))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .text_size(px(13.0))
                                        .text_color(palette.text_muted)
                                        .hover(|s| s.bg(palette.bg_hover).text_color(palette.text))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            match cmd {
                                                Some(cmd) => this.execute_command(cmd, window, cx),
                                                None => this.open_overlay(
                                                    OverlayMode::CommandPalette,
                                                    window,
                                                    cx,
                                                ),
                                            }
                                        }))
                                        .child(label)
                                        .child(ui::kbd(if is_mac { mac } else { other }, palette))
                                }),
                            ))
                        }),
                )
                .into_any_element();
        }

        let ed_read = self.editor.read(cx);
        let is_source_mode = ed_read.is_source_mode();
        let fm_visible_in_editor = ed_read.is_front_matter_visible_in_editor();
        let find_state = ed_read.find_state().clone();
        let headings = ed_read.parsed_document().headings.clone();
        let version_diff_active = ed_read.is_version_diff_active();

        let show_fm_card = self.current_meta.is_some()
            && !is_source_mode
            && !fm_visible_in_editor
            && !version_diff_active;
        let show_return_to_card_bar = self.current_meta.is_some()
            && !is_source_mode
            && fm_visible_in_editor
            && !version_diff_active;

        let conflict_el = if self.external_conflict.is_some() {
            Some(render_conflict_bar(
                palette,
                |this, window, cx| {
                    this.resolve_conflict_reload(Some(window), cx);
                },
                |this, window, cx| {
                    this.resolve_conflict_keep_local(Some(window), cx);
                },
                cx,
            ))
        } else {
            None
        };

        let find_el = if self.find_bar_open {
            Some(render_find_replace_bar(
                &self.find_query_input,
                &self.find_replace_input,
                &find_state,
                palette,
                |this, _, cx| {
                    this.editor.update(cx, |ed, cx| {
                        ed.find_prev(cx);
                    });
                    cx.notify();
                },
                |this, _, cx| {
                    this.editor.update(cx, |ed, cx| {
                        ed.find_next(cx);
                    });
                    cx.notify();
                },
                |this, _, cx| {
                    this.editor.update(cx, |ed, cx| {
                        ed.replace_current(cx);
                    });
                    cx.notify();
                },
                |this, _, cx| {
                    this.editor.update(cx, |ed, cx| {
                        ed.replace_all(cx);
                    });
                    cx.notify();
                },
                |this, _, cx| {
                    this.editor.update(cx, |ed, cx| {
                        let next = !ed.find_state().case_sensitive;
                        ed.set_find_case_sensitive(next, cx);
                    });
                    cx.notify();
                },
                |this, window, cx| {
                    this.close_find_bar(window, cx);
                },
                cx,
            ))
        } else {
            None
        };

        let fm_card_el = if show_fm_card && let Some(ref meta) = self.current_meta {
            Some(self.fm_card.render(
                meta,
                &self.all_tags,
                &self.all_categories,
                self.focus_mode,
                palette,
                FrontMatterCardCallbacks {
                    on_edits: Box::new(|this: &mut Self, edits, window, cx| {
                        let _ = window;
                        this.apply_front_matter_edit(edits, cx);
                    }),
                    on_toggle_source: Box::new(|this, window, cx| {
                        this.editor.update(cx, |ed, cx| {
                            ed.set_front_matter_visible_in_editor(true, cx);
                        });
                        window.focus(&this.editor.focus_handle(cx), cx);
                        cx.notify();
                    }),
                },
                |this, _, cx| {
                    this.fm_card.details_expanded = !this.fm_card.details_expanded;
                    cx.notify();
                },
                |this, _, cx| {
                    this.fm_card.extra_expanded = !this.fm_card.extra_expanded;
                    cx.notify();
                },
                |this, _, cx| {
                    this.fm_card.date_picker_open = !this.fm_card.date_picker_open;
                    cx.notify();
                },
                |this, delta, _, cx| {
                    let mut m = this.fm_card.picker_month as i32 + delta;
                    let mut y = this.fm_card.picker_year as i32;
                    while m < 1 {
                        m += 12;
                        y -= 1;
                    }
                    while m > 12 {
                        m -= 12;
                        y += 1;
                    }
                    this.fm_card.picker_year = y as i16;
                    this.fm_card.picker_month = m as i8;
                    cx.notify();
                },
                |this, tag, window, cx| {
                    this.add_tag_value(tag, Some(window), cx);
                },
                |this, cat, window, cx| {
                    this.add_category_value(cat, Some(window), cx);
                },
                cx,
            ))
        } else {
            None
        };

        let return_card_el = if show_return_to_card_bar {
            Some(
                div()
                    .id("fm-source-banner")
                    .w_full()
                    .px(px(32.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(palette.border.alpha(0.6))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_size(px(12.0))
                    .child(
                        div()
                            .text_color(palette.text_muted)
                            .child("正在编辑 Front Matter 源码"),
                    )
                    .child(
                        ui::button("fm-toggle-card-btn", "信息卡片", ButtonKind::Secondary, palette)
                            .aria_label("返回信息卡片")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.editor.update(cx, |ed, cx| {
                                    ed.set_front_matter_visible_in_editor(false, cx);
                                });
                                let doc = this.editor.read(cx).text();
                                if let (Some(folder), Some(rel)) =
                                    (&this.selected_folder, &this.current_article_rel_path)
                                {
                                    let meta = compute_article_meta(&folder.join(rel), &doc);
                                    this.current_meta = Some(meta.clone());
                                    let extra = this.fm_card.sync_from_meta(&meta, window, cx);
                                    this.rebuild_extra_subscriptions(&extra, cx);
                                }
                                cx.notify();
                            })),
                    ),
            )
        } else {
            None
        };

        let outline_visible = self.is_outline_visible();
        let outline_el = if outline_visible {
            Some(render_outline_popover(
                &headings,
                palette,
                |this, offset, window, cx| {
                    this.editor.update(cx, |ed, cx| {
                        ed.scroll_to_byte(offset, cx);
                    });
                    this.outline_hover_open = false;
                    window.focus(&this.editor.focus_handle(cx), cx);
                    cx.notify();
                },
                |this, _, cx| {
                    this.outline_pinned = false;
                    this.outline_hover_open = false;
                    cx.notify();
                },
                cx,
            ))
        } else {
            None
        };

        container
            .when_some(conflict_el, |c, bar| c.child(bar))
            .when_some(find_el, |c, bar| c.child(bar))
            .when_some(fm_card_el, |c, card| c.child(card))
            .when_some(return_card_el, |c, bar| c.child(bar))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .child(self.editor.clone())
                    .when(!self.focus_mode, |wrap| {
                        wrap.child(
                            div()
                                .id("editor-outline-hover-zone")
                                .test_support()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(px(14.0))
                                .on_mouse_move(cx.listener(|this, _, _, cx| {
                                    if !this.outline_hover_open {
                                        this.outline_hover_open = true;
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .when(!headings.is_empty(), |wrap| {
                        wrap.child(
                            ui::toggle_button("outline-toggle-btn", "大纲", self.outline_pinned, palette)
                                .absolute()
                                .top(px(8.0))
                                .left(px(8.0))
                                .h(px(ui::CHIP_H))
                                .px(px(6.0))
                                .text_size(px(11.0))
                                .when(!self.outline_pinned, |el| {
                                    el.border_color(gpui_kit::transparent_black())
                                        .bg(palette.bg_editor.alpha(0.9))
                                        .text_color(palette.text_muted)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_outline(cx);
                                }))
                        )
                    })
                    .when_some(outline_el, |wrap, pop| wrap.child(pop)),
            )
            .into_any_element()
    }

    fn render_statusbar(&self, palette: &ResolvedPalette, cx: &App) -> impl IntoElement {
        let count_text = format!("{} 字", self.char_count);
        let is_draft = self.current_meta.as_ref().is_none_or(|m| m.draft);
        let draft_label = if is_draft { "草稿" } else { "已发布" };
        let editor = self.editor.read(cx);
        let unmarked_count = editor.unmarked_change_count();
        let unmarked_label = format!("未标记改动 {unmarked_count} 处");
        let selected = editor.selection_char_count();
        let minutes = editor.reading_minutes();
        let reading_label = (self.article_selected && minutes > 0)
            .then(|| format!("约 {minutes} 分钟读完"));
        let selection_label = (selected > 0).then(|| format!("选中 {selected} 字"));

        div()
            .id("status-bar")
            .test_support()
            .h(px(STATUSBAR_HEIGHT_PX))
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px(px(12.0))
            .bg(palette.bg_surface)
            .border_t_1()
            .border_color(palette.border)
            .text_color(palette.text_muted)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("status-word-count")
                            .test_support()
                            .aria_label(count_text.clone())
                            .child(count_text),
                    )
                    .when_some(selection_label, |row, label| {
                        row.child(ui::vrule(palette).h(px(12.0))).child(
                            div()
                                .id("status-selection-count")
                                .test_support()
                                .aria_label(label.clone())
                                .text_color(palette.text)
                                .child(label),
                        )
                    })
                    .when_some(reading_label, |row, label| {
                        row.child(ui::vrule(palette).h(px(12.0))).child(
                            div()
                                .id("status-reading-time")
                                .test_support()
                                .aria_label(label.clone())
                                .child(label),
                        )
                    })
                    .when_some(self.status_notice.clone(), |row, msg| {
                        row.child(
                            div()
                                .id("status-notice")
                                .test_support()
                                .aria_label(msg.clone())
                                .text_color(palette.accent)
                                .child(msg),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("status-draft")
                            .test_support()
                            .aria_label(draft_label)
                            .child(draft_label),
                    )
                    .child(
                        div()
                            .id("status-divider")
                            .test_support()
                            .w(px(1.0))
                            .h(px(12.0))
                            .bg(palette.border),
                    )
                    .child(
                        div()
                            .id("status-unmarked-changes")
                            .test_support()
                            .aria_label(unmarked_label.clone())
                            .child(unmarked_label),
                    ),
            )
    }
}

impl Focusable for NaoiApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for NaoiApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_menus(cx);
        if self.pending_fm_sync {
            self.pending_fm_sync = false;
            if let Some(meta) = self.current_meta.clone() {
                let extra = self.fm_card.sync_from_meta(&meta, window, cx);
                if self.pending_extra_subs_refresh {
                    self.pending_extra_subs_refresh = false;
                    self.rebuild_extra_subscriptions(&extra, cx);
                }
            }
        }

        if let Some(target) = self.pending_focus.take() {
            match target {
                PendingFocusTarget::Editor => window.focus(&self.editor.focus_handle(cx), cx),
                PendingFocusTarget::TitleInput => {
                    window.focus(&self.fm_card.title_input.focus_handle(cx), cx)
                }
            }
        }

        if let Some((host, folder)) = self.connect_dialog_fill.take() {
            let error = self.connect_dialog.error.take();
            let needs_password = self.connect_dialog.password_needed;
            self.connect_dialog.open_with(&host, &folder, window, cx);
            self.connect_dialog.error = error;
            self.connect_dialog.password_needed = needs_password;
        }
        if self.pending_password_focus && self.connect_dialog.password_needed {
            self.pending_password_focus = false;
            self.connect_dialog
                .password_input
                .update(cx, |s, cx| s.focus(window, cx));
        }

        if self.find_bar_open && !self.editor.read(cx).find_state().open {
            self.find_bar_open = false;
        }

        let articles = self.workspace_articles().to_vec();
        self.overlay.sync_filter_if_needed(&articles, cx);

        let latest_count = self.editor.read(cx).char_count();
        if latest_count != self.char_count {
            self.char_count = latest_count;
            self.focus_idle_word_count_visible = false;
        }

        let palette = self.theme.palette();
        let is_mac = cx.platform_info().os == OperatingSystem::Mac;
        let ui_font = build_ui_font(&self.theme, &palette);
        let titlebar_height = px(TITLEBAR_HEIGHT_PX);
        let has_folder = self.selected_folder.is_some();

        let overlay_el = self.overlay.render(
            &palette,
            is_mac,
            has_folder,
            Self::close_overlay,
            Self::execute_command,
            |this, rel, window, cx| {
                this.close_overlay(window, cx);
                this.open_article(&rel, Some(window), cx);
            },
            cx,
        );

        let connect_el = self.connect_dialog.render(
            &palette,
            &self.state.recent,
            Self::close_connect_dialog,
            Self::submit_connect_dialog,
            Self::pick_recent_connect,
            Self::toggle_remember_password,
            Self::forget_connect_password,
            cx,
        );

        let dropped_el = if self.remote_dropped && !self.dropped_dismissed && !self.focus_mode {
            Some(self.render_dropped_bar(&palette, cx))
        } else {
            None
        };

        let settings_el = self.settings_modal.render(
            &palette,
            Self::close_settings,
            Self::save_settings_from_modal,
            |this, mutate, cx| {
                mutate(&mut this.settings_modal);
                cx.notify();
            },
            Self::select_settings_category,
            cx,
        );

        let focus_idle_el = if self.focus_mode && self.focus_idle_word_count_visible {
            let text = format!("{} 字", self.char_count);
            Some(
                div()
                    .id("focus-idle-word-count")
                    .test_support()
                    .aria_label(text.clone())
                    .absolute()
                    .bottom(px(16.0))
                    .right(px(20.0))
                    .text_color(palette.text_muted)
                    .child(text)
                    .with_animation(
                        ("focus-idle-fade", self.focus_idle_fade_epoch),
                        Animation::new(Duration::from_millis(FOCUS_IDLE_FADE_MS))
                            .with_easing(ease_in_out),
                        |el, delta| el.opacity(delta),
                    ),
            )
        } else {
            None
        };

        div()
            .id("naoi-workspace")
            .test_support()
            .key_context(WORKSPACE_KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(palette.bg_editor)
            .font(ui_font)
            .text_size(px(palette.ui_font_size_px))
            .text_color(palette.text)
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_action(cx.listener(|this, _: &actions::ToggleFocusMode, _, cx| {
                this.toggle_focus_mode(cx);
            }))
            .on_action(cx.listener(|this, _: &actions::CheckForUpdates, window, cx| {
                this.check_for_updates(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::About, window, cx| {
                this.show_about(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::OpenFolder, _, cx| {
                this.trigger_open_folder(cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ConnectRemote, window, cx| {
                this.open_connect_remote(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::DisconnectRemote, _, cx| {
                this.disconnect_remote(cx);
            }))
            .on_action(cx.listener(|this, action: &actions::OpenRecent, window, cx| {
                this.open_recent(action.index, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::CloseWindow, window, cx| {
                this.close_window(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::Quit, _, cx| {
                this.quit_app(cx);
            }))
            .on_action(cx.listener(|_, _: &actions::HideApp, _, cx| cx.hide()))
            .on_action(cx.listener(|_, _: &actions::HideOtherApps, _, cx| cx.hide_other_apps()))
            .on_action(cx.listener(|_, _: &actions::ShowAllApps, _, cx| cx.unhide_other_apps()))
            .on_action(cx.listener(|_, _: &actions::MinimizeWindow, window, _| {
                window.minimize_window();
            }))
            .on_action(cx.listener(|_, _: &actions::ZoomWindow, window, _| {
                window.zoom_window();
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleVersionPanel, _, cx| {
                this.toggle_versions_panel(cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleS3Panel, window, cx| {
                this.execute_command(CommandId::ToggleS3Panel, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleParagraphFocus, window, cx| {
                this.execute_command(CommandId::ToggleParagraphFocus, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleTypewriterMode, window, cx| {
                this.execute_command(CommandId::ToggleTypewriterMode, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleOutline, window, cx| {
                this.execute_command(CommandId::ToggleOutline, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::InsertMathBlock, window, cx| {
                this.run_format(FormatCommand::MathBlock, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::InsertFootnote, window, cx| {
                this.run_format(FormatCommand::Footnote, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::InsertHorizontalRule, window, cx| {
                this.run_format(FormatCommand::HorizontalRule, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ZoomInEditor, _window, cx| {
                this.zoom_editor(Some(1.0), cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ZoomOutEditor, _window, cx| {
                this.zoom_editor(Some(-1.0), cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ResetEditorZoom, _window, cx| {
                this.zoom_editor(None, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ExportHtml, window, cx| {
                this.execute_command(CommandId::ExportHtml, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::CopyRichText, window, cx| {
                this.execute_command(CommandId::CopyRichText, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::CommitToGit, window, cx| {
                this.execute_command(CommandId::CommitToGit, window, cx);
            }))
            .on_action(cx.listener(|_, _: &actions::OpenProjectHome, _, cx| {
                cx.open_url(PROJECT_HOME_URL);
            }))
            .on_action(cx.listener(|_, _: &actions::ReportIssue, _, cx| {
                cx.open_url(ISSUES_URL);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleLeftSidebar, _, cx| {
                this.toggle_left_sidebar(cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleRightSidebar, _, cx| {
                this.toggle_right_sidebar(cx);
            }))
            .on_action(cx.listener(|this, _: &actions::OpenCommandPalette, window, cx| {
                this.open_overlay(OverlayMode::CommandPalette, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::OpenArticleSearch, window, cx| {
                this.open_overlay(OverlayMode::ArticleSearch, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleSourceMode, _, cx| {
                this.toggle_source_mode(cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleTheme, _, cx| {
                this.toggle_theme(cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleEmptyArticleState, window, cx| {
                this.toggle_empty_article_state(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::NewArticle, window, cx| {
                this.create_new_article(Some(window), cx);
            }))
            .on_action(cx.listener(|this, _: &actions::TagVersion, window, cx| {
                this.open_tag_prompt(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::OpenFindReplace, window, cx| {
                this.open_find_bar(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::OpenSettings, window, cx| {
                this.open_settings(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::CloseFindReplace, window, cx| {
                this.close_find_bar(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::CloseSettings, window, cx| {
                this.close_settings(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::CloseConnectDialog, window, cx| {
                this.close_connect_dialog(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::CancelInlinePrompt, window, cx| {
                this.tag_prompt_open = false;
                this.git_prompt_open = false;
                this.prompt_error = None;
                this.restore_main_focus(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::HandleEscape, window, cx| {
                if this.connect_dialog.open {
                    this.close_connect_dialog(window, cx);
                } else if this.settings_modal.open {
                    this.close_settings(window, cx);
                } else if this.overlay.is_open() {
                    this.close_overlay(window, cx);
                } else if this.find_bar_open {
                    this.close_find_bar(window, cx);
                } else if this.tag_prompt_open || this.git_prompt_open {
                    this.tag_prompt_open = false;
                    this.git_prompt_open = false;
                    this.prompt_error = None;
                    this.restore_main_focus(window, cx);
                    cx.notify();
                } else if this.editor.read(cx).is_version_diff_active() {
                    this.previewing_version_id = None;
                    this.editor.update(cx, |ed, cx| ed.exit_version_diff(cx));
                    cx.notify();
                } else if this.outline_pinned || this.outline_hover_open {
                    this.outline_pinned = false;
                    this.outline_hover_open = false;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &actions::OverlaySelectUp, _, cx| {
                if this.overlay.is_open() {
                    let articles = this.workspace_articles().to_vec();
                    this.overlay.sync_filter_if_needed(&articles, cx);
                    this.overlay.move_selection(-1);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &actions::OverlaySelectDown, _, cx| {
                if this.overlay.is_open() {
                    let articles = this.workspace_articles().to_vec();
                    this.overlay.sync_filter_if_needed(&articles, cx);
                    this.overlay.move_selection(1);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &actions::OverlayConfirm, window, cx| {
                let articles = this.workspace_articles().to_vec();
                this.overlay.sync_filter_if_needed(&articles, cx);
                match this.overlay.mode {
                    Some(OverlayMode::CommandPalette) => {
                        if let Some(cmd) = this.overlay.selected_command() {
                            this.execute_command(cmd, window, cx);
                        }
                    }
                    Some(OverlayMode::ArticleSearch) => {
                        if let Some(rel) = this.overlay.selected_article_rel_path() {
                            this.close_overlay(window, cx);
                            this.open_article(&rel, Some(window), cx);
                        }
                    }
                    None => {}
                }
            }))
            .on_action(cx.listener(|this, _: &actions::OverlayCancel, window, cx| {
                this.close_overlay(window, cx);
            }))
            .child(self.render_titlebar(&palette))
            .when_some(dropped_el, |root, bar| root.child(bar))
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .when(!self.focus_mode && self.left_sidebar.is_rendered(), |row| {
                        let inner = self.render_left_sidebar_inner(&palette, cx);
                        row.child(self.render_animated_sidebar(
                            "left-sidebar",
                            "left-sidebar-anim",
                            &self.left_sidebar,
                            inner,
                        ))
                    })
                    .child(self.render_center_area(&palette, cx))
                    .when(!self.focus_mode && self.right_sidebar.is_rendered(), |row| {
                        let inner = self.render_right_sidebar_inner(&palette, cx);
                        row.child(self.render_animated_sidebar(
                            "right-sidebar",
                            "right-sidebar-anim",
                            &self.right_sidebar,
                            inner,
                        ))
                    }),
            )
            .when(!self.focus_mode, |root| root.child(self.render_statusbar(&palette, cx)))
            .when(self.focus_mode, |root| {
                root.child(
                    div()
                        .id("focus-left-edge-zone")
                        .test_support()
                        .absolute()
                        .left_0()
                        .top(titlebar_height)
                        .bottom_0()
                        .w(px(EDGE_TRIGGER_PX)),
                )
                .child(
                    div()
                        .id("focus-right-edge-zone")
                        .test_support()
                        .absolute()
                        .right_0()
                        .top(titlebar_height)
                        .bottom_0()
                        .w(px(EDGE_TRIGGER_PX)),
                )
            })
            .when(
                self.focus_mode && self.focus_left_slideout.is_rendered(),
                |root| {
                    let inner = self.render_left_sidebar_inner(&palette, cx);
                    root.child(
                        div()
                            .absolute()
                            .left_0()
                            .top(titlebar_height)
                            .bottom_0()
                            .child(self.render_animated_sidebar(
                                "focus-left-sidebar",
                                "focus-left-sidebar-anim",
                                &self.focus_left_slideout,
                                inner,
                            )),
                    )
                },
            )
            .when(
                self.focus_mode && self.focus_right_slideout.is_rendered(),
                |root| {
                    let inner = self.render_right_sidebar_inner(&palette, cx);
                    root.child(
                        div()
                            .absolute()
                            .right_0()
                            .top(titlebar_height)
                            .bottom_0()
                            .child(self.render_animated_sidebar(
                                "focus-right-sidebar",
                                "focus-right-sidebar-anim",
                                &self.focus_right_slideout,
                                inner,
                            )),
                    )
                },
            )
            .when_some(focus_idle_el, |root, idle| root.child(idle))
            .when_some(overlay_el, |root, overlay| root.child(overlay))
            .when_some(connect_el, |root, dialog| root.child(dialog))
            .when_some(settings_el, |root, modal| root.child(modal))
            .into_any_element()
    }
}

const STATUS_NOTICE_TTL: Duration = Duration::from_secs(4);
const EDITOR_FONT_MIN_PX: f32 = 12.0;
const EDITOR_FONT_MAX_PX: f32 = 28.0;

fn editor_style_for(palette: &ResolvedPalette, focus_mode: bool, font_size: Option<f32>) -> EditorStyle {
    let mut style = EditorStyle::from_palette(palette, focus_mode);
    if let Some(size) = font_size {
        style.font_size_px = size.clamp(EDITOR_FONT_MIN_PX, EDITOR_FONT_MAX_PX);
    }
    style
}

fn build_ui_font(theme: &NaoiTheme, palette: &ResolvedPalette) -> Font {
    let mut f = font(palette.ui_font_family.clone());
    if !theme.typography.cjk_fallback_fonts.is_empty() {
        f.fallbacks = Some(FontFallbacks::from_fonts(
            theme.typography.cjk_fallback_fonts.clone(),
        ));
    }
    f
}

fn to_s3_settings(cfg: &S3Config) -> S3CrateSettings {
    S3CrateSettings {
        endpoint: cfg.endpoint.clone(),
        region: cfg.region.clone(),
        bucket: cfg.bucket.clone(),
        public_url_prefix: cfg.public_url_prefix.clone(),
        path_style: cfg.path_style,
        compress_webp: cfg.compress_webp,
        max_edge_px: cfg.max_edge_px,
        key_template: cfg.key_template.clone(),
    }
}

/// Creates ssh connections for the app. Replaced in tests.
pub type Connector =
    Arc<dyn Fn(ConnectOptions) -> anyhow::Result<Arc<dyn RemoteTransport>> + Send + Sync>;

fn default_connector() -> Connector {
    Arc::new(|opts| {
        let client = RemoteClient::connect(opts)?;
        Ok(Arc::new(client) as Arc<dyn RemoteTransport>)
    })
}

/// A connection attempt that has not answered yet.
struct PendingConnect {
    target: String,
    folder: String,
    restore: Option<(Option<String>, usize, f32)>,
}

/// Front matter and file name for a new article, from the text and names of recent ones.
pub(crate) fn build_new_article_draft(
    recent_loaded: &[(String, Option<String>)],
    title: &str,
) -> naoi_md::NewArticleDraft {
    let recent_refs: Vec<(&str, Option<&str>)> = recent_loaded
        .iter()
        .map(|(txt, fname)| (txt.as_str(), fname.as_deref()))
        .collect();

    let now = ZonedDateTime::now();
    let now_str = if recent_refs.is_empty() {
        format!("{:04}-{:02}-{:02}", now.year(), now.month(), now.day())
    } else {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            now.year(),
            now.month(),
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        )
    };

    let clean_title = if title.trim().is_empty() {
        "新文章"
    } else {
        title.trim()
    };
    scaffold_new_article_with_filenames(&recent_refs, clean_title, &now_str)
}

fn compute_article_meta(abs_path: &Path, content: &str) -> ArticleMeta {
    let modified = fs::metadata(abs_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .map(system_time_to_epoch_secs);
    compute_article_meta_at(abs_path, content, modified)
}

fn compute_article_meta_at(
    abs_path: &Path,
    content: &str,
    modified_epoch_secs: Option<i64>,
) -> ArticleMeta {
    let file_name = abs_path.file_name().and_then(|s| s.to_str());
    let modified_str = modified_epoch_secs.map(format_epoch_datetime);
    let mut meta = extract_meta(
        content,
        &ExtractContext {
            file_name,
            modified_time: modified_str.as_deref(),
        },
    );
    if meta.title.is_none()
        && let Some(stem) = abs_path.file_stem().and_then(|s| s.to_str())
    {
        meta.title = Some(stem.to_string());
        meta.title_source = Some(TitleSource::Filename);
    }
    if meta.date.is_none()
        && let Some(mtime) = modified_str
    {
        meta.date = Some(mtime);
        meta.date_source = Some(DateSource::ModifiedTime);
    }
    meta
}

fn unique_filename_in_folder(folder: &Path, candidate: &str) -> String {
    unique_name_by(candidate, |name| folder.join(name).exists())
}

/// `candidate`, or `candidate` with `-2`, `-3`, ... before the extension until `exists` is false.
pub(crate) fn unique_name_by(candidate: &str, exists: impl Fn(&str) -> bool) -> String {
    if !exists(candidate) {
        return candidate.to_string();
    }
    let stem = candidate.strip_suffix(".md").unwrap_or(candidate);
    let mut n = 2usize;
    loop {
        let next = format!("{stem}-{n}.md");
        if !exists(&next) {
            return next;
        }
        n += 1;
    }
}

fn current_epoch_secs() -> i64 {
    system_time_to_epoch_secs(SystemTime::now())
}

fn current_epoch_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

fn system_time_to_epoch_secs(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(err) => -(err.duration().as_secs() as i64),
    }
}

fn format_epoch_datetime(epoch_secs: i64) -> String {
    match Timestamp::from_second(epoch_secs) {
        Ok(ts) => {
            let zdt = ts.to_zoned_datetime(TimeZone::system());
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                zdt.year(),
                zdt.month(),
                zdt.day(),
                zdt.hour(),
                zdt.minute(),
                zdt.second()
            )
        }
        Err(_) => "1970-01-01 00:00:00".to_string(),
    }
}

fn supported_image_ext(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" => Some(ext),
        _ => None,
    }
}

fn extract_file_name_from_pending(item: &PendingUpload) -> String {
    if let Some(rest) = item.placeholder_token.strip_prefix("naoi-panel://")
        && let Some((_, name)) = rest.split_once('/')
        && !name.is_empty()
    {
        return name.to_string();
    }
    if item.placeholder_token.starts_with("naoi-upload://") {
        if let Some(name) = Path::new(&item.object_key)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
        {
            return name.to_string();
        }
        return "粘贴图片.png".to_string();
    }
    Path::new(&item.object_key)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("图片")
        .to_string()
}

fn remote_image_label(alt: &str, src: &str) -> String {
    let trimmed = alt.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    let without_query = src.split(['?', '#']).next().unwrap_or(src);
    if let Some(seg) = without_query.rsplit('/').next().filter(|s| !s.is_empty()) {
        return seg.to_string();
    }
    "远程图片".to_string()
}
