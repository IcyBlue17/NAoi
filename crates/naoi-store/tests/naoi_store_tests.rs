use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use gix::date::parse::TimeBuf;
use gix::object::tree::EntryKind;
use naoi_md::{DateSource, TitleSource};
use naoi_store::{
    AppDirs, AppSettings, AppState, ArticleQuery, DraftFilter, IgnoreMatcher, ImageMode, PortForwardSetting, RemoteHostSettings, S3Config,
    SNAPSHOT_REF, SelfSaveTracker, SnapshotTrigger, StorageMode, TAG_REF_PREFIX, ThemeSetting,
    TimelineGroup, VersionKind, VersionStore, WorkspaceEvent, WorkspaceWatcher, atomic_write,
    collect_categories, collect_tags, filter_articles, folder_hash, group_articles_by_month,
    load_cached_index, load_settings, load_state, read_article_prefix, sanitize_article_tag_id,
    save_settings, save_state, scan_workspace, validate_tag_name,
};
use tempfile::tempdir;

fn make_git_repo_with_initial_commit(dir: &Path) -> gix::Repository {
    let repo = gix::init(dir).expect("gix init should succeed");
    let readme = dir.join("README.md");
    fs::write(&readme, "# Blog\n").expect("write README");

    let blob_id = repo.write_blob(b"# Blog\n").expect("write blob").detach();
    let mut editor = repo
        .edit_tree(repo.empty_tree().id)
        .expect("edit empty tree");
    editor
        .upsert("README.md", EntryKind::Blob, blob_id)
        .expect("upsert README");
    let tree_id = editor.write().expect("write tree").detach();

    let sig = gix::actor::Signature {
        name: "Test Author".into(),
        email: "test@example.com".into(),
        time: gix::date::Time {
            seconds: 1_700_000_000,
            offset: 0,
        },
    };
    let mut tbuf = TimeBuf::default();
    let sig_ref = sig.to_ref(&mut tbuf);
    repo.commit_as(sig_ref, sig_ref, "HEAD", "init", tree_id, std::iter::empty::<gix::ObjectId>())
        .expect("initial commit should succeed");
    repo
}

