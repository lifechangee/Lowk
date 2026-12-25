use lowk_types::*;
use std::sync::Arc;

pub mod cloud;
pub mod corrector;
pub mod diag;
pub mod local;
pub mod retx;
pub mod ring;
pub mod sidecar;

pub use corrector::{CorrectionJob, CorrectionSink, Corrector, FakeCorrector, WhisperCorrector};

#[derive(Clone, Debug)]
pub struct SttConfig {
    pub stream: Stream,
    pub langs: Vec<LangTag>,
    pub vocab_hints: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct BenchResult {
    pub rtf: f32,
    pub first_partial_ms: u32,
    pub p95_final_ms: u32,
}

pub trait SttEngine: Send {
    fn descriptor(&self) -> &EngineDescriptor;
    fn start(&mut self, cfg: &SttConfig, sink: Arc<dyn SttSink>) -> Result<()>;
    fn push(&mut self, frame: &Frame16k) -> Result<()>;
    fn flush(&mut self) -> Result<()>;
    fn stop(&mut self) -> Result<()>;
    fn abort(&mut self) -> Result<()> {
        self.stop()
    }
    fn backlog_ms(&self) -> u32;
    fn lookahead_ms(&self) -> u32 {
        0
    }
    fn stats(&self) -> Option<StreamDiag> {
        None
    }
    fn is_ready(&self) -> bool {
        true
    }
    fn backend(&self) -> Option<String> {
        None
    }
}

pub trait SttEngineFactory: Send + Sync {
    fn descriptor(&self) -> EngineDescriptor;
    fn fitness(&self, hw: &HwInfo) -> Fitness;
    fn create(&self, stream: Stream) -> Result<Box<dyn SttEngine>>;
    fn assets(&self) -> Vec<lowk_platform::download::DownloadSpec>;
    fn installed(&self) -> bool {
        self.assets().is_empty()
    }
    fn install(
        &self,
        _cancel: &std::sync::atomic::AtomicBool,
        _progress: lowk_platform::download::ProgressFn<'_>,
    ) -> Result<()> {
        Ok(())
    }
    fn needs_key(&self) -> bool {
        false
    }
    fn license_url(&self) -> String {
        String::new()
    }
    fn runtime_available(&self) -> bool {
        true
    }
}

#[derive(Default)]
pub struct EngineRegistry {
    factories: Vec<Box<dyn SttEngineFactory>>,
}
impl EngineRegistry {
    pub fn register(&mut self, f: Box<dyn SttEngineFactory>) {
        self.factories.push(f);
    }
    pub fn available(&self) -> Vec<EngineDescriptor> {
        self.factories.iter().map(|f| f.descriptor()).collect()
    }
    pub fn factory(&self, id: &str) -> Option<&dyn SttEngineFactory> {
        self.factories
            .iter()
            .find(|f| f.descriptor().id == id)
            .map(|b| &**b)
    }
    pub fn create(&self, id: &str, stream: Stream) -> Result<Box<dyn SttEngine>> {
        self.factory(id)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound).with_detail(format!("engine {id}")))?
            .create(stream)
    }

    fn on_device(f: &dyn SttEngineFactory) -> bool {
        let d = f.descriptor();
        d.kind == EngineKind::Local && d.id != "fake"
    }
    pub fn usable_local(&self, preferred: &str) -> Option<String> {
        let usable =
            |f: &&dyn SttEngineFactory| Self::on_device(*f) && f.installed() && f.runtime_available();
        self.factory(preferred)
            .filter(usable)
            .or_else(|| self.factories.iter().map(|f| &**f).find(usable))
            .map(|f| f.descriptor().id)
    }
    pub fn recommended(&self, rep: &HwReport, cloud_vendor: &str) -> Option<String> {
        let rec = lowk_platform::hw::recommend(rep);
        if rec.local() {
            if let Some(f) = self
                .factories
                .iter()
                .find(|f| Self::on_device(&***f) && !matches!(f.fitness(&rep.info), Fitness::Unsupported(_)))
            {
                return Some(f.descriptor().id);
            }
        }
        self.factories
            .iter()
            .find(|f| f.descriptor().kind == EngineKind::Cloud && f.descriptor().id == cloud_vendor)
            .or_else(|| {
                self.factories
                    .iter()
                    .find(|f| f.descriptor().kind == EngineKind::Cloud)
            })
            .map(|f| f.descriptor().id)
    }

    pub fn infos(&self, rep: &HwReport, cloud_vendor: &str) -> Vec<EngineInfo> {
        let rec = self.recommended(rep, cloud_vendor);
        self.factories
            .iter()
            .filter(|f| f.descriptor().id != "fake")
            .map(|f| {
                let d = f.descriptor();
                EngineInfo {
                    fitness: f.fitness(&rep.info),
                    installed: f.installed(),
                    recommended: rec.as_deref() == Some(d.id.as_str()),
                    needs_key: f.needs_key(),
                    license_url: f.license_url(),
                    runtime_missing: !f.runtime_available(),
                    extra_mb: 0,
                    installing: None,
                    descriptor: d,
                }
            })
            .collect()
    }

    pub fn install(
        &self,
        id: &str,
        cancel: &std::sync::atomic::AtomicBool,
        progress: lowk_platform::download::ProgressFn<'_>,
    ) -> Result<()> {
        self.factory(id)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound).with_detail(format!("engine {id}")))?
            .install(cancel, progress)
    }
}

