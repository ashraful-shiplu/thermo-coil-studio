//! Design Discovery: the setup form, the run and its files.

mod results;

use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

use eframe::egui::{self, ComboBox, DragValue, Ui, vec2};
use thermocoil_core::{
    fabrication::{
        BuiltCore, ChargeBasis, CostModel, Fabrication, ProcessCharge, RoundSize, RoundStock,
    },
    model::{AirsideModel, Project},
    segments::SegmentSplit,
};
use thermocoil_io::{ProgressFile, read_json, write_json, write_study_csv};
use thermocoil_properties::{IdealMoistAir, providers_for};
use thermocoil_solver::{
    Rating,
    selection::{AirFilmMode, calculated_film},
    study::{
        Goal, Level, MAX_CASES, Metric, POPULATION, Sampling, Study, StudyControl, StudyReport,
        StudySpec, Variable,
    },
};
use thermocoil_ui::study_form::{self as study, Explore, Factor, Form, MAX_VALUES, Outcome};

use super::{
    files::FileAction,
    rated_design,
    style::{
        action, card, colors, data, field, hint, icon, icon_button, number, page_title, primary,
        section, segmented, strong, suffix, text,
    },
};

struct Job {
    progress: Arc<Progress>,
    started: Instant,
    /// Designs that a continued study already had.
    earlier: usize,
    /// Designs per generation and generations of a genetic search.
    generations: Option<(usize, usize)>,
    rx: Receiver<Ended>,
}

#[derive(Default)]
struct Progress {
    total: AtomicUsize,
    done: AtomicUsize,
    confirmed: AtomicUsize,
    cancel: AtomicBool,
    /// Why the progress file cannot be saved at the moment.
    unsaved: Mutex<Option<String>>,
}

/// A study to run, with all that it needs away from the window.
struct Order {
    project: Project,
    spec: StudySpec,
    /// The study so far, to continue it.
    earlier: Option<StudyReport>,
    library: Option<PathBuf>,
    progress_file: Option<ProgressFile>,
    workers: usize,
    memory_mib: u32,
}

/// How a study ended.
struct Ended {
    /// The study, if this run added to it.
    report: Option<StudyReport>,
    outcome: Result<(), String>,
    /// Why the progress file lacks the last designs.
    unsaved: Option<String>,
}

impl Order {
    fn run(mut self, shared: &Progress, repaint: impl Fn()) -> Ended {
        let (mut report, mut unsaved) = (None, None);
        let outcome = (|| -> thermocoil_core::Result<()> {
            let props = providers_for(&self.project, self.library.as_deref())?;
            let study = Study::prepare(
                &self.project,
                &self.spec,
                props.fluid.as_ref(),
                props.air.as_ref(),
            )?
            .with_film_air(&IdealMoistAir);
            let mut active = self.earlier.take().unwrap_or_else(|| study.empty_report());
            shared
                .total
                .store(active.candidate_count, Ordering::Relaxed);
            // The study counts each design that it rates from here.
            shared
                .done
                .store(active.designs().count(), Ordering::Relaxed);
            let ratings = |r: &StudyReport| usize::from(r.baseline.is_some()) + r.result_count();
            let before = ratings(&active);
            let file = &mut self.progress_file;
            let result = study.run(
                &mut active,
                &StudyControl {
                    cancelled: &shared.cancel,
                    workers: self.workers,
                    budget_mib: self.memory_mib,
                    rated: Some(&shared.done),
                },
                |r| {
                    let confirmed = r.result_count() - r.designs().count();
                    shared.confirmed.store(confirmed, Ordering::Relaxed);
                    if let Some(file) = file {
                        file.save(r)?;
                        *shared.unsaved.lock().unwrap() = file.problem().map(str::to_owned);
                    }
                    repaint();
                    Ok(())
                },
            );
            if let Some(file) = &mut self.progress_file {
                unsaved = file.finish(&active).err();
            }
            if result.is_ok() || ratings(&active) > before {
                report = Some(active);
            }
            result
        })();
        Ended {
            report,
            outcome: outcome.map_err(|e| e.to_string()),
            unsaved,
        }
    }
}

impl Ended {
    /// What the run panel says about it.
    fn notice(&self, stopped: bool) -> Result<String, String> {
        let end = match &self.outcome {
            Ok(()) => "The study is finished",
            Err(_) if stopped => "The study was stopped",
            Err(error) => {
                return Err(match &self.unsaved {
                    None => error.clone(),
                    Some(problem) => format!(
                        "{error}. Also, {problem}. Choose Save results to keep the designs."
                    ),
                });
            }
        };
        match &self.unsaved {
            None => Ok(format!("{end}.")),
            Some(problem) => Err(format!(
                "{end}, but {problem}. Choose Save results to keep the designs."
            )),
        }
    }
}

pub(super) struct Workbench {
    form: Option<Form>,
    results_open: bool,
    report: Option<StudyReport>,
    view: results::View,
    job: Option<Job>,
    notice: String,
    failed: bool,
    workers: usize,
    memory_mib: u32,
    progress_file: Option<PathBuf>,
    /// Changes whenever the study results change, so the app knows they are
    /// not saved.
    revision: u64,
}

impl Default for Workbench {
    fn default() -> Self {
        let threads = std::thread::available_parallelism().map_or(4, usize::from);
        Self {
            form: None,
            results_open: false,
            report: None,
            view: results::View::default(),
            job: None,
            notice: String::new(),
            failed: false,
            // Leaves one thread for the window.
            workers: threads.saturating_sub(1).clamp(1, 16),
            memory_mib: 1024,
            progress_file: None,
            revision: 0,
        }
    }
}

impl Workbench {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Forgets the study of the previous project.
    pub fn reset(&mut self) {
        *self = Self {
            workers: self.workers,
            memory_mib: self.memory_mib,
            revision: self.revision + 1,
            ..Self::default()
        };
    }

