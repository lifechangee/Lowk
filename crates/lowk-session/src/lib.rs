mod bus;
mod deps;
mod echo;
mod lazy_engine;
mod qa;
mod replay;
mod session;
mod transcript;

pub use bus::EventBus;
pub use deps::{
    stuck_deadline, AskPhases, AudioTap, CallRecorder, CallStore, HintGenerator, HintOutcome, HintRequest,
    MemCallStore, NoShots, NullCallStore, Preflight, PresendRequest, SessionDeps, ShotSource, StubHints,
};
pub use lowk_types::{CloseReason, QaRecord, QaUpdate};
pub use qa::QaTracker;
pub use replay::{rebase, DemoPace, Pacer, ReplayItem, ReplayKind, ReplayScript, ReplaySource};
pub use session::{phase_allowed, Session};
pub use transcript::{Applied, TranscriptBuf};

#[cfg(test)]
mod tests;