#[test]
fn scanner_handles_320_articles_ignores_formats_sorting_grouping_and_filtering() {
    let ws_tmp = tempdir().expect("temp workspace");
    let app_tmp = tempdir().expect("temp app dirs");
    let root = ws_tmp.path();
    let dirs = AppDirs::from_base(app_tmp.path());

    // Ignored directories and .naoiignore rules
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join(".git/ignored.md"), "---\ntitle: Git\n---\n").unwrap();
    fs::create_dir_all(root.join(".obsidian")).unwrap();
    fs::write(root.join(".obsidian/notes.md"), "---\ntitle: Obs\n---\n").unwrap();
    fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
    fs::write(root.join("node_modules/pkg/readme.md"), "# Node\n").unwrap();
    fs::create_dir_all(root.join("target/doc")).unwrap();
    fs::write(root.join("target/doc/out.md"), "# Target\n").unwrap();
    fs::create_dir_all(root.join("public")).unwrap();
    fs::write(root.join("public/site.md"), "# Public\n").unwrap();
    fs::create_dir_all(root.join("dist")).unwrap();
    fs::write(root.join("dist/bundle.md"), "# Dist\n").unwrap();
    fs::create_dir_all(root.join("scratch/inner")).unwrap();
    fs::write(root.join("scratch/inner/tmp.md"), "---\ntitle: Scratch\n---\n").unwrap();
    fs::create_dir_all(root.join("private/secret")).unwrap();
    fs::write(root.join("private/secret/hide.md"), "---\ntitle: Secret\n---\n").unwrap();
    fs::write(root.join("old.bak.md"), "---\ntitle: Backup\n---\n").unwrap();
    fs::write(root.join(".naoiignore"), "# ignore rules\nscratch/\n*.bak.md\n").unwrap();

    // Create 320 nested markdown articles across YAML, TOML, JSON, and fallback forms
    fs::create_dir_all(root.join("2026/tech")).unwrap();
    fs::create_dir_all(root.join("2025/life")).unwrap();
    fs::create_dir_all(root.join("notes")).unwrap();

    for i in 0..320usize {
        let month = (i % 12) + 1;
        let day = (i % 28) + 1;
        let year = if (i / 12) % 2 == 0 { 2026 } else { 2025 };
        let is_draft = i % 5 == 0;
        let tag_extra = if i % 2 == 0 { "rust" } else { "essay" };

        match i % 4 {
            0 => {
                let content = format!(
                    "---\ntitle: \"YAML Article {i}\"\ndate: {year:04}-{month:02}-{day:02} 10:00:00\ntags: [\"{tag_extra}\", \"blog\"]\ncategories: [\"Tech\"]\ndraft: {is_draft}\n---\nBody {i}\n"
                );
                fs::write(root.join(format!("2026/tech/post-{i:03}.md")), content).unwrap();
            }
            1 => {
                let content = format!(
                    "+++\ntitle = \"TOML Article {i}\"\ndate = \"{year:04}-{month:02}-{day:02}\"\ntags = [\"{tag_extra}\", \"notes\"]\ncategory = \"Life\"\npublished = {}\n+++\nBody {i}\n",
                    !is_draft
                );
                fs::write(root.join(format!("2025/life/post-{i:03}.md")), content).unwrap();
            }
            2 => {
                let content = format!(
                    "{{\n  \"title\": \"JSON Article {i}\",\n  \"pubDate\": \"{year:04}-{month:02}-{day:02}T12:30:00Z\",\n  \"keywords\": [\"{tag_extra}\"],\n  \"categories\": [\"Archive\"],\n  \"draft\": {is_draft}\n}}\nBody {i}\n"
                );
                fs::write(root.join(format!("notes/post-{i:03}.md")), content).unwrap();
            }
            _ => {
                // No Front Matter: H1 heading + filename date prefix
                let content = format!("# Heading Article {i}\n\nParagraph content {i}\n");
                fs::write(
                    root.join(format!("notes/{year:04}-{month:02}-{day:02}-h1-{i:03}.md")),
                    content,
                )
                .unwrap();
            }
        }
    }

    // Large 5 MB article to verify fast prefix scan only reads the Front Matter head
    let mut big_doc = String::from(
        "---\ntitle: \"Big Prefix Only\"\ndate: 2026-12-31 23:59:59\ntags: [\"perf\"]\ndraft: false\n---\n",
    );
    let big_body = "x".repeat(5 * 1024 * 1024);
    big_doc.push_str(&big_body);
    let big_path = root.join("2026/tech/big-doc.md");
    fs::write(&big_path, &big_doc).unwrap();

    let (prefix, bytes_read) = read_article_prefix(&big_path).expect("prefix read");
    assert!(
        bytes_read < 4096,
        "prefix scan read too much ({bytes_read} bytes)"
    );
    assert!(prefix.contains("Big Prefix Only"));

    let custom_ignores = vec!["private/**".to_string()];
    let t0 = Instant::now();
    let mut index = scan_workspace(root, &custom_ignores, &dirs).expect("scan workspace");
    let elapsed = t0.elapsed();
    assert!(
        elapsed < Duration::from_secs(5),
        "workspace scan took too long: {elapsed:?}"
    );

    assert_eq!(index.articles.len(), 321);
    assert!(
        index
            .articles
            .iter()
            .all(|a| !a.rel_path.contains("node_modules")
                && !a.rel_path.contains(".git")
                && !a.rel_path.contains(".obsidian")
                && !a.rel_path.contains("target")
                && !a.rel_path.contains("public")
                && !a.rel_path.contains("dist")
                && !a.rel_path.contains("scratch")
                && !a.rel_path.contains("private")
                && !a.rel_path.ends_with(".bak.md"))
    );

    // Big doc should be sorted first (2026-12-31 23:59:59)
    assert_eq!(index.articles[0].title, "Big Prefix Only");
    assert_eq!(index.articles[0].date_source, DateSource::FrontMatter);
    assert_eq!(index.articles[0].title_source, TitleSource::FrontMatter);
    assert!(index.articles[0].content_size > 5 * 1024 * 1024);

    // Verify descending publish_time order
    for pair in index.articles.windows(2) {
        let ta = pair[0].publish_time.unwrap_or(pair[0].modified_epoch_secs);
        let tb = pair[1].publish_time.unwrap_or(pair[1].modified_epoch_secs);
        assert!(ta >= tb);
    }

    // Verify H1 / Filename date fallback entries exist
    let h1_entry = index
        .articles
        .iter()
        .find(|a| a.title == "Heading Article 3")
        .expect("heading fallback entry");
    assert_eq!(h1_entry.title_source, TitleSource::Heading);
    assert_eq!(h1_entry.date_source, DateSource::Filename);

    // Verify month grouping ("YYYY 年 MM 月")
    let groups = group_articles_by_month(&index.articles);
    assert!(!groups.is_empty());
    assert_eq!(groups[0].label, "2026 年 12 月");
    assert!(groups.iter().any(|g| g.label == "2026 年 01 月"));
    assert!(groups.iter().any(|g| g.label == "2025 年 01 月"));

    // Verify filters: All / Published / Draft, tag, category, search query
    // Only i % 4 in {0, 1, 2} have Front Matter (3/4 of 64 multiples of 5 = 48 drafts)
    let drafts = filter_articles(
        &index.articles,
        &ArticleQuery {
            status: DraftFilter::Draft,
            ..Default::default()
        },
    );
    assert_eq!(drafts.len(), 48);

    let published = filter_articles(
        &index.articles,
        &ArticleQuery {
            status: DraftFilter::Published,
            ..Default::default()
        },
    );
    assert_eq!(published.len(), 321 - 48);

    let rust_tagged = filter_articles(
        &index.articles,
        &ArticleQuery {
            tag: Some("rust".to_string()),
            ..Default::default()
        },
    );
    assert_eq!(rust_tagged.len(), 160);

    let tech_cat = filter_articles(
        &index.articles,
        &ArticleQuery {
            category: Some("Tech".to_string()),
            ..Default::default()
        },
    );
    assert_eq!(tech_cat.len(), 80);

    let search_hits = filter_articles(
        &index.articles,
        &ArticleQuery {
            search: "TOML 005".to_string(),
            ..Default::default()
        },
    );
    assert_eq!(search_hits.len(), 1);
    assert_eq!(search_hits[0].title, "TOML Article 5");

    let tags = collect_tags(&index.articles);
    assert!(tags.contains(&"rust".to_string()));
    assert!(tags.contains(&"perf".to_string()));
    let cats = collect_categories(&index.articles);
    assert!(cats.contains(&"Tech".to_string()));
    assert!(cats.contains(&"Life".to_string()));

    // Verify cache was persisted in app data dir and NOT in user folder
    let hash = folder_hash(root);
    assert!(dirs.cache_file(&hash).is_file());
    assert!(!root.join("naoi").exists());
    let loaded = load_cached_index(root, &dirs)
        .expect("load cache")
        .expect("cache exists");
    assert_eq!(loaded.articles.len(), 321);

    // Incremental refresh with implicit YAML Front Matter
    let extra_path = root.join("notes/implicit.md");
    fs::write(
        &extra_path,
        "title: Implicit YAML\ndate: 2026-06-15\n---\nImplicit body\n",
    )
    .unwrap();
    assert!(
        index
            .refresh_article("notes/implicit.md", &custom_ignores, &dirs)
            .unwrap()
    );
    assert_eq!(index.articles.len(), 322);
    assert!(
        index
            .articles
            .iter()
            .any(|a| a.rel_path == "notes/implicit.md" && a.title == "Implicit YAML")
    );
    fs::remove_file(&extra_path).unwrap();
    assert!(
        !index
            .refresh_article("notes/implicit.md", &custom_ignores, &dirs)
            .unwrap()
    );
    assert_eq!(index.articles.len(), 321);
}

