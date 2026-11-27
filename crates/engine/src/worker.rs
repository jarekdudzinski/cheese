//! The `mouse-io` thread: owns the open HID++ interfaces and runs one job at
//! a time, so the UI thread never waits on the mouse.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use cheese_core::report::MouseReport;

use crate::device::{Mouse, MouseState, Node};
use crate::{Discover, Wake};

pub(crate) enum Job {
    /// Find the mice, then load the first.
    Scan,
    Load(usize),
    Save {
        mouse: usize,
        /// (sector, contents with CRC) of each changed profile.
        profiles: Vec<(u16, Vec<u8>)>,
        directory: Vec<u8>,
        /// The profile the mouse runs from afterwards.
        then_use: u16,
    },
    Activate {
        mouse: usize,
        sector: u16,
    },
    /// Report button presses until `StopIdentify` comes or time runs out.
    Identify {
        mouse: usize,
        button_count: usize,
    },
    StopIdentify,
    /// Read everything a mouse report holds.
    Report(usize),
    /// Write a finished report to a file the user chose.
    SaveReport {
        path: PathBuf,
        text: String,
    },
}

/// Longest time button reporting stays on, in case the stop never comes
/// (the mouse's clicks may not reach the computer meanwhile).
const IDENTIFY_LIMIT: Duration = Duration::from_secs(30);
/// How often the identify loop looks for a stop request.
const IDENTIFY_POLL: Duration = Duration::from_millis(50);

pub(crate) enum Outcome {
    Scanned {
        /// One label per mouse found.
        mice: Vec<String>,
        problems: Vec<String>,
    },
    Loaded(Result<MouseState, String>),
    /// A save or activation finished; a `Loaded` follows when it worked.
    Written(Result<(), String>),
    /// The buttons (0-based) held down now, while identifying.
    Pressed(Vec<usize>),
    /// Identifying ended, with an error if it failed.
    IdentifyStopped(Option<String>),
    Reported(Result<MouseReport, String>),
    /// Where the report was saved, or why it was not.
    ReportSaved(Result<PathBuf, String>),
}

struct Worker {
    discover: Discover,
    nodes: Vec<Node>,
    /// (index into `nodes`, mouse).
    mice: Vec<(usize, Mouse)>,
}

pub(crate) fn spawn(discover: Discover, wake: Wake, jobs: Receiver<Job>, results: Sender<Outcome>) {
    let mut worker = Worker {
        discover,
        nodes: Vec::new(),
        mice: Vec::new(),
    };
    std::thread::Builder::new()
        .name("mouse-io".to_owned())
        .spawn(move || {
            for job in &jobs {
                if let Job::Identify {
                    mouse,
                    button_count,
                } = job
                {
                    worker.identify(mouse, button_count, &jobs, &results, &wake);
                    continue;
                }
                // A panic in the protocol code must not leave the engine
                // waiting forever; it becomes an ordinary error.
                let outcomes =
                    catch_unwind(AssertUnwindSafe(|| worker.run(job))).unwrap_or_else(|_| {
                        vec![Outcome::Written(Err(
                            "Internal error while talking to the mouse; see the log.".to_owned(),
                        ))]
                    });
                for outcome in outcomes {
                    if results.send(outcome).is_err() {
                        return;
                    }
                }
                wake();
            }
        })
        .expect("spawning a thread only fails when the system is out of resources");
}

