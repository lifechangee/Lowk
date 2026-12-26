use lowk_types::{Frame16k, Stream};
use parking_lot::Mutex;
use std::collections::hash_map::{Entry, HashMap};
use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub const SAMPLE_RATE: u64 = 16_000;
const HEADER: u64 = 44;
const JITTER_SAMPLES: u64 = 160;

pub fn stream_file(s: Stream) -> &'static str {
    match s {
        Stream::Me => "me.wav",
        Stream::System => "system.wav",
    }
}

fn header(data_bytes: u32) -> [u8; 44] {
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&data_bytes.saturating_add(36).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes());
    h[22..24].copy_from_slice(&1u16.to_le_bytes());
    h[24..28].copy_from_slice(&(SAMPLE_RATE as u32).to_le_bytes());
    h[28..32].copy_from_slice(&(SAMPLE_RATE as u32 * 2).to_le_bytes());
    h[32..34].copy_from_slice(&2u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    h
}

pub struct WavWriter {
    f: BufWriter<File>,
    pos: u64,
}

impl WavWriter {
    pub fn create(path: &Path) -> std::io::Result<Self> {
        if let Some(d) = path.parent() {
            fs::create_dir_all(d)?;
        }
        let mut f = File::create(path)?;
        f.write_all(&header(0))?;
        Ok(Self {
            f: BufWriter::with_capacity(64 * 1024, f),
            pos: 0,
        })
    }

    pub fn write_at(&mut self, at: u64, pcm: &[f32]) -> std::io::Result<()> {
        let at = if at <= self.pos + JITTER_SAMPLES {
            self.pos
        } else {
            at
        };
        if at > self.pos {
            self.f.seek(SeekFrom::Current(((at - self.pos) * 2) as i64))?;
            self.pos = at;
        }
        let mut buf = Vec::with_capacity(pcm.len() * 2);
        for s in pcm {
            buf.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
        }
        self.f.write_all(&buf)?;
        self.pos += pcm.len() as u64;
        Ok(())
    }

    pub fn flush(&mut self) -> std::io::Result<()> {
        self.f.flush()
    }

    pub fn samples(&self) -> u64 {
        self.pos
    }

    pub fn finish(mut self) -> std::io::Result<u64> {
        self.f.flush()?;
        seal(self.f.get_mut(), self.pos)?;
        Ok(self.pos)
    }
}

fn seal(f: &mut File, samples: u64) -> std::io::Result<()> {
    let bytes = (samples * 2).min(u32::MAX as u64) as u32;
    f.set_len(HEADER + samples * 2)?;
    f.seek(SeekFrom::Start(0))?;
    f.write_all(&header(bytes))?;
    f.sync_data()
}

fn size_on_disk(path: &Path) -> std::io::Result<u64> {
    Ok(fs::metadata(path)?.len())
}

fn salvage(path: &Path, size: std::io::Result<u64>, written: u64) -> u64 {
    let samples = match size {
        Ok(len) => len.saturating_sub(HEADER) / 2,
        Err(e) => {
            tracing::warn!(?e, "call audio left as it is");
            return written;
        }
    };
    let sealed = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|mut f| seal(&mut f, samples));
    if let Err(e) = sealed {
        tracing::warn!(?e, "closing call audio failed");
    }
    samples
}

enum Track {
    Open(WavWriter),
    Closed(u64),
}

pub struct WavReader {
    f: File,
    len: u64,
}

