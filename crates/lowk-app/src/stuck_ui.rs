use crate::state::Shared;
use lowk_stealth::STUCK;
use lowk_types::*;
use parking_lot::Mutex;
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager, State};

pub const WIDTH: f64 = 360.0;
const CLICK_GUARD: Duration = Duration::from_millis(500);
const SAVE_LIMIT: Duration = Duration::from_secs(5);
const RECOVERED_FOR: Duration = Duration::from_secs(8);
const RESTART_SHOWS: Duration = Duration::from_millis(600);

#[derive(Clone, Debug, PartialEq, serde::Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum View {
    Stuck {
        lost_lines: bool,
    },
    Unsaved {
        title: String,
        lost_lines: bool,
    },
    Saving {
        title: String,
        lost_lines: bool,
    },
    SaveFailed {
        title: String,
    },
    Restarting,
    Recovered {
        title: String,
        duration_s: u64,
        partly: bool,
    },
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Restart,
    DiscardEdit,
    Later,
    OpenDocument,
    Open,
    Close,
    ShowFile,
}

#[derive(Clone, Debug, serde::Serialize, specta::Type)]
pub struct StuckScreen {
    pub view: View,
    pub light: bool,
    pub ru: bool,
}

#[derive(Debug, PartialEq)]
enum Effect {
    Nothing,
    Restart,
    Save(u32),
    Quit,
    StayUnsaved,
    OpenDocument,
    OpenCall(Ulid),
    Reveal(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Save {
    #[default]
    Idle,
    Running(u32),
    Failed,
}

#[derive(Debug, Default)]
struct Model {
    stuck: Option<Stuck>,
    edit: Option<String>,
    later: bool,
    save: Save,
    ticket: u32,
    restarting: bool,
    quit: Option<u32>,
    unanswered: bool,
    outcome: Option<StuckOutcome>,
    for_main: Option<StuckOutcome>,
    appeared: Option<Instant>,
    sized: bool,
}

impl Model {
    const fn new() -> Self {
        Self {
            stuck: None,
            edit: None,
            later: false,
            save: Save::Idle,
            ticket: 0,
            restarting: false,
            quit: None,
            unanswered: false,
            outcome: None,
            for_main: None,
            appeared: None,
            sized: false,
        }
    }

    fn view(&self) -> Option<View> {
        if self.restarting {
            return Some(View::Restarting);
        }
        let Some(Stuck { lost_lines }) = self.stuck else {
            return Some(match self.outcome.as_ref()? {
                StuckOutcome::Recovered {
                    title,
                    duration_s,
                    partly,
                    ..
                } => View::Recovered {
                    title: title.clone(),
                    duration_s: *duration_s,
                    partly: *partly,
                },
                StuckOutcome::Failed { .. } => View::Failed,
            });
        };
        if self.later {
            return None;
        }
        let Some(title) = self.edit.clone() else {
            return Some(View::Stuck { lost_lines });
        };
        Some(match self.save {
            Save::Running(_) => View::Saving { title, lost_lines },
            Save::Failed => View::SaveFailed { title },
            Save::Idle => View::Unsaved { title, lost_lines },
        })
    }

    fn set_stuck(&mut self, stuck: Option<Stuck>) {
        if self.stuck.is_none() && stuck.is_some() {
            self.later = false;
            self.save = Save::Idle;
        }
        self.stuck = stuck;
        if stuck.is_some() {
            self.outcome = None;
        } else if !self.restarting {
            self.later = false;
            self.save = Save::Idle;
        }
    }

    fn set_edit(&mut self, title: Option<String>) {
        self.unanswered = false;
        match (title, self.save) {
            (None, Save::Running(_)) => {}
            (None, _) => {
                self.edit = None;
                self.save = Save::Idle;
            }
            (title, _) => self.edit = title,
        }
    }

    fn holds_edit(&self) -> bool {
        self.edit.is_some()
    }

    fn quit(&mut self) -> Effect {
        if self.edit.is_none() || self.unanswered {
            return Effect::Quit;
        }
        if self.quit.is_some() {
            return Effect::Nothing;
        }
        self.ticket += 1;
        self.quit = Some(self.ticket);
        Effect::Save(self.ticket)
    }

    fn press(&mut self, button: Button) -> Effect {
        if self.restarting {
            return Effect::Nothing;
        }
        match button {
            Button::Restart if self.stuck.is_some() => {
                self.later = false;
                if matches!(self.save, Save::Running(_)) {
                    Effect::Nothing
                } else if self.edit.is_some() {
                    self.ticket += 1;
                    self.save = Save::Running(self.ticket);
                    Effect::Save(self.ticket)
                } else {
                    self.restarting = true;
                    Effect::Restart
                }
            }
            Button::DiscardEdit if self.stuck.is_some() && self.save == Save::Failed => {
                self.restarting = true;
                Effect::Restart
            }
            Button::Later => {
                self.later = true;
                if matches!(self.save, Save::Running(_)) {
                    self.save = Save::Idle;
                }
                Effect::Nothing
            }
            Button::OpenDocument => {
                self.later = true;
                Effect::OpenDocument
            }
            Button::Open => match self.outcome.take() {
                Some(StuckOutcome::Recovered { id, .. }) => Effect::OpenCall(id),
                _ => Effect::Nothing,
            },
            Button::Close => {
                self.outcome = None;
                Effect::Nothing
            }
            Button::ShowFile => match &self.outcome {
                Some(StuckOutcome::Failed { file }) => Effect::Reveal(file.clone()),
                _ => Effect::Nothing,
            },
            _ => Effect::Nothing,
        }
    }

    fn timed_out(&mut self, ticket: u32, now: Instant) -> Effect {
        if self.quit != Some(ticket) && self.save != Save::Running(ticket) {
            return Effect::Nothing;
        }
        let effect = self.saved(ticket, false, now);
        self.unanswered = true;
        effect
    }

    fn saved(&mut self, ticket: u32, ok: bool, now: Instant) -> Effect {
        self.unanswered = false;
        if self.quit == Some(ticket) {
            self.quit = None;
            if !ok {
                return Effect::StayUnsaved;
            }
            self.edit = None;
            return Effect::Quit;
        }
        if self.save != Save::Running(ticket) || self.stuck.is_none() {
            return Effect::Nothing;
        }
        if ok {
            self.save = Save::Idle;
            self.edit = None;
            self.restarting = true;
            return Effect::Restart;
        }
        self.save = Save::Failed;
        self.appeared = self.appeared.map(|_| now);
        Effect::Nothing
    }

    fn appear(&mut self, now: Instant) -> bool {
        let first = self.appeared.is_none();
        self.appeared.get_or_insert(now);
        first
    }

    fn off_screen(&mut self) {
        self.appeared = None;
    }

    fn wanted(&self, call: bool) -> bool {
        let after_restart = self.stuck.is_none() && !self.restarting;
        self.sized && self.view().is_some() && !(call && after_restart)
    }

    fn hand_over(&mut self) -> bool {
        if self.stuck.is_some() || self.outcome.is_none() {
            return false;
        }
        self.for_main = self.outcome.take();
        true
    }

    fn takes_clicks(&self, now: Instant) -> bool {
        self.appeared
            .is_some_and(|t| now.duration_since(t) >= CLICK_GUARD)
    }

    fn bring_back(&mut self) -> bool {
        self.later = false;
        self.stuck.is_some()
    }

    fn expire(&mut self, shown_at: Instant) -> bool {
        let whole = matches!(self.outcome, Some(StuckOutcome::Recovered { partly: false, .. }));
        let gone = whole && self.appeared == Some(shown_at);
        if gone {
            self.outcome = None;
        }
        gone
    }
}

fn redraw(model: &Mutex<Model>, tray: &dyn Fn(bool), tell: &dyn Fn(View), settle: &dyn Fn()) {
    let (stuck, view) = {
        let m = model.lock();
        (m.stuck.is_some(), m.view())
    };
    tray(stuck);
    match view {
        Some(view) => tell(view),
        None => {
            let mut m = model.lock();
            m.off_screen();
            m.sized = false;
        }
    }
    settle();
}

fn note_stuck(model: &Mutex<Model>, stuck: Option<Stuck>) -> bool {
    let mut m = model.lock();
    let news = m.stuck != stuck;
    if news {
        m.set_stuck(stuck);
    }
    news
}

fn click(model: &Mutex<Model>, button: Button, now: Instant) -> Option<Effect> {
    let mut m = model.lock();
    m.takes_clicks(now).then(|| m.press(button))
}

#[derive(Debug, PartialEq)]
enum Shown {
    Nothing,
    LeavesFrom(Instant),
    TellMain,
}

fn after_show(model: &Mutex<Model>, on_screen: bool, now: Instant) -> Shown {
    let mut m = model.lock();
    if !on_screen {
        return if m.hand_over() {
            Shown::TellMain
        } else {
            Shown::Nothing
        };
    }
    if m.appear(now) {
        Shown::LeavesFrom(now)
    } else {
        Shown::Nothing
    }
}

static MODEL: Mutex<Model> = Mutex::new(Model::new());

fn dress(st: &Shared, view: View) -> StuckScreen {
    let light = st
        .stealth()
        .is_ok_and(|s| s.current_tone().tone == ToneKind::Light);
    StuckScreen {
        view,
        light,
        ru: crate::area::lang(st) == "ru",
    }
}

#[cfg(feature = "qa")]
pub fn qa_state(st: &Shared) -> String {
    let view = serde_json::to_string(&MODEL.lock().view()).unwrap_or_default();
    let clicks = MODEL.lock().takes_clicks(Instant::now());
    let Ok(stealth) = st.stealth() else {
        return format!("{{\"view\":{view}}}");
    };
    let Some(ctl) = &stealth.stuck else {
        return format!("{{\"view\":{view},\"window\":false}}");
    };
    format!(
        "{{\"view\":{view},\"visible\":{},\"capture\":\"{:?}\",\"frame\":{},\"clicks\":{clicks}}}",
        ctl.is_visible(),
        ctl.verify(),
        serde_json::to_string(&ctl.frame()).unwrap_or_default(),
    )
}

fn apply(st: &Shared) {
    let theirs = st.clone();
    st.driver.run(move || {
        let st = theirs;
        redraw(
            &MODEL,
            &|_stuck| {
                #[cfg(any(windows, target_os = "macos"))]
                crate::tray::stuck_changed(&st.app, _stuck);
            },
            &|view| {
                if let Err(e) = st.app.emit_to(STUCK, "stuck://screen", dress(&st, view)) {
                    tracing::warn!(%e, "the stuck Stop window was not told what to show");
                }
            },
            &|| crate::visibility::settle(&st),
        );
    });
}

pub fn session(st: &Shared) {
    if note_stuck(&MODEL, st.session.stuck()) {
        apply(st);
    }
}

fn tell_main(st: &Shared) {
    crate::windows::open_main(&st.app);
    st.emitter.to_main("stuck://outcome", serde_json::Value::Null);
    apply(st);
}

pub fn outcome(st: &Shared, outcome: StuckOutcome) {
    MODEL.lock().outcome = Some(outcome);
    let no_window = st.stealth().map_or(true, |s| s.stuck.is_none());
    if no_window && MODEL.lock().hand_over() {
        tell_main(st);
    } else {
        apply(st);
    }
}

pub fn for_main() -> Option<StuckOutcome> {
    MODEL.lock().for_main.take()
}

pub fn wanted(call: bool) -> bool {
    MODEL.lock().wanted(call)
}

pub fn hidden() {
    MODEL.lock().off_screen();
}

pub fn shown(st: &Shared, on_screen: bool) {
    match after_show(&MODEL, on_screen, Instant::now()) {
        Shown::Nothing => {}
        Shown::TellMain => {
            let theirs = st.clone();
            st.driver.run(move || tell_main(&theirs));
        }
        Shown::LeavesFrom(since) => later(RECOVERED_FOR, st, move |st| {
            if MODEL.lock().expire(since) {
                apply(&st);
            }
        }),
    }
}

pub fn edit(st: &Shared, title: Option<String>) {
    MODEL.lock().set_edit(title);
    apply(st);
}

pub fn holds_edit() -> bool {
    MODEL.lock().holds_edit()
}

pub fn bring_back(st: &Shared) -> bool {
    let stuck = MODEL.lock().bring_back();
    if stuck {
        apply(st);
    }
    stuck
}

pub fn press(st: &Shared, button: Button) {
    let effect = MODEL.lock().press(button);
    run(st, effect);
}

pub fn quit(st: &Shared) {
    let effect = MODEL.lock().quit();
    run(st, effect);
}

pub fn window_press(st: &Shared, button: Button) {
    if let Some(effect) = click(&MODEL, button, Instant::now()) {
        run(st, effect);
    }
}

pub fn saved(st: &Shared, ticket: u32, ok: bool) {
    let effect = MODEL.lock().saved(ticket, ok, Instant::now());
    run(st, effect);
}

fn timed_out(st: &Shared, ticket: u32) {
    let effect = MODEL.lock().timed_out(ticket, Instant::now());
    run(st, effect);
}

fn later(limit: Duration, st: &Shared, then: impl FnOnce(Shared) + Send + 'static) {
    let st = st.clone();
    std::thread::spawn(move || {
        std::thread::sleep(limit);
        then(st);
    });
}

fn run(st: &Shared, effect: Effect) {
    apply(st);
    match effect {
        Effect::Nothing => {}
        Effect::Save(ticket) => {
            st.emitter.to_main("stuck://save", serde_json::json!(ticket));
            later(SAVE_LIMIT, st, move |st| timed_out(&st, ticket));
        }
        Effect::Restart => later(RESTART_SHOWS, st, |st| {
            if let Err(e) = crate::commands::settings::restart_stuck(&st) {
                tracing::warn!(%e, "no restart after the stuck stop");
                MODEL.lock().restarting = false;
                apply(&st);
            }
        }),
        Effect::OpenDocument => crate::windows::open_main(&st.app),
        Effect::Quit => st.app.exit(0),
        Effect::StayUnsaved => {
            tracing::warn!("not quitting, the document edit was not saved");
            crate::windows::open_main(&st.app);
            st.emitter.to_main(
                lowk_types::events::APP_NOTICE,
                serde_json::json!({ "code": "quit_unsaved" }),
            );
        }
        Effect::OpenCall(id) => open_call(st, id),
        Effect::Reveal(file) => {
            if let Err(e) = crate::commands::settings::reveal(std::path::Path::new(&file)) {
                tracing::warn!(%e, "the file of the call cannot be shown");
            }
        }
    }
}

fn open_call(st: &Shared, id: Ulid) {
    let call = st
        .vault()
        .and_then(|v| v.calls(None))
        .unwrap_or_default()
        .into_iter()
        .find(|c| c.id == id);
    let Some(call) = call else {
        tracing::warn!("the recovered call is not in the library");
        crate::windows::open_main(&st.app);
        return;
    };
    let source = SourceRef {
        kind: RefKind::Call,
        id,
        folder: call.folder,
        title: call.title,
        at_s: None,
        page: None,
        heading_path: vec![],
        chunk_id: None,
        pinned: false,
        cite: None,
    };
    if let Err(e) = crate::commands::search::source_open(st.app.state(), source) {
        tracing::warn!(%e, "the recovered call was not opened");
    }
}

fn place(overlay: Rect, size: (f64, f64), displays: &[Rect]) -> (f64, f64) {
    let at = (overlay.x + (overlay.w - size.0) / 2.0, overlay.y);
    let centre = (overlay.x + overlay.w / 2.0, overlay.y + overlay.h / 2.0);
    lowk_stealth::magnet::clamp_origin(at, size, centre, displays)
}

fn fit(st: &Shared, height: f64) {
    if MODEL.lock().view().is_none() || !height.is_finite() {
        return;
    }
    let height = height.clamp(40.0, 600.0);
    crate::commands::stealth::on_main(st, move |st| {
        let Ok(stealth) = st.stealth() else { return };
        let (Some(ctl), Some(w)) = (&stealth.stuck, st.app.get_webview_window(STUCK)) else {
            return;
        };
        let was = (!ctl.is_visible()).then(|| stealth.overlay.frame());
        if let Some(overlay) = was {
            ctl.set_origin(overlay.x, overlay.y);
        }
        if let Err(e) = w.set_size(tauri::LogicalSize::new(WIDTH, height)) {
            tracing::warn!(%e, "the stuck Stop window was not resized");
        }
        let own = ctl.frame();
        let anchor = was.unwrap_or(own);
        let (x, y) = place(anchor, (own.w, own.h), &ctl.display_frames());
        ctl.set_origin(x, y);
    });
    MODEL.lock().sized = true;
    crate::visibility::settle(st);
}

#[tauri::command(async)]
#[specta::specta]
pub fn stuck_screen(st: State<'_, Shared>) -> Option<StuckScreen> {
    let view = MODEL.lock().view();
    view.map(|view| dress(&st, view))
}

#[tauri::command(async)]
#[specta::specta]
pub fn stuck_press(webview: tauri::Webview, st: State<'_, Shared>, button: Button) {
    if webview.label() == STUCK {
        window_press(&st, button);
    } else {
        press(&st, button);
    }
}

#[tauri::command(async)]
#[specta::specta]
pub fn stuck_fit(st: State<'_, Shared>, height: f64) {
    fit(&st, height);
}

#[tauri::command]
#[specta::specta]
pub fn stuck_edit(st: State<'_, Shared>, title: Option<String>) {
    edit(&st, title);
}

#[tauri::command(async)]
#[specta::specta]
pub fn stuck_edit_saved(st: State<'_, Shared>, ticket: u32, ok: bool) {
    saved(&st, ticket, ok);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stuck(lost_lines: bool) -> Model {
        let mut m = Model::default();
        m.set_stuck(Some(Stuck { lost_lines }));
        m
    }

    fn with_edit() -> Model {
        let mut m = stuck(false);
        m.set_edit(Some("План".into()));
        m
    }

    fn recovered(partly: bool) -> StuckOutcome {
        StuckOutcome::Recovered {
            id: Ulid::from_parts(1, 2),
            title: "Созвон".into(),
            duration_s: 47,
            partly,
        }
    }

    fn failed() -> StuckOutcome {
        StuckOutcome::Failed { file: "f".into() }
    }

    fn title() -> String {
        "План".into()
    }

    #[test]
    fn each_state_has_its_window() {
        assert_eq!(Model::default().view(), None);
        assert_eq!(stuck(false).view(), Some(View::Stuck { lost_lines: false }));
        assert_eq!(stuck(true).view(), Some(View::Stuck { lost_lines: true }));
        let mut m = with_edit();
        assert_eq!(
            m.view(),
            Some(View::Unsaved {
                title: title(),
                lost_lines: false
            })
        );
        assert_eq!(m.press(Button::Restart), Effect::Save(1));
        assert_eq!(
            m.view(),
            Some(View::Saving {
                title: title(),
                lost_lines: false
            })
        );
        assert_eq!(m.saved(1, false, Instant::now()), Effect::Nothing);
        assert_eq!(m.view(), Some(View::SaveFailed { title: title() }));
        assert_eq!(m.press(Button::DiscardEdit), Effect::Restart);
        assert_eq!(m.view(), Some(View::Restarting));
    }

    #[test]
    fn a_window_leaves_by_itself_when_the_saving_ends_after_all() {
        let mut failed = with_edit();
        failed.press(Button::Restart);
        failed.saved(1, false, Instant::now());
        let mut saving = with_edit();
        saving.press(Button::Restart);
        for mut m in [stuck(false), stuck(true), with_edit(), saving, failed] {
            m.set_stuck(None);
            assert_eq!(m.view(), None, "{m:?}");
            assert_eq!(m.saved(1, true, Instant::now()), Effect::Nothing);
            assert_eq!(m.press(Button::Restart), Effect::Nothing);
        }
    }

    #[test]
    fn restart_waits_for_the_edit_and_only_a_saved_edit_restarts() {
        let mut m = with_edit();
        assert_eq!(m.press(Button::Restart), Effect::Save(1));
        assert_eq!(m.press(Button::Restart), Effect::Nothing, "already saving");
        m.set_edit(None);
        assert!(matches!(m.view(), Some(View::Saving { .. })));
        assert_eq!(m.saved(1, true, Instant::now()), Effect::Restart);

        let mut m = with_edit();
        m.press(Button::Restart);
        m.saved(1, false, Instant::now());
        assert_eq!(m.press(Button::Restart), Effect::Save(2), "never discards");
        m.saved(1, true, Instant::now());
        assert!(
            matches!(m.view(), Some(View::Saving { .. })),
            "a late first answer"
        );
        m.saved(2, false, Instant::now());
        m.set_edit(None);
        assert_eq!(m.view(), Some(View::Stuck { lost_lines: false }));
    }

    #[test]
    fn quit_saves_the_edit_first_and_stays_when_it_cannot() {
        assert_eq!(Model::default().quit(), Effect::Quit);

        let mut m = Model::default();
        m.set_edit(Some(title()));
        assert!(m.holds_edit(), "closing the main window keeps the page");
        assert_eq!(m.quit(), Effect::Save(1));
        assert_eq!(m.quit(), Effect::Nothing, "already saving");
        assert_eq!(m.saved(1, false, Instant::now()), Effect::StayUnsaved);
        assert_eq!(m.saved(1, true, Instant::now()), Effect::Nothing, "too late");
        assert_eq!(m.quit(), Effect::Save(2), "asked again");
        m.set_edit(None);
        assert_eq!(m.saved(2, true, Instant::now()), Effect::Quit);
        assert_eq!(m.quit(), Effect::Quit);
    }

    #[test]
    fn a_page_that_never_answers_does_not_hold_the_next_quit() {
        let mut m = Model::default();
        m.set_edit(Some(title()));
        assert_eq!(m.quit(), Effect::Save(1));
        assert_eq!(m.timed_out(1, Instant::now()), Effect::StayUnsaved);
        assert_eq!(m.quit(), Effect::Quit);
    }

    #[test]
    fn a_refused_save_holds_every_quit() {
        let mut m = Model::default();
        m.set_edit(Some(title()));
        for ticket in 1..=2 {
            assert_eq!(m.quit(), Effect::Save(ticket));
            assert_eq!(m.saved(ticket, false, Instant::now()), Effect::StayUnsaved);
            assert_eq!(m.timed_out(ticket, Instant::now()), Effect::Nothing);
        }
        assert_eq!(m.quit(), Effect::Save(3));
    }

    #[test]
    fn a_sign_of_life_from_a_silent_page_makes_quit_save_first_again() {
        for alive in [
            |m: &mut Model| m.set_edit(Some("План".into())),
            |m: &mut Model| assert_eq!(m.saved(1, true, Instant::now()), Effect::Nothing),
        ] {
            let mut m = Model::default();
            m.set_edit(Some(title()));
            m.quit();
            m.timed_out(1, Instant::now());
            alive(&mut m);
            assert_eq!(m.quit(), Effect::Save(2));
        }
    }

    #[test]
    fn later_while_saving_cancels_the_restart() {
        let mut m = with_edit();
        m.press(Button::Restart);
        m.press(Button::Later);
        assert_eq!(m.view(), None);
        assert_eq!(m.saved(1, true, Instant::now()), Effect::Nothing);
        assert_eq!(m.view(), None);
    }

    #[test]
    fn the_new_call_key_brings_the_window_back() {
        assert!(!Model::default().bring_back());
        let mut m = stuck(false);
        m.press(Button::Later);
        assert_eq!(m.view(), None);
        assert!(m.bring_back());
        assert_eq!(m.view(), Some(View::Stuck { lost_lines: false }));

        let mut m = with_edit();
        m.press(Button::Restart);
        m.saved(1, false, Instant::now());
        assert_eq!(m.press(Button::OpenDocument), Effect::OpenDocument);
        assert_eq!(m.view(), None);
        assert!(m.bring_back());
        assert_eq!(m.view(), Some(View::SaveFailed { title: title() }));
    }

    #[test]
    fn clicks_count_from_half_a_second_after_the_window_appears() {
        let t = Instant::now();
        let mut m = with_edit();
        assert!(!m.takes_clicks(t));
        assert!(m.appear(t));
        assert!(!m.appear(t + Duration::from_millis(400)));
        assert!(!m.takes_clicks(t + Duration::from_millis(499)));
        assert!(m.takes_clicks(t + Duration::from_millis(500)));
        m.press(Button::Restart);
        let failed = t + Duration::from_secs(5);
        m.saved(1, false, failed);
        assert!(
            !m.takes_clicks(failed + Duration::from_millis(100)),
            "2б puts the discarding button where Later was"
        );
    }

    #[test]
    fn only_a_whole_recovery_leaves_by_itself() {
        let t = Instant::now();
        for (outcome, leaves) in [
            (recovered(false), true),
            (recovered(true), false),
            (StuckOutcome::Failed { file: "f".into() }, false),
        ] {
            let mut m = Model {
                outcome: Some(outcome),
                ..Model::default()
            };
            m.appear(t);
            assert!(m.view().is_some());
            assert_eq!(m.expire(t), leaves);
            assert_eq!(m.view().is_none(), leaves);
        }
        assert_eq!(RECOVERED_FOR, Duration::from_secs(8));
    }

    #[test]
    fn the_buttons_after_the_restart() {
        let after = |outcome| Model {
            outcome: Some(outcome),
            ..Model::default()
        };
        let mut m = after(recovered(true));
        assert_eq!(m.press(Button::Open), Effect::OpenCall(Ulid::from_parts(1, 2)));
        assert_eq!(m.view(), None);
        let mut m = after(StuckOutcome::Failed { file: "f".into() });
        assert_eq!(m.press(Button::ShowFile), Effect::Reveal("f".into()));
        assert_eq!(m.view(), Some(View::Failed), "5 stays until closed");
        m.press(Button::Close);
        assert_eq!(m.view(), None);
    }

    #[test]
    fn the_window_stands_where_the_overlay_stood_and_whole_on_that_screen() {
        let r = |x, y, w, h| Rect { x, y, w, h };
        let screens = [r(0.0, 0.0, 1440.0, 900.0), r(1440.0, 0.0, 3840.0, 2100.0)];
        assert_eq!(
            place(r(420.0, 48.0, 600.0, 384.0), (360.0, 160.0), &screens),
            (540.0, 48.0)
        );
        assert_eq!(
            place(r(1000.0, 800.0, 600.0, 384.0), (360.0, 160.0), &screens),
            (1080.0, 740.0)
        );
        assert_eq!(
            place(r(5100.0, 2000.0, 1200.0, 768.0), (720.0, 320.0), &screens),
            (4560.0, 1780.0)
        );
    }

    #[test]
    fn nothing_holds_the_model_while_the_screen_is_drawn() {
        let model = Mutex::new(stuck(false));
        let free = |what: &str| assert!(model.try_lock().is_some(), "{what}");
        redraw(&model, &|_| free("tray"), &|_| free("tell"), &|| free("settle"));
        model.lock().later = true;
        redraw(&model, &|_| free("tray"), &|_| free("tell"), &|| free("settle"));
    }

    #[test]
    fn a_new_stuck_stop_starts_clean() {
        for pressed in [Button::Later, Button::OpenDocument] {
            let mut m = stuck(false);
            m.set_stuck(None);
            m.press(pressed);
            m.set_stuck(Some(Stuck { lost_lines: false }));
            assert_eq!(m.view(), Some(View::Stuck { lost_lines: false }), "{pressed:?}");
        }
        let mut m = with_edit();
        m.press(Button::Restart);
        m.saved(1, false, Instant::now());
        m.press(Button::DiscardEdit);
        m.set_stuck(None);
        m.restarting = false;
        m.set_stuck(Some(Stuck { lost_lines: false }));
        assert!(matches!(m.view(), Some(View::Unsaved { .. })), "{:?}", m.view());
    }

    #[test]
    fn the_click_guard_starts_again_after_the_window_was_off_the_screen() {
        let mut m = stuck(false);
        let t = Instant::now();
        m.appear(t);
        m.off_screen();
        let back = t + Duration::from_secs(9);
        m.appear(back);
        assert!(!m.takes_clicks(back + Duration::from_millis(499)));
        assert!(m.takes_clicks(back + CLICK_GUARD));
    }

    #[test]
    fn the_outcome_is_not_over_a_new_call() {
        for outcome in [recovered(false), recovered(true), failed()] {
            let mut m = Model {
                outcome: Some(outcome),
                sized: true,
                ..Model::default()
            };
            assert!(m.wanted(false));
            assert!(!m.wanted(true), "{:?}", m.view());
            m.sized = false;
            assert!(!m.wanted(false), "the page has not sized it yet");
        }
        let mut m = stuck(false);
        m.sized = true;
        assert!(m.wanted(false));
        m.press(Button::Later);
        assert!(!m.wanted(false));
    }

    #[test]
    fn an_outcome_the_window_cannot_show_goes_to_the_main_window() {
        let mut m = Model {
            outcome: Some(failed()),
            ..Model::default()
        };
        assert!(m.hand_over());
        assert_eq!(m.view(), None);
        assert!(matches!(m.for_main.take(), Some(StuckOutcome::Failed { .. })));
        assert!(!m.hand_over(), "told once");
        let mut m = stuck(false);
        assert!(!m.hand_over(), "a stuck Stop has the main window line");
    }

    #[test]
    fn a_save_that_answers_after_the_limit_changes_nothing() {
        let mut m = with_edit();
        m.press(Button::Restart);
        m.saved(1, false, Instant::now());
        assert_eq!(m.saved(1, true, Instant::now()), Effect::Nothing);
        assert_eq!(m.view(), Some(View::SaveFailed { title: title() }));
    }

    #[test]
    fn a_click_reaches_the_model_only_after_the_guard_and_news_only_once() {
        let model = Mutex::new(Model::default());
        let stuck = Some(Stuck { lost_lines: false });
        assert!(note_stuck(&model, stuck));
        assert!(!note_stuck(&model, stuck));
        let t = Instant::now();
        assert_eq!(click(&model, Button::Restart, t), None, "not on screen");
        model.lock().appear(t);
        assert_eq!(click(&model, Button::Restart, t), None);
        assert_eq!(
            click(&model, Button::Restart, t + CLICK_GUARD),
            Some(Effect::Restart)
        );
    }

    #[test]
    fn eight_seconds_start_on_screen_and_a_refused_window_hands_over() {
        let outcome = || {
            Mutex::new(Model {
                outcome: Some(recovered(false)),
                ..Model::default()
            })
        };
        let model = outcome();
        let t = Instant::now();
        assert_eq!(after_show(&model, true, t), Shown::LeavesFrom(t));
        assert_eq!(after_show(&model, true, t + CLICK_GUARD), Shown::Nothing);
        let model = outcome();
        assert_eq!(after_show(&model, false, t), Shown::TellMain);
        assert_eq!(after_show(&model, false, t), Shown::Nothing);
        assert!(model.lock().for_main.is_some());
    }
}