impl Worker {
    /// Reports button presses until stopped, the time limit passes or the
    /// engine goes away; always stops the mouse's reporting at the end.
    fn identify(
        &mut self,
        mouse: usize,
        button_count: usize,
        jobs: &Receiver<Job>,
        results: &Sender<Outcome>,
        wake: &Wake,
    ) {
        let send = |outcome| {
            let _ = results.send(outcome);
            wake();
        };
        if let Err(e) = self.with_mouse(mouse, |m, t| m.start_spy(t)) {
            send(Outcome::IdentifyStopped(Some(e)));
            return;
        }
        let deadline = Instant::now() + IDENTIFY_LIMIT;
        let mut failure = None;
        loop {
            match jobs.try_recv() {
                // The engine sends nothing else meanwhile.
                Ok(Job::StopIdentify) | Err(TryRecvError::Disconnected) => break,
                Ok(_) | Err(TryRecvError::Empty) => {}
            }
            if Instant::now() >= deadline {
                break;
            }
            match self.with_mouse(mouse, |m, t| {
                m.next_spy_event(t, IDENTIFY_POLL, button_count)
            }) {
                Ok(Some(held)) => send(Outcome::Pressed(held)),
                Ok(None) => {}
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
        let stopped = self.with_mouse(mouse, |m, t| m.stop_spy(t));
        send(Outcome::IdentifyStopped(failure.or(stopped.err())));
    }

    fn run(&mut self, job: Job) -> Vec<Outcome> {
        match job {
            Job::Scan => {
                let scanned = self.scan();
                if self.mice.is_empty() {
                    vec![scanned]
                } else {
                    vec![scanned, Outcome::Loaded(self.load(0))]
                }
            }
            Job::Load(mouse) => vec![Outcome::Loaded(self.load(mouse))],
            Job::Save {
                mouse,
                profiles,
                directory,
                then_use,
            } => {
                let written =
                    self.with_mouse(mouse, |m, t| m.save(t, &profiles, &directory, then_use));
                self.then_reload(mouse, written)
            }
            Job::Activate { mouse, sector } => {
                let written = self.with_mouse(mouse, |m, t| m.activate(t, sector));
                self.then_reload(mouse, written)
            }
            Job::Report(mouse) => vec![Outcome::Reported(
                self.with_mouse(mouse, |m, t| Ok(crate::report::make(m, t))),
            )],
            Job::SaveReport { path, text } => vec![Outcome::ReportSaved(
                write_file(&path, &text)
                    .map(|()| path)
                    .map_err(|e| e.to_string()),
            )],
            // Handled in the thread's loop; a stray stop has nothing to stop.
            Job::Identify { .. } | Job::StopIdentify => Vec::new(),
        }
    }

    fn then_reload(&mut self, mouse: usize, written: Result<(), String>) -> Vec<Outcome> {
        let ok = written.is_ok();
        let mut outcomes = vec![Outcome::Written(written)];
        if ok {
            outcomes.push(Outcome::Loaded(self.load(mouse)));
        }
        outcomes
    }

    fn scan(&mut self) -> Outcome {
        self.mice.clear();
        self.nodes.clear();
        let discovery = (self.discover)();
        let mut problems = discovery.problems;
        let mut labels = Vec::new();
        for mut node in discovery.nodes {
            match Mouse::find_all(node.transport.as_mut()) {
                Ok(found) => {
                    for mut mouse in found {
                        let label = mouse
                            .name(node.transport.as_mut())
                            .unwrap_or_else(|_| format!("{} #{}", node.label, mouse.device));
                        labels.push(label);
                        self.mice.push((self.nodes.len(), mouse));
                    }
                }
                Err(e) => problems.push(format!("{}: {e}", node.label)),
            }
            self.nodes.push(node);
        }
        Outcome::Scanned {
            mice: labels,
            problems,
        }
    }

    fn load(&mut self, mouse: usize) -> Result<MouseState, String> {
        self.with_mouse(mouse, |m, t| m.read_state(t))
    }

    fn with_mouse<T>(
        &mut self,
        mouse: usize,
        f: impl FnOnce(
            &mut Mouse,
            &mut dyn crate::device::Transport,
        ) -> Result<T, crate::device::DeviceError>,
    ) -> Result<T, String> {
        let Some((node, m)) = self.mice.get_mut(mouse) else {
            return Err("That mouse is no longer connected. Press Rescan.".to_owned());
        };
        let transport = self.nodes[*node].transport.as_mut();
        f(m, transport).map_err(|e| e.to_string())
    }
}

/// Writes `text` to a temporary file beside `path`, then renames it over
/// `path`, so a failure never leaves half a file under the chosen name.
fn write_file(path: &Path, text: &str) -> std::io::Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".part");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}
