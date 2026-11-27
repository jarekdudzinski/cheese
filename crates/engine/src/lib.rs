//! App state and commands. No UI.
//!
//! The engine keeps what was last read from the mouse ([`MouseState`]) and
//! an edited copy of each profile slot (the drafts). Commands change only
//! the drafts; [`Command::Save`] writes the changed slots to the mouse.

pub mod device;
pub mod log;
pub mod platform;
mod report;
mod worker;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use cheese_core::profile::{
    self, Binding, DPI_STEPS, DirectoryEntry, Lighting, Profile, RateSlot, build_directory,
};
use cheese_core::report::{self as mouse_report, MouseReport};

pub use device::{MemoryInfo, MouseState, Node, Slot, Transport};
use worker::{Job, Outcome};

/// Called from worker threads when a result is ready, so the UI repaints and
/// calls [`Engine::tick`]. Must be cheap and must not block.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Finds and opens the HID++ interfaces; replaceable so tests use a
/// simulated mouse.
pub type Discover = Box<dyn FnMut() -> Discovery + Send>;

/// Interfaces found, and what stood in the way of opening others.
pub struct Discovery {
    pub nodes: Vec<Node>,
    pub problems: Vec<String>,
}

/// Lowest DPI accepted when the mouse does not list its values.
const FALLBACK_MIN_DPI: u16 = 100;
/// Highest DPI accepted when the mouse does not list its values.
const FALLBACK_MAX_DPI: u16 = 25600;

/// Where a new profile's settings come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileSource {
    /// The mouse's first factory profile.
    Factory,
    /// Another slot's current (possibly edited) profile.
    Slot(usize),
}

/// Every user action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Look for mice again and reload; unsaved changes are dropped.
    Rescan,
    /// Show another mouse; unsaved changes are dropped.
    SelectMouse(usize),
    SelectSlot(usize),
    /// Fill the selected slot with a copy of `source`.
    CreateProfile(ProfileSource),
    /// Empty the selected slot.
    ClearProfile,
    /// Set DPI step `step` (0 to 4) to `dpi`, or switch it off with `None`.
    /// Values are snapped to what the sensor accepts. The last step that is
    /// on cannot be switched off.
    SetDpi {
        step: usize,
        dpi: Option<u16>,
    },
    /// The step the profile starts with; must be on.
    SetDefaultDpi(usize),
    /// The step used while a DPI-shift button is held; must be on.
    SetShiftDpi(usize),
    /// A report rate in Hz; only rates the mouse offers for that slot.
    SetReportRate {
        slot: RateSlot,
        hz: u32,
    },
    SetButton {
        button: usize,
        binding: Binding,
    },
    SetName(String),
    /// The main light's effect. Unknown effects (`Lighting::Other`) are
    /// refused: they can only be kept, not chosen. Ignored for mice without
    /// lighting, and for effects their lighting feature lacks.
    SetLighting(Lighting),
    /// Whether profile switching visits the selected slot.
    SetEnabled(bool),
    /// Write every changed slot to the mouse.
    Save,
    /// Drop every unsaved change.
    Revert,
    /// Make the mouse use the selected slot's saved profile now.
    Activate,
    /// Highlight the buttons pressed on the mouse until stopped (or for 30
    /// seconds). The mouse's clicks may not reach the computer meanwhile.
    StartIdentify,
    StopIdentify,
    /// Read the selected mouse for a report to share (see
    /// `cheese_core::report`). Works also when its profiles cannot be
    /// edited. Opens the report when done.
    MakeReport,
    /// Whether the report leaves out the profile names (the default).
    SetReportBlankNames(bool),
    /// Write the open report, as shown, to `path`.
    SaveReport(PathBuf),
    CloseReport,
    DismissError,
}

impl Command {
    /// Whether the command needs the mouse thread, which is taken while
    /// identifying buttons.
    fn needs_worker(&self) -> bool {
        matches!(
            self,
            Self::Rescan
                | Self::SelectMouse(_)
                | Self::Save
                | Self::Activate
                | Self::StartIdentify
                | Self::MakeReport
                | Self::SaveReport(_)
        )
    }
}

