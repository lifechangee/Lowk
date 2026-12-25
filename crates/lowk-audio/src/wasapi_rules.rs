pub fn drain<E>(
    mut next_packet: impl FnMut() -> Result<u32, E>,
    mut read: impl FnMut() -> Result<(), E>,
) -> Result<bool, E> {
    let mut any = false;
    while next_packet()? > 0 {
        read()?;
        any = true;
    }
    Ok(any)
}

pub fn append_mono(stereo_f32: &[u8], silent: bool, out: &mut Vec<f32>) {
    out.extend(stereo_f32.chunks_exact(8).map(|f| {
        if silent {
            return 0.0;
        }
        let l = f32::from_le_bytes([f[0], f[1], f[2], f[3]]);
        let r = f32::from_le_bytes([f[4], f[5], f[6], f[7]]);
        (l + r) * 0.5
    }));
}

pub fn default_moved(opened: Option<&str>, current: Option<&str>) -> bool {
    matches!((opened, current), (Some(a), Some(b)) if a != b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn every_waiting_packet_is_read_in_one_wake_up() {
        let waiting = std::cell::RefCell::new(VecDeque::from([480u32, 480, 441]));
        let mut got = vec![];
        let any = drain::<()>(
            || Ok(waiting.borrow().front().copied().unwrap_or(0)),
            || {
                got.extend(waiting.borrow_mut().pop_front());
                Ok(())
            },
        );
        assert_eq!((any, got), (Ok(true), vec![480, 480, 441]));
        assert_eq!(drain::<()>(|| Ok(0), || Err(())), Ok(false));
        assert_eq!(drain(|| Ok(1), || Err("gone")), Err("gone"));
    }

    #[test]
    fn a_packet_marked_silent_is_silence_of_the_same_length() {
        let bytes: Vec<u8> = [0.5f32, 0.25, 1.0, 0.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let mut out = vec![];
        append_mono(&bytes, false, &mut out);
        append_mono(&bytes, true, &mut out);
        assert_eq!(out, vec![0.375, 0.5, 0.0, 0.0]);
    }

    #[test]
    fn capture_on_the_default_device_follows_a_new_default() {
        assert!(default_moved(Some("laptop"), Some("headset")));
        assert!(!default_moved(Some("laptop"), Some("laptop")));
        assert!(!default_moved(Some("laptop"), None));
        assert!(!default_moved(None, Some("headset")));
    }
}
