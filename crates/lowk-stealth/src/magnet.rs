use lowk_types::Rect;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Magnet {
    grab: (f64, f64),
    size: (f64, f64),
}

impl Magnet {
    pub fn begin(origin: (f64, f64), size: (f64, f64), cursor: (f64, f64)) -> Self {
        Self {
            grab: (origin.0 - cursor.0, origin.1 - cursor.1),
            size,
        }
    }

    pub fn target(&self, cursor: (f64, f64), displays: &[Rect]) -> (f64, f64) {
        clamp_origin(
            (cursor.0 + self.grab.0, cursor.1 + self.grab.1),
            self.size,
            cursor,
            displays,
        )
    }
}

fn contains(r: &Rect, p: (f64, f64)) -> bool {
    p.0 >= r.x && p.0 < r.x + r.w && p.1 >= r.y && p.1 < r.y + r.h
}

fn dist2(r: &Rect, p: (f64, f64)) -> f64 {
    let dx = (r.x - p.0).max(0.0).max(p.0 - (r.x + r.w));
    let dy = (r.y - p.1).max(0.0).max(p.1 - (r.y + r.h));
    dx * dx + dy * dy
}

pub fn display_for(p: (f64, f64), displays: &[Rect]) -> Option<Rect> {
    displays
        .iter()
        .find(|d| contains(d, p))
        .or_else(|| displays.iter().min_by(|a, b| dist2(a, p).total_cmp(&dist2(b, p))))
        .copied()
}

pub fn display_key(d: &Rect) -> String {
    format!("{:.0},{:.0},{:.0}x{:.0}", d.x, d.y, d.w, d.h)
}

pub fn clamp_origin(
    origin: (f64, f64),
    size: (f64, f64),
    cursor: (f64, f64),
    displays: &[Rect],
) -> (f64, f64) {
    let Some(d) = display_for(cursor, displays) else {
        return origin;
    };
    let max_x = (d.x + d.w - size.0).max(d.x);
    let max_y = (d.y + d.h - size.1).max(d.y);
    (origin.0.clamp(d.x, max_x), origin.1.clamp(d.y, max_y))
}

pub const OVERLAY_MIN: (f64, f64) = (560.0, 172.0);
pub const OVERLAY_MAX: (f64, f64) = (1400.0, 1000.0);
pub const OVERLAY_DEFAULT: (f64, f64) = (600.0, 384.0);

pub fn clamp_overlay_size(want: (f64, f64), screen: (f64, f64)) -> (f64, f64) {
    if !want.0.is_finite() || !want.1.is_finite() {
        return clamp_overlay_size(OVERLAY_DEFAULT, screen);
    }
    let max_w = OVERLAY_MAX
        .0
        .min(if screen.0 > 0.0 { screen.0 } else { OVERLAY_MAX.0 });
    let max_h = OVERLAY_MAX
        .1
        .min(if screen.1 > 0.0 { screen.1 } else { OVERLAY_MAX.1 });
    let min_w = OVERLAY_MIN.0.min(max_w);
    let min_h = OVERLAY_MIN.1.min(max_h);
    (
        want.0.clamp(min_w, max_w).round(),
        want.1.clamp(min_h, max_h).round(),
    )
}

pub const OVERLAY_EDGE: f64 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Home {
    pub rect: Rect,
    pub bottom: bool,
    pub screen: Option<Rect>,
}

impl Home {
    pub fn place(rect: Rect, displays: &[Rect]) -> Self {
        let mid = rect.y + rect.h / 2.0;
        let screen = display_for((rect.x + rect.w / 2.0, mid), displays);
        let bottom = screen.is_some_and(|d| mid > d.y + d.h / 2.0);
        Self { rect, bottom, screen }
    }

    pub fn with_height(self, h: f64) -> Self {
        let mut rect = self.rect;
        if self.bottom {
            rect.y += rect.h - h;
        }
        rect.h = h;
        Self { rect, ..self }
    }

    fn moved(self, to: &Rect, displays: &[Rect]) -> Self {
        let Some(from) = self.screen.filter(|s| !displays.contains(s)) else {
            return self;
        };
        let share = |at: f64, size: f64, start: f64, room: f64, new_start: f64, new_room: f64| {
            let part = ((at - start) / (room - size).max(1.0)).clamp(0.0, 1.0);
            new_start + part * (new_room - size).max(0.0)
        };
        let r = self.rect;
        let rect = Rect {
            x: share(r.x, r.w, from.x, from.w, to.x, to.w),
            y: share(r.y, r.h, from.y, from.h, to.y, to.h),
            ..r
        };
        Self { rect, ..self }
    }

