//! Vantage — native GPUI desktop dashboard.
//!
//! Repositories are read from the local engine scan and persisted group
//! assignments, so the UI always reflects real work trees.

mod app;
mod app_icon;
mod avatar_cache;
mod backend;
mod chrome;
mod icons;
mod layout;
mod menu;
mod model;
mod partial;
mod path;
mod root;
mod settings;
mod text;
mod theme;
mod ui;
mod update_check;
mod updater;
mod views;
mod watcher;

use std::borrow::Cow;
use std::path::PathBuf;

use gpui::{
    point, px, size, App, AppContext, Bounds, TaskExt, TitlebarOptions, WindowBackgroundAppearance,
    WindowBounds, WindowOptions,
};

use crate::app::VantageApp;
use crate::icons::Assets;
use crate::settings::UiSettings;

macro_rules! fonts {
    ($($file:literal),* $(,)?) => {
        vec![$(Cow::Borrowed(include_bytes!(concat!("../assets/fonts/", $file)).as_slice())),*]
    };
}

fn register_fonts(cx: &App) {
    cx.text_system()
        .add_fonts(fonts![
            "PublicSans-400.ttf",
            "PublicSans-500.ttf",
            "PublicSans-600.ttf",
            "PlusJakartaSans-600.ttf",
            "PlusJakartaSans-700.ttf",
            "JetBrainsMono-400.ttf",
            "JetBrainsMono-500.ttf",
            "JetBrainsMono-600.ttf",
        ])
        .expect("register bundled fonts");
}

/// Dev/QA helper: `VANTAGE_STATE=dark,sidebar,section:changes,inspector:first,modal,newgroup`
/// drives the UI into a given state so screenshots can be taken without scripting.
fn apply_env_state(entity: &gpui::Entity<VantageApp>, cx: &mut App) {
    let Ok(state) = std::env::var("VANTAGE_STATE") else {
        return;
    };
    let tokens: Vec<String> = state.split(',').map(|t| t.trim().to_string()).collect();
    entity.update(cx, |app, cx| {
        for token in &tokens {
            match token.as_str() {
                "dark" => app.theme = theme::Theme::dark(),
                "light" => app.theme = theme::Theme::light(),
                "modal" => app.open_add_modal(cx),
                "persist" => {
                    app.persist(cx);
                }
                "fetch" => {
                    if let Some(repo) = app.repos.first().cloned() {
                        app.fetch_repo(&repo, cx);
                    }
                }
                "newgroup" => app.is_adding_group = true,
                "sidebar" => app.sidebar_collapsed = true,
                other => {
                    if let Some(path) = other.strip_prefix("modalpath:") {
                        app.open_add_modal(cx);
                        app.modal_path.set(path.to_string());
                    } else if let Some(section) = other.strip_prefix("section:") {
                        app.active_section = match section {
                            "changes" => model::NavSection::Changes,
                            "attention" => model::NavSection::Attention,
                            _ => model::NavSection::Overview,
                        };
                    } else if other == "inspector:first" {
                        if let Some(repo) = app.repos.first() {
                            let id = repo.id.clone();
                            app.select_repo(id, cx);
                        }
                    } else if let Some(repo) = other.strip_prefix("inspector:") {
                        app.select_repo(repo.to_string(), cx);
                        if let Some((id, file)) = app.selected_repo().and_then(|r| {
                            r.uncommitted_files
                                .first()
                                .map(|file| (r.id.clone(), file.clone()))
                        }) {
                            app.expanded_file = Some(file.path.clone());
                            app.request_file_preview(id, &file, cx);
                        }
                    } else if let Some(tab) = other.strip_prefix("itab:") {
                        app.inspector_tab = match tab {
                            "branches" => app::InspectorTab::Branches,
                            "commits" => app::InspectorTab::Commits,
                            _ => app::InspectorTab::Changes,
                        };
                    } else if let Some(group) = other.strip_prefix("group:") {
                        app.active_group = group.to_string();
                    }
                }
            }
        }
        cx.notify();
    });

    // QA: `inspector:first` is evaluated before the first scan lands, so
    // re-select once the scan has replaced the repository list.
    if tokens.iter().any(|token| token == "inspector:first") {
        let entity = entity.clone();
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1600))
                .await;
            entity.update(cx, |app, cx| {
                if let Some(repo) = app.repos.first().cloned() {
                    let id = repo.id.clone();
                    let file = repo.uncommitted_files.first().cloned();
                    app.select_repo(id.clone(), cx);
                    if let Some(file) = file {
                        app.expanded_file = Some(file.path.clone());
                        app.request_file_preview(id, &file, cx);
                    }
                }
            });
        })
        .detach();
    }
}

