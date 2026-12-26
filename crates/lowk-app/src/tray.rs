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
#[cfg(target_os = "macos")]
const APP_QUIT_ID: &str = "quit-lowk-app";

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
static STUCK: AtomicBool = AtomicBool::new(false);

const STUCK_ID: &str = "stuck-note";
const RESTART_ID: &str = "stuck-restart";
const AMBER: [u8; 4] = [0xe5, 0x9a, 0x1c, 0xff];

fn dotted(mut rgba: Vec<u8>, side: u32, colour: [u8; 4]) -> Vec<u8> {
    let r = side as f32 * 0.2;
    let gap = side as f32 * 0.08;
    let (cx, cy) = (side as f32 - r, r);
    for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
        let (x, y) = ((i as u32 % side) as f32 + 0.5, (i as u32 / side) as f32 + 0.5);
        let d = (x - cx).hypot(y - cy);
        if d <= r {
            px.copy_from_slice(&colour);
        } else if d <= r + gap {
            px[3] = 0;
        }
    }
    rgba
}

fn base_icon(app: &AppHandle) -> tauri::Result<tauri::image::Image<'static>> {
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        tauri::image::Image::from_bytes(include_bytes!("../icons/tray-template.png"))
    }
    #[cfg(windows)]
    {
        app.default_window_icon()
            .map(|i| i.clone().to_owned())
            .ok_or_else(|| tauri::Error::AssetNotFound("default window icon".into()))
    }
}

fn menu<R: tauri::Runtime>(app: &impl Manager<R>, ru: bool, stuck: bool) -> tauri::Result<Menu<R>> {
    let item = |id, en: &str, ru_text: &str, enabled| {
        MenuItem::with_id(app, id, if ru { ru_text } else { en }, enabled, None::<&str>)
    };
    let menu = Menu::new(app)?;
    if stuck {
        menu.append(&item(
            STUCK_ID,
            "The last call got stuck while saving",
            "Прошлый звонок завис при сохранении",
            false,
        )?)?;
        menu.append(&item(RESTART_ID, "Restart Lowk", "Перезапустить Lowk", true)?)?;
    }
    menu.append(&item(OPEN_ID, "Open Lowk", "Открыть Lowk", true)?)?;
    menu.append(&item(QUIT_ID, "Quit", "Выйти", true)?)?;
    Ok(menu)
}

pub fn stuck_changed(app: &AppHandle, stuck: bool) {
    if STUCK.swap(stuck, Ordering::SeqCst) == stuck {
        return;
    }
    let ru = app
        .try_state::<Shared>()
        .is_some_and(|st| area::lang(&st) == "ru");
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let changed = (|| {
        tray.set_menu(Some(menu(app, ru, stuck)?))?;
        let base = base_icon(app)?;
        let side = base.width();
        let colour = if cfg!(windows) { AMBER } else { [0, 0, 0, 0xff] };
        let icon = if stuck {
            tauri::image::Image::new_owned(dotted(base.rgba().to_vec(), side, colour), side, base.height())
        } else {
            base
        };
        #[cfg(target_os = "macos")]
        tray.set_icon_templated(Some(icon))?;
        #[cfg(windows)]
        tray.set_icon(Some(icon))?;
        Ok::<_, tauri::Error>(())
    })();
    if let Err(e) = changed {
        tracing::warn!(%e, "the tray does not show the stuck stop");
    }
    render(app, indicator::current());
}

fn render(app: &AppHandle, indicator: Indicator) {
    let (Some(tray), Some(st)) = (app.tray_by_id(TRAY_ID), app.try_state::<Shared>()) else {
        return;
    };
    let ru = area::lang(&st) == "ru";
    let gone = OVERLAY_GONE.load(Ordering::SeqCst);
    let main_refused = st.main_refused.load(Ordering::SeqCst);
    let _ = tray.set_tooltip(Some(text(gone, main_refused, indicator, ru)));
    let stuck = STUCK.load(Ordering::SeqCst);
    let _ = tray.set_visible(gone || main_refused || stuck || indicator != Indicator::Hidden);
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

#[cfg(target_os = "macos")]
fn own_quit_item(app: &App) -> tauri::Result<()> {
    let menu = Menu::default(app.handle())?;
    if let Some(own) = menu.items()?.first().and_then(|i| i.as_submenu()) {
        own.remove_at(own.items()?.len().saturating_sub(1))?;
        let quit = MenuItem::with_id(app, APP_QUIT_ID, "Quit Lowk", true, Some("Cmd+Q"))?;
        own.append(&quit)?;
    }
    app.set_menu(menu)?;
    Ok(())
}

pub fn setup(app: &mut App, state: Shared) -> Result<(), Box<dyn std::error::Error>> {
    let ru = area::lang(&state) == "ru";
    let menu = menu(app, ru, false)?;
    let icon = base_icon(app.handle())?;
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
            RESTART_ID => crate::stuck_ui::press(&state_for_menu, crate::stuck_ui::Button::Restart),
            QUIT_ID => {
                if state_for_menu.session.phase() == SessionPhase::Idle || state_for_menu.session.stuck().is_some() {
                    crate::stuck_ui::quit(&state_for_menu);
                } else {
                    tracing::warn!(phase = ?state_for_menu.session.phase(), "ignoring tray quit request while a session is active");
                }
            }
            #[cfg(target_os = "macos")]
            APP_QUIT_ID => crate::stuck_ui::quit(&state_for_menu),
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
    #[cfg(target_os = "macos")]
    own_quit_item(app)?;
    let app = app.handle().clone();
    indicator::subscribe(Box::new(move |indicator| render(&app, indicator)));
    Ok(())
}

#[cfg(test)]
mod text_tests {
    use super::*;

    #[test]
    fn the_dot_sits_in_the_corner_with_a_gap_and_leaves_the_rest() {
        let out = dotted(vec![7; 36 * 36 * 4], 36, AMBER);
        let px = |x: usize, y: usize| &out[(y * 36 + x) * 4..][..4];
        assert_eq!(px(28, 7), AMBER);
        assert_eq!(px(19, 7)[3], 0, "the gap");
        assert_eq!(px(4, 30), [7; 4]);
    }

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