#[test]
fn atomic_write_and_state_settings_persistence_round_trip() {
    let tmp = tempdir().expect("temp dir");
    let dirs = AppDirs::from_base(tmp.path());

    // Atomic write creates target cleanly with zero leftover .naoi-tmp-* files
    let file_path = tmp.path().join("docs/article.md");
    atomic_write(&file_path, b"first version").expect("first write");
    atomic_write(&file_path, b"second version").expect("overwrite");
    assert_eq!(fs::read_to_string(&file_path).unwrap(), "second version");
    let leftover_tmps: Vec<_> = fs::read_dir(tmp.path().join("docs"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(".naoi-tmp-"))
        .collect();
    assert!(leftover_tmps.is_empty());

    // Default state and settings
    let default_state = load_state(&dirs).expect("default state");
    assert_eq!(default_state, AppState::default());
    let default_settings = load_settings(&dirs).expect("default settings");
    assert_eq!(default_settings, AppSettings::default());
    assert_eq!(default_settings.image_mode, ImageMode::Local);
    assert_eq!(default_settings.local_image_dir_template, "./{article_stem}");
    assert!(!default_settings.s3.path_style);
    assert!(default_settings.s3.compress_webp);
    assert_eq!(default_settings.s3.max_edge_px, 1920);
    assert_eq!(default_settings.s3.key_template, "{year}/{month}/{hash}.{ext}");

    // Round-trip state.json
    let state = AppState {
        last_folder: Some(tmp.path().join("blog")),
        last_article_rel_path: Some("2026/cocoa.md".to_string()),
        cursor_byte_offset: 42,
        scroll_y_offset: 128.5,
        left_sidebar_open: false,
        right_sidebar_open: true,
        recent: Vec::new(),
        last_remote: None,
    };
    save_state(&dirs, &state).expect("save state");
    assert!(dirs.state_path().is_file());
    assert_eq!(load_state(&dirs).expect("reload state"), state);

    // Round-trip settings.json (S3 non-secret fields only)
    let settings = AppSettings {
        theme_mode: ThemeSetting::Night,
        focus_mode: true,
        typewriter_mode: true,
        focus_paragraph_mode: true,
        editor_font_size: Some(18.0),
        custom_ignore_patterns: vec!["drafts/".to_string(), "*.tmp.md".to_string()],
        image_mode: ImageMode::S3,
        local_image_dir_template: "./assets/{article_stem}".to_string(),
        s3: S3Config {
            endpoint: "https://s3.example.com".to_string(),
            region: "us-east-1".to_string(),
            bucket: "my-blog".to_string(),
            public_url_prefix: "https://cdn.example.com".to_string(),
            path_style: true,
            compress_webp: false,
            max_edge_px: 1280,
            key_template: "{year}/{hash}.{ext}".to_string(),
        },
        remote_hosts: vec![RemoteHostSettings {
            target: "me@host:22".to_string(),
            server_path: Some("/opt/naoi-server".to_string()),
            port_forwards: vec![PortForwardSetting {
                remote_port: 1313,
                local_port: None,
                remote_host: None,
            }],
        }],
    };
    save_settings(&dirs, &settings).expect("save settings");
    assert!(dirs.settings_path().is_file());
    assert_eq!(load_settings(&dirs).expect("reload settings"), settings);
}

#[test]
fn self_save_tracker_and_file_watcher_detect_external_edits() {
    let mut tracker = SelfSaveTracker::new();
    tracker.set_open_file(Some("post.md"), Some("initial"));
    assert_eq!(
        tracker.classify_open_file_disk_change("post.md", "initial"),
        Some(false)
    );

    tracker.record_self_save("post.md", "self edit");
    assert!(tracker.is_self_save_or_unchanged("post.md", "self edit"));
    assert_eq!(
        tracker.classify_open_file_disk_change("post.md", "self edit"),
        Some(false)
    );
    assert_eq!(
        tracker.classify_open_file_disk_change("post.md", "external edit"),
        Some(true)
    );
    assert_eq!(
        tracker.classify_open_file_disk_change("post.md", "external edit"),
        Some(false)
    );
    assert_eq!(
        tracker.classify_open_file_disk_change("other.md", "anything"),
        None
    );

    // Real filesystem watcher test
    let ws_tmp = tempdir().expect("temp workspace");
    let root = ws_tmp.path();
    fs::create_dir_all(root.join("node_modules")).unwrap();
    fs::create_dir_all(root.join(".git")).unwrap();
    let open_file = root.join("open.md");
    fs::write(&open_file, "# Initial\n").unwrap();

    let watcher =
        WorkspaceWatcher::start(root, vec!["ignored/".to_string()], Duration::from_millis(50))
            .expect("start watcher");
    watcher.set_open_file(Some("open.md"), Some("# Initial\n"));

    // Give inotify a moment to settle
    std::thread::sleep(Duration::from_millis(60));

    // Ignored writes should not produce events
    fs::create_dir_all(root.join("ignored")).unwrap();
    fs::write(root.join("ignored/skip.md"), "skip").unwrap();
    fs::write(root.join("node_modules/skip.md"), "skip").unwrap();
    fs::write(root.join(".git/skip.md"), "skip").unwrap();
    assert!(watcher.recv_timeout(Duration::from_millis(180)).is_none());

    // Self-save must NOT emit OpenFileModifiedExternally
    let self_saved = "# Self Saved Content\n";
    watcher.record_self_save("open.md", self_saved);
    atomic_write(&open_file, self_saved.as_bytes()).unwrap();
    let mut saw_external_conflict = false;
    while let Some(ev) = watcher.recv_timeout(Duration::from_millis(220)) {
        if matches!(ev, WorkspaceEvent::OpenFileModifiedExternally { .. }) {
            saw_external_conflict = true;
        }
    }
    assert!(!saw_external_conflict, "self-save triggered false conflict");

    // External modification MUST emit OpenFileModifiedExternally
    let external_text = "# External Change\n";
    fs::write(&open_file, external_text).unwrap();
    let mut got_external = None;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Some(ev) = watcher.recv_timeout(Duration::from_millis(200))
            && let WorkspaceEvent::OpenFileModifiedExternally {
                rel_path,
                new_disk_content,
            } = ev
        {
            got_external = Some((rel_path, new_disk_content));
            break;
        }
    }
    assert_eq!(
        got_external,
        Some(("open.md".to_string(), external_text.to_string()))
    );

    // Another markdown file changed -> FilesChanged
    let other_file = root.join("another.md");
    fs::write(&other_file, "# Another\n").unwrap();
    let mut got_files_changed = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Some(WorkspaceEvent::FilesChanged { rel_paths }) =
            watcher.recv_timeout(Duration::from_millis(200))
            && rel_paths.iter().any(|p| p == "another.md")
        {
            got_files_changed = true;
            break;
        }
    }
    assert!(got_files_changed, "expected FilesChanged for another.md");
}