    fn say(&mut self, result: Result<String, String>) {
        self.failed = result.is_err();
        self.notice = result.unwrap_or_else(|message| message);
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.job else {
            return;
        };
        match job.rx.try_recv() {
            Ok(ended) => {
                let stopped = job.progress.cancel.load(Ordering::Relaxed);
                self.job = None;
                self.say(ended.notice(stopped));
                // A study that ended before its first design does not take the
                // place of the results in the window.
                let empty = |r: &StudyReport| r.designs().next().is_none();
                if let Some(report) = ended.report
                    && (!empty(&report) || self.report.as_ref().is_none_or(empty))
                {
                    self.show_report(report);
                }
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
            Err(TryRecvError::Disconnected) => {
                self.job = None;
                self.say(Err("The study ended without results.".into()));
            }
        }
    }

    fn show_report(&mut self, report: StudyReport) {
        self.view = results::View::for_report(&report);
        self.report = Some(report);
        self.results_open = true;
        self.revision += 1;
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The study setup and the last study, which are saved with the project.
    /// `film` is the source of the air film that Simulation setup shows.
    pub fn to_save(
        &self,
        project: &Project,
        film: AirFilmMode,
    ) -> (Option<StudySpec>, Option<&StudyReport>) {
        let form = self.form.as_ref();
        let setup = form.and_then(|form| definition(form, project, film).ok());
        (setup, self.report.as_ref())
    }

    /// Shows the study that was saved with the project.
    pub fn restore(
        &mut self,
        setup: Option<StudySpec>,
        report: Option<StudyReport>,
        project: &Project,
    ) {
        self.reset();
        if let Some(report) = report {
            self.show_report_of(report, project, "Study results restored.");
        }
        if let Some(setup) = setup {
            self.form = Some(Form::from_spec(&setup));
        }
    }

    /// Shows a study with its results and says whether it is finished and
    /// whose results they are.
    fn show_report_of(&mut self, report: StudyReport, project: &Project, done: &str) {
        self.form = Some(Form::from_spec(&report.spec));
        let mut notice = if report.complete {
            done.to_owned()
        } else {
            "This study is not finished. You can continue it.".to_owned()
        };
        if !rated_design(&report.project, project) {
            notice.push_str(&format!(
                " Its results belong to “{}”, which differs from the open project.",
                report.project.name
            ));
        }
        if let Some(version) = super::files::earlier_version(&report.software_version) {
            notice.push_str(&format!(
                " It was run with version {version}, and results can differ. Run it again to update it."
            ));
        }
        self.show_report(report);
        self.say(Ok(notice));
    }

    /// Opens a saved setup, or a study with its results.
    pub fn open(&mut self, path: &Path, project: &Project) -> Result<(), String> {
        let content: serde_json::Value = read_json(path).map_err(|e| e.to_string())?;
        if content.get("candidate_count").is_some() {
            let report: StudyReport = read_json(path).map_err(|e| e.to_string())?;
            self.show_report_of(report, project, "Study opened.");
        } else if content.get("axes").is_some() {
            let spec: StudySpec = read_json(path).map_err(|e| e.to_string())?;
            self.form = Some(Form::from_spec(&spec));
            self.results_open = false;
            self.say(Ok("Study setup opened.".into()));
        } else {
            return Err("This file is not a Design Discovery study.".into());
        }
        Ok(())
    }

    pub fn save(
        &mut self,
        action: FileAction,
        path: &Path,
        project: &Project,
        film: AirFilmMode,
    ) -> Result<(), String> {
        let report = || self.report.as_ref().ok_or("Run a study first.");
        match action {
            FileAction::StudySetup => {
                let form = self.form.as_ref().ok_or("Set up a study first.")?;
                write_json(path, &definition(form, project, film)?)
            }
            FileAction::StudyCsv => write_study_csv(path, report()?),
            FileAction::StudyJson => write_json(path, report()?),
            FileAction::StudyProgress => {
                self.progress_file = Some(path.to_path_buf());
                return Ok(());
            }
            _ => unreachable!("not a study file"),
        }
        .map_err(|e| e.to_string())
    }

    /// The run panel. `film` is the source of the air film that Simulation
    /// setup shows. Returns the file dialog that the engineer asked for.
    pub fn inspect(
        &mut self,
        ui: &mut Ui,
        project: &Project,
        film: AirFilmMode,
        library: Option<PathBuf>,
    ) -> Option<FileAction> {
        let c = colors(ui);
        if let Some(job) = &self.job {
            show_progress(ui, job);
            ui.add_space(6.0);
            if ui.add(action(ui, icon::STOP, "Stop study")).clicked() {
                job.progress.cancel.store(true, Ordering::Relaxed);
            }
            hint(
                ui,
                "You can continue later. Finished designs are kept. Designs being rated start again.",
            );
            return None;
        }
        let mut start = None;
        if let Some(form) = &mut self.form {
            let spec = definition(form, project, film);
            let count = spec
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|spec| spec.case_count(project).map_err(|e| e.to_string()));
            match &count {
                Ok(count) => {
                    data(ui, "Designs to rate", count.to_string());
                    if let Ok(Some(check)) = spec.as_ref().map(|s| s.verification) {
                        data(
                            ui,
                            "Best designs to confirm",
                            check.shortlist.min(*count).to_string(),
                        );
                    }
                }
                Err(message) => {
                    ui.colored_label(c.error, message);
                }
            }
            // A measured value stays as it is, without a choice here.
            let calculated = match film {
                AirFilmMode::Automatic => calculated_film(project, &IdealMoistAir),
                AirFilmMode::Entered => None,
            };
            if calculated.is_some() {
                ui.checkbox(&mut form.keep_air_film, "Keep the air film of the open coil")
                    .on_hover_text("Compares the designs at the same air film. Otherwise a design with other fins, rows or airflow gets a film of its own.");
            }
            ui.add_space(4.0);
            let run =
                primary(ui, icon::RUN, "Run study").min_size(vec2(ui.available_width(), 36.0));
            if ui.add_enabled(count.is_ok(), run).clicked() {
                start = spec.ok().map(|spec| (project.clone(), spec, None));
            }
            for note in notes(form, project, calculated) {
                hint(ui, note);
            }
        } else {
            hint(
                ui,
                "A study starts from the open coil, so the coil has to be ready to rate.",
            );
        }
        if let Some(report) = self.report.as_ref().filter(|r| !r.complete) {
            ui.add_space(4.0);
            let label = format!(
                "Continue ({} of {} designs kept)",
                report.designs().count(),
                report.candidate_count
            );
            let resume = action(ui, icon::RUN, &label).min_size(vec2(ui.available_width(), 34.0));
            if ui.add(resume).clicked() {
                let report = report.clone();
                start = Some((report.project.clone(), report.spec.clone(), Some(report)));
            }
        }
        if let Some((project, spec, report)) = start
            && let Err(message) = self.start(ui.ctx(), project, spec, report, library)
        {
            self.say(Err(message));
        }
        if !self.notice.is_empty() {
            ui.add_space(4.0);
            let color = if self.failed { c.error } else { c.accent };
            ui.colored_label(color, &self.notice);
        }

        let mut asked = None;
        section(ui, "Files");
        let width = ui.available_width();
        let mut file = |ui: &mut Ui, enabled: bool, symbol, label, wanted| {
            let button = action(ui, symbol, label).min_size(vec2(width, 32.0));
            if ui.add_enabled(enabled, button).clicked() {
                asked = Some(wanted);
            }
        };
        let rated = self.report.is_some();
        file(ui, true, icon::OPEN, "Open study", FileAction::StudyOpen);
        file(
            ui,
            self.form.is_some(),
            icon::SAVE,
            "Save setup",
            FileAction::StudySetup,
        );
        file(ui, rated, icon::SAVE, "Save results", FileAction::StudyJson);
        file(
            ui,
            rated,
            icon::EXPORT,
            "Export table for Excel (CSV)",
            FileAction::StudyCsv,
        );
        ui.add_space(8.0);
        egui::CollapsingHeader::new("Run settings").show(ui, |ui| {
            field(ui, "Designs rated at once", |ui, size| {
                ui.add_sized(size, DragValue::new(&mut self.workers).range(1..=64))
                    .on_hover_text("The designs being rated share every processor core, so a study of a few designs uses them all too.");
            });
            field(ui, "Memory limit", |ui, size| {
                ui.add_sized(
                    size,
                    DragValue::new(&mut self.memory_mib)
                        .range(1..=16_384)
                        .suffix(" MiB"),
                );
            });
            if let Some(path) = &self.progress_file {
                hint(
                    ui,
                    format!("Progress is saved to {}", path.display()),
                );
                if ui.button("Stop saving progress").clicked() {
                    self.progress_file = None;
                }
            } else {
                hint(
                    ui,
                    "For a long study, save the progress to a file. You can open that file later and continue.",
                );
                if ui.button("Save progress to a file").clicked() {
                    asked = Some(FileAction::StudyProgress);
                }
            }
        });
        asked
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        project: Project,
        spec: StudySpec,
        earlier: Option<StudyReport>,
        library: Option<PathBuf>,
    ) -> Result<(), String> {
        let progress = Arc::new(Progress::default());
        let shared = Arc::clone(&progress);
        let rated = earlier.as_ref().map_or(0, |r| r.designs().count());
        let generations = match spec.sampling {
            Sampling::Nsga2 {
                population,
                generations,
                ..
            } => Some((population, generations)),
            _ => None,
        };
        let order = Order {
            project,
            spec,
            earlier,
            library,
            progress_file: self.progress_file.clone().map(ProgressFile::new),
            workers: self.workers,
            memory_mib: self.memory_mib,
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("design-study".into())
            .spawn(move || {
                let _ = tx.send(order.run(&shared, || ctx.request_repaint()));
                ctx.request_repaint();
            })
            .map_err(|e| format!("Cannot start the study. {e}"))?;
        self.job = Some(Job {
            progress,
            started: Instant::now(),
            earlier: rated,
            generations,
            rx,
        });
        self.notice.clear();
        Ok(())
    }

    /// The setup form or the results. Returns a design to open as a project.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        project: &Project,
        rating: Option<&Rating>,
    ) -> Option<Project> {
        page_title(
            ui,
            "Design Discovery",
            "Rate many versions of the open coil and compare them",
        );
        segmented(
            ui,
            &mut self.results_open,
            &[(false, "Setup"), (true, "Results")],
        );
        ui.add_space(4.0);
        if self.results_open {
            let Some(report) = &self.report else {
                card(ui, |ui| {
                    ui.label("No results yet. Set up the study, then run it.");
                });
                return None;
            };
            return match self.view.show(ui, report, self.job.is_some())? {
                Ok(project) => Some(project),
                Err(message) => {
                    self.say(Err(message));
                    None
                }
            };
        }
        if self.form.is_none() && project.validate_run().is_ok() {
            self.form = Some(Form::starter(project));
        }
        let free = self.job.is_none();
        let Some(form) = &mut self.form else {
            card(ui, |ui| {
                ui.label("Complete the coil and its operating conditions first. Then choose here what to vary.");
                if let Err(error) = project.validate_run() {
                    hint(ui, error.to_string());
                }
            });
            return None;
        };
        ui.add_enabled_ui(free, |ui| {
            card(ui, |ui| parameters(ui, form, project));
            card(ui, |ui| goals(ui, form, project, rating));
            card(ui, |ui| method(ui, form, project));
            card(ui, |ui| limits(ui, form, project));
            card(ui, |ui| cost(ui, form, project));
        });
        None
    }
}

fn show_progress(ui: &mut Ui, job: &Job) {
    let read = |n: &AtomicUsize| n.load(Ordering::Relaxed);
    let (total, done) = (read(&job.progress.total), read(&job.progress.done));
    if job.progress.cancel.load(Ordering::Relaxed) {
        ui.label("Stopping the study.");
    } else if total == 0 || (done == 0 && job.earlier == 0) {
        ui.label("Rating the first designs.");
    } else if done == total {
        ui.label(format!(
            "All {total} designs are rated. Confirming the best ones on a finer mesh, {} done.",
            read(&job.progress.confirmed)
        ));
    } else if let Some(generation) = job
        .generations
        .map(|(population, count)| (done / population + 1).min(count))
    {
        let count = job.generations.map_or(0, |g| g.1);
        ui.label(format!(
            "Generation {generation} of {count}: {done} of {total} designs rated"
        ));
    } else {
        ui.label(format!("{done} of {total} designs rated"));
    }
    ui.add(
        egui::ProgressBar::new(done as f32 / total.max(1) as f32)
            .desired_height(8.0)
            .corner_radius(4),
    );
    let elapsed = job.started.elapsed().as_secs_f64();
    let finished = done - job.earlier.min(done);
    if finished > 0 && done < total {
        let left = elapsed / finished as f64 * (total - done) as f64;
        hint(ui, format!("About {} left", duration(left)));
    } else {
        let whole = elapsed as u64;
        hint(ui, format!("Running for {}:{:02}", whole / 60, whole % 60));
    }
    if let Some(problem) = &*job.progress.unsaved.lock().unwrap() {
        let text = format!("The study goes on, but {problem}. Saving is tried again.");
        ui.colored_label(colors(ui).error, text);
    }
}

fn duration(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round() as u64;
    match minutes {
        0 => "1 minute or less".into(),
        1 => "1 minute".into(),
        2..=89 => format!("{minutes} minutes"),
        _ => format!("{:.1} hours", seconds / 3600.0),
    }
}

/// The definition of the study in `form`. `film` is the source of the air film
/// that Simulation setup shows. A measured value stays in every design, also
/// one that is equal to the film that a correlation gives.
fn definition(form: &Form, project: &Project, film: AirFilmMode) -> Result<StudySpec, String> {
    let mut spec = form.spec(project)?;
    spec.keep_air_film |=
        film == AirFilmMode::Entered && calculated_film(project, &IdealMoistAir).is_some();
    Ok(spec)
}

/// What the study keeps or changes beyond the chosen parameters. `calculated`
/// is the correlation that gave the open coil the film that it stores.
fn notes(
    form: &Form,
    project: &Project,
    calculated: Option<AirsideModel>,
) -> Vec<Cow<'static, str>> {
    let varies = |list: &[Variable]| form.factors.iter().any(|f| list.contains(&f.variable));
    let film: Option<Cow<'static, str>> = match calculated {
        Some(model) if !form.keep_air_film => {
            let model = model.label();
            Some(format!("The air film is calculated for each design by {model}, as for the open coil.").into())
        }
        Some(_) => Some("Every design keeps the air film of the open coil, even when the fins or the airflow change.".into()),
        None if project.setup.airside_model.is_prescribed() => {
            Some("This project uses a fixed air film coefficient. Every design keeps it, even when the fins or the airflow change.".into())
        }
        None => None,
    };
    let mut notes = Vec::from_iter(film);
    let mut push = |note: &'static str| notes.push(note.into());
    if varies(&[Variable::LengthM]) {
        if project.own_row_lengths().is_some() {
            push(
                "Each tube row has its own length. A different finned length makes every row longer or shorter by the same amount.",
            );
        } else if project.coil_shape.is_some() {
            push("On a bent coil, a different length changes only the last straight face.");
        }
    }
    if project.circuit_layout.is_some()
        && varies(&[
            Variable::Rows,
            Variable::TubesPerRow,
            Variable::ParallelCircuits,
            Variable::CircuitLengthRatio,
        ])
    {
        push(
            "Each design gets newly generated hairpin circuits. Circuits that you arranged by hand are not used.",
        );
    }
    if varies(&[Variable::CircuitLengthRatio]) {
        push(
            "A circuit length ratio of 2 makes the bottom circuits twice as long as the top ones, for a fan that blows more air through the top. Below 1, the top circuits are longer.",
        );
    }
    if let Some(second) = &project.second_segment {
        if form.factors.iter().any(|f| f.variable.on_core()) {
            push(if second.own.is_some() {
                "Coil parameters change both segments. The second segment keeps its tube length in proportion to the first; every other value, parallel circuits per segment included, is the same in both."
            } else {
                "Coil parameters change both segments alike: the second segment copies the first, and parallel circuits are counted per segment."
            });
        }
        push(
            "Refrigerant and air flows are totals for the coil, divided between the two segments. Metal mass, core volume, cost and the manufacturing limits cover both segments; each segment is priced as one coil.",
        );
        if second.split == SegmentSplit::PressureBalanced {
            push(
                "The refrigerant split is pressure balanced, so every design rates both segments several times over. The study takes several times longer than with an equal split.",
            );
        }
    }
    if project.geometry.headers.is_some() && varies(&[Variable::ParallelCircuits]) {
        push(
            "A design with a single circuit has no inlet and outlet headers to feed, so it is rated without them.",
        );
    }
    notes
}

