use crate::{area, indicator, state::Shared, windows};
use lowk_types::{AttentionReason, Indicator, SessionPhase, StealthStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
#[cfg(windows)]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
use tauri::{App, AppHandle, Manager};

const TRAY_ID: &str = "lowk";
const OPEN_ID: &str = "open-lowk";
const QUIT_ID: &str = "quit-lowk";

fn tooltip(state: Indicator, ru: bool) -> &'static str {
    match (state, ru) {
        (Indicator::Background, true) => "Lowk работает в фоне · запись не идёт",
        (Indicator::Background, false) => "Lowk is running in the background · not recording",
        (
            Indicator::Attention {
                reason: AttentionReason::EngineMissing,
            },
            true,
        ) => "Lowk: нужно скачать модель распознавания",
        (
            Indicator::Attention {
                reason: AttentionReason::EngineMissing,
            },
            false,
        ) => "Lowk: the speech model needs downloading",
        (Indicator::Hidden, _) => "Lowk",
    }
}

static OVERLAY_GONE: AtomicBool = AtomicBool::new(false);

fn render(app: &AppHandle, indicator: Indicator) {
    let (Some(tray), Some(st)) = (app.tray_by_id(TRAY_ID), app.try_state::<Shared>()) else {
        return;
    };
    let ru = area::lang(&st) == "ru";
    let gone = OVERLAY_GONE.load(Ordering::SeqCst);
    let main_refused = st.main_refused.load(Ordering::SeqCst);
    let _ = tray.set_tooltip(Some(text(gone, main_refused, indicator, ru)));
    let _ = tray.set_visible(gone || main_refused || indicator != Indicator::Hidden);
}

fn text(overlay_gone: bool, main_refused: bool, indicator: Indicator, ru: bool) -> &'static str {
    match (overlay_gone, main_refused, ru) {
        (true, _, true) => "Оверлей убран: система не даёт скрыть его от показа экрана",
        (true, _, false) => "Overlay removed: the system refuses to hide it from screen sharing",
        (false, true, true) => "Главное окно Lowk: система не даёт скрыть его от показа экрана",
        (false, true, false) => "Lowk main window: the system refuses to hide it from screen sharing",
        (false, false, _) => tooltip(indicator, ru),
    }
}

pub fn main_changed(app: &AppHandle) {
    render(app, indicator::current());
}

pub fn stealth_changed(app: &AppHandle, status: &StealthStatus) {
    let gone = matches!(status, StealthStatus::Unavailable(_));
    if OVERLAY_GONE.swap(gone, Ordering::SeqCst) != gone {
        render(app, indicator::current());
        if gone {
            let ru = app
                .try_state::<Shared>()
                .is_some_and(|st| area::lang(&st) == "ru");
            let text = if ru {
                "Окно убрано с экрана. Причина в приложении"
            } else {
                "The window was taken off the screen. Open the app to see why"
            };
            lowk_platform::notify::show("Lowk", text, &app.config().identifier);
        }
    }
}

pub fn setup(app: &mut App, state: Shared) -> Result<(), Box<dyn std::error::Error>> {
    let ru = area::lang(&state) == "ru";
    let open = MenuItem::with_id(
        app,
        OPEN_ID,
        if ru { "Открыть Lowk" } else { "Open Lowk" },
        true,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(
        app,
        QUIT_ID,
        if ru { "Выйти" } else { "Quit" },
        true,
        None::<&str>,
    )?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    #[cfg(windows)]
    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or("default window icon is missing")?;
    #[cfg(target_os = "macos")]
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray-template.png"))?;
    #[cfg(windows)]
    let handle = app.handle().clone();
    let state_for_menu = state.clone();
    let builder = TrayIconBuilder::with_id(TRAY_ID);
    #[cfg(target_os = "macos")]
    let builder = builder.icon_templated(icon);
    #[cfg(windows)]
    let builder = builder.icon(icon);
    let builder = builder
        .tooltip(tooltip(indicator::current(), ru))
        .menu(&menu)
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(move |app, event| match event.id().as_ref() {
            OPEN_ID => windows::open_main(app),
            QUIT_ID => {
                if state_for_menu.session.phase() == SessionPhase::Idle || state_for_menu.session.stuck().is_some() {
                    app.exit(0);
                } else {
                    tracing::warn!(phase = ?state_for_menu.session.state().phase, "ignoring tray quit request while a session is active");
                }
            }
            _ => {}
        });
    #[cfg(windows)]
    let builder = builder.on_tray_icon_event(move |_, event| {
        if matches!(
            event,
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
        ) {
            windows::open_main(&handle);
        }
    });
    builder.build(app)?;
    let app = app.handle().clone();
    indicator::subscribe(Box::new(move |indicator| render(&app, indicator)));
    Ok(())
}

#[cfg(test)]
mod text_tests {
    use super::*;

    #[test]
    fn the_tray_names_the_window_that_could_not_be_hidden() {
        for ru in [false, true] {
            let main = text(false, true, Indicator::Hidden, ru);
            let overlay = text(true, false, Indicator::Hidden, ru);
            assert!(
                main.contains(if ru {
                    "Главное окно"
                } else {
                    "main window"
                }),
                "{main}"
            );
            assert!(
                overlay.contains(if ru { "Оверлей" } else { "Overlay" }),
                "{overlay}"
            );
            assert_eq!(text(false, false, Indicator::Hidden, ru), "Lowk");
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn template_icon_has_expected_dimensions_and_transparency() {
        let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray-template.png"))
            .expect("template PNG should decode");
        assert_eq!((icon.width(), icon.height()), (36, 36));
        assert_eq!(icon.rgba()[3], 0);
        assert!(icon.rgba().chunks_exact(4).any(|pixel| pixel[3] > 0));
        assert!(icon.rgba().chunks_exact(4).all(|pixel| pixel[..3] == [0, 0, 0]));
    }
}