/// What the engine is waiting for, if anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Busy {
    Scanning,
    Loading,
    Saving,
    /// Reporting button presses; profile edits still work meanwhile.
    Identifying,
    /// Reading the mouse for a report.
    Reporting,
    /// Writing the report to a file.
    SavingReport,
}

pub struct Engine {
    jobs: Sender<Job>,
    results: Receiver<Outcome>,
    busy: Option<Busy>,
    /// Labels of the mice found by the last scan.
    mice: Vec<String>,
    selected_mouse: usize,
    /// What problems the last scan ran into (no permission, ...).
    problems: Vec<String>,
    state: Option<MouseState>,
    drafts: Vec<Draft>,
    selected_slot: usize,
    error: Option<String>,
    /// Buttons (0-based) held down now, while identifying.
    held: Vec<usize>,
    /// The button pressed last since identifying started.
    last_pressed: Option<usize>,
    report: ReportState,
}

/// The open mouse report, if any.
struct ReportState {
    report: Option<MouseReport>,
    /// `report` rendered with `blank_names`; empty when there is none.
    text: String,
    blank_names: bool,
    /// What became of the last save, for the report window.
    notice: Option<String>,
}

impl ReportState {
    fn render(&mut self) {
        self.text = self
            .report
            .as_ref()
            .map(|r| mouse_report::render(r, self.blank_names))
            .unwrap_or_default();
    }
}

/// The edited state of one slot.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Draft {
    profile: Option<Profile>,
    enabled: bool,
}

impl Engine {
    /// An engine that finds mice with `discover`. Starts a scan at once.
    pub fn new(discover: Discover, wake: Wake) -> Self {
        let (jobs, job_receiver) = mpsc::channel();
        let (result_sender, results) = mpsc::channel();
        worker::spawn(discover, wake, job_receiver, result_sender);
        let mut engine = Self {
            jobs,
            results,
            busy: None,
            mice: Vec::new(),
            selected_mouse: 0,
            problems: Vec::new(),
            state: None,
            drafts: Vec::new(),
            selected_slot: 0,
            error: None,
            held: Vec::new(),
            last_pressed: None,
            report: ReportState {
                report: None,
                text: String::new(),
                blank_names: true,
                notice: None,
            },
        };
        engine.start(Job::Scan, Busy::Scanning);
        engine
    }

    /// An engine that talks to the mice on this system.
    pub fn with_system_devices(wake: Wake) -> Self {
        Self::new(Box::new(platform::discover), wake)
    }

    fn start(&mut self, job: Job, busy: Busy) {
        // The worker lives as long as the engine; a failed send means it
        // died, which `tick` reports when nothing comes back.
        if self.jobs.send(job).is_ok() {
            self.busy = Some(busy);
        } else {
            self.error = Some("The mouse thread stopped; restart the app.".to_owned());
        }
    }

    /// Collects finished background work. Cheap; call it every frame.
    pub fn tick(&mut self) {
        while let Ok(outcome) = self.results.try_recv() {
            match outcome {
                Outcome::Scanned { mice, problems } => {
                    let found = !mice.is_empty();
                    self.mice = mice;
                    self.problems = problems;
                    self.selected_mouse = 0;
                    self.state = None;
                    self.drafts.clear();
                    self.busy = found.then_some(Busy::Loading);
                }
                Outcome::Loaded(Ok(state)) => {
                    self.drafts = state
                        .slots
                        .iter()
                        .map(|s| Draft {
                            profile: s.profile.clone(),
                            enabled: s.enabled,
                        })
                        .collect();
                    if self.state.is_none() {
                        // First load: start on the profile the mouse uses.
                        self.selected_slot = state
                            .slots
                            .iter()
                            .position(|s| s.sector == state.active_sector)
                            .unwrap_or(0);
                    }
                    self.selected_slot =
                        self.selected_slot.min(self.drafts.len().saturating_sub(1));
                    self.state = Some(state);
                    self.busy = None;
                }
                Outcome::Loaded(Err(e)) => {
                    self.error = Some(e);
                    self.busy = None;
                }
                Outcome::Written(Ok(())) => {
                    // A reload follows.
                    self.busy = Some(Busy::Loading);
                }
                Outcome::Pressed(held) => {
                    if let Some(&first) = held.first() {
                        self.last_pressed = Some(first);
                    }
                    self.held = held;
                }
                Outcome::IdentifyStopped(failure) => {
                    // Highlights belong to the identification only.
                    self.held.clear();
                    self.last_pressed = None;
                    if let Some(e) = failure {
                        self.error = Some(format!("Identifying buttons failed: {e}"));
                    }
                    self.busy = None;
                }
                Outcome::Written(Err(e)) => {
                    self.error = Some(format!("Saving failed: {e}"));
                    self.busy = None;
                }
                Outcome::Reported(Ok(mut report)) => {
                    report
                        .errors
                        .extend(self.problems.iter().map(|p| format!("scan: {p}")));
                    self.report.report = Some(report);
                    self.report.notice = None;
                    self.report.render();
                    self.busy = None;
                }
                Outcome::Reported(Err(e)) => {
                    self.error = Some(format!("The report could not be made: {e}"));
                    self.busy = None;
                }
                Outcome::ReportSaved(saved) => {
                    self.report.notice = Some(match saved {
                        Ok(path) => format!("Saved to {}", path.display()),
                        Err(e) => format!("Saving failed: {e}"),
                    });
                    self.busy = None;
                }
            }
        }
    }

