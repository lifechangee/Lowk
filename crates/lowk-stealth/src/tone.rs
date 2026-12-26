use crate::palette::{self, Oklab, Rgb};
use lowk_types::{Tone, ToneGrid, ToneKind, ToneMode};

pub const SAMPLE_W: u32 = 48;
pub const SAMPLE_H: u32 = 32;
pub const GRID_COLS: usize = 12;
pub const GRID_ROWS: usize = 8;
const MIXED_SPREAD: f32 = 0.30;

#[derive(Clone, Copy, Debug)]
pub struct ToneParams {
    pub deadband: f32,
    pub scrim_delta: f32,
    pub color_on: f32,
    pub color_off: f32,
    pub target_contrast: f32,
    pub black_known: bool,
}

impl Default for ToneParams {
    fn default() -> Self {
        Self {
            deadband: 0.03,
            scrim_delta: 0.02,
            color_on: 0.05,
            color_off: 0.035,
            target_contrast: 4.5,
            black_known: !cfg!(windows),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SampleStats {
    pub median: f32,
    pub p10: f32,
    pub p90: f32,
    pub busy: f32,
    pub lab: Oklab,
}

pub fn luminance(r: u8, g: u8, b: u8) -> f32 {
    palette::rel_luminance([r, g, b])
}

pub fn analyze(rgba: &[u8], w: u32, h: u32) -> Option<SampleStats> {
    analyze_opts(rgba, w, h, false)
}

pub fn analyze_opts(rgba: &[u8], w: u32, h: u32, black_known: bool) -> Option<SampleStats> {
    let n = (w as usize).checked_mul(h as usize)?;
    if n == 0 || rgba.len() < n * 4 {
        return None;
    }
    let px = &rgba[..n * 4];
    if !black_known && px.chunks_exact(4).all(|p| p[0] == 0 && p[1] == 0 && p[2] == 0) {
        return None;
    }
    let mut ys: Vec<f32> = Vec::with_capacity(n);
    let mut sum = [0f64; 3];
    for p in px.chunks_exact(4) {
        ys.push(luminance(p[0], p[1], p[2]));
        for (s, c) in sum.iter_mut().zip(p) {
            *s += f64::from(palette::srgb_to_linear(*c));
        }
    }
    ys.sort_by(|a, b| a.total_cmp(b));
    let at = |q: f32| ys[(((n - 1) as f32) * q).round() as usize];
    let (median, p10, p90) = (at(0.5), at(0.1), at(0.9));
    let mean = [
        (sum[0] / n as f64) as f32,
        (sum[1] / n as f64) as f32,
        (sum[2] / n as f64) as f32,
    ];
    Some(SampleStats {
        median,
        p10,
        p90,
        busy: (p90.sqrt() - p10.sqrt()).clamp(0.0, 1.0),
        lab: palette::linear_to_oklab(mean[0], mean[1], mean[2]),
    })
}

pub fn contrast(a: f32, b: f32) -> f32 {
    palette::wcag(a, b)
}

pub fn required_scrim_alpha(scrim: f32, fg: f32, bg_worst: f32, target: f32) -> f32 {
    let comp = |a: f32| a * scrim + (1.0 - a) * bg_worst;
    let ok = |a: f32| contrast(fg, comp(a)) >= target;
    if ok(0.0) {
        return 0.0;
    }
    if !ok(0.95) {
        return 0.95;
    }
    let (mut lo, mut hi) = (0.0f32, 0.95f32);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.0;
        if ok(mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    hi
}

pub fn opacity_k(percent: u8) -> f32 {
    f32::from(percent.min(90)) / 100.0
}

struct Preset {
    rgb: &'static str,
    fg: &'static str,
    inv: &'static str,
    int: &'static str,
    mv: &'static str,
}
const DARK: Preset = Preset {
    rgb: "12,12,15",
    fg: "247,247,249",
    inv: "0,0,0",
    int: "94,224,138",
    mv: "255,194,74",
};
const LIGHT: Preset = Preset {
    rgb: "255,255,255",
    fg: "10,11,15",
    inv: "255,255,255",
    int: "0,113,49",
    mv: "130,91,0",
};

fn tone_from(kind: ToneKind, sch: &palette::Scheme, stats: &SampleStats, target: f32) -> Tone {
    let (rgb, fg, inv, int, mv) = if sch.tinted || sch.dark_text {
        (
            palette::fmt(sch.scrim),
            palette::fmt(sch.fg),
            palette::fmt(sch.inv),
            palette::fmt(sch.int),
            palette::fmt(sch.mv),
        )
    } else {
        (
            DARK.rgb.into(),
            DARK.fg.into(),
            DARK.inv.into(),
            DARK.int.into(),
            DARK.mv.into(),
        )
    };
    let worst = if sch.dark_text { stats.p10 } else { stats.p90 };
    Tone {
        tone: kind,
        rgb,
        fg,
        inv,
        int,
        mv,
        luma: stats.median,
        busy: stats.busy,
        scrim_min: required_scrim_alpha(
            palette::rel_luminance(sch.scrim),
            palette::rel_luminance(sch.fg),
            worst,
            target,
        ),
        grid: None,
    }
}

#[derive(Default)]
struct Chan {
    cur: Option<[f32; 4]>,
    pend: Option<[f32; 4]>,
    dark_text: Option<bool>,
    color: bool,
}

fn vdist(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    ((a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2) + (a[3] - b[3]).powi(2)).sqrt()
}
const FOLLOW_DIST: f32 = 0.04;
const CONFIRM_DIST: f32 = 0.06;

impl Chan {
    fn smooth(&mut self, v: [f32; 4], coherent: bool) -> [f32; 4] {
        let Some(cur) = self.cur else {
            self.cur = Some(v);
            return v;
        };
        let confirmed = matches!(self.pend, Some(p) if vdist(&p, &v) < CONFIRM_DIST);
        if vdist(&v, &cur) < FOLLOW_DIST || confirmed || coherent {
            self.pend = None;
            self.cur = Some(v);
        } else {
            self.pend = Some(v);
        }
        self.cur.unwrap_or(v)
    }

    fn select(&mut self, params: &ToneParams, stats: SampleStats, coherent: bool) -> Tone {
        let sm = self.smooth([stats.median, stats.lab.l, stats.lab.a, stats.lab.b], coherent);
        let lab = Oklab {
            l: sm[1],
            a: sm[2],
            b: sm[3],
        };
        let mut stats = stats;
        stats.median = sm[0];
        stats.lab = lab;

        let dark_text = palette::polarity(&lab, self.dark_text);
        self.dark_text = Some(dark_text);
        let scheme = palette::scheme(&lab, dark_text);
        let gate = if self.color {
            params.color_off
        } else {
            params.color_on
        };
        self.color = !dark_text && scheme.tinted && lab.chroma() >= gate;
        let kind = if dark_text {
            ToneKind::Light
        } else if self.color {
            ToneKind::Color
        } else {
            ToneKind::Dark
        };
        tone_from(kind, &scheme, &stats, params.target_contrast)
    }
}

fn differs(prev: &Tone, new: &Tone, params: &ToneParams) -> bool {
    prev.tone != new.tone
        || (prev.luma - new.luma).abs() >= params.deadband
        || (prev.scrim_min - new.scrim_min).abs() >= 0.05
        || scrim_dist(&prev.rgb, &new.rgb) >= params.scrim_delta
}

const AGREE_DIST: f32 = 0.10;
pub const COHERENT_CELLS: usize = 3;
const COHERENT_GLOBAL: usize = 4;

pub fn coherent_cells(changed: &[bool], v: &[[f32; 4]]) -> (Vec<bool>, usize) {
    let n = changed.len().min(v.len());
    let mut group = vec![usize::MAX; n];
    let mut sizes: Vec<usize> = Vec::new();
    for start in 0..n {
        if !changed[start] || group[start] != usize::MAX {
            continue;
        }
        let g = sizes.len();
        let mut stack = vec![start];
        group[start] = g;
        let mut size = 0;
        while let Some(i) = stack.pop() {
            size += 1;
            let (c, r) = ((i % GRID_COLS) as isize, (i / GRID_COLS) as isize);
            for (dc, dr) in [
                (-1, -1),
                (0, -1),
                (1, -1),
                (-1, 0),
                (1, 0),
                (-1, 1),
                (0, 1),
                (1, 1),
            ] {
                let (nc, nr) = (c + dc, r + dr);
                if nc < 0 || nr < 0 || nc >= GRID_COLS as isize || nr >= GRID_ROWS as isize {
                    continue;
                }
                let j = nr as usize * GRID_COLS + nc as usize;
                if j < n && changed[j] && group[j] == usize::MAX && vdist(&v[i], &v[j]) < AGREE_DIST {
                    group[j] = g;
                    stack.push(j);
                }
            }
        }
        sizes.push(size);
    }
    let flags = (0..n)
        .map(|i| group[i] != usize::MAX && sizes[group[i]] >= COHERENT_CELLS)
        .collect();
    (flags, sizes.into_iter().max().unwrap_or(0))
}

fn cell_bitmap(rgba: &[u8], w: usize, h: usize, col: usize, row: usize) -> (Vec<u8>, u32, u32) {
    let (x0, x1) = (col * w / GRID_COLS, (col + 1) * w / GRID_COLS);
    let (y0, y1) = (row * h / GRID_ROWS, (row + 1) * h / GRID_ROWS);
    let mut out = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
    for y in y0..y1 {
        out.extend_from_slice(&rgba[(y * w + x0) * 4..(y * w + x1) * 4]);
    }
    (out, (x1 - x0) as u32, (y1 - y0) as u32)
}

fn dominant_pixels(cell: Vec<u8>) -> Vec<u8> {
    let v: Vec<f32> = cell
        .chunks_exact(4)
        .map(|p| luminance(p[0], p[1], p[2]).sqrt())
        .collect();
    let (mn, mx) = v
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(*x), b.max(*x)));
    if v.is_empty() || mx - mn <= MIXED_SPREAD {
        return cell;
    }
    let mid = (mn + mx) / 2.0;
    let dark = v.iter().filter(|x| **x < mid).count();
    let keep_dark = dark * 2 >= v.len();
    let mut out = Vec::with_capacity(cell.len());
    for (p, x) in cell.chunks_exact(4).zip(&v) {
        if (*x < mid) == keep_dark {
            out.extend_from_slice(p);
        }
    }
    out
}

pub fn cell_means(rgba: &[u8], w: u32, h: u32) -> Vec<[u8; 3]> {
    let (wu, hu) = (w as usize, h as usize);
    if wu < GRID_COLS || hu < GRID_ROWS || rgba.len() < wu * hu * 4 {
        return vec![];
    }
    (0..GRID_COLS * GRID_ROWS)
        .map(|i| {
            let (b, ..) = cell_bitmap(rgba, wu, hu, i % GRID_COLS, i / GRID_COLS);
            let n = (b.len() / 4).max(1) as u64;
            let mut s = [0u64; 3];
            for p in b.chunks_exact(4) {
                for (a, c) in s.iter_mut().zip(p) {
                    *a += u64::from(*c);
                }
            }
            [(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8]
        })
        .collect()
}

fn uniform_grid(t: &Tone) -> ToneGrid {
    let mut cell = t.clone();
    cell.grid = None;
    ToneGrid {
        cols: GRID_COLS as u8,
        rows: GRID_ROWS as u8,
        cells: vec![cell; GRID_COLS * GRID_ROWS],
    }
}

fn fixed_with_grid(kind: ToneKind, p: &Preset) -> Tone {
    let mut t = fixed(kind, p);
    t.grid = Some(uniform_grid(&t));
    t
}

pub const POLL_MS: u64 = 100;
pub const SETTLE_MS: u64 = 50;
pub const SETTLE_POLLS: u8 = 1;

#[derive(Default)]
pub struct ChangeGate {
    last: Option<u64>,
    settle: u8,
}

impl ChangeGate {
    pub fn admit(&mut self, bmp: &[u8]) -> bool {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        bmp.hash(&mut h);
        let id = h.finish();
        if self.last != Some(id) {
            self.last = Some(id);
            self.settle = SETTLE_POLLS;
            return true;
        }
        if self.settle > 0 {
            self.settle -= 1;
            return true;
        }
        false
    }
}

pub struct AdaptiveTone {
    params: ToneParams,
    mode: ToneMode,
    global: Chan,
    cells: Vec<Chan>,
    cell_last: Vec<Option<Tone>>,
    last: Option<Tone>,
    last_floor: Option<f32>,
}

impl AdaptiveTone {
    pub fn new(mode: ToneMode) -> Self {
        Self::with_params(mode, ToneParams::default())
    }
    pub fn with_params(mode: ToneMode, params: ToneParams) -> Self {
        Self {
            params,
            mode,
            global: Chan::default(),
            cells: (0..GRID_COLS * GRID_ROWS).map(|_| Chan::default()).collect(),
            cell_last: vec![None; GRID_COLS * GRID_ROWS],
            last: None,
            last_floor: None,
        }
    }

    pub fn set_mode(&mut self, mode: ToneMode) {
        if self.mode != mode {
            self.mode = mode;
            self.last = None;
        }
    }

    pub fn has_pending(&self) -> bool {
        self.global.pend.is_some() || self.cells.iter().any(|c| c.pend.is_some())
    }

    pub fn current(&self) -> Tone {
        match (&self.last, self.mode) {
            (_, ToneMode::Dark) => fixed_with_grid(ToneKind::Dark, &DARK),
            (_, ToneMode::Light) => fixed_with_grid(ToneKind::Light, &LIGHT),
            (Some(t), _) => t.clone(),
            (None, ToneMode::Auto) => fixed_with_grid(ToneKind::Dark, &DARK),
        }
    }

    pub fn min_scrim_alpha(&self) -> f32 {
        self.last_floor.unwrap_or(0.0)
    }

    pub fn update(&mut self, rgba: &[u8], w: u32, h: u32) -> Option<Tone> {
        if self.mode != ToneMode::Auto {
            if self.last.is_none() {
                let t = self.current();
                self.last = Some(t.clone());
                return Some(t);
            }
            return None;
        }
        let stats = analyze_opts(rgba, w, h, self.params.black_known)?;

        let (wu, hu) = (w as usize, h as usize);
        let tiled = wu % GRID_COLS == 0 && hu % GRID_ROWS == 0;
        let mut cell_stats: Vec<Option<SampleStats>> = Vec::new();
        let mut coherent = vec![false; GRID_COLS * GRID_ROWS];
        let mut biggest = 0;
        if tiled {
            for i in 0..GRID_COLS * GRID_ROWS {
                let (bmp, ..) = cell_bitmap(rgba, wu, hu, i % GRID_COLS, i / GRID_COLS);
                let bmp = dominant_pixels(bmp);
                cell_stats.push(analyze_opts(&bmp, (bmp.len() / 4) as u32, 1, true));
            }
            let vecs: Vec<[f32; 4]> = cell_stats
                .iter()
                .map(|c| c.map_or([0.0; 4], |c| [c.median, c.lab.l, c.lab.a, c.lab.b]))
                .collect();
            let changed: Vec<bool> = cell_stats
                .iter()
                .zip(&self.cells)
                .zip(&vecs)
                .map(|((c, ch), v)| c.is_some() && ch.cur.is_some_and(|cur| vdist(v, &cur) >= FOLLOW_DIST))
                .collect();
            (coherent, biggest) = coherent_cells(&changed, &vecs);
        }
        let mut tone = self
            .global
            .select(&self.params, stats, biggest >= COHERENT_GLOBAL);
        self.last_floor = Some(tone.scrim_min);

        let mut grid_changed = false;
        if tiled {
            let mut cells = Vec::with_capacity(GRID_COLS * GRID_ROWS);
            for i in 0..GRID_COLS * GRID_ROWS {
                let fresh = match cell_stats[i] {
                    Some(cs) => self.cells[i].select(&self.params, cs, coherent[i]),
                    None => self.cell_last[i].clone().unwrap_or_else(|| tone.clone()),
                };
                let kept = match &self.cell_last[i] {
                    Some(prev) if !differs(prev, &fresh, &self.params) => prev.clone(),
                    _ => {
                        grid_changed = true;
                        fresh
                    }
                };
                self.cell_last[i] = Some(kept.clone());
                cells.push(kept);
            }
            tone.grid = Some(ToneGrid {
                cols: GRID_COLS as u8,
                rows: GRID_ROWS as u8,
                cells,
            });
        }

        let global_changed = match &self.last {
            None => true,
            Some(prev) => differs(prev, &tone, &self.params),
        };
        if global_changed {
            self.last = Some(tone.clone());
            Some(tone)
        } else if grid_changed {
            let mut out = self.last.clone().expect("last set when global unchanged");
            out.grid = tone.grid;
            self.last = Some(out.clone());
            Some(out)
        } else {
            None
        }
    }
}

fn fixed(kind: ToneKind, p: &Preset) -> Tone {
    Tone {
        tone: kind,
        rgb: p.rgb.into(),
        fg: p.fg.into(),
        inv: p.inv.into(),
        int: p.int.into(),
        mv: p.mv.into(),
        luma: if kind == ToneKind::Light { 0.9 } else { 0.05 },
        busy: 0.0,
        scrim_min: 0.0,
        grid: None,
    }
}

fn parse_rgb(s: &str) -> Option<Rgb> {
    let v: Vec<u8> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    <[u8; 3]>::try_from(v).ok()
}

fn scrim_dist(a: &str, b: &str) -> f32 {
    match (parse_rgb(a), parse_rgb(b)) {
        (Some(a), Some(b)) => palette::rgb_to_oklab(a).dist(&palette::rgb_to_oklab(b)),
        _ => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(r: u8, g: u8, b: u8) -> Vec<u8> {
        (0..SAMPLE_W * SAMPLE_H).flat_map(|_| [r, g, b, 255]).collect()
    }
    fn feed(t: &mut AdaptiveTone, bmp: &[u8]) -> Option<Tone> {
        t.update(bmp, SAMPLE_W, SAMPLE_H)
    }

    #[test]
    fn step_reaches_the_ui_within_two_polls() {
        const LATENCY_POLLS: usize = 2;
        let step = |from: [u8; 3], to: [u8; 3]| {
            let mut t = AdaptiveTone::new(ToneMode::Auto);
            let mut gate = ChangeGate::default();
            let a = flat(from[0], from[1], from[2]);
            let b = flat(to[0], to[1], to[2]);
            for _ in 0..8 {
                if gate.admit(&a) {
                    feed(&mut t, &a);
                }
            }
            let want = if to[0] > 128 {
                ToneKind::Light
            } else {
                ToneKind::Dark
            };
            for poll in 0..LATENCY_POLLS {
                if gate.admit(&b) {
                    if let Some(x) = feed(&mut t, &b) {
                        if x.tone == want {
                            return Some(poll + 1);
                        }
                    }
                }
            }
            None
        };
        let up = step([20, 20, 24], [240, 240, 240]).expect("dark -> light within the budget");
        assert!(up <= 2);
        let down = step([240, 240, 240], [20, 20, 24]).expect("light -> dark within the budget");
        assert!(
            up * POLL_MS as usize <= 200 && down * POLL_MS as usize <= 200,
            "{up} {down}"
        );
        assert_eq!((up, down), (1, 1));
    }

    fn with_cells(base: [u8; 3], cells: &[(usize, usize)], rgb: [u8; 3]) -> Vec<u8> {
        let mut v = flat(base[0], base[1], base[2]);
        let (cw, ch) = (SAMPLE_W as usize / GRID_COLS, SAMPLE_H as usize / GRID_ROWS);
        for &(c, r) in cells {
            for y in r * ch..(r + 1) * ch {
                for x in c * cw..(c + 1) * cw {
                    let i = (y * SAMPLE_W as usize + x) * 4;
                    v[i..i + 3].copy_from_slice(&rgb);
                }
            }
        }
        v
    }

    #[test]
    fn coherent_block_of_cells_is_adopted_on_the_first_frame() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        feed(&mut t, &flat(20, 20, 24)).unwrap();
        let block: Vec<(usize, usize)> = (6..12).flat_map(|c| (0..8).map(move |r| (c, r))).collect();
        let g = feed(&mut t, &with_cells([20, 20, 24], &block, [240, 240, 240]))
            .unwrap()
            .grid
            .unwrap();
        assert_eq!(g.cells[9].tone, ToneKind::Light, "right half light at once");
        assert_eq!(g.cells[2].tone, ToneKind::Dark, "left half unchanged");
    }

    #[test]
    fn a_two_cell_blip_waits_for_confirmation_and_a_single_frame_never_gets_it() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        feed(&mut t, &flat(20, 20, 24)).unwrap();
        let blip = with_cells([20, 20, 24], &[(4, 3), (5, 3)], [240, 240, 240]);
        let r = feed(&mut t, &blip);
        assert!(r.is_none_or(|x| x
            .grid
            .is_none_or(|g| g.cells[4 + 3 * GRID_COLS].tone == ToneKind::Dark)));
        assert!(t.has_pending(), "a confirming sample is awaited");
        let back = feed(&mut t, &flat(20, 20, 24));
        assert!(back.is_none_or(|x| x
            .grid
            .is_none_or(|g| g.cells[4 + 3 * GRID_COLS].tone == ToneKind::Dark)));
        assert!(!t.has_pending());
    }

    #[test]
    fn a_small_group_that_stays_is_adopted_on_the_re_fed_sample() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        feed(&mut t, &flat(20, 20, 24)).unwrap();
        let blip = with_cells([20, 20, 24], &[(4, 3), (5, 3)], [240, 240, 240]);
        feed(&mut t, &blip);
        let g = feed(&mut t, &blip)
            .expect("same bitmap again = confirmed")
            .grid
            .unwrap();
        assert_eq!(g.cells[4 + 3 * GRID_COLS].tone, ToneKind::Light);
    }

    #[test]
    fn coherent_cells_needs_adjacent_agreeing_cells() {
        let n = GRID_COLS * GRID_ROWS;
        let v = vec![[0.9, 0.9, 0.0, 0.0]; n];
        let mut ch = vec![false; n];
        ch[10] = true;
        assert_eq!(
            coherent_cells(&ch, &v).0.iter().filter(|b| **b).count(),
            0,
            "single cell"
        );
        ch[11] = true;
        assert_eq!(
            coherent_cells(&ch, &v).0.iter().filter(|b| **b).count(),
            0,
            "pair"
        );
        ch[11 + GRID_COLS] = true;
        let (f, big) = coherent_cells(&ch, &v);
        assert_eq!((f.iter().filter(|b| **b).count(), big), (3, 3));
        let mut far = vec![false; n];
        far[0] = true;
        far[50] = true;
        far[95] = true;
        assert_eq!(coherent_cells(&far, &v).1, 1);
        let mut w = v.clone();
        w[11][1] = 0.1;
        w[11 + GRID_COLS][1] = 0.5;
        assert_eq!(coherent_cells(&ch, &w).1, 1);
    }

    #[test]
    fn gate_skips_identical_bitmaps_only_after_settling() {
        let mut g = ChangeGate::default();
        let a = flat(1, 2, 3);
        assert!(g.admit(&a));
        assert!(g.admit(&a));
        assert!(!g.admit(&a), "settled: identical frames are free");
        assert!(g.admit(&flat(9, 9, 9)), "a change is always analysed");
    }

    #[test]
    fn luminance_extremes() {
        assert!(luminance(0, 0, 0) < 1e-6);
        assert!((luminance(255, 255, 255) - 1.0).abs() < 1e-3);
        assert!(luminance(0, 255, 0) > luminance(255, 0, 0));
    }

    #[test]
    fn black_is_unknown() {
        assert!(analyze(&flat(0, 0, 0), SAMPLE_W, SAMPLE_H).is_none());
        let mut t = AdaptiveTone::with_params(
            ToneMode::Auto,
            ToneParams {
                black_known: false,
                ..ToneParams::default()
            },
        );
        assert!(feed(&mut t, &flat(0, 0, 0)).is_none());
        assert!(analyze(&[1, 2, 3], 4, 4).is_none());
        assert!(analyze(&[], 0, 0).is_none());
    }

    #[test]
    fn black_cells_and_black_frames_are_real_black() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        for _ in 0..4 {
            feed(&mut t, &flat(255, 255, 255));
        }
        let bmp = split_lr(0, 255);
        for _ in 0..4 {
            feed(&mut t, &bmp);
        }
        let g = t.current().grid.unwrap();
        for (i, c) in g.cells.iter().enumerate() {
            let left = i % GRID_COLS < GRID_COLS / 2;
            assert_eq!(c.tone == ToneKind::Light, !left, "cell {i}: {:?}", c.rgb);
        }
        let mut t = AdaptiveTone::with_params(
            ToneMode::Auto,
            ToneParams {
                black_known: true,
                ..ToneParams::default()
            },
        );
        feed(&mut t, &flat(255, 255, 255));
        for _ in 0..4 {
            feed(&mut t, &flat(0, 0, 0));
        }
        assert_eq!(t.current().tone, ToneKind::Dark);
        assert!(t
            .current()
            .grid
            .unwrap()
            .cells
            .iter()
            .all(|c| c.tone == ToneKind::Dark));
    }