fn card_title(ui: &mut Ui, title: &str, text: &str) {
    ui.label(strong(title, 16.0));
    hint(ui, text);
    ui.add_space(2.0);
}

fn parameters(ui: &mut Ui, form: &mut Form, project: &Project) {
    card_title(
        ui,
        "Parameters to vary",
        match form.explore {
            Explore::Combinations => "The study rates every combination of these values.",
            Explore::Spread | Explore::Random | Explore::Genetic => {
                "The study picks values between these limits for each design."
            }
            Explore::Sensitivity => {
                "The study changes one parameter at a time, below and above the current value."
            }
        },
    );
    let unused: Vec<Variable> = study::available(project)
        .into_iter()
        .filter(|v| form.factors.iter().all(|f| f.variable != *v))
        // A sensitivity needs a value below and above the current one.
        .filter(|v| form.explore != Explore::Sensitivity || *v != Variable::Arrangement)
        .collect();
    let mut remove = None;
    for (index, factor) in form.factors.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            ui.horizontal(|ui| {
                ComboBox::from_id_salt("parameter")
                    .width(220.0)
                    .selected_text(strong(study::variable(factor.variable).name, 14.0))
                    .show_ui(ui, |ui| {
                        for &v in &unused {
                            if ui
                                .selectable_label(false, study::variable(v).name)
                                .clicked()
                            {
                                *factor = Factor::around(v, project);
                            }
                        }
                    });
                if icon_button(ui, icon::REMOVE, "Remove this parameter").clicked() {
                    remove = Some(index);
                }
                match factor.variable.get(project) {
                    Ok(level) => hint(
                        ui,
                        format!("Now {}", study::level_text(factor.variable, level)),
                    ),
                    Err(_) => {
                        let message = "The open coil does not have this parameter.";
                        ui.colored_label(colors(ui).error, message);
                    }
                }
            });
            factor_values(ui, factor, form.explore);
        });
        ui.separator();
    }
    if let Some(index) = remove {
        form.factors.remove(index);
    }
    let add = action(ui, icon::ADD, "Add parameter");
    ui.add_enabled_ui(!unused.is_empty(), |ui| {
        egui::containers::menu::MenuButton::from_button(add).ui(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(620.0)
                .show(ui, |ui| {
                    for v in unused {
                        if ui.button(study::variable(v).name).clicked() {
                            form.factors.push(Factor::around(v, project));
                            ui.close();
                        }
                    }
                });
        });
    });
}

