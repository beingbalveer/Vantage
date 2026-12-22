//! Native application menu bar.
//!
//! GPUI only shows the macOS menu bar when the app installs one. These menus
//! keep the standard app-level commands (hide, services, quit) alongside the
//! few Vantage actions that make sense from the menu bar.

use gpui::{actions, App, Entity, KeyBinding, Menu, MenuItem, SystemMenuType, Window};

use crate::app::{VantageApp, MODAL_KEY_CONTEXT, REPO_LIST_BINDING_CONTEXT};

actions!(
    vantage_menu,
    [
        About,
        CheckForUpdates,
        Settings,
        AddRepository,
        ScanFolder,
        NewRepository,
        CloneRepository,
        RefreshStatus,
        FetchOrigin,
        PullBranch,
        PullWithRebase,
        PushBranch,
        CommitStaged,
        ToggleSidebar,
        ToggleTheme,
        ToggleFullscreen,
        Minimize,
        Zoom,
        BringAllToFront,
        CloseWindow,
        Hide,
        HideOthers,
        ShowAll,
        Quit,
        OpenRepository,
        SectionOverview,
        SectionAttention,
        SectionChanges,
        SelectPrevRepo,
        SelectNextRepo,
        OpenRepo,
        FocusRepoSearch,
        FocusDiffSearch,
        DismissModal,
    ]
);