fn initial_window_bounds(settings: &UiSettings, cx: &App) -> Bounds<gpui::Pixels> {
    if settings.remember_window {
        if let Some(ref saved) = settings.window_bounds {
            let bounds = Bounds {
                origin: point(px(saved.x as f32), px(saved.y as f32)),
                size: size(px(saved.width as f32), px(saved.height as f32)),
            };
            if visible_on_any_display(bounds, cx) {
                return bounds;
            }
        }
    }
    Bounds::centered(None, size(px(1440.0), px(900.0)), cx)
}

fn visible_on_any_display(bounds: Bounds<gpui::Pixels>, cx: &App) -> bool {
    cx.displays()
        .iter()
        .any(|display| display.bounds().intersects(&bounds))
}

/// Command-line options this binary understands.
#[derive(Debug, Default, PartialEq, Eq)]
struct LaunchArgs {
    print_fonts: bool,
    /// Repository folders to open at startup, in order.
    paths: Vec<PathBuf>,
}

/// Parse argv without the program name.
///
/// Every non-flag argument is a repository path, `--` ends flag parsing, and
/// unknown flags are ignored (the app is also launched by the OS with none).
/// A leading `~/` is expanded here because the app later canonicalizes the
/// path, which would not resolve a literal tilde.
fn parse_launch_args(args: impl IntoIterator<Item = String>) -> LaunchArgs {
    let mut parsed = LaunchArgs::default();
    let mut literal = false;
    for arg in args {
        if !literal {
            match arg.as_str() {
                "--" => {
                    literal = true;
                    continue;
                }
                "--print-fonts" => {
                    parsed.print_fonts = true;
                    continue;
                }
                other if other.starts_with('-') => continue,
                _ => {}
            }
        }
        let path = match arg.strip_prefix("~/") {
            Some(rest) => dirs::home_dir()
                .map(|home| home.join(rest))
                .unwrap_or_else(|| PathBuf::from(&arg)),
            None => PathBuf::from(&arg),
        };
        parsed.paths.push(path);
    }
    parsed
}

/// Route Rust `log` statements (gpui and its dependencies) through `tracing`.
///
/// The level comes from `RUST_LOG` (for example `RUST_LOG=gpui=debug,warn`) and
/// defaults to warnings, so font and render failures are visible in the
/// terminal instead of being silently dropped.
fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
}

