use lowk_input::{HookError, Typed};
use std::sync::mpsc::{channel, Receiver, Sender};

type Frag = Vec<Option<char>>;

const NEXT_LINE: f64 = 0.45;
const OTHER_LINE: f64 = 0.8;
const MIN_JUMP: usize = 5;
const MIN_CATCH_UP: usize = 6;
const WINDOW: usize = 5;
const BEHIND: usize = 4;
const AHEAD_PENALTY: f64 = 0.02;
const MAX_FRAGMENT: usize = 60;
const MAX_TYPED: usize = 240;

struct Line {
    raw: String,
    key: Vec<char>,
}

pub struct CodeFollower {
    lines: Vec<Line>,
    cur: usize,
    frag: Frag,
    old: Frag,
    text: String,
    tabbed: bool,
    inserted: bool,
}

fn normal(c: char) -> Option<char> {
    let c = c.to_ascii_lowercase();
    (!" \t)]}\"'`".contains(c)).then_some(c)
}

fn squeezed(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

fn align(frag: &[Option<char>], line: &[char]) -> f64 {
    let mut prev: Vec<f64> = (0..=line.len()).map(|j| -0.3 * j as f64).collect();
    for typed in frag {
        let Some(c) = typed else {
            for j in 1..prev.len() {
                prev[j] = prev[j].max(prev[j - 1] + 0.7);
            }
            continue;
        };
        let mut cur = vec![prev[0] - 0.3];
        for j in 1..prev.len() {
            let hit = prev[j - 1] + if line[j - 1] == *c { 1.0 } else { -0.5 };
            cur.push(hit.max(prev[j] - 0.3).max(cur[j - 1] - 0.3));
        }
        prev = cur;
    }
    prev[line.len()]
}

fn real(frag: &[Option<char>]) -> usize {
    frag.iter().flatten().count()
}

fn similar(frag: &[Option<char>], line: &[char]) -> f64 {
    let real = real(frag);
    if line.is_empty() || real < line.len().min(2) {
        return 0.0;
    }
    let size = if real < frag.len() {
        line.len()
    } else {
        line.len().max(real)
    };
    align(frag, line) / size as f64
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Seen {
    pub call: bool,
    pub visible: bool,
    pub interactive: bool,
    pub own_window: bool,
}

#[derive(Default)]
pub struct Typing {
    follower: Option<CodeFollower>,
    listening: bool,
    deaf: bool,
}

impl Typing {
    pub fn answer(&mut self, lines: &[String], call: bool) {
        self.follower = (call && !lines.is_empty()).then(|| CodeFollower::new(lines));
        self.deaf = false;
    }

    pub fn follower(&mut self) -> Option<&mut CodeFollower> {
        self.follower.as_mut()
    }

    pub fn hear(
        &mut self,
        key: Typed,
        watch: impl FnOnce(Option<Sender<Typed>>) -> Result<(), HookError>,
    ) -> Option<Option<usize>> {
        if key == Typed::Lost {
            self.deaf = true;
            self.listening = false;
            if let Err(e) = watch(None) {
                tracing::warn!(?e, "the dead keyboard listener was not released");
            }
            return Some(None);
        }
        let f = self.follower.as_mut()?;
        let was = f.line();
        let now = f.feed(key);
        (now != was).then_some(Some(now))
    }

    pub fn reconcile(
        &mut self,
        seen: Seen,
        watch: impl FnOnce(Option<Sender<Typed>>) -> Result<(), HookError>,
    ) -> Result<Option<Receiver<Typed>>, HookError> {
        let wanted = self.follower.is_some()
            && !self.deaf
            && seen.call
            && seen.visible
            && !seen.interactive
            && !seen.own_window;
        if wanted == self.listening {
            return Ok(None);
        }
        let (tx, rx) = channel();
        if let Err(e) = watch(wanted.then_some(tx)) {
            self.deaf = true;
            self.listening = false;
            return Err(e);
        }
        self.listening = wanted;
        Ok(wanted.then_some(rx))
    }
}

impl CodeFollower {
    pub fn new(lines: &[String]) -> Self {
        Self {
            lines: lines
                .iter()
                .map(|l| Line {
                    raw: squeezed(l),
                    key: l.chars().filter_map(normal).collect(),
                })
                .collect(),
            cur: 0,
            frag: vec![],
            old: vec![],
            text: String::new(),
            tabbed: false,
            inserted: false,
        }
    }

    pub fn line(&self) -> usize {
        self.cur
    }

    pub fn jump_to(&mut self, line: usize) {
        self.cur = line.min(self.lines.len());
        self.inserted = false;
        self.forget();
    }

    fn forget(&mut self) {
        self.frag.clear();
        self.old.clear();
        self.text.clear();
        self.tabbed = false;
    }

    fn push(&mut self, c: Option<char>) {
        self.frag.push(c);
        if self.frag.len() > MAX_TYPED {
            self.frag.remove(0);
        }
    }

    fn joined(&self) -> Frag {
        let mut all = self.old.clone();
        all.push(None);
        all.extend(&self.frag);
        all
    }

    fn accept(&mut self) -> bool {
        let cur = self.cur;
        if let Some(l) = self.lines.get(cur).filter(|l| l.key.is_empty()) {
            if squeezed(&self.text) == l.raw {
                self.cur += 1;
                return true;
            }
        }
        let whole = (!self.old.is_empty()).then(|| self.joined());
        let mut best: Option<(usize, f64, usize)> = None;
        let mut steps = 0usize;
        for j in cur.saturating_sub(BEHIND)..self.lines.len().min(cur + WINDOW) {
            let line = &self.lines[j].key;
            if j >= cur && !line.is_empty() {
                steps += 1;
            }
            let ahead = steps.saturating_sub(1);
            let penalty = if j >= cur {
                AHEAD_PENALTY * ahead as f64
            } else {
                0.05
            };
            for f in std::iter::once(&self.frag).chain(&whole) {
                let score = similar(f, line) - penalty;
                if score > best.map_or(0.0, |b| b.1) {
                    best = Some((j, score, ahead));
                }
            }
        }
        let Some((line, score, ahead)) = best else {
            return false;
        };
        if line < cur {
            return score >= OTHER_LINE;
        }
        let key = &self.lines[line].key;
        let mut ok = if ahead == 0 {
            score >= NEXT_LINE
        } else {
            score >= OTHER_LINE && real(&self.frag) + real(&self.old) >= MIN_JUMP.min(key.len() + 3)
        };
        if let (true, Some(Some(c))) = (ok && score < OTHER_LINE, self.frag.last()) {
            ok = Some(c) == key.last();
        }
        if ok {
            self.cur = line + 1;
        }
        ok
    }

    fn jump(&mut self) {
        let Some(typed) = self.frag.iter().copied().collect::<Option<Vec<char>>>() else {
            return;
        };
        if typed.len() < MIN_JUMP {
            return;
        }
        if self
            .lines
            .get(self.cur)
            .is_some_and(|l| l.key.starts_with(&typed[..MIN_JUMP]))
        {
            return;
        }
        let only = |until: usize| {
            let mut hits = (self.cur + 1..self.lines.len().min(until))
                .filter(|&j| self.lines[j].key.starts_with(&typed));
            hits.next().filter(|_| hits.next().is_none())
        };
        let far = self.inserted && typed.len() >= MIN_CATCH_UP;
        let hit = only(self.cur + WINDOW).or_else(|| if far { only(usize::MAX) } else { None });
        if let Some(j) = hit {
            self.cur = j;
            self.inserted = false;
        }
    }

    pub fn feed(&mut self, t: Typed) -> usize {
        match t {
            Typed::Char(c) => {
                if self.text.len() + c.len_utf8() <= MAX_TYPED {
                    self.text.push(c);
                }
                if let Some(c) = normal(c) {
                    self.push(Some(c));
                    self.jump();
                }
            }
            Typed::Back => {
                self.frag.pop();
                self.text.pop();
            }
            Typed::WordBack => {
                while matches!(self.frag.last(), Some(Some(c)) if c.is_alphanumeric()) {
                    self.frag.pop();
                }
                self.frag.pop();
                self.text.clear();
            }
            Typed::Tab | Typed::Paste => {
                self.push(None);
                self.tabbed = true;
                self.inserted = true;
            }
            Typed::Enter => {
                let typed = real(&self.frag) > 0;
                if self.accept() {
                    self.forget();
                } else if self.tabbed && self.text.trim().is_empty() && self.old.is_empty() {
                    self.cur = (self.cur + 1).min(self.lines.len());
                    self.forget();
                } else if typed {
                    let mut all = if self.old.is_empty() {
                        self.frag.clone()
                    } else {
                        self.joined()
                    };
                    self.old = all.split_off(all.len().saturating_sub(MAX_FRAGMENT));
                    self.frag.clear();
                    self.text.clear();
                    self.tabbed = false;
                }
                if typed {
                    self.inserted = false;
                }
            }
            Typed::Vertical => {
                if self.accept() {
                    self.forget();
                }
            }
            Typed::Click => {
                self.accept();
                self.forget();
                self.inserted = false;
            }
            Typed::Lost => {}
            Typed::Undo => {
                self.forget();
                self.inserted = false;
            }
        }
        self.cur
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: &[&str] = &[
        "from collections import OrderedDict",
        "class Cache:",
        "    def __init__(self, size):",
        "        self.size = size",
        "        self.items = OrderedDict()",
        "    def get(self, key):",
        "        if key not in self.items:",
        "            return None",
        "        self.items.move_to_end(key)",
        "        return self.items[key]",
    ];

    fn follower() -> CodeFollower {
        CodeFollower::new(&CODE.iter().map(|l| l.to_string()).collect::<Vec<_>>())
    }

    fn write(f: &mut CodeFollower, text: &str) -> usize {
        for c in text.chars() {
            f.feed(match c {
                '\n' => Typed::Enter,
                '\t' => Typed::Tab,
                c => Typed::Char(c),
            });
        }
        f.line()
    }

    #[test]
    fn a_line_counts_only_after_enter_and_brackets_may_be_closed_by_the_editor() {
        let mut f = follower();
        assert_eq!(write(&mut f, "from collections import OrderedDict"), 0);
        assert_eq!(write(&mut f, "\nclass Cache:\n"), 2);
        assert_eq!(write(&mut f, "def __init__(self, size:\nself.size = size\n"), 4);
        assert_eq!(write(&mut f, "self.items = OrderedDict(\n"), 5);
    }

    #[test]
    fn own_names_typos_and_a_completed_word_do_not_lose_the_place() {
        let mut f = follower();
        f.jump_to(2);
        write(&mut f, "def __init__(self, limit:\nself.limit = limit\n");
        let found = write(&mut f, "self.items = Ord\t(\n");
        assert_eq!(found, 5, "the next line finds the place again");
        write(&mut f, "def got");
        f.feed(Typed::Back);
        f.feed(Typed::Back);
        assert_eq!(write(&mut f, "et(self, key:\n"), 6);
    }

    #[test]
    fn unrelated_typing_and_a_question_in_a_chat_move_nothing() {
        let mut f = follower();
        f.jump_to(5);
        assert_eq!(write(&mut f, "ok, one moment please\n"), 5);
        assert_eq!(write(&mut f, "print(123)\n"), 5);
    }

    #[test]
    fn after_a_pasted_block_the_next_typed_line_catches_up() {
        let mut f = follower();
        assert_eq!(write(&mut f, "from collections import OrderedDict\n"), 1);
        f.feed(Typed::Paste);
        f.feed(Typed::Enter);
        assert_eq!(f.line(), 2, "one line at least");
        assert_eq!(write(&mut f, "return self.i"), 9);
    }

    #[test]
    fn the_mark_never_leaves_the_code() {
        let mut f = follower();
        f.jump_to(99);
        assert_eq!(f.line(), CODE.len());
        for _ in 0..3 {
            f.feed(Typed::Paste);
            f.feed(Typed::Enter);
        }
        assert_eq!(write(&mut f, "anything at all\n"), CODE.len());
    }

    #[test]
    fn typing_is_listened_to_only_for_code_on_a_visible_passive_overlay_in_a_call() {
        let on = Seen {
            call: true,
            visible: true,
            interactive: false,
            own_window: false,
        };
        let listening = std::cell::Cell::new(false);
        let step = |t: &mut Typing, screen| {
            t.reconcile(screen, |tx| {
                listening.set(tx.is_some());
                Ok(())
            })
            .unwrap();
            listening.get()
        };
        let code = vec!["a = 1".to_string()];
        let mut t = Typing::default();
        assert!(!step(&mut t, on), "no code on screen");
        t.answer(&code, true);
        for (what, off) in [
            ("no call", Seen { call: false, ..on }),
            ("hidden", Seen { visible: false, ..on }),
            (
                "interactive",
                Seen {
                    interactive: true,
                    ..on
                },
            ),
            (
                "Lowk's own window",
                Seen {
                    own_window: true,
                    ..on
                },
            ),
        ] {
            assert!(step(&mut t, on), "back on after {what}");
            assert!(!step(&mut t, off), "{what}");
        }
        t.answer(&[], true);
        assert!(!step(&mut t, on), "the answer left the screen");
        t.answer(&code, false);
        assert!(!step(&mut t, on), "a request that arrives after Stop is refused");
    }

    #[test]
    fn a_listener_that_cannot_start_is_not_retried_and_clicks_still_mark() {
        let on = Seen {
            call: true,
            visible: true,
            ..Seen::default()
        };
        let mut t = Typing::default();
        let code = ["a = 1".to_string(), "b = 2".to_string()];
        t.answer(&code, true);
        let denied = HookError::Failed("denied".into());
        assert_eq!(t.reconcile(on, |_| Err(denied.clone())).err(), Some(denied));
        assert!(t.follower().is_some(), "a click on a line needs it");
        assert!(t.reconcile(on, |_| panic!("asked again")).unwrap().is_none());
        t.answer(&code, true);
        assert!(
            t.reconcile(on, |_| Ok(())).unwrap().is_some(),
            "the next answer asks again"
        );
    }

    #[test]
    fn a_listener_that_dies_during_an_answer_is_reported_once() {
        let on = Seen {
            call: true,
            visible: true,
            ..Seen::default()
        };
        let mut t = Typing::default();
        t.answer(&["a = 1".to_string()], true);
        assert!(t.reconcile(on, |_| Ok(())).unwrap().is_some());
        let mut released = false;
        let told = t.hear(Typed::Lost, |tx| {
            released = tx.is_none();
            Ok(())
        });
        assert_eq!(told, Some(None), "the interface is told there is no line");
        assert!(released, "the listener is no longer counted as watched");
        assert!(t.reconcile(on, |_| panic!("asked again")).unwrap().is_none());
        assert!(t.follower().is_some(), "a click on a line needs it");
    }

    #[test]
    fn endless_typing_does_not_grow_the_buffers() {
        let mut f = follower();
        for _ in 0..2_000 {
            f.feed(Typed::Char('x'));
            f.feed(Typed::Paste);
        }
        assert!(
            f.frag.len() <= MAX_TYPED && f.text.len() <= MAX_TYPED,
            "{} {}",
            f.frag.len(),
            f.text.len()
        );
    }
}