#[test]
fn version_store_in_git_repo_snapshots_tags_restore_prune_rename_and_commit() {
    let repo_tmp = tempdir().expect("temp git repo");
    let app_tmp = tempdir().expect("temp app dirs");
    let root = repo_tmp.path();
    let dirs = AppDirs::from_base(app_tmp.path());

    let repo = make_git_repo_with_initial_commit(root);
    fs::create_dir_all(root.join("posts")).unwrap();
    fs::write(
        root.join("posts/a.md"),
        "---\ntitle: \"Alpha\"\n---\nA v0\n",
    )
    .unwrap();
    fs::write(root.join("posts/b.md"), "---\ntitle: \"Beta\"\n---\nB v0\n").unwrap();

    let mut store = VersionStore::open(root, &dirs).expect("open version store");
    assert_eq!(store.storage_mode(), StorageMode::GitRepo);

    let t0 = 1_750_000_000i64;

    // Coalescing in active session + 5 min idle trigger
    assert!(
        store
            .record_edit_activity_at("posts/a.md", "A draft 1", t0)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .record_edit_activity_at("posts/a.md", "A draft 2", t0 + 120)
            .unwrap()
            .is_none()
    );
    assert!(store.has_pending_edit("posts/a.md"));
    assert!(
        store
            .flush_idle_snapshots_at(t0 + 120 + 299)
            .unwrap()
            .is_empty()
    );
    let flushed = store
        .flush_idle_snapshots_at(t0 + 120 + 300)
        .unwrap();
    assert_eq!(flushed.len(), 1);
    assert!(!store.has_pending_edit("posts/a.md"));

    // Snapshot on article B -> isolated per-article timelines
    let b_snap = store
        .flush_snapshot_now_at("posts/b.md", "B v1", SnapshotTrigger::ArticleSwitch, t0 + 500)
        .unwrap()
        .expect("b snapshot");
    let a_snap2 = store
        .flush_snapshot_now_at("posts/a.md", "A draft 3", SnapshotTrigger::ArticleSwitch, t0 + 600)
        .unwrap()
        .expect("a snapshot 2");

    // Verify hidden ref refs/naoi/snapshots exists and is NOT a branch under refs/heads/
    assert!(
        repo.try_find_reference(SNAPSHOT_REF)
            .unwrap()
            .is_some()
    );
    let branches = store.list_local_branches().unwrap();
    assert!(!branches.iter().any(|b| b.contains("naoi") || b.contains("snapshot")));

    let a_tl = store.article_timeline("posts/a.md").unwrap();
    let b_tl = store.article_timeline("posts/b.md").unwrap();
    assert_eq!(a_tl.len(), 2);
    assert_eq!(b_tl.len(), 1);
    assert_eq!(
        store.read_version_content(&b_snap.version_id, "posts/b.md").unwrap(),
        "B v1"
    );

    // Tagging + tag validation + latest_tagged_content
    assert!(validate_tag_name("").is_err());
    assert!(validate_tag_name("bad/slash").is_err());
    assert!(validate_tag_name("bad..dots").is_err());
    assert!(validate_tag_name("bad.lock").is_err());

    let tagged = store
        .tag_version_at("posts/a.md", "A tagged v1", "初稿", t0 + 700)
        .unwrap();
    assert_eq!(tagged.kind, VersionKind::Tagged);
    assert_eq!(tagged.kind.label(), "标记");
    assert_eq!(tagged.tag_name.as_deref(), Some("初稿"));

    let expected_tag_ref = format!(
        "{TAG_REF_PREFIX}{}/初稿",
        sanitize_article_tag_id("posts/a.md")
    );
    assert!(
        repo.try_find_reference(&expected_tag_ref)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store.latest_tagged_content("posts/a.md").unwrap().as_deref(),
        Some("A tagged v1")
    );

    // Restore + undo restore without disturbing posts/b.md
    let restored = store
        .restore_version_at("posts/a.md", &a_snap2.version_id, "A unsaved work", true, t0 + 800)
        .unwrap();
    assert_eq!(restored, "A draft 3");
    assert_eq!(fs::read_to_string(root.join("posts/a.md")).unwrap(), "A draft 3");
    assert_eq!(
        fs::read_to_string(root.join("posts/b.md")).unwrap(),
        "---\ntitle: \"Beta\"\n---\nB v0\n"
    );

    let a_tl_after_restore = store.article_timeline("posts/a.md").unwrap();
    let pre_restore_entry = a_tl_after_restore
        .iter()
        .find(|v| {
            store
                .read_version_content(&v.version_id, "posts/a.md")
                .is_ok_and(|c| c == "A unsaved work")
        })
        .expect("pre-restore snapshot must exist so restore is undoable");
    let undone = store
        .restore_version_at(
            "posts/a.md",
            &pre_restore_entry.version_id,
            &restored,
            true,
            t0 + 900,
        )
        .unwrap();
    assert_eq!(undone, "A unsaved work");
    assert_eq!(
        fs::read_to_string(root.join("posts/a.md")).unwrap(),
        "A unsaved work"
    );

    // Timeline grouping Today / Yesterday / Earlier
    let day_now = t0 + 1000;
    store
        .flush_snapshot_now_at("posts/g.md", "g today", SnapshotTrigger::Manual, day_now)
        .unwrap();
    store
        .flush_snapshot_now_at(
            "posts/g.md",
            "g yesterday",
            SnapshotTrigger::Manual,
            day_now - 86_400,
        )
        .unwrap();
    store
        .flush_snapshot_now_at(
            "posts/g.md",
            "g earlier",
            SnapshotTrigger::Manual,
            day_now - 5 * 86_400,
        )
        .unwrap();
    let sections = store.article_timeline_grouped_at("posts/g.md", day_now).unwrap();
    assert_eq!(sections.len(), 3);
    assert_eq!(sections[0].group, TimelineGroup::Today);
    assert_eq!(sections[0].label, "今天");
    assert_eq!(sections[1].group, TimelineGroup::Yesterday);
    assert_eq!(sections[1].label, "昨天");
    assert_eq!(sections[2].group, TimelineGroup::Earlier);
    assert_eq!(sections[2].label, "更早");

    // Rename history tracking
    store.record_rename("posts/a.md", "posts/a-renamed.md").unwrap();
    let renamed_tl = store.article_timeline("posts/a-renamed.md").unwrap();
    assert!(!renamed_tl.is_empty());
    assert_eq!(
        store
            .read_version_content(&tagged.version_id, "posts/a-renamed.md")
            .unwrap(),
        "A tagged v1"
    );

    // Formal single-article git commit on HEAD branch:
    // Ensure dirty unrelated file `posts/dirty.md` is NOT included in the commit.
    fs::write(
        root.join("posts/a-renamed.md"),
        "---\ntitle: \"Alpha Renamed\"\n---\nPublished text\n",
    )
    .unwrap();
    fs::write(root.join("posts/dirty.md"), "untracked dirty content").unwrap();
    let commit_entry = store
        .commit_article_to_git_at("posts/a-renamed.md", None, t0 + 1100)
        .unwrap();
    assert_eq!(commit_entry.kind, VersionKind::Commit);
    assert_eq!(commit_entry.kind.label(), "提交");
    assert_eq!(commit_entry.message, "更新：Alpha Renamed");

    // Verify HEAD tree has `posts/a-renamed.md` and does NOT have `posts/dirty.md`
    let reopened_repo = gix::open(root).unwrap();
    let head_tree = reopened_repo.head_tree().unwrap();
    assert!(
        head_tree
            .lookup_entry_by_path("posts/a-renamed.md")
            .unwrap()
            .is_some()
    );
    assert!(
        head_tree
            .lookup_entry_by_path("posts/dirty.md")
            .unwrap()
            .is_none()
    );

    // Retention pruning test (relative to t0 so existing 24h snapshots are kept)
    let prune_now = t0 + 2000;
    // Tagged old snapshot (30 days ago) -> MUST survive forever
    let old_tag = store
        .tag_version_at(
            "posts/prune.md",
            "tagged 30d ago",
            "archive",
            prune_now - 30 * 86_400,
        )
        .unwrap();
    // 2 snapshots on same day 10 days ago -> keep 1
    store
        .flush_snapshot_now_at(
            "posts/prune.md",
            "10d s1",
            SnapshotTrigger::Manual,
            prune_now - 10 * 86_400 + 100,
        )
        .unwrap();
    store
        .flush_snapshot_now_at(
            "posts/prune.md",
            "10d s2",
            SnapshotTrigger::Manual,
            prune_now - 10 * 86_400 + 200,
        )
        .unwrap();
    // 2 snapshots in same hour 3 days ago -> keep 1
    let base_3d_hour = ((prune_now - 3 * 86_400) / 3600) * 3600;
    store
        .flush_snapshot_now_at(
            "posts/prune.md",
            "3d s1",
            SnapshotTrigger::Manual,
            base_3d_hour + 10,
        )
        .unwrap();
    store
        .flush_snapshot_now_at(
            "posts/prune.md",
            "3d s2",
            SnapshotTrigger::Manual,
            base_3d_hour + 50,
        )
        .unwrap();
    // 2 snapshots in last 24h -> keep BOTH
    store
        .flush_snapshot_now_at(
            "posts/prune.md",
            "2h s1",
            SnapshotTrigger::Manual,
            prune_now - 7200,
        )
        .unwrap();
    store
        .flush_snapshot_now_at(
            "posts/prune.md",
            "1h s2",
            SnapshotTrigger::Manual,
            prune_now - 3600,
        )
        .unwrap();

    let pruned = store.prune_snapshots_at(prune_now).unwrap();
    assert_eq!(pruned, 2);

    let after_prune = store.article_timeline("posts/prune.md").unwrap();
    // 1 tagged + 1 (10d) + 1 (3d) + 2 (last 24h) = 5
    assert_eq!(after_prune.len(), 5);
    assert!(after_prune.iter().any(|v| v.tag_name.as_deref() == Some("archive")));
    assert_eq!(
        store
            .read_version_content(&old_tag.version_id, "posts/prune.md")
            .unwrap(),
        "tagged 30d ago"
    );

    // Delete local versions index file and verify rebuild from git preserves exact pruned timeline
    let versions_file = dirs.versions_file(&folder_hash(root));
    fs::remove_file(&versions_file).unwrap();
    let mut rebuilt = VersionStore::open(root, &dirs).unwrap();
    let rebuilt_tl = rebuilt.article_timeline("posts/prune.md").unwrap();
    assert_eq!(rebuilt_tl.len(), 5);
    assert!(rebuilt_tl.iter().any(|v| v.tag_name.as_deref() == Some("archive")));
}