    /// Carries out one user action. Never panics; actions that make no
    /// sense now are ignored.
    pub fn execute(&mut self, command: Command) {
        self.error = None;
        match self.busy {
            None => {}
            Some(Busy::Identifying) => {
                if command == Command::StopIdentify {
                    // Stays busy until the worker has stopped the mouse.
                    let _ = self.jobs.send(Job::StopIdentify);
                    return;
                }
                if command.needs_worker() {
                    return;
                }
            }
            Some(_) => return,
        }
        match command {
            Command::Rescan => {
                self.state = None;
                self.start(Job::Scan, Busy::Scanning);
            }
            Command::SelectMouse(index) => {
                if index < self.mice.len() {
                    self.selected_mouse = index;
                    self.state = None;
                    self.start(Job::Load(index), Busy::Loading);
                }
            }
            Command::SelectSlot(index) => {
                if index < self.drafts.len() {
                    self.selected_slot = index;
                }
            }
            Command::CreateProfile(source) => self.create_profile(source),
            Command::ClearProfile => {
                if let Some(draft) = self.drafts.get_mut(self.selected_slot) {
                    draft.profile = None;
                    draft.enabled = false;
                }
            }
            Command::SetDpi { step, dpi } => self.set_dpi(step, dpi),
            Command::SetDefaultDpi(step) => {
                if let Some(p) = self.draft_profile_mut()
                    && step < DPI_STEPS
                    && p.dpi_step(step).is_on()
                {
                    p.set_default_dpi(step);
                }
            }
            Command::SetShiftDpi(step) => {
                if let Some(p) = self.draft_profile_mut()
                    && step < DPI_STEPS
                    && p.dpi_step(step).is_on()
                {
                    p.set_shift_dpi(step);
                }
            }
            Command::SetReportRate { slot, hz } => {
                let offered = self.state.as_ref().is_some_and(|s| {
                    s.report_rates
                        .iter()
                        .any(|(sl, rates)| *sl == slot && (rates.is_empty() || rates.contains(&hz)))
                });
                if offered && let Some(p) = self.draft_profile_mut() {
                    // Refused (false) when the profile cannot store it.
                    p.set_report_rate_hz(slot, hz);
                }
            }
            Command::SetButton { button, binding } => {
                let count = self.state.as_ref().map_or(0, |s| s.memory.button_count);
                let valid = match binding {
                    Binding::Mouse(n) => (1..=profile::MAX_MOUSE_BUTTON).contains(&n),
                    Binding::Other(_) | Binding::Unassigned => false,
                    _ => true,
                };
                if button < count
                    && valid
                    && let Some(p) = self.draft_profile_mut()
                {
                    p.set_button(button, binding);
                }
            }
            Command::SetName(name) => {
                if let Some(p) = self.draft_profile_mut() {
                    p.set_name(name.trim());
                }
            }
            Command::SetLighting(lighting) => {
                let light = self.state.as_ref().and_then(|s| s.lighting);
                if let Some(light) = light.filter(|l| l.feature.offers(lighting))
                    && let Some(p) = self.draft_profile_mut()
                {
                    p.set_lighting(light.slot, lighting);
                }
            }
            Command::SetEnabled(enabled) => {
                if let Some(draft) = self.drafts.get_mut(self.selected_slot)
                    && draft.profile.is_some()
                {
                    draft.enabled = enabled;
                }
            }
            Command::Save => self.save(),
            Command::Revert => {
                if let Some(state) = &self.state {
                    for (draft, slot) in self.drafts.iter_mut().zip(&state.slots) {
                        draft.profile = slot.profile.clone();
                        draft.enabled = slot.enabled;
                    }
                }
            }
            Command::Activate => {
                if let Some(state) = &self.state
                    && let Some(slot) = state.slots.get(self.selected_slot)
                    && slot.profile.is_some()
                {
                    let job = Job::Activate {
                        mouse: self.selected_mouse,
                        sector: slot.sector,
                    };
                    self.start(job, Busy::Saving);
                }
            }
            // The error was cleared above.
            Command::DismissError | Command::StopIdentify => {}
            Command::MakeReport => {
                if self.selected_mouse < self.mice.len() {
                    self.start(Job::Report(self.selected_mouse), Busy::Reporting);
                }
            }
            Command::SetReportBlankNames(blank) => {
                self.report.blank_names = blank;
                self.report.render();
            }
            Command::SaveReport(path) => {
                if self.report.report.is_some() {
                    let text = self.report.text.clone();
                    self.start(Job::SaveReport { path, text }, Busy::SavingReport);
                }
            }
            Command::CloseReport => {
                self.report.report = None;
                self.report.notice = None;
                self.report.render();
            }
            Command::StartIdentify => {
                if let Some(state) = &self.state {
                    let job = Job::Identify {
                        mouse: self.selected_mouse,
                        button_count: state.memory.button_count,
                    };
                    self.held.clear();
                    self.last_pressed = None;
                    self.start(job, Busy::Identifying);
                }
            }
        }
    }

