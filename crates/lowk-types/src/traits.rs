use crate::*;
use std::sync::mpsc::Receiver;
use std::sync::Arc;

pub trait MainThread: Send + Sync {
    fn run(&self, f: Box<dyn FnOnce() + Send>);
    fn is_main(&self) -> bool;
}

impl dyn MainThread {
    pub fn run_sync<R: Send + 'static>(&self, f: impl FnOnce() -> R + Send + 'static) -> R {
        if self.is_main() {
            return f();
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.run(Box::new(move || {
            let _ = tx.send(f());
        }));
        rx.recv().expect("main thread dropped the job")
    }
}

pub trait CursorSource: Send + Sync {
    fn position(&self) -> (f64, f64);
}

pub trait Retriever: Send + Sync {
    fn retrieve(&self, q: &RetrievalQuery) -> Result<Vec<ContextChunk>>;

    fn retrieve_pack(&self, q: &RetrievalQuery) -> Result<ContextPack> {
        Ok(ContextPack {
            relevant: self.retrieve(q)?,
            ..ContextPack::default()
        })
    }

    fn current(&self, _ids: &[String], _cloud_provider: bool) -> Result<Vec<ContextChunk>> {
        Ok(vec![])
    }
}

pub trait OverlayController: Send + Sync {
    fn show(&self) -> Result<()>;
    fn hide(&self);
    fn panic_hide(&self);
    fn set_mode(&self, m: OverlayMode) -> Result<()>;
    fn mode(&self) -> OverlayMode;
    fn move_hold(&self, phase: Phase, cursor: Arc<dyn CursorSource>);
    fn status(&self) -> StealthStatus;
    fn selftest(&self) -> Result<SelfTestReport>;
}

pub trait SettingsStore: Send + Sync {
    fn get(&self) -> Settings;
    fn patch(&self, p: SettingsPatch) -> Result<Settings>;
    fn subscribe(&self) -> Receiver<Settings>;
}

pub trait InputBackend: Send {
    fn set_binds(&mut self, binds: &[BindSpec]) -> Result<BindReport>;
    fn set_hold_delay(&mut self, _delay: std::time::Duration) {}
    fn events(&self) -> Receiver<BindEvent>;
}

pub trait EventSink: Send + Sync {
    fn emit(&self, ev: AppEvent);
}

pub trait RegionSampler: Send + Sync {
    fn grab_region(&self, rect: Rect, w: u32, h: u32) -> Result<Vec<u8>>;

    fn open_stream(&self, _rect: Rect, _w: u32, _h: u32) -> Option<Box<dyn RegionStream>> {
        None
    }
}

pub trait RegionStream: Send {
    fn retarget(&mut self, rect: Rect) -> Result<()>;
    fn next_frame(&mut self, timeout: std::time::Duration) -> Option<Vec<u8>>;
    fn counters(&self) -> (u64, u64);
    fn error(&self) -> Option<String>;
}

pub trait ScreenGrab: Send + Sync {
    fn grab(&self, rect: Rect) -> Result<(Vec<u8>, u32, u32)>;
}
