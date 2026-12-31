pub mod aec;
pub mod file;
#[cfg(any(windows, test))]
mod icon;
pub mod mic_use;
pub mod pipeline;
pub mod pipeline_file;
mod proc_tree;
pub mod target_watch;
#[cfg(any(windows, test))]
mod wasapi_rules;

#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(windows)]
pub mod win;

pub use aec::AecLink;
pub use file::{FileAudioSource, FileDone};
pub use lowk_platform::perm::SystemAudioProbe;
pub use lowk_types::{SourceInfo, SourceKind};
pub use pipeline_file::{PipelineFileSource, PipelineOpts};

pub const MIC_NONE: &str = "none";

pub(crate) const JOIN_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

pub(crate) fn join_until(thread: std::thread::JoinHandle<()>, until: std::time::Instant) {
    while !thread.is_finished() {
        if std::time::Instant::now() >= until {
            tracing::warn!("an audio thread did not end, going on without it");
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = thread.join();
}

#[cfg(test)]
mod join_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_thread_that_never_ends_is_left_after_the_limit() {
        let (_keep, wait) = std::sync::mpsc::channel::<()>();
        let stuck = std::thread::spawn(move || {
            let _ = wait.recv();
        });
        let t0 = Instant::now();
        join_until(stuck, t0 + Duration::from_millis(100));
        assert!(t0.elapsed() >= Duration::from_millis(100) && t0.elapsed() < Duration::from_secs(2));
    }
}

use lowk_types::{AecMode, AppError, AudioApp, DeviceInfo, ErrorCode, Frame16k, Result, Stream, Target};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
pub struct CaptureConfig {
    pub system: Option<Target>,
    pub mic: Option<String>,
    pub aec: AecMode,
    pub mic_on: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AudioEvent {
    Level { me: f32, sys: f32 },
    Dropped { stream: Stream, samples: u64 },
    TapRebuilt { reason: String },
    DeviceChanged,
    TargetLost,
    TargetRestored,
    Mic(Option<lowk_types::MicIssue>),
    System(Option<lowk_types::SystemIssue>),
}

pub type FrameSink = Arc<dyn Fn(Frame16k) + Send + Sync>;
pub type AudioEventSink = Arc<dyn Fn(AudioEvent) + Send + Sync>;

pub trait CaptureHandle: Send {
    fn set_mic(&self, _on: bool) -> Result<()> {
        Ok(())
    }
}

pub trait AudioBackend: Send {
    fn list_apps(&self) -> Result<Vec<AudioApp>>;
    fn list_mics(&self) -> Result<Vec<DeviceInfo>>;
    fn start(
        &mut self,
        cfg: &CaptureConfig,
        sink: FrameSink,
        ev: AudioEventSink,
    ) -> Result<Box<dyn CaptureHandle>>;
}

pub fn start_failure(mic_on: bool, mic: Option<Result<()>>, system: Option<Result<()>>) -> Option<AppError> {
    let tried: Vec<_> = [mic.filter(|_| mic_on), system].into_iter().flatten().collect();
    let hard = |r: &Result<()>| matches!(r, Err(e) if e.code != ErrorCode::AudioTargetLost);
    if tried.iter().any(Result::is_ok) || !tried.iter().any(hard) {
        return None;
    }
    tried.into_iter().find_map(Result::err)
}

pub fn default_backend() -> Box<dyn AudioBackend> {
    #[cfg(target_os = "macos")]
    {
        Box::new(mac::CoreAudio)
    }
    #[cfg(windows)]
    {
        Box::new(win::Wasapi)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Box::new(NoopAudioBackend)
    }
}

pub fn list_sources() -> Result<Vec<SourceInfo>> {
    #[cfg(target_os = "macos")]
    {
        mac::procs::list_sources()
    }
    #[cfg(windows)]
    {
        win::list_sources()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Ok(vec![])
    }
}

pub fn list_installed_sources() -> Result<Vec<SourceInfo>> {
    #[cfg(target_os = "macos")]
    {
        mac::procs::list_installed()
    }
    #[cfg(windows)]
    {
        win::list_installed()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Ok(vec![])
    }
}

pub fn probe_system_audio(timeout: std::time::Duration) -> SystemAudioProbe {
    #[cfg(target_os = "macos")]
    {
        mac::probe_system_audio(timeout)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = timeout;
        SystemAudioProbe::Working
    }
}

#[derive(Default)]
pub struct NoopAudioBackend;

struct NoopHandle;
impl CaptureHandle for NoopHandle {}

impl AudioBackend for NoopAudioBackend {
    fn list_apps(&self) -> Result<Vec<AudioApp>> {
        Ok(vec![])
    }
    fn list_mics(&self) -> Result<Vec<DeviceInfo>> {
        Ok(vec![])
    }
    fn start(
        &mut self,
        _c: &CaptureConfig,
        _s: FrameSink,
        _e: AudioEventSink,
    ) -> Result<Box<dyn CaptureHandle>> {
        Ok(Box::new(NoopHandle))
    }
}

#[derive(Default)]
struct FakeShared {
    sinks: Option<(FrameSink, AudioEventSink)>,
    starts: u32,
    stops: u32,
    mic_open: bool,
    mic_opens: u32,
    mic_closes: u32,
}

#[derive(Clone, Default)]
pub struct FakeAudioRemote(Arc<Mutex<FakeShared>>);

impl FakeAudioRemote {
    pub fn push_frame(&self, f: Frame16k) -> bool {
        let sink = self.0.lock().unwrap().sinks.as_ref().map(|s| s.0.clone());
        sink.map(|s| s(f)).is_some()
    }
    pub fn push_event(&self, e: AudioEvent) -> bool {
        let sink = self.0.lock().unwrap().sinks.as_ref().map(|s| s.1.clone());
        sink.map(|s| s(e)).is_some()
    }
    pub fn is_capturing(&self) -> bool {
        self.0.lock().unwrap().sinks.is_some()
    }
    pub fn starts(&self) -> u32 {
        self.0.lock().unwrap().starts
    }
    pub fn stops(&self) -> u32 {
        self.0.lock().unwrap().stops
    }
    pub fn mic_open(&self) -> bool {
        self.0.lock().unwrap().mic_open
    }
    pub fn mic_opens(&self) -> u32 {
        self.0.lock().unwrap().mic_opens
    }
    pub fn mic_closes(&self) -> u32 {
        self.0.lock().unwrap().mic_closes
    }
}

struct FakeHandle(Arc<Mutex<FakeShared>>);
impl CaptureHandle for FakeHandle {
    fn set_mic(&self, on: bool) -> Result<()> {
        let mut g = self.0.lock().unwrap();
        match (on, g.mic_open) {
            (true, false) => {
                g.mic_open = true;
                g.mic_opens += 1;
            }
            (false, true) => {
                g.mic_open = false;
                g.mic_closes += 1;
            }
            _ => {}
        }
        Ok(())
    }
}
impl Drop for FakeHandle {
    fn drop(&mut self) {
        let mut g = self.0.lock().unwrap();
        g.sinks = None;
        g.stops += 1;
        if g.mic_open {
            g.mic_open = false;
            g.mic_closes += 1;
        }
    }
}

#[derive(Default)]
pub struct FakeAudioBackend {
    remote: FakeAudioRemote,
}
impl FakeAudioBackend {
    pub fn new() -> (Self, FakeAudioRemote) {
        let b = Self::default();
        let r = b.remote.clone();
        (b, r)
    }
    pub fn remote(&self) -> FakeAudioRemote {
        self.remote.clone()
    }
}
impl AudioBackend for FakeAudioBackend {
    fn list_apps(&self) -> Result<Vec<AudioApp>> {
        Ok(vec![AudioApp {
            id: "fake.meet".into(),
            name: "Fake Meet".into(),
            producing_audio: true,
            pids: vec![1],
        }])
    }
    fn list_mics(&self) -> Result<Vec<DeviceInfo>> {
        Ok(vec![DeviceInfo {
            id: "fake-mic".into(),
            name: "Fake microphone".into(),
            is_default: true,
        }])
    }
    fn start(
        &mut self,
        c: &CaptureConfig,
        s: FrameSink,
        e: AudioEventSink,
    ) -> Result<Box<dyn CaptureHandle>> {
        let mut g = self.remote.0.lock().unwrap();
        if g.sinks.is_some() {
            return Err(AppError::new(ErrorCode::SessionBusy));
        }
        g.sinks = Some((s, e));
        g.starts += 1;
        if c.mic_on && c.mic.as_deref() != Some(MIC_NONE) {
            g.mic_open = true;
            g.mic_opens += 1;
        }
        Ok(Box::new(FakeHandle(self.remote.0.clone())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lowk_types::Stream;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn a_switched_off_microphone_does_not_hide_a_failed_system_capture() {
        let failed = || Some(Err(AppError::new(ErrorCode::AudioDevice)));
        let lost = || Some(Err(AppError::new(ErrorCode::AudioTargetLost)));
        assert!(start_failure(false, Some(Ok(())), failed()).is_some());
        assert!(start_failure(false, None, failed()).is_some());
        assert!(start_failure(true, Some(Ok(())), failed()).is_none());
        assert!(start_failure(true, failed(), Some(Ok(()))).is_none());
        assert!(start_failure(true, failed(), failed()).is_some());
        assert!(start_failure(false, Some(Ok(())), lost()).is_none());
        assert!(start_failure(false, Some(Ok(())), None).is_none());
        assert!(start_failure(false, None, None).is_none());
    }

    #[test]
    fn fake_backend_routes_frames_until_handle_dropped() {
        let (mut b, remote) = FakeAudioBackend::new();
        let n = Arc::new(AtomicU32::new(0));
        let n2 = n.clone();
        let cfg = CaptureConfig {
            system: None,
            mic: None,
            aec: AecMode::Off,
            mic_on: true,
        };
        let h = b
            .start(
                &cfg,
                Arc::new(move |_| {
                    n2.fetch_add(1, Ordering::SeqCst);
                }),
                Arc::new(|_| {}),
            )
            .unwrap();
        let f = Frame16k {
            stream: Stream::Me,
            t_mono_ns: 0,
            pcm: vec![0.0; 320],
        };
        assert!(remote.push_frame(f.clone()));
        assert!(remote.is_capturing());
        drop(h);
        assert!(!remote.push_frame(f));
        assert_eq!(
            (n.load(Ordering::SeqCst), remote.starts(), remote.stops()),
            (1, 1, 1)
        );
    }
}