fn factor_values(ui: &mut Ui, factor: &mut Factor, explore: Explore) {
    if factor.variable == Variable::Arrangement {
        ui.horizontal(|ui| {
            ui.checkbox(&mut factor.inline, "Inline");
            ui.checkbox(&mut factor.staggered, "Staggered");
        });
        return;
    }
    let q = study::variable(factor.variable);
    let sensitivity = explore == Explore::Sensitivity;
    let limits_only = sensitivity
        || (explore != Explore::Combinations
            && factor.list.is_none()
            && !factor.variable.integer());
    let decimals = if factor.variable.integer() { 0 } else { 6 };
    ui.horizontal_wrapped(|ui| {
        if !sensitivity {
            let mut listed = factor.list.is_some();
            segmented(ui, &mut listed, &[(false, "Range"), (true, "List")]);
            if listed != factor.list.is_some() {
                factor.list = listed.then(|| {
                    factor.values().map_or_else(
                        |_| String::new(),
                        |values| {
                            values
                                .iter()
                                .map(f64::to_string)
                                .collect::<Vec<_>>()
                                .join(", ")
                        },
                    )
                });
            }
        }
        if let Some(list) = factor.list.as_mut().filter(|_| !sensitivity) {
            ui.add(
                egui::TextEdit::singleline(list)
                    .hint_text("Values with commas between them")
                    .margin(egui::Margin::symmetric(8, 5))
                    .desired_width(280.0),
            );
            ui.label(q.unit);
            return;
        }
        for (label, value) in [("From", &mut factor.from), ("To", &mut factor.to)] {
            ui.label(label);
            ui.add_sized(
                vec2(96.0, 27.0),
                DragValue::new(value)
                    .speed(q.speed)
                    .max_decimals(decimals)
                    .suffix(suffix(q.unit)),
            );
        }
        if !limits_only {
            ui.label("Values");
            ui.add_sized(
                vec2(52.0, 27.0),
                DragValue::new(&mut factor.count)
                    .speed(0.05)
                    .range(1..=MAX_VALUES),
            );
        }
    });
    if limits_only || factor.list.is_some() {
        return;
    }
    if let Ok(values) = factor.values() {
        let mut shown: Vec<String> = values.iter().take(12).map(|v| study::figures(*v)).collect();
        if values.len() > shown.len() {
            shown.push(format!("… {} values", values.len()));
        }
        hint(ui, format!("{}{}", shown.join(", "), suffix(q.unit)));
    }
}

