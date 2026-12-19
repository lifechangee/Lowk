use crate::{AppError, CallId};
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RetxBackend {
    Local,
    Cloud,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RetxEvent {
    Start {
        call: CallId,
        total_s: u32,
        backend: RetxBackend,
    },
    Progress {
        call: CallId,
        done_s: u32,
        total_s: u32,
    },
    Paused {
        call: CallId,
    },
    Resumed {
        call: CallId,
    },
    Done {
        call: CallId,
        rev: u32,
        chunks: u32,
    },
    Cancelled {
        call: CallId,
    },
    Error {
        call: CallId,
        error: AppError,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct RetxStatus {
    pub has_audio: bool,
    pub running: bool,
    pub paused: bool,
    pub done_s: u32,
    pub total_s: u32,
    pub rev: u32,
    pub revisions: Vec<RetxRevision>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RetxRevision {
    pub rev: u32,
    pub kind: String,
    pub at: String,
}