pub fn install(cx: &mut App, app: Entity<VantageApp>) {
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-,", Settings, None),
        KeyBinding::new("cmd-o", AddRepository, None),
        KeyBinding::new("cmd-shift-o", CloneRepository, None),
        KeyBinding::new("cmd-n", NewRepository, None),
        KeyBinding::new("cmd-r", RefreshStatus, None),
        KeyBinding::new("cmd-shift-f", FetchOrigin, None),
        KeyBinding::new("cmd-shift-p", PullBranch, None),
        KeyBinding::new("cmd-alt-p", PullWithRebase, None),
        KeyBinding::new("cmd-p", PushBranch, None),
        KeyBinding::new("cmd-enter", CommitStaged, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-shift-l", ToggleTheme, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullscreen, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        // Plain arrows walk the repository list; Enter opens the highlighted
        // one. The context keeps them out of every text field.
        KeyBinding::new("up", SelectPrevRepo, Some(REPO_LIST_BINDING_CONTEXT)),
        KeyBinding::new("down", SelectNextRepo, Some(REPO_LIST_BINDING_CONTEXT)),
        KeyBinding::new("enter", OpenRepo, Some(REPO_LIST_BINDING_CONTEXT)),
        // ⌘K puts the caret in the inventory search without changing its text.
        KeyBinding::new("cmd-k", FocusRepoSearch, None),
        // ⌘F finds inside the open diff, when one is on screen.
        KeyBinding::new("cmd-f", FocusDiffSearch, None),
        // Dialogs own Escape while they are open. The card carries the context,
        // so this matches no matter which control inside has focus. Tab is
        // handled by the focused control, where a Window is available.
        KeyBinding::new("escape", DismissModal, Some(MODAL_KEY_CONTEXT)),
        KeyBinding::new("cmd-1", SectionOverview, None),
        KeyBinding::new("cmd-2", SectionAttention, None),
        KeyBinding::new("cmd-3", SectionChanges, None),
    ]);

    cx.on_action({
        let app = app.clone();
        move |_: &About, cx: &mut App| {
            #[cfg(target_os = "macos")]
            {
                let _ = (&app, cx);
                show_about_panel();
            }
            #[cfg(not(target_os = "macos"))]
            app.update(cx, |app, cx| app.show_about(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &CheckForUpdates, cx: &mut App| {
            app.update(cx, |app, cx| app.check_for_updates(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &Settings, cx: &mut App| {
            app.update(cx, |app, cx| app.open_settings(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &AddRepository, cx: &mut App| {
            app.update(cx, |app, cx| app.open_add_modal(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &ScanFolder, cx: &mut App| {
            app.update(cx, |app, cx| app.open_scan_folder(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &CloneRepository, cx: &mut App| {
            app.update(cx, |app, cx| app.open_clone_modal(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &NewRepository, cx: &mut App| {
            app.update(cx, |app, cx| app.open_new_repo_modal(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &RefreshStatus, cx: &mut App| {
            app.update(cx, |app, cx| app.refresh(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &FetchOrigin, cx: &mut App| {
            app.update(cx, |app, cx| app.fetch_selected(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &PullBranch, cx: &mut App| {
            app.update(cx, |app, cx| app.pull_selected(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &PullWithRebase, cx: &mut App| {
            app.update(cx, |app, cx| app.pull_selected_with_rebase(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &PushBranch, cx: &mut App| {
            app.update(cx, |app, cx| app.push_selected(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &CommitStaged, cx: &mut App| {
            app.update(cx, |app, cx| app.commit_selected(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &ToggleTheme, cx: &mut App| {
            app.update(cx, |app, cx| app.toggle_theme(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &SectionOverview, cx: &mut App| {
            app.update(cx, |app, cx| app.show_overview(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &SectionAttention, cx: &mut App| {
            app.update(cx, |app, cx| app.show_attention(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &SectionChanges, cx: &mut App| {
            app.update(cx, |app, cx| app.show_changes(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &ToggleSidebar, cx: &mut App| {
            app.update(cx, |app, cx| app.toggle_sidebar(cx));
        }
    });

    cx.on_action({
        let app = app.clone();
        move |_: &SelectPrevRepo, cx: &mut App| {
            app.update(cx, |app, cx| app.move_selection(-1, cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &SelectNextRepo, cx: &mut App| {
            app.update(cx, |app, cx| app.move_selection(1, cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &OpenRepo, cx: &mut App| {
            app.update(cx, |app, cx| app.open_selected(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &FocusRepoSearch, cx: &mut App| {
            app.update(cx, |app, cx| app.focus_repo_search(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &FocusDiffSearch, cx: &mut App| {
            app.update(cx, |app, cx| app.focus_diff_search(cx));
        }
    });
    cx.on_action({
        let app = app.clone();
        move |_: &DismissModal, cx: &mut App| {
            app.update(cx, |app, cx| app.dismiss_modal(cx));
        }
    });

    cx.on_action(|_: &Hide, cx: &mut App| cx.hide());
    cx.on_action(|_: &HideOthers, cx: &mut App| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx: &mut App| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx: &mut App| cx.quit());

    cx.on_action(|_: &BringAllToFront, cx: &mut App| {
        cx.activate(true);
    });
    cx.on_action(|_: &ToggleFullscreen, cx: &mut App| {
        with_active_window(cx, |window, _| window.toggle_fullscreen());
    });
    cx.on_action(|_: &Minimize, cx: &mut App| {
        with_active_window(cx, |window, _| window.minimize_window());
    });
    cx.on_action(|_: &Zoom, cx: &mut App| {
        with_active_window(cx, |window, _| window.zoom_window());
    });
    cx.on_action(|_: &CloseWindow, cx: &mut App| {
        with_active_window(cx, |window, _| window.remove_window());
    });
    cx.on_action(|_: &OpenRepository, _cx: &mut App| {
        open_repository_page();
    });

    cx.set_menus(vec![
        Menu {
            name: "Vantage".into(),
            items: vec![
                MenuItem::action("About Vantage", About),
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::action("Settings…", Settings),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Hide Vantage", Hide),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::action("Show All", ShowAll),
                MenuItem::separator(),
                MenuItem::action("Quit Vantage", Quit),
            ],
            disabled: false,
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("Add Repository…", AddRepository),
                MenuItem::action("Scan Folder for Repositories…", ScanFolder),
                MenuItem::action("New Repository…", NewRepository),
                MenuItem::action("Clone Repository…", CloneRepository),
                MenuItem::separator(),
                MenuItem::action("Refresh Status", RefreshStatus),
                MenuItem::action("Pull", PullBranch),
                MenuItem::action("Pull with Rebase", PullWithRebase),
                MenuItem::action("Push", PushBranch),
                MenuItem::action("Fetch Origin", FetchOrigin),
                MenuItem::separator(),
                MenuItem::action("Commit Staged Changes", CommitStaged),
                MenuItem::separator(),
                MenuItem::action("Close Window", CloseWindow),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("All Repositories", SectionOverview),
                MenuItem::action("Needs Attention", SectionAttention),
                MenuItem::action("Pending Changes", SectionChanges),
                MenuItem::separator(),
                MenuItem::action("Toggle Sidebar", ToggleSidebar),
                MenuItem::action("Toggle Light/Dark Mode", ToggleTheme),
                MenuItem::action("Toggle Full Screen", ToggleFullscreen),
            ],
            disabled: false,
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Minimize", Minimize),
                MenuItem::action("Zoom", Zoom),
                MenuItem::separator(),
                MenuItem::action("Bring All to Front", BringAllToFront),
            ],
            disabled: false,
        },
        Menu {
            name: "Help".into(),
            items: vec![MenuItem::action("Vantage on GitHub", OpenRepository)],
            disabled: false,
        },
    ]);
}

fn with_active_window(cx: &mut App, action: impl FnOnce(&mut Window, &mut App)) {
    if let Some(handle) = cx.active_window() {
        let _ = handle.update(cx, |_, window, cx| action(window, cx));
    }
}

#[cfg(target_os = "macos")]
fn show_about_panel() {
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        app.orderFrontStandardAboutPanel(None);
    }
}

#[cfg(target_os = "macos")]
fn open_repository_page() {
    let _ = std::process::Command::new("open")
        .arg("https://github.com/beingbalveer/Vantage")
        .spawn();
}

#[cfg(not(target_os = "macos"))]
fn open_repository_page() {}