fn goals(ui: &mut Ui, form: &mut Form, project: &Project, rating: Option<&Rating>) {
    card_title(
        ui,
        "Goals and limits",
        "With several goals, the study looks for designs where no goal can improve without another getting worse.",
    );
    let unused: Vec<Metric> = study::results(project, form.cost.is_some())
        .into_iter()
        .filter(|m| form.outcomes.iter().all(|o| o.metric != *m))
        .collect();
    let mut remove = None;
    for (index, outcome) in form.outcomes.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            let q = study::metric(outcome.metric);
            ui.horizontal(|ui| {
                ComboBox::from_id_salt("result")
                    .width(220.0)
                    .selected_text(strong(q.name, 14.0))
                    .show_ui(ui, |ui| {
                        for &m in &unused {
                            if ui.selectable_label(false, study::metric(m).name).clicked() {
                                *outcome = Outcome::new(m, outcome.goal);
                            }
                        }
                    });
                if icon_button(ui, icon::REMOVE, "Remove this result").clicked() {
                    remove = Some(index);
                }
            });
            ui.horizontal_wrapped(|ui| {
                segmented(
                    ui,
                    &mut outcome.goal,
                    &[
                        (Some(Goal::Maximize), "Maximize"),
                        (Some(Goal::Minimize), "Minimize"),
                        (None, "Limit only"),
                    ],
                );
                let metric = outcome.metric;
                for (label, bound) in [
                    ("At least", &mut outcome.min),
                    ("At most", &mut outcome.max),
                ] {
                    let mut on = bound.is_some();
                    if ui.checkbox(&mut on, label).changed() {
                        // Starts from the current design when it is known.
                        *bound = on.then(|| {
                            current(metric, project, rating)
                                .map_or(0.0, |v| study::figures(q.shown(v)).parse().unwrap_or(0.0))
                        });
                    }
                    if let Some(value) = bound {
                        ui.add_sized(
                            vec2(96.0, 27.0),
                            DragValue::new(value).speed(q.speed).suffix(suffix(q.unit)),
                        );
                    }
                }
            });
        });
        ui.separator();
    }
    if let Some(index) = remove {
        form.outcomes.remove(index);
    }
    let add = action(ui, icon::ADD, "Add result");
    ui.add_enabled_ui(!unused.is_empty(), |ui| {
        egui::containers::menu::MenuButton::from_button(add).ui(ui, |ui| {
            for m in unused {
                if ui.button(study::metric(m).name).clicked() {
                    form.outcomes.push(Outcome::new(m, None));
                    ui.close();
                }
            }
        });
    });
}

/// A result of the open design, when it is known without a study.
fn current(metric: Metric, project: &Project, rating: Option<&Rating>) -> Option<f64> {
    let value = match metric {
        Metric::HeatToAirW => rating?.heat_to_air_w,
        Metric::CoolingDutyW => -rating?.heat_to_air_w,
        Metric::FluidPressureLossPa => rating?.total_fluid_pressure_loss_pa,
        Metric::AirPressureLossPa => rating?.air_pressure_loss_pa?,
        Metric::InventoryKg => rating?.straight_tube_inventory_kg,
        Metric::OutletSuperheatK => rating?.fluid_out_superheat_k?,
        Metric::OutletSubcoolingK => rating?.fluid_out_subcooling_k?,
        Metric::MetalMassKg | Metric::CoreVolumeM3 => {
            // Both segments of a coil that has two.
            let cores = BuiltCore::of(project).ok()?;
            if metric == Metric::MetalMassKg {
                Fabrication::total(&cores).metal_mass_kg()
            } else {
                cores.iter().map(|c| c.fabrication.core_volume_m3()).sum()
            }
        }
        Metric::AirVolumeFlowM3S => rating?.inlet_air_volume_flow_m3_s(),
        Metric::FaceVelocityVariation => rating?.cabinet_airflow.as_ref()?.velocity_variation,
        Metric::LowestSegmentSuperheatK | Metric::LowestSegmentSubcoolingK => {
            let superheat = metric == Metric::LowestSegmentSuperheatK;
            let part = |s: &thermocoil_solver::CoilSegmentRating| {
                if superheat {
                    s.fluid_out_superheat_k
                } else {
                    s.fluid_out_subcooling_k
                }
            };
            let segments = &rating?.coil_segments;
            if segments.is_empty() {
                return None;
            }
            segments
                .iter()
                .map(part)
                .try_fold(f64::INFINITY, |least, x| Some(least.min(x?)))?
        }
        Metric::TotalCost | Metric::MaxPassFlowCv => return None,
    };
    Some(value)
}
fn method(ui: &mut Ui, form: &mut Form, project: &Project) {
    card_title(ui, "Method", "How the study chooses the designs to rate.");
    let before = form.explore;
    segmented(
        ui,
        &mut form.explore,
        &[
            (Explore::Combinations, "All combinations"),
            (Explore::Spread, "Spread sample"),
            (Explore::Random, "Random sample"),
            (Explore::Sensitivity, "Sensitivity"),
            (Explore::Genetic, "Genetic search"),
        ],
    );
    if form.explore != before && form.explore == Explore::Sensitivity {
        form.factors.retain(|f| f.variable != Variable::Arrangement);
    }
    hint(
        ui,
        match form.explore {
            Explore::Combinations => "Best for one to three parameters.",
            Explore::Spread => {
                "Covers the whole range evenly with a set number of designs (Latin hypercube). Best for four or more parameters."
            }
            Explore::Random => "Picks every design independently.",
            Explore::Sensitivity => "Shows how strongly each parameter affects the results.",
            Explore::Genetic => {
                "Breeds better designs generation by generation from the best so far (NSGA-II). Best for many parameters and two or three goals. Needs at least one goal."
            }
        },
    );
    if form.explore == Explore::Genetic {
        let (low, high) = POPULATION;
        field(ui, "Designs per generation", |ui, size| {
            ui.add_sized(size, DragValue::new(&mut form.samples).range(low..=high))
                .on_hover_text("An even number. 20 to 60 suits most studies.");
        });
        form.samples += form.samples % 2;
        let most = (MAX_CASES / form.samples.max(1)).max(2);
        field(ui, "Generations", |ui, size| {
            ui.add_sized(size, DragValue::new(&mut form.generations).range(2..=most))
                .on_hover_text("The first generation spreads over the whole range. Each later one is bred from the best designs so far.");
        });
        field(ui, "Sample number", |ui, size| {
            ui.add_sized(size, DragValue::new(&mut form.seed).speed(0.1))
                .on_hover_text("The same number always gives the same search.");
        });
    }
    if matches!(form.explore, Explore::Spread | Explore::Random) {
        field(ui, "Number of designs", |ui, size| {
            ui.add_sized(size, DragValue::new(&mut form.samples).range(1..=4096));
        });
        field(ui, "Sample number", |ui, size| {
            ui.add_sized(size, DragValue::new(&mut form.seed).speed(0.1))
                .on_hover_text("The same number always gives the same sample.");
        });
    }
    if form.outcomes.iter().any(|o| o.goal.is_some()) {
        field(ui, "Best designs to confirm", |ui, size| {
            ui.add_sized(
                size,
                DragValue::new(&mut form.confirmed)
                    .speed(0.05)
                    .range(1..=32),
            )
            .on_hover_text(
                "The study rates its best designs again on a finer mesh before it recommends them.",
            );
        });
        let coarse = project.setup.segments_per_leg;
        let mut cells = form.confirm_cells(project);
        field(ui, "Cells per tube to confirm", |ui, size| {
            let cells = DragValue::new(&mut cells).range(coarse.saturating_add(1)..=4096);
            ui.add_sized(size, cells)
                .on_hover_text(format!("The project uses {coarse} cells per tube leg."));
        });
        if cells != form.confirm_cells(project) {
            form.confirm_cells = Some(cells);
        }
    }
}

