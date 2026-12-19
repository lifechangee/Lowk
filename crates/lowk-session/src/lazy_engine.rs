use lowk_stt::{SttConfig, SttEngine};
use lowk_types::*;
use std::sync::Arc;

type Make = Box<dyn Fn() -> Result<Box<dyn SttEngine>> + Send>;

pub(crate) struct LazyEngine {
    desc: EngineDescriptor,
    stream: Stream,
    make: Make,
    cfg: Option<SttConfig>,
    sink: Option<Arc<dyn SttSink>>,
    inner: Option<Box<dyn SttEngine>>,
    failed: bool,
}

impl LazyEngine {
    pub(crate) fn new(desc: EngineDescriptor, stream: Stream, make: Make) -> Self {
        Self {
            desc,
            stream,
            make,
            cfg: None,
            sink: None,
            inner: None,
            failed: false,
        }
    }

    fn open(&mut self) -> Result<()> {
        let (Some(cfg), Some(sink)) = (&self.cfg, &self.sink) else {
            return Ok(());
        };
        let mut e = (self.make)()?;
        e.start(cfg, sink.clone())?;
        self.inner = Some(e);
        Ok(())
    }
}

impl SttEngine for LazyEngine {
    fn descriptor(&self) -> &EngineDescriptor {
        &self.desc
    }
    fn start(&mut self, cfg: &SttConfig, sink: Arc<dyn SttSink>) -> Result<()> {
        self.cfg = Some(cfg.clone());
        self.sink = Some(sink);
        Ok(())
    }
    fn push(&mut self, frame: &Frame16k) -> Result<()> {
        if self.inner.is_none() && !self.failed {
            if let Err(e) = self.open() {
                self.failed = true;
                if let Some(s) = &self.sink {
                    s.error(SttError {
                        stream: self.stream,
                        message: format!("cannot start the speech engine: {e}"),
                        recoverable: false,
                        code: Some(ErrorCode::SttEngine),
                    });
                }
                return Err(e);
            }
        }
        self.inner.as_mut().map_or(Ok(()), |e| e.push(frame))
    }
    fn flush(&mut self) -> Result<()> {
        self.inner.as_mut().map_or(Ok(()), |e| e.flush())
    }
    fn stop(&mut self) -> Result<()> {
        self.inner.take().map_or(Ok(()), |mut e| e.stop())
    }
    fn backlog_ms(&self) -> u32 {
        self.inner.as_ref().map_or(0, |e| e.backlog_ms())
    }
    fn lookahead_ms(&self) -> u32 {
        self.inner.as_ref().map_or(0, |e| e.lookahead_ms())
    }
    fn stats(&self) -> Option<StreamDiag> {
        self.inner.as_ref().and_then(|e| e.stats())
    }
    fn is_ready(&self) -> bool {
        self.inner.as_ref().is_none_or(|e| e.is_ready())
    }
    fn backend(&self) -> Option<String> {
        self.inner.as_ref().and_then(|e| e.backend())
    }
}