#[test]
fn version_store_in_non_git_folder_creates_zero_files_in_user_folder() {
    let user_tmp = tempdir().expect("user non-git folder");
    let app_tmp = tempdir().expect("app data dir");
    let user_dir = user_tmp.path();
    let dirs = AppDirs::from_base(app_tmp.path());

    fs::write(user_dir.join("solo.md"), "# Solo\n").unwrap();

    let mut store = VersionStore::open(user_dir, &dirs).expect("open bare version store");
    assert_eq!(store.storage_mode(), StorageMode::BareAppData);
    assert!(store.repo_dir().starts_with(dirs.repos_dir()));

    let snap1 = store
        .flush_snapshot_now_at("solo.md", "v1", SnapshotTrigger::Manual, 1_750_000_000)
        .unwrap()
        .expect("snap 1");
    let tag1 = store
        .tag_version_at("solo.md", "v2 tagged", "release", 1_750_000_100)
        .unwrap();

    // Verify commit_article_to_git refuses on non-git folder
    assert!(store.commit_article_to_git("solo.md", None).is_err());

    // Restore works cleanly
    let restored = store
        .restore_version_at("solo.md", &snap1.version_id, "v3 unsaved", true, 1_750_000_200)
        .unwrap();
    assert_eq!(restored, "v1");
    assert_eq!(fs::read_to_string(user_dir.join("solo.md")).unwrap(), "v1");
    assert_eq!(
        store.latest_tagged_content("solo.md").unwrap().as_deref(),
        Some("v2 tagged")
    );
    assert_eq!(
        store.read_version_content(&tag1.version_id, "solo.md").unwrap(),
        "v2 tagged"
    );

    // Strictly ZERO extra files or hidden directories inside user's non-git folder.
    let entries: HashSet<String> = fs::read_dir(user_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, HashSet::from(["solo.md".to_string()]));
}

