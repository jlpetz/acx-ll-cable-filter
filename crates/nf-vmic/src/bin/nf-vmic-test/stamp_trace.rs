//! Stamp probe's off-thread driver observations. A new segment cannot start until its predecessor's post-Stop sample returns.
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::{Acquire, Release};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use super::{CaptureTrace, Device, StampRow, Target, qpc_now, read_stats};

enum Command {
    Start,
    Stopped,
}

struct Observation {
    through: usize,
    start: u64,
    ticks: u64,
    trace: CaptureTrace,
}

impl Observation {
    fn read(device: &Device, through: usize) -> Result<Self, String> {
        let start = qpc_now();
        let trace = read_stats(device)?.capture_trace;
        Ok(Self { through, start, ticks: qpc_now() - start, trace })
    }
}

struct Segment {
    samples: Vec<Observation>,
    stopped: Observation,
}

impl Segment {
    /// A sample covers only rows already released before its STATS call began. Each row gets the earliest such sample.
    fn apply(&self, rows: &mut [StampRow]) -> Option<CaptureTrace> {
        if self.stopped.through != rows.len() || self.stopped.trace.last_notify_qpc == 0 {
            return None;
        }
        let mut covered = 0;
        for s in self.samples.iter().chain([&self.stopped]) {
            let batch = rows.get_mut(covered..s.through)?;
            for row in batch {
                if row.host_qpc > s.start || s.trace.last_notify_qpc == 0 {
                    return None;
                }
                row.trace = s.trace;
                row.stats_qpc = s.start;
                row.stats_ticks = s.ticks;
            }
            covered = s.through;
        }
        Some(self.stopped.trace)
    }
}

pub(super) struct Sampler {
    through: Arc<AtomicUsize>,
    commands: Sender<Command>,
    results: Receiver<Result<Segment, String>>,
}

impl Sampler {
    pub(super) fn new(cable: Target) -> Result<Self, String> {
        let (commands, requests) = mpsc::channel();
        let (reply, results) = mpsc::channel();
        let through = Arc::new(AtomicUsize::new(0));
        let published = through.clone();
        std::thread::Builder::new()
            .name("stamp-trace".into())
            .spawn(move || {
                let run = || -> Result<(), String> {
                    let device = cable.open()?;
                    while let Ok(Command::Start) = requests.recv() {
                        let mut samples = Vec::new();
                        let mut covered = 0;
                        loop {
                            let stopped = match requests.recv_timeout(Duration::from_millis(1)) {
                                Ok(Command::Stopped) => true,
                                Err(RecvTimeoutError::Timeout) => false,
                                Err(RecvTimeoutError::Disconnected) => return Ok(()),
                                Ok(Command::Start) => return Err("stamp sampler received two Starts".into()),
                            };
                            let count = published.load(Acquire);
                            if stopped {
                                let stopped = Observation::read(&device, count)?;
                                if reply.send(Ok(Segment { samples, stopped })).is_err() {
                                    return Ok(());
                                }
                                break;
                            }
                            // At most one observation per published row. No IO during warm-up or while waiting for a new packet.
                            if count > covered {
                                samples.push(Observation::read(&device, count)?);
                                covered = count;
                            }
                        }
                    }
                    Ok(())
                };
                if let Err(e) = run() {
                    let _ = reply.send(Err(e));
                }
            })
            .map_err(|e| format!("couldn't start the stamp sampler: {e}"))?;
        Ok(Self { through, commands, results })
    }

    pub(super) fn start(&self) -> Result<(), String> {
        self.through.store(0, Release);
        self.commands.send(Command::Start).map_err(|_| "stamp sampler stopped before Start".to_string())
    }

    pub(super) fn released(&self, count: usize) {
        self.through.store(count, Release);
    }

    /// Called after a successful WASAPI Stop, before any subsequent Start. A stalled IO cannot block the tool indefinitely.
    pub(super) fn finish(&self, rows: &mut [StampRow]) -> Result<Option<CaptureTrace>, String> {
        let _ = self.commands.send(Command::Stopped);
        match self.results.recv_timeout(Duration::from_secs(3)) {
            Ok(segment) => Ok(segment?.apply(rows)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err("stamp sampler stopped before returning its observations".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(through: usize, start: u64, packet: u64) -> Observation {
        Observation {
            through,
            start,
            ticks: 7,
            trace: CaptureTrace { last_notify_qpc: start, last_notify_packet: packet, ..Default::default() },
        }
    }

    #[test]
    fn a_batch_shares_its_first_post_release_sample_and_the_final_row_gets_the_stopped_sample() {
        let mut rows = [10, 12, 22].map(|host_qpc| StampRow { host_qpc, ..Default::default() });
        let segment = Segment { samples: vec![sample(2, 14, 5)], stopped: sample(3, 26, 6) };
        assert_eq!(segment.apply(&mut rows).unwrap().last_notify_packet, 6);
        assert_eq!(rows.map(|r| (r.stats_qpc, r.trace.last_notify_packet)), [(14, 5), (14, 5), (26, 6)]);
    }

    #[test]
    fn insufficient_or_early_observations_cannot_establish_the_rows_reference() {
        let mut rows = [StampRow { host_qpc: 102, ..Default::default() }];
        assert!(Segment { samples: vec![], stopped: sample(0, 104, 1) }.apply(&mut rows).is_none());
        assert!(Segment { samples: vec![sample(1, 99, 1)], stopped: sample(1, 104, 2) }.apply(&mut rows).is_none());
    }
}