/// An optional length limit that starts from the open design.
fn length_limit(ui: &mut Ui, label: &str, limit: &mut Option<f64>, start: Option<f64>) {
    ui.horizontal(|ui| {
        let mut on = limit.is_some();
        if ui
            .add_sized(vec2(230.0, 27.0), |ui: &mut Ui| {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.checkbox(&mut on, label)
                })
                .inner
            })
            .changed()
        {
            *limit = on.then(|| start.unwrap_or(0.001));
        }
        if let Some(value) = limit {
            let q = study::variable(Variable::FinPitchM);
            let mut mm = q.shown(*value);
            let edit = DragValue::new(&mut mm)
                .speed(0.05)
                .range(0.0..=f64::MAX)
                .suffix(" mm");
            if ui.add_sized(vec2(110.0, 27.0), edit).changed() {
                *value = q.si(mm);
            }
        }
    });
}

fn limits(ui: &mut Ui, form: &mut Form, project: &Project) {
    egui::CollapsingHeader::new(strong("Manufacturing limits", 16.0))
        .id_salt("study-limits")
        .show(ui, |ui| {
            hint(ui, "Designs outside these limits are listed but not rated.");
            // The largest dimensions and thinnest wall of the segments.
            let fabrication = BuiltCore::of(project)
                .ok()
                .map(|cores| Fabrication::total(&cores));
            let start = |get: fn(Fabrication) -> Option<f64>| fabrication.and_then(get);
            let limits = &mut form.limits;
            length_limit(
                ui,
                "Longest coil",
                &mut limits.max_length_m,
                start(|f| Some(f.length_m)),
            );
            length_limit(
                ui,
                "Highest coil",
                &mut limits.max_height_m,
                start(|f| Some(f.height_m)),
            );
            length_limit(
                ui,
                "Deepest coil",
                &mut limits.max_depth_m,
                start(|f| Some(f.depth_m)),
            );
            length_limit(
                ui,
                "Thinnest tube wall",
                &mut limits.min_wall_m,
                start(|f| Some(f.minimum_wall_m)),
            );
            if project.setup.model.is_microchannel() {
                length_limit(
                    ui,
                    "Thinnest web between ports",
                    &mut limits.min_port_web_m,
                    project.microchannel.as_ref().map(|core| core.tube.web_m.0),
                );
                return;
            }
            length_limit(
                ui,
                "Smallest gap between fins",
                &mut limits.min_fin_gap_m,
                project
                    .derive_geometry()
                    .ok()
                    .and_then(|d| d.clear_fin_spacing_m),
            );
            length_limit(
                ui,
                "Smallest return bend radius",
                &mut limits.min_return_radius_m,
                start(|f| f.minimum_return_radius_m),
            );
            length_limit(
                ui,
                "Room for return bends",
                &mut limits.available_axial_clearance_m,
                start(|f| f.return_axial_clearance_m),
            );
            let g = &project.geometry;
            let own = RoundSize {
                outside_m: g.outside_diameter_m.0,
                inside_m: g.inside_diameter_m.0,
            };
            let mut listed = limits.round_stock.is_some();
            if ui.checkbox(&mut listed, "Only these tube sizes").changed() {
                limits.round_stock = listed.then(|| RoundStock {
                    source: String::new(),
                    tolerance_m: 0.000_01,
                    sizes: vec![own],
                });
            }
            let Some(stock) = &mut limits.round_stock else {
                return;
            };
            let mut remove = None;
            let last = stock.sizes.len() == 1;
            for (index, size) in stock.sizes.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    for (label, value) in [
                        ("Outside", &mut size.outside_m),
                        ("Inside", &mut size.inside_m),
                    ] {
                        let q = study::variable(Variable::RoundOuterDiameterM);
                        let mut mm = q.shown(*value);
                        ui.label(label);
                        let edit = DragValue::new(&mut mm)
                            .speed(0.01)
                            .range(0.0..=f64::MAX)
                            .suffix(" mm");
                        if ui.add_sized(vec2(90.0, 27.0), edit).changed() {
                            *value = q.si(mm);
                        }
                    }
                    if !last && icon_button(ui, icon::REMOVE, "Remove this size").clicked() {
                        remove = Some(index);
                    }
                });
            }
            if let Some(index) = remove {
                stock.sizes.remove(index);
            }
            if ui.button("Add tube size").clicked() {
                stock.sizes.push(own);
            }
        });
}

