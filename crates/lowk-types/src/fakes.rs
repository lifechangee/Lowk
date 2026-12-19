use crate::*;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;

/// Runs everything inline on the calling thread.
#[derive(Default, Clone, Copy)]
pub struct InlineMainThread;
impl MainThread for InlineMainThread {
    fn run(&self, f: Box<dyn FnOnce() + Send>) {
        f()
    }
    fn is_main(&self) -> bool {
        true
    }
}

#[derive(Default, Clone, Copy)]
pub struct NoopRetriever;
impl Retriever for NoopRetriever {
    fn retrieve(&self, _q: &RetrievalQuery) -> Result<Vec<ContextChunk>> {
        Ok(vec![])
    }
}

/// In-memory settings store.
pub struct MemSettingsStore {
    cur: Mutex<Settings>,
    subs: Mutex<Vec<Sender<Settings>>>,
}
impl MemSettingsStore {
    pub fn new(s: Settings) -> Self {
        Self {
            cur: Mutex::new(s),
            subs: Mutex::new(vec![]),
        }
    }
}
impl Default for MemSettingsStore {
    fn default() -> Self {
        Self::new(Settings::default())
    }
}
impl SettingsStore for MemSettingsStore {
    fn get(&self) -> Settings {
        self.cur.lock().unwrap().clone()
    }
    fn patch(&self, p: SettingsPatch) -> Result<Settings> {
        let mut cur = self.cur.lock().unwrap();
        let next = cur.apply_patch(&p)?;
        *cur = next.clone();
        self.subs.lock().unwrap().retain(|s| s.send(next.clone()).is_ok());
        Ok(next)
    }
    fn subscribe(&self) -> Receiver<Settings> {
        let (tx, rx) = channel();
        self.subs.lock().unwrap().push(tx);
        rx
    }
}
