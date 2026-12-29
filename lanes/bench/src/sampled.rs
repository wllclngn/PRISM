//! What a run samples beside its processes: A source asked at once, then
//! once a period, then once more at the run's stop, each number it gives a
//! line of the file its word's samples are. What the source reads is the
//! binary's to hand over, a loaded scheduler's maps among it: This lane asks
//! no kernel.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// The column of a samples file its numbers are in: Each line is the seconds
/// into the sampling, the entry, the CPU, - where the map keeps no value a
/// CPU, and the number.
pub const VALUE: usize = 4;

/// One number a source gave: Which of the run's words it is of, the entry
/// it stood in and, in a per-CPU map, the CPU whose it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub of: usize,
    pub key: u32,
    pub cpu: Option<u32>,
    pub value: i128,
}

/// What a sampling asks: Every number as it stands now, or why none.
pub type Source = Box<dyn FnMut() -> Result<Vec<Sample>, String> + Send>;

/// A sampling under way, on a thread of its own.
pub struct Sampler {
    stop: Sender<()>,
    thread: JoinHandle<Sampled>,
}

/// What a sampling left.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sampled {
    /// How many times the source answered.
    pub asked: usize,
    /// Why it ended before its stop: The source's own word, or a file's.
    pub failed: Option<String>,
}

/// One answer of the source's as lines, each number's in its word's file.
fn write(out: &mut [BufWriter<File>], at: Duration, samples: &[Sample]) -> Result<(), String> {
    let named = out.len();
    for sample in samples {
        let file = out.get_mut(sample.of).ok_or_else(|| format!("a number of word {}, and the run names {named}", sample.of + 1))?;
        let cpu = sample.cpu.map_or_else(|| "-".to_string(), |cpu| cpu.to_string());
        writeln!(file, "{:.3} {} {cpu} {}", at.as_secs_f64(), sample.key, sample.value).map_err(|e| format!("its samples are not written: {e}"))?;
    }
    Ok(())
}

impl Sampler {
    /// Ask `source` now and every `period` after, each number it gives a
    /// line of `files[of]`, the file of that word's samples. A failure ends
    /// the sampling where it stands, with what it wrote kept.
    pub fn start(mut source: Source, files: Vec<File>, period: Duration) -> std::io::Result<Sampler> {
        let (stop, stopped) = mpsc::channel();
        let thread = thread::Builder::new().name("prism-sampler".into()).spawn(move || {
            let mut out: Vec<BufWriter<File>> = files.into_iter().map(BufWriter::new).collect();
            let mut left = Sampled::default();
            // The sampling begins with its first asking, which is at 0.
            let began = Instant::now();
            let mut at = Duration::ZERO;
            let mut last = false;
            loop {
                match source().and_then(|samples| write(&mut out, at, &samples)) {
                    Ok(()) => left.asked += 1,
                    Err(why) => {
                        left.failed = Some(why);
                        break;
                    }
                }
                if last {
                    break;
                }
                // The next whole period past now: One the source ran
                // through is not made up for.
                let periods = began.elapsed().as_nanos() / period.as_nanos().max(1) + 1;
                let next = period.saturating_mul(u32::try_from(periods).unwrap_or(u32::MAX));
                match stopped.recv_timeout(next.saturating_sub(began.elapsed())) {
                    Err(RecvTimeoutError::Timeout) => {}
                    Ok(()) | Err(RecvTimeoutError::Disconnected) => last = true,
                }
                at = began.elapsed();
            }
            for file in &mut out {
                if let Err(e) = file.flush() {
                    left.failed.get_or_insert(format!("its samples are not written: {e}"));
                }
            }
            left
        })?;
        Ok(Sampler { stop, thread })
    }

    /// One more asking, the sampling's last, and its files written out.
    pub fn stop(self) -> Sampled {
        let _ = self.stop.send(());
        self.thread.join().unwrap_or_else(|_| Sampled { asked: 0, failed: Some("the sampling's thread ended on a panic".into()) })
    }
}