    pub fn display(&self, displays: &[Rect]) -> Option<Rect> {
        let r = self.rect;
        let y = if self.bottom { r.y + r.h } else { r.y };
        display_for((r.x + r.w / 2.0, y), displays)
    }

    pub fn window(&self, panel: Rect, was: Option<(Rect, Rect)>, displays: &[Rect]) -> Rect {
        let Some(d) = self.display(displays) else {
            return panel;
        };
        let held = |r: Rect| if self.bottom { r.y + r.h } else { r.y };
        let at = |y: f64| Rect {
            y,
            h: (2.0 * d.h).round(),
            ..panel
        };
        was.map(|(panel_was, window_was)| at(window_was.y + held(panel) - held(panel_was)))
            .filter(|w| w.y <= d.y && w.y + w.h >= d.y + d.h)
            .unwrap_or_else(|| at((held(panel) - d.h).round()))
    }

    pub fn panel(&self, h: f64, edge: f64, displays: &[Rect]) -> Rect {
        let Some(d) = self.display(displays) else {
            return self.with_height(h).rect;
        };
        let h = h.min(d.h - 2.0 * edge);
        let r = self.moved(&d, displays).with_height(h).rect;
        let w = r.w.min(d.w - 2.0 * edge);
        Rect {
            x: r.x.clamp(d.x + edge, d.x + d.w - edge - w).round(),
            y: r.y.clamp(d.y + edge, d.y + d.h - edge - h).round(),
            w: w.round(),
            h: h.round(),
        }
    }
}

pub fn overlay_limit(display_h: f64) -> f64 {
    (display_h * 2.0 / 3.0)
        .min(OVERLAY_MAX.1)
        .min(display_h - 80.0)
        .max(OVERLAY_MIN.1)
        .round()
}