fn main() {
    init_logging();
    let args = parse_launch_args(std::env::args().skip(1));
    if args.print_fonts {
        gpui_platform::headless().run(|cx: &mut App| {
            register_fonts(cx);
            let mut names: Vec<String> = cx
                .text_system()
                .all_font_names()
                .into_iter()
                .filter(|name| {
                    name.contains("Public Sans")
                        || name.contains("Jakarta")
                        || name.contains("JetBrains")
                })
                .collect();
            names.sort();
            for name in names {
                println!("font: {name}");
            }
            cx.quit();
        });
        return;
    }

    gpui_platform::application()
        .with_assets(Assets)
        .run(|cx: &mut App| {
            // Unbundled binaries have no Info.plist icon; give the process the
            // brand icon before the first window appears.
            app_icon::install();
            register_fonts(cx);
            cx.on_window_closed(|cx, _window_id| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let (persisted, startup_warning) = vantage_core::repos::load_state();
            let settings = UiSettings::from_state(&persisted);
            let bounds = initial_window_bounds(&settings, cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Vantage".into()),
                        // macOS: let the app header draw under the titlebar and
                        // place the three system buttons inside the 42px bar.
                        #[cfg(target_os = "macos")]
                        appears_transparent: true,
                        #[cfg(not(target_os = "macos"))]
                        appears_transparent: false,
                        #[cfg(target_os = "macos")]
                        traffic_light_position: Some(gpui::point(px(20.0), px(14.0))),
                        #[cfg(not(target_os = "macos"))]
                        traffic_light_position: None,
                    }),
                    window_min_size: Some(size(
                        px(layout::MIN_WINDOW_WIDTH),
                        px(layout::MIN_WINDOW_HEIGHT),
                    )),
                    window_background: WindowBackgroundAppearance::Opaque,
                    app_id: Some("Vantage".to_string()),
                    ..Default::default()
                },
                move |window, cx| {
                    let entity = match startup_warning {
                        Some(warning) => cx
                            .new(move |cx| VantageApp::new_with_startup_warning(cx, Some(warning))),
                        None => cx.new(VantageApp::new),
                    };

                    menu::install(cx, entity.clone());

                    entity.update(cx, |app, cx| {
                        app.apply_theme(window.appearance());
                        cx.observe_window_appearance(window, |app, window, cx| {
                            app.on_appearance_changed(window, cx)
                        })
                        .detach();
                        cx.observe_window_activation(window, |app, window, cx| {
                            if window.is_window_active() {
                                app.refresh_on_focus(cx);
                            }
                        })
                        .detach();
                    });

                    let bounds_entity = entity.clone();
                    window.on_window_should_close(cx, move |window, cx| {
                        let bounds = window.bounds();
                        let fullscreen = window.is_fullscreen();
                        bounds_entity.update(cx, |app, cx| {
                            app.save_window_bounds(bounds, fullscreen, cx);
                            app.flush_state();
                        });
                        true
                    });

                    apply_env_state(&entity, cx);
                    let launch_paths = args.paths;
                    entity.update(cx, |app, cx| {
                        app.start_scan(cx);
                        app.start_auto_fetch(cx);
                        app.watch_state_notices(cx);
                        // `vantage <path>` opens that repository (adding it first when
                        // it is new). The scan above paints the existing list while
                        // the add runs in the background.
                        app.open_launch_paths(launch_paths, cx);
                    });

                    cx.new(|_| root::RootView::new(entity))
                },
            )
            .detach_and_log_err(cx);

            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> LaunchArgs {
        parse_launch_args(args.iter().map(|arg| arg.to_string()))
    }

    #[test]
    fn positional_arguments_are_repository_paths() {
        let parsed = parse(&["/tmp/one", "relative/two"]);
        assert!(!parsed.print_fonts);
        assert_eq!(
            parsed.paths,
            vec![PathBuf::from("/tmp/one"), PathBuf::from("relative/two")]
        );
    }

    #[test]
    fn flags_are_read_and_unknown_flags_are_ignored() {
        let parsed = parse(&["--print-fonts", "--future-flag", "/tmp/repo"]);
        assert!(parsed.print_fonts);
        assert_eq!(parsed.paths, vec![PathBuf::from("/tmp/repo")]);
    }

    #[test]
    fn double_dash_keeps_everything_after_it_as_a_path() {
        let parsed = parse(&["--", "--print-fonts", "-weird-folder"]);
        assert!(!parsed.print_fonts);
        assert_eq!(
            parsed.paths,
            vec![
                PathBuf::from("--print-fonts"),
                PathBuf::from("-weird-folder")
            ]
        );
    }

    #[test]
    fn a_leading_tilde_is_expanded() {
        let Some(home) = dirs::home_dir() else {
            return;
        };
        let parsed = parse(&["~/Projects/vantage"]);
        assert_eq!(parsed.paths, vec![home.join("Projects/vantage")]);
    }
}
