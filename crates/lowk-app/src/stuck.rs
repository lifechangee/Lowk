use lowk_store::Vault;
use lowk_types::*;
use parking_lot::Mutex;

pub const AFTER_STUCK_ENV: &str = "LOWK_AFTER_STUCK";
pub const WAIT_ENV: &str = "LOWK_WAIT_STDIN";
const PARTLY: &str = ",partly";

static RECEIVED: Mutex<Option<AfterStuck>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AfterStuck {
    pub call: Option<Ulid>,
    pub partly: bool,
}

impl AfterStuck {
    pub fn note(self) -> String {
        let call = self.call.map(|id| id.to_string()).unwrap_or_default();
        format!("{call}{}", if self.partly { PARTLY } else { "" })
    }

    fn from_note(note: &str) -> Self {
        let call = note.strip_suffix(PARTLY);
        Self {
            partly: call.is_some(),
            call: call.unwrap_or(note).parse().ok(),
        }
    }
}

fn read_once(mut old_process: impl std::io::Read) -> Option<AfterStuck> {
    let note = std::env::var(AFTER_STUCK_ENV).ok();
    let wait = std::env::var_os(WAIT_ENV).is_some();
    std::env::remove_var(AFTER_STUCK_ENV);
    std::env::remove_var(WAIT_ENV);
    if wait {
        let _ = std::io::copy(&mut old_process, &mut std::io::sink());
    }
    note.map(|n| AfterStuck::from_note(&n))
}

pub fn receive() {
    *RECEIVED.lock() = read_once(std::io::stdin().lock());
}

pub fn received() -> Option<AfterStuck> {
    RECEIVED.lock().take()
}

pub fn outcome(vault: &Vault, after: AfterStuck, recovered: &mut Vec<RecoveredCall>) -> StuckOutcome {
    let unrecovered = vault.recoverable_calls().unwrap_or_default();
    let id = after
        .call
        .or_else(|| recovered.last().map(|r| r.id))
        .or_else(|| unrecovered.last().map(|r| r.id));
    let Some(id) = id else {
        tracing::warn!("no call found after the stuck stop");
        return StuckOutcome::Failed {
            file: vault.root().display().to_string(),
        };
    };
    let journal_left = unrecovered.iter().any(|r| r.id == id);
    let found = match recovered.iter().position(|r| r.id == id) {
        Some(i) => Some(recovered.remove(i)),
        None if journal_left => None,
        None => vault
            .calls(None)
            .unwrap_or_default()
            .into_iter()
            .find(|c| c.id == id && c.ended.is_some())
            .map(|c| RecoveredCall {
                id,
                title: c.title,
                duration_s: c.duration_s.unwrap_or(0),
            }),
    };
    match found {
        Some(r) => StuckOutcome::Recovered {
            id,
            title: r.title,
            duration_s: r.duration_s,
            partly: after.partly || journal_left,
        },
        None => {
            tracing::warn!("the call was not recovered after the stuck stop");
            let journal = vault.journal_path(&id);
            let file = if journal.exists() {
                journal
            } else {
                vault.root().to_path_buf()
            };
            StuckOutcome::Failed {
                file: file.display().to_string(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crashed_call(vault: &Vault) -> Ulid {
        let mut w = vault
            .begin_call(NewCall {
                title: "Созвон".into(),
                folder: FolderRef::Unsorted,
                started: "2026-12-26T10:00:00+03:00".into(),
                sources: CallSources {
                    me: None,
                    system: None,
                },
                stt_engine: None,
                languages: vec![],
                speaker_me: "Я".into(),
                speaker_system: "Система".into(),
                clock: None,
            })
            .unwrap();
        w.heartbeat(47).unwrap();
        w.id()
    }

    fn only_call_file(vault: &Vault) -> std::path::PathBuf {
        std::fs::read_dir(vault.root().join("Unsorted/Calls"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|e| e == "md"))
            .expect("the call file")
    }

    fn run(vault: &Vault, call: Ulid, partly: bool) -> (StuckOutcome, Vec<RecoveredCall>) {
        let mut done = vault.reconcile_recordings().unwrap();
        let after = AfterStuck {
            call: Some(call),
            partly,
        };
        (outcome(vault, after, &mut done), done)
    }

    #[test]
    fn a_second_start_from_the_same_process_does_not_carry_the_note() {
        for call in [Some(Ulid::from_parts(5, 7)), None] {
            for partly in [false, true] {
                let after = AfterStuck { call, partly };
                let exe = std::path::Path::new("lowk");
                let new = crate::commands::settings::replacement(exe, &after.note());
                for (k, v) in new.get_envs() {
                    std::env::set_var(k, v.unwrap());
                }
                assert_eq!(read_once(std::io::empty()), Some(after));
                assert_eq!(read_once(std::io::empty()), None);
                assert!(std::env::var_os(WAIT_ENV).is_none());
            }
        }
    }

    #[test]
    fn a_recovered_call_is_reported_whole_or_partly_and_not_twice() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        for lost in [false, true] {
            let (stuck, other) = (crashed_call(&vault), crashed_call(&vault));
            let (got, left) = run(&vault, stuck, lost);
            assert_eq!(
                got,
                StuckOutcome::Recovered {
                    id: stuck,
                    title: "Созвон".into(),
                    duration_s: 47,
                    partly: lost
                }
            );
            assert_eq!(left.iter().map(|r| r.id).collect::<Vec<_>>(), [other]);
        }
    }

    #[test]
    fn a_call_the_stop_still_managed_to_finish_is_reported_recovered() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        let id = crashed_call(&vault);
        vault.reconcile_recordings().unwrap();
        let (got, _) = run(&vault, id, false);
        assert!(
            matches!(got, StuckOutcome::Recovered { partly: false, .. }),
            "{got:?}"
        );
    }

    #[test]
    fn a_failed_recovery_names_the_journal() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        let id = crashed_call(&vault);
        let md = only_call_file(&vault);
        std::fs::remove_file(&md).unwrap();
        std::fs::create_dir_all(md.join("blocker")).unwrap();
        let (got, _) = run(&vault, id, false);
        assert_eq!(
            got,
            StuckOutcome::Failed {
                file: vault.journal_path(&id).display().to_string()
            }
        );
    }

    #[test]
    fn nothing_found_is_still_said() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        let (got, _) = run(&vault, Ulid::from_parts(1, 1), true);
        assert!(matches!(got, StuckOutcome::Failed { .. }), "{got:?}");
        let mut none = vec![];
        let after = AfterStuck {
            call: None,
            partly: false,
        };
        assert!(matches!(
            outcome(&vault, after, &mut none),
            StuckOutcome::Failed { .. }
        ));
    }
}