pub fn flip_y(r: Rect, primary_height: f64) -> Rect {
    Rect {
        x: r.x,
        y: primary_height - (r.y + r.h),
        w: r.w,
        h: r.h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn no_jump_on_grab() {
        let m = Magnet::begin((100.0, 200.0), (360.0, 160.0), (150.0, 230.0));
        let d = [r(0.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(m.target((150.0, 230.0), &d), (100.0, 200.0));
        assert_eq!(m.target((200.0, 300.0), &d), (150.0, 270.0));
    }

    #[test]
    fn clamps_to_display() {
        let m = Magnet::begin((100.0, 100.0), (360.0, 160.0), (100.0, 100.0));
        let d = [r(0.0, 0.0, 1000.0, 800.0)];
        assert_eq!(m.target((-500.0, -500.0), &d), (0.0, 0.0));
        assert_eq!(m.target((999.0, 799.0), &d), (640.0, 640.0));
    }

    #[test]
    fn follows_cursor_across_displays() {
        let m = Magnet::begin((10.0, 10.0), (100.0, 50.0), (10.0, 10.0));
        let d = [r(0.0, 0.0, 1000.0, 800.0), r(1000.0, 0.0, 1000.0, 800.0)];
        let t = m.target((1500.0, 100.0), &d);
        assert_eq!(t, (1500.0, 100.0));
        let t = m.target((1005.0, 100.0), &d);
        assert!(t.0 >= 1000.0);
    }

    #[test]
    fn nearest_display_when_cursor_is_outside() {
        let d = [r(0.0, 0.0, 100.0, 100.0), r(500.0, 0.0, 100.0, 100.0)];
        assert_eq!(display_for((450.0, 50.0), &d).unwrap().x, 500.0);
        assert_eq!(display_for((-10.0, 50.0), &d).unwrap().x, 0.0);
        assert!(display_for((0.0, 0.0), &[]).is_none());
    }

    #[test]
    fn overlay_size_is_clamped_to_min_max_and_screen() {
        let screen = (1440.0, 900.0);
        assert_eq!(clamp_overlay_size((600.0, 384.0), screen), (600.0, 384.0));
        assert_eq!(clamp_overlay_size((100.0, 100.0), screen), OVERLAY_MIN);
        assert_eq!(clamp_overlay_size((700.0, 250.0), screen), (700.0, 250.0));
        assert_eq!(clamp_overlay_size((5000.0, 5000.0), screen), (1400.0, 900.0));
        assert_eq!(
            clamp_overlay_size((5000.0, 5000.0), (3000.0, 2000.0)),
            OVERLAY_MAX
        );
        assert_eq!(clamp_overlay_size((600.0, 384.0), (500.0, 300.0)), (500.0, 300.0));
        assert_eq!(clamp_overlay_size((700.5, 400.4), (0.0, 0.0)), (701.0, 400.0));
        assert_eq!(clamp_overlay_size((f64::NAN, 10.0), screen), OVERLAY_DEFAULT);
    }

    #[test]
    fn upper_half_grows_down_and_lower_half_grows_up() {
        let d = [r(0.0, 0.0, 1440.0, 900.0)];
        let top = Home::place(r(420.0, 48.0, 600.0, 384.0), &d);
        assert_eq!(top.panel(600.0, 8.0, &d), r(420.0, 48.0, 600.0, 600.0));
        assert_eq!(top.panel(172.0, 8.0, &d), r(420.0, 48.0, 600.0, 172.0));
        let low = Home::place(r(420.0, 480.0, 600.0, 384.0), &d);
        assert!(low.bottom);
        assert_eq!(low.panel(600.0, 8.0, &d), r(420.0, 264.0, 600.0, 600.0));
        assert_eq!(low.panel(172.0, 8.0, &d), r(420.0, 692.0, 600.0, 172.0));
    }

    #[test]
    fn the_window_stays_put_while_the_panel_changes_height() {
        let d = [r(0.0, 0.0, 1440.0, 900.0)];
        for (y, window_y) in [(480.0, -36.0), (48.0, -852.0)] {
            let home = Home::place(r(420.0, y, 600.0, 384.0), &d);
            let mut was = None;
            for h in [172.0, 384.0, 600.0, 240.0] {
                let panel = home.panel(h, 8.0, &d);
                let window = home.window(panel, was, &d);
                assert_eq!(window, r(420.0, window_y, 600.0, 1800.0));
                was = Some((panel, window));
            }
        }
        let alone = r(420.0, 480.0, 600.0, 384.0);
        assert_eq!(Home::place(alone, &d).window(alone, None, &[]), alone);
    }

    #[test]
    fn a_drop_across_the_middle_leaves_the_window_where_the_drag_put_it() {
        let d = [r(0.0, 0.0, 1440.0, 900.0)];
        let mut panel = r(420.0, 480.0, 600.0, 384.0);
        let mut window = Home::place(panel, &d).window(panel, None, &d);
        for y in [60.0, 500.0, 40.0, 420.0, 100.0] {
            let dropped = r(420.0, y, 600.0, 384.0);
            let dragged = Rect {
                y: window.y + y - panel.y,
                ..window
            };
            window = Home::place(dropped, &d).window(dropped, Some((panel, window)), &d);
            assert_eq!(window, dragged, "dropped at {y}");
            assert!(window.y <= 0.0 && window.y + window.h >= 900.0);
            panel = dropped;
        }
    }

    #[test]
    fn a_window_that_no_longer_covers_the_display_is_placed_again() {
        let d = [r(0.0, 0.0, 1440.0, 900.0)];
        let panel = r(420.0, 40.0, 600.0, 384.0);
        let home = Home::place(panel, &d);
        let off = r(420.0, 10.0, 600.0, 1800.0);
        assert_eq!(home.window(panel, Some((panel, off)), &d).y, -860.0);
    }

    #[test]
    fn a_grown_panel_shifts_inside_the_screen_and_comes_back() {
        let d = [r(0.0, 0.0, 1440.0, 900.0)];
        let home = Home::place(r(1000.0, 250.0, 600.0, 384.0), &d);
        assert!(!home.bottom);
        assert_eq!(home.panel(800.0, 8.0, &d), r(832.0, 92.0, 600.0, 800.0));
        assert_eq!(home.panel(384.0, 8.0, &d), r(832.0, 250.0, 600.0, 384.0));
        assert_eq!(home.rect, r(1000.0, 250.0, 600.0, 384.0));
        assert_eq!(home.panel(5000.0, 8.0, &d).h, 884.0);
    }

    #[test]
    fn a_low_short_panel_keeps_its_bottom_edge_through_a_height_change() {
        let d = [r(0.0, 0.0, 1440.0, 900.0)];
        let dropped = Home::place(r(420.0, 380.0, 600.0, 172.0), &d);
        assert!(dropped.bottom);
        let home = dropped.with_height(384.0);
        assert_eq!(home.rect.y + home.rect.h, 552.0);
        assert_eq!(home.panel(172.0, 8.0, &d), r(420.0, 380.0, 600.0, 172.0));
    }

    #[test]
    fn a_home_on_a_missing_display_moves_in_whole() {
        let d = [r(0.0, 0.0, 1440.0, 900.0)];
        let home = Home::place(r(2000.0, 300.0, 600.0, 384.0), &d);
        assert_eq!(home.panel(384.0, 8.0, &d), r(832.0, 300.0, 600.0, 384.0));
        assert_eq!(home.panel(384.0, 8.0, &[]), home.rect);
    }

    #[test]
    fn an_unplugged_display_keeps_the_corner_and_gives_the_place_back() {
        let (main, second) = (r(0.0, 0.0, 1440.0, 900.0), r(1440.0, -200.0, 1920.0, 1080.0));
        let both = [main, second];
        let at = |x, y| Home::place(r(x, y, 600.0, 384.0), &both);
        let gone = |home: Home| home.panel(384.0, 8.0, &[main]);
        assert_eq!(gone(at(1448.0, -192.0)), r(8.0, 8.0, 600.0, 384.0), "top left");
        assert_eq!(
            gone(at(2752.0, 488.0)),
            r(832.0, 508.0, 600.0, 384.0),
            "bottom right"
        );
        assert_eq!(
            gone(at(2100.0, -192.0)),
            r(420.0, 8.0, 600.0, 384.0),
            "top middle"
        );
        let home = at(2752.0, 488.0);
        assert_eq!(home.panel(384.0, 8.0, &both), r(2752.0, 488.0, 600.0, 384.0));
        assert_eq!(home.panel(500.0, 8.0, &[main]), r(832.0, 392.0, 600.0, 500.0));
        let on_main = at(420.0, 48.0);
        assert_eq!(gone(on_main), r(420.0, 48.0, 600.0, 384.0));
    }

    #[test]
    fn the_remaining_display_may_get_new_coordinates() {
        let before = [r(0.0, 0.0, 2560.0, 1440.0), r(2560.0, 0.0, 1440.0, 900.0)];
        let home = Home::place(r(3392.0, 508.0, 600.0, 384.0), &before);
        assert_eq!(
            home.panel(384.0, 8.0, &[r(0.0, 0.0, 1440.0, 900.0)]),
            r(832.0, 508.0, 600.0, 384.0)
        );
    }

    #[test]
    fn the_automatic_limit_follows_the_screen() {
        assert_eq!(overlay_limit(720.0), 480.0);
        assert_eq!(overlay_limit(996.0), 664.0);
        assert_eq!(overlay_limit(2000.0), 1000.0);
        assert_eq!(overlay_limit(220.0), 172.0);
    }

    #[test]
    fn oversize_window_pins_top_left_and_no_displays_passthrough() {
        let d = [r(0.0, 0.0, 100.0, 100.0)];
        assert_eq!(
            clamp_origin((50.0, 50.0), (200.0, 200.0), (10.0, 10.0), &d),
            (0.0, 0.0)
        );
        assert_eq!(
            clamp_origin((50.0, 60.0), (10.0, 10.0), (10.0, 10.0), &[]),
            (50.0, 60.0)
        );
    }

    #[test]
    fn display_key_is_stable_and_distinct() {
        let a = r(0.0, 25.0, 1512.0, 957.0);
        assert_eq!(display_key(&a), "0,25,1512x957");
        assert_ne!(display_key(&a), display_key(&r(1512.0, 0.0, 1920.0, 1080.0)));
    }

    #[test]
    fn flip_is_involutive() {
        let a = r(10.0, 20.0, 300.0, 100.0);
        let f = flip_y(a, 900.0);
        assert_eq!(f, r(10.0, 780.0, 300.0, 100.0));
        assert_eq!(flip_y(f, 900.0), a);
    }
}