    fn draft_profile_mut(&mut self) -> Option<&mut Profile> {
        self.drafts.get_mut(self.selected_slot)?.profile.as_mut()
    }

    fn create_profile(&mut self, source: ProfileSource) {
        let Some(state) = &self.state else { return };
        let profile = match source {
            ProfileSource::Factory => state.factory.first().map(|(_, p)| p.clone()),
            ProfileSource::Slot(i) if i != self.selected_slot => {
                self.drafts.get(i).and_then(|d| d.profile.clone())
            }
            ProfileSource::Slot(_) => None,
        };
        if let (Some(mut profile), Some(draft)) = (profile, self.drafts.get_mut(self.selected_slot))
        {
            profile.set_name("");
            draft.profile = Some(profile);
            draft.enabled = true;
        }
    }

    fn set_dpi(&mut self, step: usize, dpi: Option<u16>) {
        if step >= DPI_STEPS {
            return;
        }
        let ranges = self.state.as_ref().and_then(|s| s.dpi_ranges.clone());
        let Some(p) = self.draft_profile_mut() else {
            return;
        };
        match dpi {
            Some(dpi) => {
                let dpi = match &ranges {
                    Some(r) => r.snap(dpi),
                    None => dpi.clamp(FALLBACK_MIN_DPI, FALLBACK_MAX_DPI),
                };
                p.set_dpi_step(step, Some(dpi));
            }
            None => {
                let on = (0..DPI_STEPS).filter(|&i| p.dpi_step(i).is_on()).count();
                if !p.dpi_step(step).is_on() || on <= 1 {
                    return;
                }
                p.set_dpi_step(step, None);
                let first_on = (0..DPI_STEPS)
                    .find(|&i| p.dpi_step(i).is_on())
                    .expect("at least one step stays on");
                if p.default_dpi() == step {
                    p.set_default_dpi(first_on);
                }
                if p.shift_dpi() == step {
                    p.set_shift_dpi(first_on);
                }
            }
        }
    }