fn fake_descriptor() -> EngineDescriptor {
    EngineDescriptor {
        id: "fake".into(),
        name: "Fake engine".into(),
        kind: EngineKind::Local,
        languages: vec!["ru".into(), "en".into()],
        streaming: StreamingMode::Native,
        size_mb: 0,
        license: "AGPL-3.0-or-later".into(),
    }
}

pub const FAKE_PARTIAL_EVERY: u64 = 10;

pub struct FakeEngine {
    desc: EngineDescriptor,
    stream: Stream,
    sink: Option<Arc<dyn SttSink>>,
    frames: u64,
    utt: UttId,
    rev: u32,
    t_start: MonoNs,
}
impl FakeEngine {
    pub fn new(stream: Stream) -> Self {
        Self {
            desc: fake_descriptor(),
            stream,
            sink: None,
            frames: 0,
            utt: 0,
            rev: 0,
            t_start: 0,
        }
    }
}
impl SttEngine for FakeEngine {
    fn descriptor(&self) -> &EngineDescriptor {
        &self.desc
    }
    fn start(&mut self, _cfg: &SttConfig, sink: Arc<dyn SttSink>) -> Result<()> {
        self.sink = Some(sink);
        Ok(())
    }
    fn push(&mut self, frame: &Frame16k) -> Result<()> {
        if self.frames == 0 {
            self.utt += 1;
            self.rev = 0;
            self.t_start = frame.t_mono_ns;
        }
        self.frames += 1;
        if self.frames % FAKE_PARTIAL_EVERY == 0 {
            if let Some(s) = &self.sink {
                s.emit(SttEvent {
                    stream: self.stream,
                    utt: self.utt,
                    rev: self.rev,
                    kind: SttKind::Partial,
                    text: format!("fake utterance ({} frames)", self.frames),
                    lang: None,
                    lang_src: None,
                    t_start_ns: self.t_start,
                    t_audio_end_ns: frame.t_mono_ns,
                    t_emit_ns: now_mono_ns(),
                });
                self.rev += 1;
            }
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        if self.frames == 0 {
            return Ok(());
        }
        if let Some(s) = &self.sink {
            let now = now_mono_ns();
            s.emit(SttEvent {
                stream: self.stream,
                utt: self.utt,
                rev: self.rev,
                kind: SttKind::Final,
                text: format!("fake utterance ({} frames)", self.frames),
                lang: None,
                lang_src: None,
                t_start_ns: self.t_start,
                t_audio_end_ns: now.max(self.t_start),
                t_emit_ns: now,
            });
        }
        self.frames = 0;
        Ok(())
    }
    fn stop(&mut self) -> Result<()> {
        self.sink = None;
        Ok(())
    }
    fn backlog_ms(&self) -> u32 {
        0
    }
}

#[derive(Default)]
pub struct FakeEngineFactory;
impl SttEngineFactory for FakeEngineFactory {
    fn descriptor(&self) -> EngineDescriptor {
        fake_descriptor()
    }
    fn fitness(&self, _hw: &HwInfo) -> Fitness {
        Fitness::Possible
    }
    fn create(&self, stream: Stream) -> Result<Box<dyn SttEngine>> {
        Ok(Box::new(FakeEngine::new(stream)))
    }
    fn assets(&self) -> Vec<lowk_platform::download::DownloadSpec> {
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lowk_types::test_support::arc_sink;

    #[test]
    fn fake_engine_emits_final_on_flush() {
        let sink = arc_sink();
        let mut e = FakeEngine::new(Stream::Me);
        e.start(
            &SttConfig {
                stream: Stream::Me,
                langs: vec![],
                vocab_hints: vec![],
            },
            sink.clone(),
        )
        .unwrap();
        e.push(&Frame16k {
            stream: Stream::Me,
            t_mono_ns: 0,
            pcm: vec![0.0; 320],
        })
        .unwrap();
        e.flush().unwrap();
        assert_eq!(sink.events.lock().unwrap().len(), 1);
    }

    #[test]
    fn fake_engine_partials_then_final_with_monotonic_revs() {
        let sink = arc_sink();
        let mut e = FakeEngine::new(Stream::System);
        let cfg = SttConfig {
            stream: Stream::System,
            langs: vec![],
            vocab_hints: vec![],
        };
        e.start(&cfg, sink.clone()).unwrap();
        let f = Frame16k {
            stream: Stream::System,
            t_mono_ns: 5,
            pcm: vec![0.0; 320],
        };
        for _ in 0..25 {
            e.push(&f).unwrap();
        }
        e.flush().unwrap();
        e.flush().unwrap();
        let evs = sink.events.lock().unwrap();
        let kinds: Vec<_> = evs.iter().map(|x| (x.utt, x.rev, x.kind)).collect();
        assert_eq!(
            kinds,
            vec![
                (1, 0, SttKind::Partial),
                (1, 1, SttKind::Partial),
                (1, 2, SttKind::Final)
            ]
        );
    }

    fn rep(os: Os, chip: &str, ram: f32, gen: Option<u8>) -> HwReport {
        HwReport {
            info: HwInfo {
                os,
                os_version: String::new(),
                arch: "aarch64".into(),
                chip: chip.into(),
                ram_gb: ram,
                gpus: vec![],
                cpu_features: vec![],
                free_disk_gb: 100.0,
                on_battery: false,
            },
            physical_cores: 10,
            logical_cores: 10,
            apple_silicon_gen: gen,
        }
    }

    struct Dummy(EngineKind, &'static str);
    impl SttEngineFactory for Dummy {
        fn descriptor(&self) -> EngineDescriptor {
            EngineDescriptor {
                id: self.1.into(),
                kind: self.0,
                ..fake_descriptor()
            }
        }
        fn fitness(&self, _: &HwInfo) -> Fitness {
            Fitness::Possible
        }
        fn create(&self, _: Stream) -> Result<Box<dyn SttEngine>> {
            Err(AppError::new(ErrorCode::NotImplemented))
        }
        fn assets(&self) -> Vec<lowk_platform::download::DownloadSpec> {
            vec![]
        }
    }

    #[test]
    fn recommendation_follows_the_hardware_check() {
        let mut r = EngineRegistry::default();
        r.register(Box::new(FakeEngineFactory));
        r.register(Box::new(Dummy(EngineKind::Cloud, "soniox")));
        r.register(Box::new(Dummy(EngineKind::Cloud, "deepgram")));
        r.register(Box::new(Dummy(EngineKind::Local, "nemotron-local")));
        let m4 = rep(Os::Macos, "Apple M4", 24.0, Some(4));
        assert_eq!(r.recommended(&m4, "soniox").as_deref(), Some("nemotron-local"));
        let weak = rep(Os::Macos, "Intel", 16.0, None);
        assert_eq!(r.recommended(&weak, "deepgram").as_deref(), Some("deepgram"));
        assert!(r.infos(&m4, "soniox").iter().all(|i| i.descriptor.id != "fake"));
    }

    struct OnDisk {
        id: &'static str,
        installed: bool,
        runs: bool,
    }
    impl SttEngineFactory for OnDisk {
        fn descriptor(&self) -> EngineDescriptor {
            EngineDescriptor {
                id: self.id.into(),
                kind: EngineKind::Local,
                ..fake_descriptor()
            }
        }
        fn fitness(&self, _: &HwInfo) -> Fitness {
            Fitness::Possible
        }
        fn create(&self, _: Stream) -> Result<Box<dyn SttEngine>> {
            Err(AppError::new(ErrorCode::NotImplemented))
        }
        fn assets(&self) -> Vec<lowk_platform::download::DownloadSpec> {
            vec![]
        }
        fn installed(&self) -> bool {
            self.installed
        }
        fn runtime_available(&self) -> bool {
            self.runs
        }
    }

    #[test]
    fn a_usable_local_engine_is_installed_can_run_and_prefers_the_selected_one() {
        let mut r = EngineRegistry::default();
        for (id, installed, runs) in [
            ("missing", false, true),
            ("no-worker", true, false),
            ("first", true, true),
            ("second", true, true),
        ] {
            r.register(Box::new(OnDisk { id, installed, runs }));
        }
        assert_eq!(r.usable_local("second").as_deref(), Some("second"));
        assert_eq!(r.usable_local("no-worker").as_deref(), Some("first"));
        assert_eq!(r.usable_local("").as_deref(), Some("first"));
    }
}