fn cost(ui: &mut Ui, form: &mut Form, project: &Project) {
    egui::CollapsingHeader::new(strong("Cost estimate", 16.0))
        .id_salt("study-cost")
        .show(ui, |ui| {
            let mut on = form.cost.is_some();
            if ui
                .checkbox(&mut on, "Estimate the cost of every design")
                .changed()
            {
                form.cost = on.then(|| CostModel {
                    currency: "USD".into(),
                    scrap_fraction: 0.0,
                    materials: Vec::new(),
                    charges: Vec::new(),
                });
                if !on {
                    form.outcomes.retain(|o| o.metric != Metric::TotalCost);
                }
            }
            let Some(cost) = &mut form.cost else {
                hint(ui, "Enter your own prices. The app has no price list.");
                return;
            };
            study::add_missing_prices(cost, project);
            field(ui, "Currency", |ui, size| {
                let edit = egui::TextEdit::singleline(&mut cost.currency).char_limit(3);
                if ui.add_sized(size, edit).changed() {
                    cost.currency.make_ascii_uppercase();
                }
            });
            let mut scrap = 100.0 * cost.scrap_fraction;
            if number(ui, "Material lost as scrap", &mut scrap, "%", 0.1) {
                cost.scrap_fraction = (scrap / 100.0).clamp(0.0, 0.99);
            }
            let unit = format!("{}/kg", cost.currency);
            for (id, name) in study::materials(project) {
                if let Some(price) = cost.materials.iter_mut().find(|m| m.material_id == id) {
                    number(ui, &name, &mut price.price_per_kg, &unit, 0.05);
                }
            }
            section(ui, "Other charges");
            let mut remove = None;
            for (index, charge) in cost.charges.iter_mut().enumerate() {
                ui.push_id(index, |ui| {
                    text(ui, "Name", &mut charge.name, "Assembly");
                    ui.horizontal(|ui| {
                        ComboBox::from_id_salt("basis")
                            .width(160.0)
                            .selected_text(study::basis(charge.basis))
                            .show_ui(ui, |ui| {
                                for basis in [
                                    ChargeBasis::Coil,
                                    ChargeBasis::StraightTube,
                                    ChargeBasis::StraightTubeMeter,
                                    ChargeBasis::Fin,
                                    ChargeBasis::RoundReturn,
                                ] {
                                    ui.selectable_value(
                                        &mut charge.basis,
                                        basis,
                                        study::basis(basis),
                                    );
                                }
                            });
                        let edit = DragValue::new(&mut charge.rate)
                            .speed(0.05)
                            .range(0.0..=f64::MAX)
                            .suffix(suffix(&cost.currency));
                        ui.add_sized(vec2(110.0, 27.0), edit);
                        if icon_button(ui, icon::REMOVE, "Remove this charge").clicked() {
                            remove = Some(index);
                        }
                    });
                });
            }
            if let Some(index) = remove {
                cost.charges.remove(index);
            }
            if ui.button("Add charge").clicked() {
                cost.charges.push(ProcessCharge {
                    name: String::new(),
                    basis: ChargeBasis::Coil,
                    rate: 0.0,
                    source: String::new(),
                });
            }
        });
}