#[test]
fn version_store_handles_git_commit_rename_detection_and_subfolders() {
    let repo_tmp = tempdir().expect("temp git repo");
    let app_tmp = tempdir().expect("temp app dirs");
    let repo_root = repo_tmp.path();
    let dirs = AppDirs::from_base(app_tmp.path());

    let repo = make_git_repo_with_initial_commit(repo_root);
    let posts_dir = repo_root.join("content/posts");
    fs::create_dir_all(&posts_dir).unwrap();

    // Create commit 1 adding content/posts/old-name.md
    let text1 = "---\ntitle: \"Rename Test\"\n---\nLine 1\nLine 2\nLine 3\n";
    fs::write(posts_dir.join("old-name.md"), text1).unwrap();
    let blob1 = repo.write_blob(text1.as_bytes()).unwrap().detach();
    let head1 = repo.head_commit().unwrap();
    let mut ed1 = repo.edit_tree(head1.tree_id().unwrap()).unwrap();
    ed1.upsert("content/posts/old-name.md", EntryKind::Blob, blob1)
        .unwrap();
    let t1 = ed1.write().unwrap().detach();
    let sig = gix::actor::Signature {
        name: "Author".into(),
        email: "author@example.com".into(),
        time: gix::date::Time {
            seconds: 1_700_001_000,
            offset: 0,
        },
    };
    let mut tb1 = TimeBuf::default();
    repo.commit_as(
        sig.to_ref(&mut tb1),
        sig.to_ref(&mut TimeBuf::default()),
        "HEAD",
        "add old-name",
        t1,
        [head1.id],
    )
    .unwrap();

    // Open VersionStore on subfolder `content/posts` and take a snapshot on `old-name.md`
    let mut store = VersionStore::open(&posts_dir, &dirs).expect("open subfolder store");
    assert_eq!(store.storage_mode(), StorageMode::GitRepo);
    store
        .flush_snapshot_now_at("old-name.md", "snap before git mv", SnapshotTrigger::Manual, 1_700_001_500)
        .unwrap();

    // Commit 2 renames content/posts/old-name.md -> content/posts/new-name.md via git tree
    let head2 = repo.head_commit().unwrap();
    let mut ed2 = repo.edit_tree(head2.tree_id().unwrap()).unwrap();
    ed2.remove("content/posts/old-name.md").unwrap();
    ed2.upsert("content/posts/new-name.md", EntryKind::Blob, blob1)
        .unwrap();
    let t2 = ed2.write().unwrap().detach();
    let sig2 = gix::actor::Signature {
        name: "Author".into(),
        email: "author@example.com".into(),
        time: gix::date::Time {
            seconds: 1_700_002_000,
            offset: 0,
        },
    };
    let mut tb2 = TimeBuf::default();
    repo.commit_as(
        sig2.to_ref(&mut tb2),
        sig2.to_ref(&mut TimeBuf::default()),
        "HEAD",
        "rename old-name to new-name",
        t2,
        [head2.id],
    )
    .unwrap();

    let timeline = store.article_timeline("new-name.md").unwrap();
    // Should include both git commits (add and rename) and the NAoi snapshot before rename.
    assert!(
        timeline.iter().any(|v| v.kind == VersionKind::Auto),
        "expected migrated Auto snapshot across git rename"
    );
    let commit_count = timeline
        .iter()
        .filter(|v| v.kind == VersionKind::Commit)
        .count();
    assert_eq!(commit_count, 2, "expected both add and rename commits");
    for entry in &timeline {
        let content = store
            .read_version_content(&entry.version_id, "new-name.md")
            .expect("content across rename should be readable");
        assert!(!content.is_empty());
    }
}