    #[test]
    fn dark_light_basic() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        let d = feed(&mut t, &flat(24, 26, 32)).unwrap();
        assert_eq!(d.tone, ToneKind::Dark);
        assert_eq!(d.fg, "247,247,249");
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        let l = feed(&mut t, &flat(245, 245, 240)).unwrap();
        assert_eq!(l.tone, ToneKind::Light);
        assert_eq!(l.rgb, "255,255,255");
    }

    #[test]
    fn color_background_tints() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        let c = feed(&mut t, &flat(120, 30, 190)).unwrap();
        assert_eq!(c.tone, ToneKind::Color);
        assert_eq!(c.fg, "247,247,249");
        let rgb: Vec<u8> = c.rgb.split(',').map(|x| x.parse().unwrap()).collect();
        assert!(rgb[2] > rgb[1], "tint follows the hue: {rgb:?}");
        assert!(rgb.iter().all(|v| *v <= 90));
    }

    fn rgbs(t: &Tone) -> Vec<u8> {
        t.rgb.split(',').map(|x| x.parse().unwrap()).collect()
    }

    #[test]
    fn navy_and_dark_blue_keep_their_hue() {
        for navy in [
            [0u8, 0, 128],
            [8, 16, 70],
            [20, 40, 160],
            [0, 0, 255],
            [30, 60, 130],
        ] {
            let mut t = AdaptiveTone::new(ToneMode::Auto);
            let c = feed(&mut t, &flat(navy[0], navy[1], navy[2])).unwrap();
            assert_eq!(c.tone, ToneKind::Color, "{navy:?}");
            let rgb = rgbs(&c);
            assert!(
                rgb[2] > rgb[0] + 20 && rgb[2] > rgb[1] + 8,
                "{navy:?} -> {rgb:?} is not blue"
            );
            assert_ne!(c.rgb, "12,12,15", "{navy:?} fell back to the black preset");
            assert_ne!(c.int, "94,224,138");
        }
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        let c = feed(&mut t, &flat(170, 205, 255)).unwrap();
        assert_eq!(c.tone, ToneKind::Light);
        assert_eq!(c.fg, "10,11,15");
        let rgb = rgbs(&c);
        assert!(rgb[2] >= rgb[0] && rgb.iter().all(|v| *v >= 235), "{rgb:?}");
    }

    #[test]
    fn red_purple_green_teal_get_dark_tinted_scrims() {
        let want = |bg: [u8; 3], dom: usize| {
            let mut t = AdaptiveTone::new(ToneMode::Auto);
            let c = feed(&mut t, &flat(bg[0], bg[1], bg[2])).unwrap();
            assert_eq!(c.tone, ToneKind::Color, "{bg:?}");
            let rgb = rgbs(&c);
            let max = *rgb.iter().max().unwrap();
            assert_eq!(rgb[dom], max, "{bg:?} -> {rgb:?}");
            assert!(max <= 110, "dark scrim: {rgb:?}");
        };
        want([200, 30, 30], 0);
        want([160, 20, 40], 0);
        want([0, 150, 60], 1);
        want([0, 128, 128], 2);
    }

    #[test]
    fn colour_transition_has_hysteresis_and_no_flicker() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        for _ in 0..4 {
            feed(&mut t, &flat(20, 40, 150));
        }
        let mut flips = 0;
        let mut last = ToneKind::Color;
        for i in 0..40 {
            let v = 40 + (i % 5) as u8 * 3;
            if let Some(x) = feed(&mut t, &flat(v, v + 30, 175)) {
                if x.tone != last {
                    flips += 1;
                    last = x.tone;
                }
            }
        }
        assert!(flips <= 1, "{flips} flips");
        let before = t.current();
        let flash = feed(&mut t, &with_cells([52, 82, 175], &[(3, 3)], [255, 255, 255]));
        assert!(flash.is_none() || flash.unwrap().tone != ToneKind::Light);
        assert_eq!(before.tone, t.current().tone);
    }

    #[test]
    fn photo_like_noise_gets_a_stable_legible_tone() {
        let mut x = 0x2545_f491_u32;
        let mut r = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 8) as u8
        };
        let bmp: Vec<u8> = (0..SAMPLE_W * SAMPLE_H)
            .flat_map(|_| [r() / 2 + 90, r() / 2 + 50, r() / 3 + 30, 255])
            .collect();
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        let tone = feed(&mut t, &bmp).unwrap();
        assert!(tone.scrim_min <= 0.95);
        assert!(feed(&mut t, &bmp).is_none(), "the same frame never re-emits");
    }

    #[test]
    fn bright_saturated_is_light_not_color() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        let y = feed(&mut t, &flat(255, 235, 40)).unwrap();
        assert_eq!(y.tone, ToneKind::Light);
    }

    #[test]
    fn schmitt_hysteresis_no_flapping() {
        let mid = |v: u8| flat(v, v, v);
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        feed(&mut t, &mid(20)).unwrap();
        for i in 0..20 {
            let v = if i % 2 == 0 { 118 } else { 108 };
            if let Some(tn) = feed(&mut t, &mid(v)) {
                assert_eq!(tn.tone, ToneKind::Dark);
            }
        }
        let mut got = None;
        for _ in 0..3 {
            if let Some(tn) = feed(&mut t, &mid(200)) {
                got = Some(tn);
            }
        }
        assert_eq!(got.unwrap().tone, ToneKind::Light);
        for _ in 0..4 {
            if let Some(tn) = feed(&mut t, &mid(118)) {
                assert_eq!(tn.tone, ToneKind::Light);
            }
        }
        let mut got = None;
        for _ in 0..3 {
            if let Some(tn) = feed(&mut t, &mid(40)) {
                got = Some(tn);
            }
        }
        assert_eq!(got.unwrap().tone, ToneKind::Dark);
    }

    #[test]
    fn a_one_frame_flash_is_rejected() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        feed(&mut t, &flat(20, 20, 20)).unwrap();
        feed(&mut t, &flat(20, 20, 20));
        let r = feed(&mut t, &with_cells([20, 20, 20], &[(5, 4)], [255, 255, 255]));
        assert!(r.is_none_or(|x| x
            .grid
            .is_none_or(|g| g.cells[5 + 4 * GRID_COLS].tone == ToneKind::Dark)));
        let r = feed(&mut t, &flat(20, 20, 20));
        assert!(r.is_none_or(|x| x.tone == ToneKind::Dark));
        assert_eq!(t.current().tone, ToneKind::Dark);
        assert!(t
            .current()
            .grid
            .is_none_or(|g| g.cells[5 + 4 * GRID_COLS].tone == ToneKind::Dark));
    }

    #[test]
    fn deadband_suppresses_noise() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        assert!(feed(&mut t, &flat(30, 30, 30)).is_some());
        assert!(feed(&mut t, &flat(31, 31, 31)).is_none());
        assert!(feed(&mut t, &flat(30, 31, 30)).is_none());
    }

    #[test]
    fn forced_modes() {
        let mut t = AdaptiveTone::new(ToneMode::Light);
        let l = feed(&mut t, &flat(0, 0, 10)).unwrap();
        assert_eq!(l.tone, ToneKind::Light);
        assert!(feed(&mut t, &flat(0, 0, 10)).is_none());
        t.set_mode(ToneMode::Dark);
        assert_eq!(t.current().tone, ToneKind::Dark);
        assert_eq!(feed(&mut t, &flat(250, 250, 250)).unwrap().tone, ToneKind::Dark);
    }

    #[test]
    fn busy_is_high_for_text_like_content() {
        let mut bmp = flat(10, 10, 10);
        for (i, p) in bmp.chunks_exact_mut(4).enumerate() {
            if i % 3 == 0 {
                p[0] = 240;
                p[1] = 240;
                p[2] = 240;
            }
        }
        let s = analyze(&bmp, SAMPLE_W, SAMPLE_H).unwrap();
        assert!(s.busy > 0.5, "{s:?}");
        let flat_s = analyze(&flat(10, 10, 10), SAMPLE_W, SAMPLE_H).unwrap();
        assert!(flat_s.busy < 0.01);
    }

    #[test]
    fn scrim_alpha_reaches_target_contrast() {
        assert_eq!(required_scrim_alpha(0.004, 0.93, 0.01, 4.5), 0.0);
        let a = required_scrim_alpha(0.004, 0.93, 0.9, 4.5);
        assert!(a > 0.3 && a < 0.95, "{a}");
        let comp = a * 0.004 + (1.0 - a) * 0.9;
        assert!(contrast(0.93, comp) >= 4.49);
        let b = required_scrim_alpha(1.0, 0.004, 0.05, 4.5);
        assert!(b > 0.1 && b < 0.5, "{b}");
        assert_eq!(required_scrim_alpha(0.5, 0.5, 0.5, 4.5), 0.95);
    }

    #[test]
    fn min_scrim_alpha_follows_busy_bright_background() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        feed(&mut t, &flat(20, 20, 20));
        let calm = t.min_scrim_alpha();
        let mut bmp = flat(20, 20, 20);
        for (i, p) in bmp.chunks_exact_mut(4).enumerate() {
            if i % 4 == 0 {
                p[..3].copy_from_slice(&[255, 255, 255]);
            }
        }
        let mut t2 = AdaptiveTone::new(ToneMode::Auto);
        feed(&mut t2, &bmp);
        assert!(t2.min_scrim_alpha() >= calm);
    }

    fn split_lr(l: u8, r: u8) -> Vec<u8> {
        (0..SAMPLE_W * SAMPLE_H)
            .flat_map(|i| {
                let v = if (i % SAMPLE_W) < SAMPLE_W / 2 { l } else { r };
                [v, v, v, 255]
            })
            .collect()
    }

    #[test]
    fn grid_adapts_each_region_independently() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        let tone = feed(&mut t, &split_lr(245, 20)).unwrap();
        let g = tone.grid.expect("grid rides on the tone");
        assert_eq!((g.cols as usize, g.rows as usize), (GRID_COLS, GRID_ROWS));
        assert_eq!(g.cells.len(), GRID_COLS * GRID_ROWS);
        for (i, c) in g.cells.iter().enumerate() {
            let left = i % GRID_COLS < GRID_COLS / 2;
            assert_eq!(
                c.tone,
                if left { ToneKind::Light } else { ToneKind::Dark },
                "cell {i}"
            );
            assert!(c.grid.is_none());
        }
    }

    #[test]
    fn grid_change_alone_emits_and_noise_does_not() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        feed(&mut t, &split_lr(30, 30)).unwrap();
        assert!(
            feed(&mut t, &split_lr(31, 30)).is_none(),
            "noise stays inside every deadband"
        );
        let mut got = None;
        for _ in 0..3 {
            if let Some(x) = feed(&mut t, &split_lr(250, 30)) {
                got = Some(x);
            }
        }
        let g = got.expect("grid change is emitted").grid.unwrap();
        assert_eq!(g.cells[0].tone, ToneKind::Light);
        assert_eq!(g.cells[GRID_COLS - 1].tone, ToneKind::Dark);
    }

    #[test]
    fn forced_mode_grid_is_uniform() {
        let mut t = AdaptiveTone::new(ToneMode::Light);
        let g = feed(&mut t, &flat(0, 0, 10)).unwrap().grid.unwrap();
        assert!(g.cells.iter().all(|c| c.tone == ToneKind::Light));
    }

    #[test]
    fn opacity_k_clamps() {
        assert_eq!(opacity_k(0), 0.0);
        assert!((opacity_k(60) - 0.6).abs() < 1e-6);
        assert!((opacity_k(200) - 0.9).abs() < 1e-6);
    }

    fn quad(tl: [u8; 3], tr: [u8; 3], bl: [u8; 3], br: [u8; 3]) -> Vec<u8> {
        let mut v = Vec::new();
        for y in 0..SAMPLE_H {
            for x in 0..SAMPLE_W {
                let c = match (x < SAMPLE_W / 2, y < SAMPLE_H / 2) {
                    (true, true) => tl,
                    (false, true) => tr,
                    (true, false) => bl,
                    (false, false) => br,
                };
                v.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        v
    }
    fn settle(bmp: &[u8]) -> Tone {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        let mut last = None;
        for _ in 0..4 {
            if let Some(x) = t.update(bmp, SAMPLE_W, SAMPLE_H) {
                last = Some(x);
            }
        }
        last.unwrap_or_else(|| t.current())
    }
    fn scrim_l(c: &Tone) -> f32 {
        let v: Vec<u8> = c.rgb.split(',').map(|x| x.trim().parse().unwrap()).collect();
        luminance(v[0], v[1], v[2])
    }

    #[test]
    fn light_backdrops_never_leave_the_grid_dark() {
        let t = settle(&quad([255; 3], [240, 220, 40], [225; 3], [255; 3]));
        let g = t.grid.expect("grid");
        assert_eq!(g.cells.len(), GRID_COLS * GRID_ROWS);
        for (i, c) in g.cells.iter().enumerate() {
            assert!(scrim_l(c) > 0.6, "cell {i} stayed dark: {} ({:?})", c.rgb, c.tone);
        }
    }

    #[test]
    fn every_quadrant_of_a_mixed_backdrop_gets_its_own_polarity() {
        let t = settle(&quad([0; 3], [255; 3], [10, 20, 90], [240, 220, 40]));
        let g = t.grid.expect("grid");
        let l = |col: usize, row: usize| scrim_l(&g.cells[row * GRID_COLS + col]);
        let (hc, hr) = (GRID_COLS / 2, GRID_ROWS / 2);
        for c in 0..GRID_COLS {
            for r in 0..GRID_ROWS {
                if c + 1 == hc || c == hc || r + 1 == hr || r == hr {
                    continue;
                }
                let light = c >= hc;
                assert_eq!(l(c, r) > 0.6, light, "cell ({c},{r})");
                if !light {
                    assert!(l(c, r) < 0.12, "cell ({c},{r})");
                }
            }
        }
        assert_eq!(
            cell_means(
                &quad([0; 3], [255; 3], [10, 20, 90], [240, 220, 40]),
                SAMPLE_W,
                SAMPLE_H
            )[GRID_COLS - 1],
            [255, 255, 255]
        );
    }

    #[test]
    fn an_all_black_frame_is_dark_but_a_black_cell_next_to_white_does_not_darken_the_rest() {
        let t = settle(&quad([0; 3], [255; 3], [255; 3], [255; 3]));
        let g = t.grid.expect("grid");
        assert!(scrim_l(&g.cells[0]) < 0.12);
        assert!(scrim_l(&g.cells[GRID_COLS * GRID_ROWS - 1]) > 0.6);
    }

    #[test]
    fn cell_means_reports_raw_colours() {
        let m = cell_means(
            &quad([1, 2, 3], [4, 5, 6], [7, 8, 9], [10, 11, 12]),
            SAMPLE_W,
            SAMPLE_H,
        );
        let at = |c: usize, r: usize| m[r * GRID_COLS + c];
        assert_eq!(
            (
                m.len(),
                at(0, 0),
                at(GRID_COLS - 1, 0),
                at(0, GRID_ROWS - 1),
                at(GRID_COLS - 1, GRID_ROWS - 1)
            ),
            (
                GRID_COLS * GRID_ROWS,
                [1, 2, 3],
                [4, 5, 6],
                [7, 8, 9],
                [10, 11, 12]
            )
        );
        assert!(cell_means(&[0; 8], 2, 1).is_empty());
    }

    const NAVY: [u8; 3] = [10, 20, 90];
    const RED: [u8; 3] = [200, 30, 30];
    const YELLOW: [u8; 3] = [240, 220, 40];
    const TEAL: [u8; 3] = [0, 128, 128];
    const WHITE: [u8; 3] = [250, 250, 250];

    fn paint(mut f: impl FnMut(usize, usize) -> [u8; 3]) -> Vec<u8> {
        let mut v = Vec::new();
        for y in 0..SAMPLE_H as usize {
            for x in 0..SAMPLE_W as usize {
                let c = f(x, y);
                v.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        v
    }
    fn is_light(c: [u8; 3]) -> bool {
        luminance(c[0], c[1], c[2]) > 0.3
    }
    fn cell_vote(bmp: &[u8], col: usize, row: usize) -> bool {
        let (cw, ch) = (SAMPLE_W as usize / GRID_COLS, SAMPLE_H as usize / GRID_ROWS);
        let mut light = 0;
        for y in row * ch..(row + 1) * ch {
            for x in col * cw..(col + 1) * cw {
                let p = &bmp[(y * SAMPLE_W as usize + x) * 4..];
                light += usize::from(is_light([p[0], p[1], p[2]]));
            }
        }
        light * 2 > cw * ch
    }
    fn light_cells(g: &ToneGrid) -> Vec<bool> {
        g.cells.iter().map(|c| c.tone == ToneKind::Light).collect()
    }
    fn assert_follows_pixels(bmp: &[u8], what: &str) -> ToneGrid {
        let g = settle(bmp).grid.expect("grid");
        for (i, l) in light_cells(&g).into_iter().enumerate() {
            let (c, r) = (i % GRID_COLS, i / GRID_COLS);
            assert_eq!(l, cell_vote(bmp, c, r), "{what}: cell ({c},{r})");
        }
        g
    }

    #[test]
    fn quadrants_with_off_grid_borders_follow_the_pixels() {
        for (bx, by) in [(22usize, 13usize), (21, 14), (27, 9), (19, 21)] {
            let bmp = paint(|x, y| match (x < bx, y < by) {
                (true, true) => NAVY,
                (false, true) => RED,
                (true, false) => YELLOW,
                (false, false) => TEAL,
            });
            let g = assert_follows_pixels(&bmp, &format!("border ({bx},{by})"));
            let (cw, ch) = (SAMPLE_W as usize / GRID_COLS, SAMPLE_H as usize / GRID_ROWS);
            for (i, l) in light_cells(&g).into_iter().enumerate() {
                let (c, r) = (i % GRID_COLS, i / GRID_COLS);
                let (x0, x1, y0, y1) = (c * cw, (c + 1) * cw, r * ch, (r + 1) * ch);
                let fully_top = y1 <= by;
                let fully_left = x1 <= bx;
                if fully_top {
                    assert!(!l, "({bx},{by}): light haze at ({c},{r}) over the dark top");
                }
                if y0 >= by && x1 <= bx {
                    assert!(l, "({bx},{by}): dark cell ({c},{r}) inside the yellow area");
                }
                if fully_left && y1 <= by {
                    assert!(!l);
                }
                let _ = x0;
            }
            let row_switch = |r: usize, a: bool| {
                (0..GRID_COLS)
                    .find(|c| light_cells(&g)[r * GRID_COLS + c] == a)
                    .map(|c| c * cw)
            };
            let bottom_first_dark = row_switch(GRID_ROWS - 1, false).expect("teal is dark");
            assert!(
                (bottom_first_dark as i64 - bx as i64).abs() <= cw as i64,
                "teal edge {bottom_first_dark} vs {bx}"
            );
            let col0_light_from = (0..GRID_ROWS).find(|r| light_cells(&g)[r * GRID_COLS]).unwrap() * ch;
            assert!(
                (col0_light_from as i64 - by as i64).abs() <= ch as i64,
                "yellow top {col0_light_from} vs {by}"
            );
        }
    }

    #[test]
    fn navy_yellow_split_in_the_middle_of_a_cell_has_no_grey_cell() {
        for bx in [20usize, 21, 22, 23, 25, 26] {
            let bmp = paint(|x, _| if x < bx { NAVY } else { YELLOW });
            let g = assert_follows_pixels(&bmp, &format!("split at {bx}"));
            let cw = SAMPLE_W as usize / GRID_COLS;
            for (i, c) in g.cells.iter().enumerate() {
                let col = i % GRID_COLS;
                let y = scrim_l(c);
                assert!(
                    y < 0.15 || y > 0.55,
                    "split {bx}: cell col {col} scrim {} (L {y})",
                    c.rgb
                );
                if (col + 1) * cw <= bx {
                    assert!(
                        c.tone != ToneKind::Light,
                        "split {bx}: light haze over navy at col {col}"
                    );
                }
                if col * cw >= bx {
                    assert!(
                        c.tone == ToneKind::Light,
                        "split {bx}: dark cell inside yellow at col {col}"
                    );
                }
            }
        }
    }

    #[test]
    fn thin_stripes_do_not_haze_a_dark_field() {
        let bmp = paint(|x, _| if x % 8 == 3 { WHITE } else { NAVY });
        let g = assert_follows_pixels(&bmp, "1px stripes");
        assert!(
            light_cells(&g).iter().all(|l| !l),
            "1 px stripes must not light any cell"
        );
        let bmp = paint(|x, _| if x % 8 == 3 { NAVY } else { WHITE });
        let g = assert_follows_pixels(&bmp, "1px dark hairlines");
        assert!(light_cells(&g).iter().all(|l| *l));
        let bmp = paint(|x, _| if (24..28).contains(&x) { WHITE } else { NAVY });
        let g = assert_follows_pixels(&bmp, "cell wide stripe");
        for (i, l) in light_cells(&g).into_iter().enumerate() {
            assert_eq!(l, i % GRID_COLS == 6, "cell {i}");
        }
    }

    fn polls_to(
        t: &mut AdaptiveTone,
        gate: &mut ChangeGate,
        bmp: &[u8],
        max: usize,
        ok: impl Fn(&Tone) -> bool,
    ) -> Option<usize> {
        for poll in 1..=max {
            if gate.admit(bmp) {
                if let Some(x) = feed(t, bmp) {
                    if ok(&x) {
                        return Some(poll);
                    }
                }
            }
        }
        None
    }

    #[test]
    fn region_step_settles_in_two_polls() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        let mut gate = ChangeGate::default();
        let dark = paint(|_, _| NAVY);
        for _ in 0..4 {
            if gate.admit(&dark) {
                feed(&mut t, &dark);
            }
        }
        let part = paint(|x, _| if x >= 36 { WHITE } else { NAVY });
        let n = polls_to(&mut t, &mut gate, &part, 4, |x| {
            let g = x.grid.as_ref().unwrap();
            g.cells[GRID_COLS - 1].tone == ToneKind::Light && g.cells[0].tone != ToneKind::Light
        })
        .expect("region step reaches the UI");
        assert!(n <= 2, "{n} polls");
        assert!(n as u64 * POLL_MS <= 200);
        let n = polls_to(&mut t, &mut gate, &dark, 4, |x| {
            x.grid.as_ref().unwrap().cells[GRID_COLS - 1].tone != ToneKind::Light
        })
        .expect("step back");
        assert!(n <= 2, "{n} polls");
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        assert!(feed(&mut t, &part).is_some());
    }

    #[test]
    fn single_frame_blip_in_one_region_is_ignored_but_a_held_change_is_not() {
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        let dark = paint(|_, _| NAVY);
        let blip = paint(|x, y| {
            if (20..28).contains(&x) && y < 8 {
                WHITE
            } else {
                NAVY
            }
        });
        for _ in 0..3 {
            feed(&mut t, &dark);
        }
        feed(&mut t, &blip);
        feed(&mut t, &dark);
        assert!(
            light_cells(&t.current().grid.unwrap()).iter().all(|l| !l),
            "one-frame blip"
        );
        feed(&mut t, &blip);
        feed(&mut t, &blip);
        assert!(
            light_cells(&t.current().grid.unwrap()).iter().any(|l| *l),
            "held change"
        );
    }

    #[test]
    #[ignore = "benchmark of wall time, run alone: cargo test -p lowk-stealth tick_cost -- --ignored --nocapture"]
    fn tick_cost_is_small() {
        let mut x = 0x1234_5678_u32;
        let mut r = move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 8) as u8
        };
        let frames: Vec<Vec<u8>> = (0..16)
            .map(|_| {
                paint(|px, py| {
                    if (px / 6 + py / 5) % 2 == 0 {
                        [r(), r(), r()]
                    } else {
                        [r() / 4, 40, r() / 2]
                    }
                })
            })
            .collect();
        let mut t = AdaptiveTone::new(ToneMode::Auto);
        let n = 160;
        let t0 = std::time::Instant::now();
        for i in 0..n {
            t.update(&frames[i % frames.len()], SAMPLE_W, SAMPLE_H);
        }
        let per = t0.elapsed().as_secs_f64() * 1000.0 / n as f64;
        eprintln!("tone tick: {per:.3} ms per analysed frame");
        let limit = if cfg!(debug_assertions) { 20.0 } else { 1.0 };
        assert!(per < limit, "{per} ms");
    }
}