/// The number of a level, for a chart axis or a sorted column.
fn level_number(level: &Level) -> f64 {
    match level {
        Level::Number(n) => *n,
        Level::Arrangement(value) => *value as u8 as f64,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use eframe::egui::{Shape, pos2};
    use thermocoil_core::units::LengthM;
    use thermocoil_properties::{IdealMoistAir, WaterTable};

    use super::{
        super::style::{install_fonts, theme},
        *,
    };

    /// Everything that `draw` writes.
    pub(super) fn texts(draw: impl FnMut(&mut Ui)) -> Vec<String> {
        fn collect(shape: &Shape, texts: &mut Vec<String>) {
            match shape {
                Shape::Text(text) => texts.push(text.galley.text().to_owned()),
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, texts)),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        theme(&ctx, false);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                pos2(0.0, 0.0),
                vec2(1400.0, 3000.0),
            )),
            ..Default::default()
        };
        let drawn = ctx.run_ui(input, draw);
        let mut texts = Vec::new();
        for clipped in &drawn.shapes {
            collect(&clipped.shape, &mut texts);
        }
        texts
    }

    /// An empty folder of its own for one test.
    fn folder(name: &str) -> PathBuf {
        let name = format!("thermocoil-desktop-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        path
    }

    fn workbench() -> Workbench {
        Workbench {
            workers: 2,
            memory_mib: 32,
            ..Workbench::default()
        }
    }

    /// A job whose study is at `progress`, and the channel for its end.
    fn job(progress: Arc<Progress>) -> (Job, mpsc::SyncSender<Ended>) {
        let (tx, rx) = mpsc::sync_channel(1);
        let job = Job {
            progress,
            started: Instant::now(),
            earlier: 0,
            generations: None,
            rx,
        };
        (job, tx)
    }

    #[test]
    fn illustrative_a_study_goes_on_when_its_progress_cannot_be_saved() {
        let (project, spec) = (Project::illustrative(), StudySpec::illustrative());
        let study = Study::prepare(&project, &spec, &WaterTable, &IdealMoistAir).unwrap();
        let folder = folder("goes-on");
        let path = folder.join("study.json");
        // The first save succeeds. Then a folder takes the name of the file, so
        // every later one fails. The study starts once the next save is due.
        let clock = Instant::now();
        let mut file = ProgressFile::new(path.clone());
        file.save(&study.empty_report()).unwrap();
        let pause = 25 * clock.elapsed();
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        std::thread::sleep(pause);

        let progress = Arc::new(Progress::default());
        let order = Order {
            project: project.clone(),
            spec,
            earlier: None,
            library: None,
            progress_file: Some(file),
            workers: 2,
            memory_mib: 32,
        };
        let ended = order.run(&progress, || {});
        fs::remove_dir_all(folder).unwrap();
        let (job, tx) = job(progress);
        let mut bench = workbench();
        bench.job = Some(job);
        let panel = |bench: &mut Workbench| {
            texts(|ui| {
                bench.inspect(ui, &project, AirFilmMode::Automatic, None);
            })
            .join("\n")
        };
        let problem = format!("the progress cannot be saved to {}", path.display());
        let shown = panel(&mut bench);
        assert!(
            shown.contains(&format!("The study goes on, but {problem}")),
            "{shown}"
        );
        assert!(shown.contains("Saving is tried again."), "{shown}");

        tx.send(ended).unwrap();
        bench.poll(&egui::Context::default());
        let shown = panel(&mut bench);
        assert!(
            shown.contains(&format!("The study is finished, but {problem}")),
            "{shown}"
        );
        assert!(
            shown.contains("Choose Save results to keep the designs."),
            "{shown}"
        );
        assert!(bench.failed && !bench.busy());
        assert!(bench.report.unwrap().complete);
    }

    #[test]
    fn illustrative_a_study_without_designs_leaves_the_results_in_the_window() {
        let (project, spec) = (Project::illustrative(), StudySpec::illustrative());
        let folder = folder("refused");
        let run = |bench: &mut Workbench, earlier: Option<StudyReport>| {
            let ctx = egui::Context::default();
            bench
                .start(&ctx, project.clone(), spec.clone(), earlier, None)
                .unwrap();
            while bench.busy() {
                bench.poll(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let mut bench = workbench();
        let path = folder.join("study.json");
        bench.progress_file = Some(path.clone());
        run(&mut bench, None);
        assert_eq!(
            (bench.notice.as_str(), bench.failed),
            ("The study is finished.", false)
        );
        let whole = bench.report.clone().unwrap();
        assert!(whole.complete);
        assert_eq!(read_json::<StudyReport>(&path).unwrap(), whole);

        // The progress file cannot be written, which ends the next study at
        // its start.
        bench.progress_file = Some(folder.join("away").join("study.json"));
        run(&mut bench, None);
        assert!(bench.failed);
        assert!(
            bench.notice.contains("the progress cannot be saved to"),
            "{}",
            bench.notice
        );
        assert_eq!(bench.report.as_ref(), Some(&whole));

        // A study that is stopped before its first design.
        let mut begun = whole.clone();
        begun.complete = false;
        begun.cases.clear();
        begun.verified.clear();
        begun.verified_front.clear();
        begun.sensitivity.clear();
        let stop = |bench: &mut Workbench, report: StudyReport| {
            let progress = Arc::new(Progress::default());
            progress.cancel.store(true, Ordering::Relaxed);
            let (job, tx) = job(progress);
            bench.job = Some(job);
            let ended = Ended {
                report: Some(report),
                outcome: Err("Simulation cancelled".into()),
                unsaved: None,
            };
            tx.send(ended).unwrap();
            bench.poll(&egui::Context::default());
            assert_eq!(bench.notice, "The study was stopped.");
        };
        stop(&mut bench, begun.clone());
        assert_eq!(bench.report.as_ref(), Some(&whole));
        // Two designs later, one of them behind a slower design, it has results
        // to show and can be continued.
        let mut stopped = begun;
        stopped.cases.push(whole.cases[0].clone());
        stopped.ahead.push(whole.cases[3].clone());
        stop(&mut bench, stopped.clone());
        assert_eq!(bench.report.as_ref(), Some(&stopped));
        let shown = texts(|ui| {
            bench.inspect(ui, &project, AirFilmMode::Automatic, None);
            bench.show(ui, &project, None);
        });
        for text in ["Continue (2 of 20 designs kept)", "2 of 20"] {
            assert!(shown.iter().any(|t| t.contains(text)), "{text}: {shown:?}");
        }
        bench.progress_file = Some(path.clone());
        run(&mut bench, Some(stopped));
        assert_eq!(bench.report.as_ref(), Some(&whole));
        assert_eq!(read_json::<StudyReport>(&path).unwrap(), whole);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn analytical_a_study_of_the_length_says_what_becomes_of_the_row_lengths() {
        const NOTE: &str = "Each tube row has its own length. A different finned length makes every row longer or shorter by the same amount.";
        let equal = Project::illustrative();
        let mut own = equal.clone();
        own.geometry.row_lengths_m = Some([0.6, 0.6, 0.4].map(LengthM).to_vec());
        for (project, variable, said) in [
            (&equal, Variable::LengthM, false),
            (&own, Variable::LengthM, true),
            (&own, Variable::FinPitchM, false),
        ] {
            let mut form = Form::starter(project);
            form.factors = vec![Factor::around(variable, project)];
            let notes = notes(&form, project, None);
            assert_eq!(notes.iter().any(|note| note == NOTE), said, "{variable:?}");
        }
    }

    /// The rating of an entered volume flow resolves the mass flow by itself,
    /// so another mass flow does not make it another project.
    #[test]
    fn analytical_a_study_belongs_to_the_project_with_its_volume_flow() {
        let (mut project, spec) = (Project::illustrative(), StudySpec::illustrative());
        project.air.volume_flow_m3_s = Some(0.2);
        let study = Study::prepare(&project, &spec, &WaterTable, &IdealMoistAir);
        let report = study.unwrap().empty_report();
        let mut bench = workbench();
        for (volume, differs) in [(0.2, false), (0.21, true)] {
            project.air.volume_flow_m3_s = Some(volume);
            project.air.dry_air_mass_flow_kg_s.0 *= 1.0002;
            bench.restore(None, Some(report.clone()), &project);
            let notice = &bench.notice;
            assert_eq!(notice.contains("differs from"), differs, "{notice}");
        }
    }

    #[test]
    fn analytical_the_end_of_a_study_says_what_to_do_about_its_progress_file() {
        let notice = |outcome: Result<(), &str>, unsaved: Option<&str>, stopped| {
            let ended = Ended {
                report: None,
                outcome: outcome.map_err(str::to_owned),
                unsaved: unsaved.map(str::to_owned),
            };
            ended.notice(stopped)
        };
        let full = Some("the progress cannot be saved to a.json: the disk is full");
        let limit = "Invalid input: case 4 needs more memory";
        assert_eq!(
            notice(Ok(()), None, false),
            Ok("The study is finished.".into())
        );
        // The study ended just before the click on Stop.
        assert_eq!(
            notice(Ok(()), None, true),
            Ok("The study is finished.".into())
        );
        let cancelled = Err("Simulation cancelled");
        assert_eq!(
            notice(cancelled, None, true),
            Ok("The study was stopped.".into())
        );
        assert_eq!(notice(Err(limit), None, false), Err(limit.into()));
        for (outcome, stopped, start) in [
            (Ok(()), false, "The study is finished, but the progress"),
            (cancelled, true, "The study was stopped, but the progress"),
            (
                Err(limit),
                false,
                "Invalid input: case 4 needs more memory. Also, the progress",
            ),
        ] {
            let end = "cannot be saved to a.json: the disk is full. Choose Save results to keep the designs.";
            assert_eq!(
                notice(outcome, full, stopped),
                Err(format!("{start} {end}"))
            );
        }
    }
}