#[test]
fn prefix_scan_bounds_and_version_store_edge_cases() {
    let tmp = tempdir().expect("temp dir");
    let app_tmp = tempdir().expect("app dir");
    let dirs = AppDirs::from_base(app_tmp.path());

    // 1. Huge body without Front Matter: stops at first H1 heading
    let h1_doc_path = tmp.path().join("h1-huge.md");
    let mut h1_doc = String::from("Intro paragraph\n\n# Early Heading\n\n");
    h1_doc.push_str(&"y\n".repeat(1_000_000));
    fs::write(&h1_doc_path, &h1_doc).unwrap();
    let (prefix, bytes_read) = read_article_prefix(&h1_doc_path).unwrap();
    assert!(bytes_read < 2048);
    assert!(prefix.contains("# Early Heading"));

    // 2. Huge body without Front Matter and without heading: bounded scan cap
    let no_heading_path = tmp.path().join("no-heading-huge.md");
    let no_heading_doc = "plain line\n".repeat(200_000);
    fs::write(&no_heading_path, &no_heading_doc).unwrap();
    let (_, bounded_bytes) = read_article_prefix(&no_heading_path).unwrap();
    assert!(bounded_bytes <= 20 * 1024);

    // 3. Version labels contain zero git jargon
    for label in [
        VersionKind::Auto.label(),
        VersionKind::Tagged.label(),
        VersionKind::Commit.label(),
        TimelineGroup::Today.label(),
        TimelineGroup::Yesterday.label(),
        TimelineGroup::Earlier.label(),
    ] {
        let lower = label.to_lowercase();
        assert!(!lower.contains("commit"));
        assert!(!lower.contains("branch"));
        assert!(!lower.contains("merge"));
        assert!(!lower.contains("ref"));
    }

    // 4. App close flush_all_pending + duplicate tag rejection + tracked dirty file isolation
    let repo_tmp = tempdir().expect("git repo dir");
    let repo = make_git_repo_with_initial_commit(repo_tmp.path());

    // Commit a tracked file `tracked.md`
    fs::write(repo_tmp.path().join("tracked.md"), "committed tracked v1\n").unwrap();
    let tracked_blob = repo.write_blob(b"committed tracked v1\n").unwrap().detach();
    let head = repo.head_commit().unwrap();
    let mut ed = repo.edit_tree(head.tree_id().unwrap()).unwrap();
    ed.upsert("tracked.md", EntryKind::Blob, tracked_blob)
        .unwrap();
    let tree_id = ed.write().unwrap().detach();
    let sig = gix::actor::Signature {
        name: "Author".into(),
        email: "author@example.com".into(),
        time: gix::date::Time {
            seconds: 1_700_000_500,
            offset: 0,
        },
    };
    let mut tb = TimeBuf::default();
    repo.commit_as(
        sig.to_ref(&mut tb),
        sig.to_ref(&mut TimeBuf::default()),
        "HEAD",
        "add tracked",
        tree_id,
        [head.id],
    )
    .unwrap();

    // Modify tracked.md on disk without committing it
    fs::write(repo_tmp.path().join("tracked.md"), "dirty modified v2\n").unwrap();
    fs::write(
        repo_tmp.path().join("target.md"),
        "---\ntitle: \"Target Post\"\n---\nBody\n",
    )
    .unwrap();

    let mut store = VersionStore::open(repo_tmp.path(), &dirs).unwrap();
    store
        .record_edit_activity_at("target.md", "pending target", 1_750_000_000)
        .unwrap();
    store
        .record_edit_activity_at("other.md", "pending other", 1_750_000_010)
        .unwrap();
    let flushed = store.flush_all_pending_at(1_750_000_020).unwrap();
    assert_eq!(flushed.len(), 2);

    store
        .tag_version_at("target.md", "tagged body", "v1", 1_750_000_030)
        .unwrap();
    assert!(
        store
            .tag_version_at("target.md", "tagged body", "v1", 1_750_000_040)
            .is_err()
    );

    store
        .commit_article_to_git_at("target.md", Some("发布：Target Post"), 1_750_000_050)
        .unwrap();

    let latest_repo = gix::open(repo_tmp.path()).unwrap();
    let latest_tree = latest_repo.head_tree().unwrap();
    let tracked_entry = latest_tree
        .lookup_entry_by_path("tracked.md")
        .unwrap()
        .expect("tracked.md still present");
    let tracked_blob_after = tracked_entry.object().unwrap().into_blob();
    assert_eq!(tracked_blob_after.data, b"committed tracked v1\n");
}