impl WavReader {
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let mut f = File::open(path)?;
        let mut h = [0u8; 44];
        f.read_exact(&mut h)?;
        let ok = &h[0..4] == b"RIFF"
            && &h[8..12] == b"WAVE"
            && u16::from_le_bytes([h[20], h[21]]) == 1
            && u16::from_le_bytes([h[22], h[23]]) == 1
            && u32::from_le_bytes([h[24], h[25], h[26], h[27]]) as u64 == SAMPLE_RATE
            && u16::from_le_bytes([h[34], h[35]]) == 16
            && &h[36..40] == b"data";
        if !ok {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "not a 16 kHz mono 16-bit WAV written by Lowk",
            ));
        }
        let file_len = f.metadata()?.len();
        Ok(Self {
            f,
            len: file_len.saturating_sub(HEADER) / 2,
        })
    }

    pub fn len_samples(&self) -> u64 {
        self.len
    }

    pub fn read(&mut self, start: u64, n: usize) -> std::io::Result<Vec<f32>> {
        let start = start.min(self.len);
        let n = n.min((self.len - start) as usize);
        self.f.seek(SeekFrom::Start(HEADER + start * 2))?;
        let mut b = vec![0u8; n * 2];
        self.f.read_exact(&mut b)?;
        Ok(b.chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
            .collect())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamAudio {
    pub stream: Stream,
    pub path: PathBuf,
    pub samples: u64,
}

impl StreamAudio {
    pub fn seconds(&self) -> f64 {
        self.samples as f64 / SAMPLE_RATE as f64
    }
}

pub fn list_audio(dir: &Path) -> Vec<StreamAudio> {
    [Stream::Me, Stream::System]
        .into_iter()
        .filter_map(|s| {
            let path = dir.join(stream_file(s));
            let samples = fs::metadata(&path).ok()?.len().saturating_sub(HEADER) / 2;
            (samples > 0).then_some(StreamAudio {
                stream: s,
                path,
                samples,
            })
        })
        .collect()
}

pub struct AudioKeeper {
    dir: PathBuf,
    t0_mono: u64,
    tracks: Mutex<HashMap<Stream, Track>>,
}

impl AudioKeeper {
    pub fn create(dir: PathBuf, t0_mono: u64) -> std::io::Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            t0_mono,
            tracks: Mutex::new(HashMap::new()),
        })
    }

    pub fn write(&self, f: &Frame16k) -> Option<std::io::Error> {
        let at = f.t_mono_ns.saturating_sub(self.t0_mono) * SAMPLE_RATE / 1_000_000_000;
        let path = self.dir.join(stream_file(f.stream));
        let mut g = self.tracks.lock();
        let track = match g.entry(f.stream) {
            Entry::Occupied(o) => o.into_mut(),
            Entry::Vacant(v) => match WavWriter::create(&path) {
                Ok(w) => v.insert(Track::Open(w)),
                Err(e) => {
                    tracing::warn!(?e, stream = ?f.stream, "cannot save call audio");
                    v.insert(Track::Closed(0));
                    return Some(e);
                }
            },
        };
        let Track::Open(w) = track else { return None };
        let e = w.write_at(at, &f.pcm).err()?;
        tracing::warn!(?e, stream = ?f.stream, "saving call audio stopped");
        let written = w.samples();
        *track = Track::Closed(salvage(&path, size_on_disk(&path), written));
        Some(e)
    }

    pub fn finish(&self) -> bool {
        let mut any = false;
        for (stream, track) in self.tracks.lock().iter_mut() {
            let samples = match std::mem::replace(track, Track::Closed(0)) {
                Track::Closed(n) => n,
                Track::Open(w) => {
                    let written = w.samples();
                    w.finish().unwrap_or_else(|e| {
                        tracing::warn!(?e, "closing call audio failed");
                        let path = self.dir.join(stream_file(*stream));
                        salvage(&path, size_on_disk(&path), written)
                    })
                }
            };
            *track = Track::Closed(samples);
            any |= samples > 0;
        }
        any
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(s: Stream, t_ms: u64, n: usize, v: f32) -> Frame16k {
        Frame16k {
            stream: s,
            t_mono_ns: 1_000 + t_ms * 1_000_000,
            pcm: vec![v; n],
        }
    }

    #[test]
    fn samples_sit_at_call_time_and_gaps_are_silence() {
        let d = tempfile::tempdir().unwrap();
        let k = AudioKeeper::create(d.path().join("a"), 1_000).unwrap();
        k.write(&frame(Stream::Me, 0, 320, 0.5));
        k.write(&frame(Stream::Me, 20, 320, 0.5));
        k.write(&frame(Stream::Me, 2040, 320, -0.5));
        k.write(&frame(Stream::System, 0, 160, 0.25));
        assert!(k.finish());
        let files = list_audio(&d.path().join("a"));
        assert_eq!(files.len(), 2);
        let me = files.iter().find(|f| f.stream == Stream::Me).unwrap();
        assert_eq!(me.samples, 2040 * 16 + 320);
        let mut r = WavReader::open(&me.path).unwrap();
        assert_eq!(r.len_samples(), me.samples);
        assert!(r.read(100, 10).unwrap().iter().all(|x| (x - 0.5).abs() < 1e-3));
        assert!(
            r.read(16_000, 100).unwrap().iter().all(|x| *x == 0.0),
            "the gap reads as silence"
        );
        assert!(r
            .read(2040 * 16, 10)
            .unwrap()
            .iter()
            .all(|x| (x + 0.5).abs() < 1e-3));
        assert_eq!(r.read(me.samples - 5, 50).unwrap().len(), 5);
    }

    #[test]
    fn an_unfinished_file_is_readable_by_its_length() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("me.wav");
        let mut w = WavWriter::create(&p).unwrap();
        w.write_at(0, &[0.1; 1000]).unwrap();
        w.flush().unwrap();
        drop(w);
        let r = WavReader::open(&p).unwrap();
        assert_eq!(r.len_samples(), 1000);
    }

    fn samples_in(d: &Path, s: Stream) -> u64 {
        list_audio(d)
            .iter()
            .find(|a| a.stream == s)
            .map_or(0, |a| a.samples)
    }

    fn break_disk(k: &AudioKeeper, s: Stream) {
        let mut g = k.tracks.lock();
        let Some(Track::Open(w)) = g.get_mut(&s) else {
            panic!("no open file")
        };
        w.flush().unwrap();
        let read_only = File::open(k.dir.join(stream_file(s))).unwrap();
        w.f = BufWriter::with_capacity(0, read_only);
    }

    #[test]
    fn a_failed_write_keeps_what_was_recorded() {
        let d = tempfile::tempdir().unwrap();
        let k = AudioKeeper::create(d.path().to_path_buf(), 1_000).unwrap();
        k.write(&frame(Stream::Me, 0, 320, 0.5));
        k.write(&frame(Stream::System, 0, 320, 0.5));
        break_disk(&k, Stream::Me);
        k.write(&frame(Stream::Me, 20, 320, 0.5));
        k.write(&frame(Stream::Me, 40, 320, 0.5));
        k.write(&frame(Stream::System, 20, 320, 0.5));
        assert!(k.finish());
        assert_eq!(samples_in(d.path(), Stream::Me), 320, "me.wav");
        assert_eq!(samples_in(d.path(), Stream::System), 640, "system.wav");
        let h = fs::read(d.path().join("me.wav")).unwrap();
        assert_eq!(u32::from_le_bytes([h[40], h[41], h[42], h[43]]), 640);
    }

    #[test]
    fn a_frame_after_finish_does_not_erase_the_file() {
        let d = tempfile::tempdir().unwrap();
        let k = AudioKeeper::create(d.path().to_path_buf(), 1_000).unwrap();
        k.write(&frame(Stream::Me, 0, 320, 0.5));
        assert!(k.finish());
        k.write(&frame(Stream::Me, 20, 160, 0.5));
        assert_eq!(samples_in(d.path(), Stream::Me), 320);
    }

    #[test]
    fn a_file_that_cannot_be_created_is_reported_once() {
        let d = tempfile::tempdir().unwrap();
        let k = AudioKeeper::create(d.path().to_path_buf(), 1_000).unwrap();
        fs::create_dir(d.path().join("me.wav")).unwrap();
        assert!(k.write(&frame(Stream::Me, 0, 320, 0.5)).is_some());
        assert!(k.write(&frame(Stream::Me, 20, 320, 0.5)).is_none());
        assert!(!k.finish());
    }

    #[test]
    fn a_file_whose_size_cannot_be_read_is_left_alone() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("me.wav");
        let mut w = WavWriter::create(&p).unwrap();
        w.write_at(0, &[0.1; 1000]).unwrap();
        w.flush().unwrap();
        drop(w);
        let kept = salvage(&p, Err(std::io::Error::other("no size")), 1000);
        assert_eq!(fs::metadata(&p).unwrap().len(), HEADER + 2000, "bytes on disk");
        assert_eq!(kept, 1000);
    }
}
