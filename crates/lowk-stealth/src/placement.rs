use crate::magnet::{self, Home, OVERLAY_DEFAULT, OVERLAY_EDGE, OVERLAY_MIN};
use lowk_types::{OverlayLayout, Rect};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Intent {
    Place {
        home: Home,
        own: Option<(f64, f64)>,
        scale: f64,
    },
    Fit {
        height: f64,
        above: f64,
    },
    DragStart {
        cursor: (f64, f64),
    },
    DragTo {
        cursor: (f64, f64),
    },
    DragEnd,
    ResizeStart {
        height: f64,
    },
    ResizeTo {
        dw: f64,
        dh: f64,
    },
    ResizeEnd,
    Moved {
        frame: Rect,
    },
    Hidden,
    Displays,
    HoldStart,
    Scale {
        scale: f64,
        at: (f64, f64),
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Native {
    Frame { panel: Rect, window: Rect, clip: bool },
    Origin { x: f64, y: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Save {
    pub home: Home,
    pub size: Option<(f64, f64)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Step {
    pub native: Option<Native>,
    pub save: Option<Save>,
}

fn within(r: Rect, d: Rect) -> bool {
    r.x >= d.x && r.y >= d.y && r.x + r.w <= d.x + d.w && r.y + r.h <= d.y + d.h
}

#[derive(Clone, Copy, Debug)]
enum Gesture {
    Drag {
        start: Rect,
        grab: (f64, f64),
        at: (f64, f64),
    },
    Resize {
        start: Rect,
    },
}

#[derive(Clone, Debug)]
pub struct Placement {
    home: Home,
    frame: Rect,
    window: Option<Rect>,
    above: f64,
    scale: f64,
    own: Option<(f64, f64)>,
    gesture: Option<Gesture>,
    pending: Option<(f64, f64)>,
    stale: bool,
    holding: Option<(f64, f64)>,
    revision: u32,
    seen: Option<Vec<Rect>>,
}

impl Placement {
    pub fn new(home: Home, own: Option<(f64, f64)>, scale: f64, displays: &[Rect]) -> (Self, Step) {
        let mut p = Self {
            home,
            frame: home.rect,
            window: None,
            above: 0.0,
            scale,
            own,
            gesture: None,
            pending: None,
            stale: false,
            holding: None,
            revision: 0,
            seen: None,
        };
        let step = p.apply(Intent::Place { home, own, scale }, displays);
        (p, step)
    }

    pub fn apply(&mut self, intent: Intent, displays: &[Rect]) -> Step {
        self.revision += 1;
        if self.seen.as_deref() != Some(displays) {
            self.seen = None;
        }
        match intent {
            Intent::Place { home, own, scale } => {
                (self.home, self.own, self.scale) = (home, own, scale);
                (self.gesture, self.pending) = (None, None);
                (self.stale, self.holding) = (false, None);
                let frame = home.panel(home.rect.h, self.edge(), displays);
                self.set(frame, 0.0, true, displays)
            }
            Intent::Fit { height, above } => {
                if self.holding.is_some() || self.gesture.is_some() {
                    self.pending = Some((height, above));
                    return Step::default();
                }
                self.pending = None;
                self.fit(height, above, displays)
            }
            Intent::DragStart { cursor } => {
                let step = self.finish(displays);
                let start = self.frame;
                self.gesture = Some(Gesture::Drag {
                    start,
                    grab: (start.x - cursor.0, start.y - cursor.1),
                    at: cursor,
                });
                step
            }
            Intent::DragTo { cursor } => self.drag_to(cursor, displays),
            Intent::ResizeStart { height } => {
                self.finish(displays);
                let panel = self.panel();
                let h = (height * self.scale).round();
                let y = if self.home.bottom {
                    panel.y + panel.h - h
                } else {
                    panel.y
                };
                let start = Rect { y, h, ..panel };
                self.gesture = Some(Gesture::Resize { start });
                self.set(start, 0.0, false, displays)
            }
            Intent::ResizeTo { dw, dh } => self.resize_to(dw, dh, displays),
            Intent::DragEnd | Intent::ResizeEnd => self.finish(displays),
            Intent::Moved { frame } => {
                let frame = Rect {
                    x: frame.x,
                    y: frame.y,
                    ..self.frame
                };
                let held = self.holding.take();
                let (x, y) = held.unwrap_or((self.frame.x, self.frame.y));
                if (frame.x - x).abs() < 1.0 && (frame.y - y).abs() < 1.0 {
                    if held.is_none() {
                        return Step::default();
                    }
                    (self.frame.x, self.frame.y) = (frame.x, frame.y);
                    return self.catch_up(Step::default(), displays);
                }
                let step = self.moved(frame, displays);
                self.catch_up(step, displays)
            }
            Intent::Hidden => {
                (self.pending, self.holding) = (None, None);
                self.finish(displays)
            }
            Intent::HoldStart => {
                self.holding.get_or_insert((self.frame.x, self.frame.y));
                Step::default()
            }
            Intent::Displays => {
                if self.holding.is_some() || self.gesture.is_some() {
                    self.stale = true;
                    return Step::default();
                }
                self.refit(displays)
            }
            Intent::Scale { scale, at } => {
                let ratio = scale / self.scale;
                self.scale = scale;
                self.home.rect.w = (self.home.rect.w * ratio).round();
                self.home.rect.h = (self.home.rect.h * ratio).round();
                self.frame.w = (self.frame.w * ratio).round();
                self.frame.h = (self.frame.h * ratio).round();
                self.above = (self.above * ratio).round();
                if let Some(Gesture::Drag { grab, at, .. }) = &mut self.gesture {
                    *grab = (grab.0 * ratio, grab.1 * ratio);
                    let at = *at;
                    self.drag_to(at, displays);
                    return self.set(self.frame, self.above, true, displays);
                }
                if self.holding.is_some() {
                    (self.frame.x, self.frame.y) = at;
                    return self.set(self.frame, self.above, true, displays);
                }
                if self.gesture.is_some() {
                    self.stale = true;
                    return Step::default();
                }
                self.refit(displays)
            }
        }
    }

    pub fn unchanged(&self, displays: &[Rect], window: Rect) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() < 1.0;
        let at = self.frame;
        self.seen.as_deref() == Some(displays)
            && near(window.x, at.x)
            && near(window.y, at.y)
            && near(window.w, at.w)
            && near(window.h, at.h)
    }

    pub fn layout(&self, displays: &[Rect]) -> OverlayLayout {
        let k = self.scale;
        let display = self.home.display(displays);
        let tall = display.map_or(900.0, |d| d.h / k);
        let own = self.own.map(|(_, h)| h);
        let limit = magnet::overlay_limit(tall);
        let panel = self.panel();
        let window = self.window.unwrap_or(self.frame);
        let inset = if self.home.bottom {
            window.y + window.h - panel.y - panel.h
        } else {
            panel.y - window.y
        };
        OverlayLayout {
            bottom: self.home.bottom,
            height: panel.h / k,
            above: self.above / k,
            limit: own.map_or(limit, |h| limit.max(h.min(tall - 2.0 * OVERLAY_EDGE))),
            own,
            inset: inset / k,
            revision: self.revision,
        }
    }

    fn edge(&self) -> f64 {
        OVERLAY_EDGE * self.scale
    }

    fn panel(&self) -> Rect {
        Rect {
            y: self.frame.y + self.above,
            h: self.frame.h - self.above,
            ..self.frame
        }
    }

    fn set(&mut self, frame: Rect, above: f64, clip: bool, displays: &[Rect]) -> Step {
        let was = self.window.map(|window| (self.panel(), window));
        let panel = Rect {
            y: frame.y + above,
            h: frame.h - above,
            ..frame
        };
        let window = self.home.window(panel, was, displays);
        (self.frame, self.above, self.window) = (frame, above, Some(window));
        Step {
            native: Some(Native::Frame {
                panel: frame,
                window,
                clip,
            }),
            save: None,
        }
    }

    fn fit(&mut self, height: f64, above: f64, displays: &[Rect]) -> Step {
        let panel = self
            .home
            .panel(height.max(OVERLAY_MIN.1) * self.scale, self.edge(), displays);
        let room = self.home.display(displays).map_or(0.0, |d| panel.y - d.y);
        let above = (above * self.scale).max(0.0).min(room.max(0.0)).round();
        let frame = Rect {
            y: panel.y - above,
            h: panel.h + above,
            ..panel
        };
        self.set(frame, above, true, displays)
    }

    fn refit(&mut self, displays: &[Rect]) -> Step {
        self.stale = false;
        self.seen = Some(displays.to_vec());
        let mut frame = self.panel();
        let display = self.home.display(displays);
        if let Some(d) = display.filter(|d| within(self.home.rect, *d)) {
            self.home.screen = Some(d);
        }
        if !display.is_some_and(|d| within(frame, d)) {
            frame = self.home.panel(frame.h, self.edge(), displays);
        }
        self.set(frame, 0.0, true, displays)
    }

    fn drag_to(&mut self, cursor: (f64, f64), displays: &[Rect]) -> Step {
        let Some(Gesture::Drag { grab, at, .. }) = &mut self.gesture else {
            return Step::default();
        };
        *at = cursor;
        let want = (cursor.0 + grab.0, cursor.1 + grab.1);
        let centre = (want.0 + self.frame.w / 2.0, want.1 + self.frame.h / 2.0);
        let (x, y) = magnet::clamp_origin(want, (self.frame.w, self.frame.h), centre, displays);
        if let Some(w) = &mut self.window {
            w.x += x - self.frame.x;
            w.y += y - self.frame.y;
        }
        (self.frame.x, self.frame.y) = (x, y);
        Step {
            native: Some(Native::Origin { x, y }),
            save: None,
        }
    }

    fn resize_to(&mut self, dw: f64, dh: f64, displays: &[Rect]) -> Step {
        let Some(Gesture::Resize { start: s }) = self.gesture else {
            return Step::default();
        };
        let (k, edge, bottom) = (self.scale, self.edge(), self.home.bottom);
        let display = self.home.display(displays);
        let room = display.map_or((0.0, 0.0), |d| {
            let tall = if bottom {
                s.y + s.h - d.y - edge
            } else {
                d.y + d.h - edge - s.y
            };
            ((d.x + d.w - edge - s.x) / k, tall / k)
        });
        let dh = if bottom { -dh } else { dh };
        let (w, h) = magnet::clamp_overlay_size((s.w / k + dw, s.h / k + dh), room);
        let (w, h) = ((w * k).round(), (h * k).round());
        let frame = Rect {
            x: s.x,
            y: if bottom { s.y + s.h - h } else { s.y },
            w,
            h,
        };
        self.home = Home {
            rect: frame,
            bottom,
            screen: display,
        };
        self.set(frame, 0.0, false, displays)
    }

    fn moved(&mut self, frame: Rect, displays: &[Rect]) -> Step {
        let panel = Rect {
            y: frame.y + self.above,
            h: frame.h - self.above,
            ..frame
        };
        let tall = self.own.map_or(OVERLAY_DEFAULT.1, |(_, h)| h) * self.scale;
        self.home = Home::place(panel, displays).with_height(tall);
        let mut step = self.set(frame, self.above, true, displays);
        step.save = Some(Save {
            home: self.home,
            size: None,
        });
        step
    }

    fn finish(&mut self, displays: &[Rect]) -> Step {
        let step = match self.gesture.take() {
            None => return Step::default(),
            Some(Gesture::Drag { start, .. }) => {
                if (self.frame.x - start.x).abs() < 1.0 && (self.frame.y - start.y).abs() < 1.0 {
                    Step::default()
                } else {
                    self.moved(self.frame, displays)
                }
            }
            Some(Gesture::Resize { start }) => {
                self.pending = None;
                let resized = self.panel() != start;
                let mut step = self.set(self.frame, self.above, true, displays);
                if resized {
                    let r = self.home.rect;
                    let own = ((r.w / self.scale).round(), (r.h / self.scale).round());
                    self.own = Some(own);
                    step.save = Some(Save {
                        home: self.home,
                        size: Some(own),
                    });
                }
                step
            }
        };
        self.catch_up(step, displays)
    }

    fn catch_up(&mut self, mut step: Step, displays: &[Rect]) -> Step {
        if self.stale {
            step.native = self.refit(displays).native;
        }
        if let Some((height, above)) = self.pending.take() {
            step.native = self.fit(height, above, displays).native;
        }
        step
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1440.0,
        h: 900.0,
    };

    fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    fn at(rect: Rect, own: Option<(f64, f64)>, screen: Rect) -> Placement {
        Placement::new(Home::place(rect, &[screen]), own, 1.0, &[screen]).0
    }

    fn inside(p: &Placement, screen: Rect) -> bool {
        let f = p.panel();
        f.x >= screen.x
            && f.y >= screen.y
            && f.x + f.w <= screen.x + screen.w
            && f.y + f.h <= screen.y + screen.h
    }

    fn fit(height: f64) -> Intent {
        Intent::Fit { height, above: 0.0 }
    }

    #[test]
    fn commands_in_any_order_keep_the_panel_on_screen_and_number_every_layout() {
        let intents = [
            fit(640.0),
            Intent::DragStart { cursor: (0.0, 0.0) },
            Intent::DragTo {
                cursor: (900.0, 900.0),
            },
            Intent::DragEnd,
            Intent::ResizeStart { height: 300.0 },
            Intent::ResizeTo { dw: 90.0, dh: 2000.0 },
            Intent::Hidden,
            Intent::Displays,
        ];
        let mut order: Vec<usize> = (0..intents.len()).collect();
        for round in 0..5000u64 {
            let mut seed = round.wrapping_mul(2654435761).wrapping_add(1);
            for i in (1..order.len()).rev() {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                order.swap(i, (seed % (i as u64 + 1)) as usize);
            }
            let mut p = at(r(420.0, 48.0, 600.0, 384.0), None, SCREEN);
            let mut last = p.layout(&[SCREEN]).revision;
            for &i in &order {
                p.apply(intents[i], &[SCREEN]);
                let layout = p.layout(&[SCREEN]);
                assert!(layout.revision > last, "{order:?}");
                last = layout.revision;
                assert!(
                    inside(&p, SCREEN),
                    "{order:?} after {:?}: {:?}",
                    intents[i],
                    p.panel()
                );
            }
            p.apply(Intent::Hidden, &[SCREEN]);
            assert!(p.gesture.is_none() && p.pending.is_none(), "{order:?}");
        }
    }

    #[test]
    fn a_fit_waits_for_the_hold_move_and_the_gesture_to_end() {
        let mut p = at(r(420.0, 48.0, 600.0, 384.0), None, SCREEN);
        p.apply(Intent::HoldStart, &[SCREEN]);
        assert_eq!(p.apply(fit(600.0), &[SCREEN]), Step::default());
        assert_eq!(p.panel().h, 384.0);
        p.apply(
            Intent::Moved {
                frame: r(100.0, 60.0, 600.0, 384.0),
            },
            &[SCREEN],
        );
        assert_eq!(p.panel(), r(100.0, 60.0, 600.0, 600.0));
        p.apply(Intent::DragStart { cursor: (0.0, 0.0) }, &[SCREEN]);
        assert_eq!(p.apply(fit(200.0), &[SCREEN]), Step::default());
        assert_eq!(p.panel().h, 600.0);
        p.apply(Intent::DragTo { cursor: (10.0, 10.0) }, &[SCREEN]);
        p.apply(Intent::DragEnd, &[SCREEN]);
        assert_eq!(p.panel().h, 200.0);
    }

    #[test]
    fn hiding_ends_a_gesture_and_keeps_what_the_user_did() {
        let mut p = at(r(420.0, 48.0, 600.0, 384.0), None, SCREEN);
        p.apply(Intent::DragStart { cursor: (0.0, 0.0) }, &[SCREEN]);
        p.apply(
            Intent::DragTo {
                cursor: (-100.0, 0.0),
            },
            &[SCREEN],
        );
        let step = p.apply(Intent::Hidden, &[SCREEN]);
        assert_eq!(step.save.map(|s| s.home.rect.x), Some(320.0));
        assert_eq!(
            p.apply(Intent::DragTo { cursor: (50.0, 0.0) }, &[SCREEN]),
            Step::default()
        );
    }

    #[test]
    fn the_menu_room_is_capped_and_the_side_does_not_change_on_a_720_screen() {
        let screen = r(0.0, 0.0, 1280.0, 720.0);
        let mut p = at(r(300.0, 328.0, 600.0, 384.0), None, screen);
        let bottom = p.layout(&[screen]).bottom;
        assert!(bottom);
        for _ in 0..3 {
            p.apply(
                Intent::Fit {
                    height: 480.0,
                    above: 500.0,
                },
                &[screen],
            );
            let l = p.layout(&[screen]);
            assert_eq!((l.bottom, l.height, l.above), (bottom, 480.0, 232.0));
            assert!(inside(&p, screen));
        }
    }

    #[test]
    fn a_resize_starts_from_the_height_on_screen() {
        for (y, fixed_top) in [(48.0, true), (480.0, false)] {
            let mut p = at(r(420.0, y, 600.0, 384.0), None, SCREEN);
            p.apply(fit(600.0), &[SCREEN]);
            let tall = p.panel();
            p.apply(Intent::ResizeStart { height: 450.0 }, &[SCREEN]);
            let start = p.panel();
            assert_eq!(start.h, 450.0);
            if fixed_top {
                assert_eq!(start.y, tall.y);
            } else {
                assert_eq!(start.y + start.h, tall.y + tall.h);
            }
            p.apply(Intent::ResizeTo { dw: 0.0, dh: 0.0 }, &[SCREEN]);
            assert_eq!(p.panel().h, 450.0);
            assert_eq!(p.apply(Intent::ResizeEnd, &[SCREEN]).save, None);
        }
    }

    #[test]
    fn a_saved_height_above_the_automatic_limit_opens_as_saved() {
        let p = at(r(420.0, 8.0, 600.0, 820.0), Some((600.0, 820.0)), SCREEN);
        let l = p.layout(&[SCREEN]);
        assert_eq!((l.height, l.limit, l.own), (820.0, 820.0, Some(820.0)));
        let p = at(r(420.0, 8.0, 600.0, 1000.0), Some((600.0, 1000.0)), SCREEN);
        let l = p.layout(&[SCREEN]);
        assert_eq!((l.height, l.limit), (884.0, 884.0));
        let p = at(r(420.0, 48.0, 600.0, 300.0), Some((600.0, 300.0)), SCREEN);
        assert_eq!(p.layout(&[SCREEN]).limit, magnet::overlay_limit(900.0));
    }

    #[test]
    fn a_dock_or_taskbar_change_does_not_move_a_panel_that_still_fits() {
        let work = r(0.0, 25.0, 1440.0, 875.0);
        let mut p = at(r(400.0, 300.0, 600.0, 384.0), None, work);
        let before = p.panel();
        let docked = r(0.0, 25.0, 1440.0, 800.0);
        p.apply(Intent::Displays, &[docked]);
        assert_eq!(p.panel(), before);
        p.apply(fit(384.0), &[docked]);
        assert_eq!(p.panel(), before);
        let tall_dock = r(0.0, 25.0, 1440.0, 600.0);
        p.apply(Intent::Displays, &[tall_dock]);
        assert!(inside(&p, tall_dock), "{:?}", p.panel());
        let mut p = at(r(400.0, 60.0, 600.0, 700.0), None, work);
        p.apply(fit(200.0), &[work]);
        let short = p.panel();
        p.apply(Intent::Displays, &[tall_dock]);
        assert_eq!(p.panel(), short);
    }

    #[test]
    fn a_display_change_during_a_gesture_is_applied_when_it_ends() {
        let (main, second) = (SCREEN, r(1440.0, 0.0, 1920.0, 1080.0));
        let home = Home::place(r(2000.0, 100.0, 600.0, 384.0), &[main, second]);
        let mut p = Placement::new(home, None, 1.0, &[main, second]).0;
        p.apply(Intent::DragStart { cursor: (0.0, 0.0) }, &[main, second]);
        assert_eq!(p.apply(Intent::Displays, &[main]), Step::default());
        p.apply(Intent::DragEnd, &[main]);
        assert!(inside(&p, main), "{:?}", p.panel());
    }

    #[test]
    fn a_panel_returns_when_its_display_returns() {
        let (main, second) = (SCREEN, r(1440.0, 0.0, 1920.0, 1080.0));
        let home = Home::place(r(2000.0, 100.0, 600.0, 384.0), &[main, second]);
        let mut p = Placement::new(home, None, 1.0, &[main, second]).0;
        let before = p.panel();
        p.apply(Intent::Displays, &[main]);
        assert!(inside(&p, main), "{:?}", p.panel());
        p.apply(Intent::Displays, &[main, second]);
        assert_eq!(p.panel(), before);
    }

    #[test]
    fn a_new_scale_during_a_gesture_is_applied_when_it_ends() {
        let mut p = at(r(420.0, 48.0, 600.0, 384.0), None, SCREEN);
        p.apply(Intent::ResizeStart { height: 384.0 }, &[SCREEN]);
        assert_eq!(
            p.apply(
                Intent::Scale {
                    scale: 1.5,
                    at: (0.0, 0.0)
                },
                &[SCREEN]
            ),
            Step::default()
        );
        let step = p.apply(Intent::ResizeEnd, &[SCREEN]);
        assert!(
            matches!(step.native, Some(Native::Frame { panel, .. }) if panel.w == 900.0),
            "{step:?}"
        );
    }

    #[test]
    fn a_press_or_a_move_report_that_changes_nothing_saves_nothing() {
        let mut p = at(r(420.0, 48.0, 600.0, 384.0), None, SCREEN);
        p.apply(Intent::DragStart { cursor: (0.0, 0.0) }, &[SCREEN]);
        assert_eq!(p.apply(Intent::DragEnd, &[SCREEN]), Step::default());
        let frame = p.panel();
        assert_eq!(p.apply(Intent::Moved { frame }, &[SCREEN]), Step::default());
    }

    const WIDE: [Rect; 2] = [
        Rect {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1080.0,
        },
        Rect {
            x: 1920.0,
            y: 0.0,
            w: 2880.0,
            h: 1620.0,
        },
    ];

    fn carried() -> (Placement, Step) {
        let home = Home::place(r(420.0, 48.0, 600.0, 384.0), &WIDE);
        let mut p = Placement::new(home, None, 1.0, &WIDE).0;
        p.apply(Intent::HoldStart, &WIDE);
        let step = p.apply(
            Intent::Scale {
                scale: 1.5,
                at: (2400.0, 100.0),
            },
            &WIDE,
        );
        (p, step)
    }

    #[test]
    fn a_new_scale_under_hold_to_move_resizes_the_panel_where_it_is_carried() {
        let (_, step) = carried();
        assert!(
            matches!(step.native, Some(Native::Frame { panel, clip: true, .. }) if panel == r(2400.0, 100.0, 900.0, 576.0)),
            "{step:?}"
        );
        assert_eq!(step.save, None);
    }

    #[test]
    fn a_new_scale_processed_after_the_key_is_released_keeps_the_drop() {
        let (mut p, step) = carried();
        let reported = match step.native {
            Some(Native::Frame { panel, .. }) => panel,
            _ => r(2400.0, 100.0, 600.0, 2000.0),
        };
        let drop = p.apply(Intent::Moved { frame: reported }, &WIDE);
        assert_eq!(p.panel(), r(2400.0, 100.0, 900.0, 576.0));
        assert_eq!(drop.save.map(|s| s.home.rect.x), Some(2400.0));
    }

    #[test]
    fn a_height_that_arrived_during_a_resize_does_not_override_it() {
        let mut p = at(r(420.0, 48.0, 600.0, 384.0), None, SCREEN);
        p.apply(Intent::ResizeStart { height: 384.0 }, &[SCREEN]);
        p.apply(fit(600.0), &[SCREEN]);
        p.apply(Intent::ResizeTo { dw: 0.0, dh: 50.0 }, &[SCREEN]);
        p.apply(Intent::ResizeEnd, &[SCREEN]);
        assert_eq!(p.panel().h, 434.0);
    }

    #[test]
    fn a_new_scale_during_a_drag_keeps_the_panel_under_the_cursor() {
        let home = Home::place(r(420.0, 48.0, 600.0, 384.0), &WIDE);
        let mut p = Placement::new(home, None, 1.0, &WIDE).0;
        p.apply(
            Intent::DragStart {
                cursor: (500.0, 60.0),
            },
            &WIDE,
        );
        let drag = Intent::DragTo {
            cursor: (2100.0, 160.0),
        };
        p.apply(drag, &WIDE);
        let scale = Intent::Scale {
            scale: 1.5,
            at: (0.0, 0.0),
        };
        let step = p.apply(scale, &WIDE);
        assert!(
            matches!(step.native, Some(Native::Frame { panel, .. }) if panel == r(1980.0, 142.0, 900.0, 576.0)),
            "{step:?}"
        );
        p.apply(drag, &WIDE);
        assert_eq!(p.panel(), r(1980.0, 142.0, 900.0, 576.0));
    }

    #[test]
    fn hiding_drops_a_height_that_was_waiting() {
        let mut p = at(r(420.0, 48.0, 600.0, 384.0), None, SCREEN);
        p.apply(Intent::HoldStart, &[SCREEN]);
        p.apply(fit(600.0), &[SCREEN]);
        p.apply(Intent::Hidden, &[SCREEN]);
        p.apply(
            Intent::Moved {
                frame: r(100.0, 60.0, 600.0, 384.0),
            },
            &[SCREEN],
        );
        assert_eq!(p.panel().h, 384.0);
    }

    #[test]
    fn a_drop_on_the_same_spot_still_applies_the_waiting_height() {
        let mut p = at(r(420.0, 48.0, 600.0, 384.0), None, SCREEN);
        p.apply(Intent::HoldStart, &[SCREEN]);
        p.apply(fit(600.0), &[SCREEN]);
        let frame = p.panel();
        p.apply(Intent::Moved { frame }, &[SCREEN]);
        assert_eq!(p.panel().h, 600.0);
    }

    #[test]
    fn a_new_scale_also_scales_the_room_above_the_panel() {
        let screen = r(0.0, 0.0, 2160.0, 1350.0);
        let mut p = at(r(630.0, 800.0, 600.0, 384.0), None, screen);
        p.apply(
            Intent::Fit {
                height: 384.0,
                above: 100.0,
            },
            &[screen],
        );
        p.apply(Intent::HoldStart, &[screen]);
        let at = (p.frame.x, p.frame.y);
        p.apply(Intent::Scale { scale: 1.5, at }, &[screen]);
        assert_eq!((p.above, p.panel().h), (150.0, 576.0));
    }

    fn tap(p: &mut Placement, displays: &[Rect]) -> Step {
        p.apply(Intent::HoldStart, displays);
        let frame = p.panel();
        p.apply(Intent::Moved { frame }, displays)
    }

    #[test]
    fn a_tap_on_the_move_key_keeps_the_home_on_an_unplugged_display() {
        let (main, second) = (SCREEN, r(1440.0, 0.0, 1920.0, 1080.0));
        let home = Home::place(r(2000.0, 100.0, 600.0, 384.0), &[main, second]);
        let mut p = Placement::new(home, None, 1.0, &[main, second]).0;
        let before = p.panel();
        p.apply(Intent::Displays, &[main]);
        assert_eq!(tap(&mut p, &[main]).save, None);
        p.apply(Intent::Displays, &[main, second]);
        assert_eq!(p.panel(), before);
    }

    #[test]
    fn a_tap_on_the_move_key_keeps_the_home_under_a_tall_answer() {
        let mut p = at(r(420.0, 480.0, 600.0, 384.0), None, SCREEN);
        p.apply(fit(880.0), &[SCREEN]);
        assert_eq!(tap(&mut p, &[SCREEN]).save, None);
        p.apply(fit(384.0), &[SCREEN]);
        assert_eq!(p.panel(), r(420.0, 480.0, 600.0, 384.0));
    }

    #[test]
    fn a_display_change_under_the_move_key_waits_for_the_drop() {
        let mut p = at(r(420.0, 480.0, 600.0, 384.0), None, SCREEN);
        let short = r(0.0, 0.0, 1440.0, 600.0);
        p.apply(Intent::HoldStart, &[SCREEN]);
        assert_eq!(p.apply(Intent::Displays, &[short]), Step::default());
        let frame = p.panel();
        p.apply(Intent::Moved { frame }, &[short]);
        assert!(inside(&p, short), "{:?}", p.panel());
    }

    #[test]
    fn hiding_or_placing_again_ends_a_hold() {
        let home = Home::place(r(420.0, 48.0, 600.0, 384.0), &[SCREEN]);
        let place = Intent::Place {
            home,
            own: None,
            scale: 1.0,
        };
        for end in [Intent::Hidden, place] {
            let mut p = at(r(420.0, 48.0, 600.0, 384.0), None, SCREEN);
            p.apply(Intent::HoldStart, &[SCREEN]);
            p.apply(end, &[SCREEN]);
            p.apply(fit(600.0), &[SCREEN]);
            assert_eq!(p.panel().h, 600.0, "{end:?}");
        }
    }

    #[test]
    fn a_new_scale_recomputes_size_window_and_layout() {
        let screen = r(0.0, 0.0, 2160.0, 1350.0);
        let mut p = at(r(630.0, 72.0, 600.0, 384.0), None, screen);
        let step = p.apply(
            Intent::Scale {
                scale: 1.5,
                at: (0.0, 0.0),
            },
            &[screen],
        );
        let Some(Native::Frame { panel, window, clip }) = step.native else {
            panic!("{step:?}")
        };
        assert_eq!((panel, clip), (r(630.0, 72.0, 900.0, 576.0), true));
        assert_eq!((window.w, window.h), (900.0, 2700.0));
        let l = p.layout(&[screen]);
        assert_eq!((l.height, l.limit), (384.0, 600.0));
    }

    #[test]
    fn a_resize_by_hand_is_saved_in_logical_units_at_any_scale() {
        let screen = r(0.0, 0.0, 2160.0, 1350.0);
        let home = Home::place(r(630.0, 72.0, 900.0, 576.0), &[screen]);
        let mut p = Placement::new(home, None, 1.5, &[screen]).0;
        p.apply(Intent::ResizeStart { height: 384.0 }, &[screen]);
        p.apply(Intent::ResizeTo { dw: 100.0, dh: 100.0 }, &[screen]);
        let save = p.apply(Intent::ResizeEnd, &[screen]).save.unwrap();
        assert_eq!(save.size, Some((700.0, 484.0)));
        assert_eq!(p.layout(&[screen]).own, Some(484.0));
    }

    fn notify(p: &mut Placement, displays: &[Rect], window: Rect) -> Step {
        if p.unchanged(displays, window) {
            return Step::default();
        }
        p.apply(Intent::Displays, displays)
    }

    #[test]
    fn a_repeated_display_notification_does_nothing_unless_the_window_or_the_screens_moved() {
        let mut p = at(r(420.0, 480.0, 600.0, 384.0), None, SCREEN);
        p.apply(
            Intent::Fit {
                height: 384.0,
                above: 100.0,
            },
            &[SCREEN],
        );
        let shown = p.frame;
        assert!(notify(&mut p, &[SCREEN], shown).native.is_some());
        p.apply(
            Intent::Fit {
                height: 384.0,
                above: 100.0,
            },
            &[SCREEN],
        );
        let shown = p.frame;
        for _ in 0..3 {
            assert_eq!(notify(&mut p, &[SCREEN], shown), Step::default());
        }
        assert_eq!(p.above, 100.0);

        let pushed = Rect { y: 0.0, ..shown };
        let back = notify(&mut p, &[SCREEN], pushed).native;
        assert!(
            matches!(back, Some(Native::Frame { panel, .. }) if panel == p.panel()),
            "{back:?}"
        );

        let shown = p.frame;
        let docked = r(0.0, 0.0, 1440.0, 700.0);
        assert!(notify(&mut p, &[docked], shown).native.is_some());
        assert!(inside(&p, docked), "{:?}", p.panel());
    }

    #[test]
    fn screens_that_changed_and_returned_between_notifications_are_applied_again() {
        let mut p = at(r(420.0, 48.0, 600.0, 384.0), None, SCREEN);
        p.apply(Intent::Displays, &[SCREEN]);
        p.apply(fit(384.0), &[r(0.0, 0.0, 1440.0, 700.0)]);
        assert!(!p.unchanged(&[SCREEN], p.frame));
    }
}
