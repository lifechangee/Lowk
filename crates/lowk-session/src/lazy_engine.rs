use lowk_stt::{SttConfig, SttEngine};
use lowk_types::*;
use std::sync::Arc;

type Make = Box<dyn Fn() -> Result<Box<dyn SttEngine>> + Send>;

enum State {
    Idle,
    Armed(SttConfig, Arc<dyn SttSink>),
    Open(Box<dyn SttEngine>),
    Stopped(Box<dyn SttEngine>),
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
                        service: None,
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
    fn abort(&mut self) -> Result<()> {
        match &mut self.state {
            State::Open(e) => e.abort(),
            _ => self.stop(),
        }
    }
    fn stop(&mut self) -> Result<()> {
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Open(mut e) => {
                let stopped = e.stop();
                self.state = State::Stopped(e);
                stopped
            }
            State::Stopped(e) => {
                self.state = State::Stopped(e);
                Ok(())
            }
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
            State::Open(e) | State::Stopped(e) => Some(e.as_ref()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Calls {
        pushes: AtomicUsize,
        stops: AtomicUsize,
        aborts: AtomicUsize,
    }

    struct Fake(Arc<Calls>);

    impl SttEngine for Fake {
        fn descriptor(&self) -> &EngineDescriptor {
            unreachable!()
        }
        fn start(&mut self, _: &SttConfig, _: Arc<dyn SttSink>) -> Result<()> {
            Ok(())
        }
        fn push(&mut self, _: &Frame16k) -> Result<()> {
            self.0.pushes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
        fn stop(&mut self) -> Result<()> {
            self.0.stops.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn abort(&mut self) -> Result<()> {
            self.0.aborts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn backlog_ms(&self) -> u32 {
            0
        }
        fn stats(&self) -> Option<StreamDiag> {
            Some(StreamDiag {
                stream: Stream::Me,
                emit_lag: Percentiles::default(),
                final_lag: Percentiles::default(),
                backlog_ms: 0,
                restarts: 0,
                dropped_frames: 7,
            })
        }
    }

    struct Quiet;

    impl SttSink for Quiet {
        fn emit(&self, _: SttEvent) {}
        fn error(&self, _: SttError) {}
        fn recovered(&self, _: Stream) {}
    }

    #[test]
    fn a_stopped_engine_keeps_its_stats_and_takes_nothing_more() {
        let calls = Arc::new(Calls::default());
        let made = calls.clone();
        let desc = EngineDescriptor {
            id: "fake".into(),
            name: "fake".into(),
            kind: EngineKind::Cloud,
            languages: vec![],
            streaming: StreamingMode::Native,
            size_mb: 0,
            license: String::new(),
        };
        let mut lazy = LazyEngine::new(
            desc,
            Stream::Me,
            Box::new(move || Ok(Box::new(Fake(made.clone())) as Box<dyn SttEngine>)),
        );
        let config = SttConfig {
            stream: Stream::Me,
            langs: vec![],
            vocab_hints: vec![],
        };
        lazy.start(&config, Arc::new(Quiet)).unwrap();
        let frame = Frame16k {
            stream: Stream::Me,
            t_mono_ns: 0,
            pcm: vec![0.0; 160],
        };
        lazy.push(&frame).unwrap();
        lazy.stop().unwrap();
        lazy.stop().unwrap();
        lazy.push(&frame).unwrap();
        assert_eq!(lazy.stats().map(|s| s.dropped_frames), Some(7));
        assert_eq!(calls.stops.load(Ordering::SeqCst), 1);
        assert_eq!(calls.pushes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_abort_reaches_the_open_engine_and_the_later_stop_still_waits_for_it() {
        let calls = Arc::new(Calls::default());
        let made = calls.clone();
        let desc = EngineDescriptor {
            id: "fake".into(),
            name: "fake".into(),
            kind: EngineKind::Cloud,
            languages: vec![],
            streaming: StreamingMode::Native,
            size_mb: 0,
            license: String::new(),
        };
        let mut lazy = LazyEngine::new(
            desc,
            Stream::Me,
            Box::new(move || Ok(Box::new(Fake(made.clone())) as Box<dyn SttEngine>)),
        );
        let config = SttConfig {
            stream: Stream::Me,
            langs: vec![],
            vocab_hints: vec![],
        };
        lazy.start(&config, Arc::new(Quiet)).unwrap();
        let frame = Frame16k {
            stream: Stream::Me,
            t_mono_ns: 0,
            pcm: vec![0.0; 160],
        };
        lazy.push(&frame).unwrap();
        lazy.abort().unwrap();
        assert_eq!(calls.aborts.load(Ordering::SeqCst), 1);
        assert_eq!(calls.stops.load(Ordering::SeqCst), 0);
        lazy.stop().unwrap();
        assert_eq!(calls.stops.load(Ordering::SeqCst), 1);
    }
}
