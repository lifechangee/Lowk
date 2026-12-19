use lowk_stt::{SttConfig, SttEngine};
use lowk_types::*;
use std::sync::Arc;

type Make = Box<dyn Fn() -> Result<Box<dyn SttEngine>> + Send>;

enum State {
    Idle,
    Armed(SttConfig, Arc<dyn SttSink>),
    Open(Box<dyn SttEngine>),
    Failed,
}

pub(crate) struct LazyEngine {
    desc: EngineDescriptor,
    stream: Stream,
    make: Make,
    state: State,
}

impl LazyEngine {
    pub(crate) fn new(desc: EngineDescriptor, stream: Stream, make: Make) -> Self {
        Self {
            desc,
            stream,
            make,
            state: State::Idle,
        }
    }

    fn open(&self, cfg: &SttConfig, sink: &Arc<dyn SttSink>) -> Result<Box<dyn SttEngine>> {
        let mut e = (self.make)()?;
        e.start(cfg, sink.clone())?;
        Ok(e)
    }
}

impl SttEngine for LazyEngine {
    fn descriptor(&self) -> &EngineDescriptor {
        &self.desc
    }
    fn start(&mut self, cfg: &SttConfig, sink: Arc<dyn SttSink>) -> Result<()> {
        self.state = State::Armed(cfg.clone(), sink);
        Ok(())
    }
    fn push(&mut self, frame: &Frame16k) -> Result<()> {
        if let State::Armed(cfg, sink) = &self.state {
            match self.open(cfg, sink) {
                Ok(e) => self.state = State::Open(e),
                Err(e) => {
                    sink.error(SttError {
                        stream: self.stream,
                        message: format!("cannot start the speech engine: {e}"),
                        recoverable: false,
                        code: Some(ErrorCode::SttEngine),
                    });
                    self.state = State::Failed;
                    return Err(e);
                }
            }
        }
        match &mut self.state {
            State::Open(e) => e.push(frame),
            _ => Ok(()),
        }
    }
    fn flush(&mut self) -> Result<()> {
        match &mut self.state {
            State::Open(e) => e.flush(),
            _ => Ok(()),
        }
    }
    fn stop(&mut self) -> Result<()> {
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Open(mut e) => e.stop(),
            _ => Ok(()),
        }
    }
    fn backlog_ms(&self) -> u32 {
        self.open_engine().map_or(0, |e| e.backlog_ms())
    }
    fn lookahead_ms(&self) -> u32 {
        self.open_engine().map_or(0, |e| e.lookahead_ms())
    }
    fn stats(&self) -> Option<StreamDiag> {
        self.open_engine().and_then(|e| e.stats())
    }
    fn is_ready(&self) -> bool {
        self.open_engine().is_none_or(|e| e.is_ready())
    }
    fn backend(&self) -> Option<String> {
        self.open_engine().and_then(|e| e.backend())
    }
}

impl LazyEngine {
    fn open_engine(&self) -> Option<&dyn SttEngine> {
        match &self.state {
            State::Open(e) => Some(e.as_ref()),
            _ => None,
        }
    }
}