#[test]
fn dir_only_ignore_rules_match_descendant_files_and_skip_same_named_files() {
    let ws_tmp = tempdir().expect("temp workspace");
    let matcher = IgnoreMatcher::from_folder(
        ws_tmp.path(),
        &[
            "ignored/".to_string(),
            "/nested/cache/".to_string(),
            "/root_only/".to_string(),
        ],
    );

    assert!(!matcher.is_ignored("ignored", false));
    assert!(matcher.is_ignored("ignored", true));
    assert!(matcher.is_ignored("ignored/skip.md", false));
    assert!(matcher.is_ignored("deep/ignored/skip.md", false));
    assert!(!matcher.is_ignored("deep/ignored", false));

    assert!(!matcher.is_ignored("nested/cache", false));
    assert!(matcher.is_ignored("nested/cache", true));
    assert!(matcher.is_ignored("nested/cache/skip.md", false));
    assert!(matcher.is_ignored("nested/cache/sub/skip.md", false));
    assert!(!matcher.is_ignored("other/nested/cache/skip.md", false));

    assert!(!matcher.is_ignored("root_only", false));
    assert!(matcher.is_ignored("root_only", true));
    assert!(matcher.is_ignored("root_only/skip.md", false));
    assert!(!matcher.is_ignored("sub/root_only/skip.md", false));
}

#[test]
fn scan_handles_cjk_file_names_without_dates() {
    let ws_tmp = tempdir().expect("temp workspace");
    let app_tmp = tempdir().expect("temp app dirs");
    let dirs = AppDirs::from_base(app_tmp.path());
    // No date in the front matter, so the scanner falls back to the file name.
    fs::write(ws_tmp.path().join("自我介绍.md"), "# 自我介绍\n正文\n").unwrap();
    fs::write(ws_tmp.path().join("中文长文件名.md"), "---\ntitle: 中文\n---\n").unwrap();
    let index = scan_workspace(ws_tmp.path(), &[], &dirs).expect("scan workspace");
    assert_eq!(index.articles.len(), 2);
}