    fn save(&mut self) {
        let Some(state) = &self.state else { return };
        if !self.is_dirty() {
            return;
        }
        let changed: Vec<(u16, Vec<u8>)> = state
            .slots
            .iter()
            .zip(&self.drafts)
            .filter(|(slot, draft)| draft.profile.is_some() && draft.profile != slot.profile)
            .filter_map(|(slot, draft)| Some((slot.sector, draft.profile.as_ref()?.to_sector())))
            .collect();
        let entries: Vec<DirectoryEntry> = state
            .slots
            .iter()
            .zip(&self.drafts)
            .filter(|(_, d)| d.profile.is_some())
            .map(|(slot, d)| DirectoryEntry {
                sector: slot.sector,
                enabled: d.enabled,
            })
            .collect();
        let directory = build_directory(&entries, state.memory.sector_size);
        // Keep the profile in use when it stays; otherwise (the mouse runs
        // from its factory profile, or the profile was removed) switch to
        // the profile being edited, so the changes are felt at once.
        let listed = |sector: u16| entries.iter().any(|e| e.sector == sector);
        let selected = state.slots[self.selected_slot].sector;
        let then_use = if listed(state.active_sector) {
            state.active_sector
        } else if listed(selected) {
            selected
        } else {
            entries.first().map_or(state.factory[0].0, |e| e.sector)
        };
        let job = Job::Save {
            mouse: self.selected_mouse,
            profiles: changed,
            directory,
            then_use,
        };
        self.start(job, Busy::Saving);
    }

    /// What the engine is waiting for. Meanwhile commands are ignored,
    /// except [`Command::DismissError`], and while identifying also every
    /// command that does not need the mouse.
    pub fn busy(&self) -> Option<Busy> {
        self.busy
    }

    /// Labels of the mice found.
    pub fn mice(&self) -> &[String] {
        &self.mice
    }

    pub fn selected_mouse(&self) -> usize {
        self.selected_mouse
    }

    /// Problems found while scanning (devices that could not be opened).
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// What was last read from the mouse; `None` before the first read.
    pub fn mouse(&self) -> Option<&MouseState> {
        self.state.as_ref()
    }

    pub fn selected_slot(&self) -> usize {
        self.selected_slot
    }

    /// The edited profile of slot `index`; `None` when it is (to be) empty.
    pub fn draft(&self, index: usize) -> Option<&Profile> {
        self.drafts.get(index)?.profile.as_ref()
    }

    /// Whether slot `index` is to be visited by profile switching.
    pub fn draft_enabled(&self, index: usize) -> bool {
        self.drafts.get(index).is_some_and(|d| d.enabled)
    }

    /// Whether slot `index` differs from what the mouse holds.
    pub fn slot_dirty(&self, index: usize) -> bool {
        let (Some(state), Some(draft)) = (&self.state, self.drafts.get(index)) else {
            return false;
        };
        let slot = &state.slots[index];
        draft.profile != slot.profile || (draft.profile.is_some() && draft.enabled != slot.enabled)
    }

    /// Whether anything is unsaved.
    pub fn is_dirty(&self) -> bool {
        (0..self.drafts.len()).any(|i| self.slot_dirty(i))
    }

    /// Buttons (0-based) held down on the mouse now, while identifying.
    pub fn held_buttons(&self) -> &[usize] {
        &self.held
    }

    /// The button pressed last while identifying; `None` once it ends.
    pub fn last_pressed(&self) -> Option<usize> {
        self.last_pressed
    }

    /// The open report as text, as it would be shared; `None` when no
    /// report is open.
    pub fn report_text(&self) -> Option<&str> {
        self.report
            .report
            .as_ref()
            .map(|_| self.report.text.as_str())
    }

    /// Whether the report leaves out the profile names.
    pub fn report_blank_names(&self) -> bool {
        self.report.blank_names
    }

    /// Whether the open report can leave out the profile names: only when
    /// their place in the mouse's profile format is known.
    pub fn report_names_blankable(&self) -> bool {
        self.report
            .report
            .as_ref()
            .is_some_and(MouseReport::names_blankable)
    }

    /// What became of the last save of the open report.
    pub fn report_notice(&self) -> Option<&str> {
        self.report.notice.as_deref()
    }

    /// A file name for the open report: "cheese-report-g305.txt".
    pub fn report_file_name(&self) -> String {
        let name = self
            .report
            .report
            .as_ref()
            .and_then(|r| r.name.as_deref())
            .unwrap_or("mouse");
        let slug: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let slug = slug
            .split('-')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        let slug = if slug.is_empty() { "mouse" } else { &slug };
        format!("cheese-report-{slug}.txt")
    }

    /// The message to show, until dismissed or the next command.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}
