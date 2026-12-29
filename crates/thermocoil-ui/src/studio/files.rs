//! Windows file dialogs, unsaved edits, and what happens to a chosen file.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
};

use eframe::egui::{self, Context, Id, ViewportCommand};
use thermocoil_core::model::Project;
use thermocoil_core::solid::CoilSolidsOptions;
use thermocoil_io::{
    ResultsToSave, check_output_paths, is_results_file, load_project_for_editing,
    load_project_results, load_workbook_project, save_project_for_editing, save_project_results,
    write_json, write_rating_html, write_rating_workbook, write_segments_csv, write_step,
};
use thermocoil_ui::study_form::file_stem;

use super::{
    Page, Studio, rated_design,
    style::{action, icon, primary},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FileAction {
    Open,
    Save,
    ExportJson,
    ExportCsv,
    ExportHtml,
    ExportXlsx,
    /// The coil's solids for CAD.
    ExportStep,
    /// The CoolProp library.
    Library,
    /// A study setup, or a study with results.
    StudyOpen,
    StudySetup,
    StudyCsv,
    StudyJson,
    /// The file that a running study updates.
    StudyProgress,
}

impl FileAction {
    fn title(self) -> &'static str {
        match self {
            Self::Open => "Open project",
            Self::Save => "Save project",
            Self::ExportJson => "Export rating data",
            Self::ExportCsv => "Export segment table",
            Self::ExportHtml => "Export engineering report",
            Self::ExportXlsx => "Export Excel workbook",
            Self::ExportStep => "Export 3D geometry",
            Self::Library => "Select the CoolProp library",
            Self::StudyOpen => "Open study",
            Self::StudySetup => "Save study setup",
            Self::StudyCsv => "Export study table",
            Self::StudyJson => "Save study results",
            Self::StudyProgress => "Save study progress to",
        }
    }

    fn opens(self) -> bool {
        matches!(self, Self::Open | Self::Library | Self::StudyOpen)
    }

    fn filter(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Open => ("Projects and rating workbooks", &["json", "xlsx"]),
            Self::Save => ("ThermoCoil project", &["json"]),
            Self::ExportJson => ("Rating data", &["json"]),
            Self::ExportCsv | Self::StudyCsv => ("Comma-separated table", &["csv"]),
            Self::ExportHtml => ("HTML report", &["html"]),
            Self::ExportXlsx => ("Excel workbook", &["xlsx"]),
            Self::ExportStep => ("STEP model", &["step", "stp"]),
            Self::Library => ("CoolProp library", &["dll", "so", "dylib"]),
            Self::StudyOpen | Self::StudySetup | Self::StudyJson | Self::StudyProgress => {
                ("ThermoCoil study", &["json"])
            }
        }
    }

    /// What follows the project name in a suggested file name.
    fn ending(self) -> &'static str {
        match self {
            Self::Save => ".json",
            Self::ExportJson => " rating.json",
            Self::ExportCsv => " segments.csv",
            Self::ExportHtml => " report.html",
            Self::ExportXlsx => " rating.xlsx",
            Self::ExportStep => " coil.step",
            Self::StudySetup => " study setup.json",
            Self::StudyCsv => " study.csv",
            Self::StudyJson => " study.json",
            Self::StudyProgress => " study progress.json",
            Self::Open | Self::Library | Self::StudyOpen => "",
        }
    }
}

pub(super) struct Dialog {
    action: FileAction,
    answer: Receiver<Option<PathBuf>>,
}

/// A step that replaces or closes the open project.
#[derive(Clone)]
pub(super) enum Leave {
    /// A blank round-tube or microchannel project.
    New(bool),
    Open,
    Example(fn() -> Project),
    /// A design of a study.
    Design(Box<Project>),
    Quit,
}

#[derive(Default)]
pub(super) struct Files {
    /// Opened at the start of the next frame, which holds the window handle.
    request: Option<FileAction>,
    dialog: Option<Dialog>,
    leaving: Option<Leave>,
    after_save: Option<Leave>,
    quitting: bool,
    problem: Option<(&'static str, String)>,
}

impl Files {
    pub(super) fn busy(&self) -> bool {
        self.request.is_some() || self.dialog.is_some()
    }

    pub(super) fn modal_open(&self) -> bool {
        self.leaving.is_some() || self.problem.is_some()
    }

    pub(super) fn ask(&mut self, action: FileAction) {
        if !self.busy() {
            self.request = Some(action);
        }
    }
}

pub(super) fn is_workbook(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("xlsx"))
}

/// The version that made a saved result, unless it is this one.
pub(super) fn earlier_version(version: &str) -> Option<&str> {
    (version != env!("CARGO_PKG_VERSION")).then_some(version)
}

impl Studio {
    pub(super) fn unsaved(&self) -> bool {
        !rated_design(&self.saved_project, &self.project) || self.unsaved_results()
    }

    /// Whether a project with a file has a rating or study that is not saved
    /// with it.
    fn unsaved_results(&self) -> bool {
        self.project_path.is_some() && self.results_key() != self.saved_results
    }

    /// Writes the current rating and the study beside the project file.
    fn save_results(&mut self, path: &Path) -> Result<(), String> {
        let film = self.shown_film_mode();
        let (setup, study) = self.studies.to_save(&self.project, film);
        let results = ResultsToSave {
            rating: self.current_rating(),
            study_setup: setup.as_ref(),
            study,
        };
        let saved = results.rating.is_some() || results.study.is_some();
        save_project_results(path, results)
            .map_err(|e| format!("The project was saved, but its results were not: {e}"))?;
        self.saved_results = self.results_key();
        self.status = if saved {
            format!("Saved {} with its results", path.display())
        } else {
            format!("Saved {}", path.display())
        };
        Ok(())
    }

    /// Restores the rating and study saved beside a project that just opened,
    /// and says so.
    fn open_results(&mut self, path: &Path) {
        let opened = format!("Opened {}", path.display());
        let results = match load_project_results(path) {
            Ok(Some(results)) => results,
            Ok(None) => return self.say_opened(&opened),
            Err(error) => {
                self.say_opened(&format!(
                    "{opened}. Its saved results could not be read: {error}"
                ));
                self.failed = true;
                return;
            }
        };
        let mut parts = vec![];
        let mut stale = false;
        let mut earlier = None;
        if let Some(rating) = results.rating {
            if rated_design(&rating.inputs, &self.project) {
                earlier = earlier_version(rating.software_version);
                self.keep_rated_models();
                self.rating = Some(rating);
                self.page = Page::Results;
                parts.push("rating");
            } else {
                stale = true;
            }
        }
        if results.study.is_some() {
            parts.push("Design Discovery study");
        }
        self.studies
            .restore(results.study_setup, results.study, &self.project);
        self.saved_results = self.results_key();
        let mut status = match parts.as_slice() {
            [] => opened,
            parts => format!("{opened} with its {}", parts.join(" and ")),
        };
        if stale {
            status.push_str(
                ". The saved rating is of other inputs, so it was not restored. Run the project again",
            );
        }
        if let Some(version) = earlier {
            status.push_str(&format!(
                ". The rating was made with version {version}, and results can differ. Run the project again to update it"
            ));
        }
        status.push('.');
        self.say_opened(&status);
    }

    /// Saves to the project's file, or asks for one.
    pub(super) fn save(&mut self, ctx: &Context) -> bool {
        match self.project_path.clone().filter(|path| !is_workbook(path)) {
            Some(path) => self.finish(FileAction::Save, &path, ctx),
            None => {
                self.files.ask(FileAction::Save);
                false
            }
        }
    }

    /// Takes a step that replaces the project, after asking about unsaved edits.
    pub(super) fn leave(&mut self, step: Leave, ctx: &Context) {
        if self.unsaved() {
            self.files.leaving = Some(step);
        } else {
            self.proceed(step, ctx);
        }
    }

    fn proceed(&mut self, step: Leave, ctx: &Context) {
        match step {
            Leave::New(microchannel) => {
                self.replace_project(Project::blank(microchannel), None);
                self.status = "Enter coil dimensions and operating conditions.".into();
                self.failed = false;
            }
            Leave::Open => self.files.ask(FileAction::Open),
            Leave::Example(make) => self.open_example(make()),
            Leave::Design(project) => self.open_design(*project),
            Leave::Quit => {
                self.files.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    /// Opens requested dialogs and handles their answers.
    pub(super) fn poll_files(&mut self, ctx: &Context, frame: &eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.files.quitting && self.unsaved() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if !self.files.busy() {
                self.files.leaving = Some(Leave::Quit);
            }
        }
        if let Some(action) = self.files.request.take() {
            self.open_dialog(action, ctx, frame);
        }
        let Some(dialog) = &self.files.dialog else {
            return;
        };
        let (action, path) = match dialog.answer.try_recv() {
            Ok(path) => (dialog.action, path),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => (dialog.action, None),
        };
        self.files.dialog = None;
        let next = self.files.after_save.take();
        if let Some(path) = path
            && self.finish(action, &path, ctx)
            && action == FileAction::Save
            && let Some(step) = next
        {
            self.proceed(step, ctx);
        }
    }

    fn open_dialog(&mut self, action: FileAction, ctx: &Context, frame: &eframe::Frame) {
        let (name, extensions) = action.filter();
        let mut dialog = rfd::FileDialog::new()
            .set_title(action.title())
            .add_filter(name, extensions)
            .set_parent(frame);
        if action.opens() {
            dialog = dialog.add_filter("All files", &["*"]);
        } else {
            let file = self.project_path.as_deref();
            let stem = file.and_then(Path::file_stem).map_or_else(
                || file_stem(&self.project.name),
                |stem| {
                    let stem = stem.to_string_lossy();
                    stem.strip_suffix(".thermocoil").unwrap_or(&stem).to_owned()
                },
            );
            dialog = dialog.set_file_name(format!("{stem}{}", action.ending()));
            if let Some(folder) = file.and_then(Path::parent).filter(|p| p.is_dir()) {
                dialog = dialog.set_directory(folder);
            }
        }
        // The dialog runs on its own thread, so the window keeps drawing.
        let (send, answer) = mpsc::sync_channel(1);
        let repaint = ctx.clone();
        let worker = std::thread::Builder::new()
            .name("file-dialog".into())
            .spawn(move || {
                let path = if action.opens() {
                    dialog.pick_file()
                } else {
                    dialog.save_file()
                };
                let _ = send.send(path);
                repaint.request_repaint();
            });
        match worker {
            Ok(_) => self.files.dialog = Some(Dialog { action, answer }),
            Err(error) => self.files.problem = Some((action.title(), error.to_string())),
        }
    }

    /// Carries out an action on a file and reports a failure in a dialog.
    pub(super) fn finish(&mut self, action: FileAction, path: &Path, ctx: &Context) -> bool {
        match self.file_operation(action, path, ctx) {
            Ok(()) => true,
            Err(message) => {
                self.files.problem = Some((action.title(), message));
                false
            }
        }
    }

    fn file_operation(
        &mut self,
        action: FileAction,
        path: &Path,
        ctx: &Context,
    ) -> Result<(), String> {
        match action {
            FileAction::Open => {
                if is_results_file(path) {
                    return Err(
                        "This file holds the results of a project. Open the project file beside it."
                            .into(),
                    );
                }
                let project = if is_workbook(path) {
                    load_workbook_project(path)
                } else {
                    load_project_for_editing(path)
                }
                .map_err(|e| e.to_string())?;
                self.replace_project(project, Some(path.to_path_buf()));
                if is_workbook(path) {
                    // A workbook is written from a rating of its project.
                    self.keep_rated_models();
                    self.say_opened(&format!("Opened {}", path.display()));
                } else {
                    self.open_results(path);
                }
                return Ok(());
            }
            FileAction::Save => {
                if is_workbook(path) {
                    return Err(
                        "Save the project as JSON. Use Export for an Excel workbook.".into(),
                    );
                }
                if let Some(source) = self.project_path.as_deref().filter(|p| is_workbook(p)) {
                    check_output_paths(Some(source), &[path]).map_err(|e| e.to_string())?;
                }
                if is_results_file(path) {
                    return Err(
                        "This name is kept for the results of a project. Choose another.".into(),
                    );
                }
                save_project_for_editing(path, &self.project).map_err(|e| e.to_string())?;
                self.project_path = Some(path.to_path_buf());
                self.saved_project = self.project.clone();
                self.save_results(path)?;
            }
            FileAction::Library => self.set_library(path.to_string_lossy().into_owned()),
            FileAction::StudyOpen => self.studies.open(path, &self.project)?,
            FileAction::StudySetup
            | FileAction::StudyCsv
            | FileAction::StudyJson
            | FileAction::StudyProgress => {
                check_output_paths(self.project_path.as_deref(), &[path])
                    .map_err(|e| e.to_string())?;
                let film = self.shown_film_mode();
                self.studies.save(action, path, &self.project, film)?;
                if action != FileAction::StudyProgress {
                    self.status = format!("Saved {}", path.display());
                }
            }
            FileAction::ExportJson
            | FileAction::ExportCsv
            | FileAction::ExportHtml
            | FileAction::ExportXlsx => return self.export(action, path, ctx),
            FileAction::ExportStep => return self.export_step(path, ctx),
        }
        self.failed = false;
        Ok(())
    }

    /// Writes the coil's solids on a thread of its own: a large coil has
    /// hundreds of tubes and bends.
    fn export_step(&mut self, path: &Path, ctx: &Context) -> Result<(), String> {
        if self.working() {
            return Err("Wait for the running rating, export or study to finish.".into());
        }
        check_output_paths(self.project_path.as_deref(), &[path]).map_err(|e| e.to_string())?;
        let project = self.project.clone();
        let options = CoilSolidsOptions {
            return_bends: self.step_bends,
            tube_extension_m: None,
        };
        let path = path.to_path_buf();
        let ctx = ctx.clone();
        let (send, received) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("step-export".into())
            .spawn(move || {
                let result = write_step(&path, &project, options)
                    .map_err(|e| format!("The 3D geometry could not be exported: {e}"))
                    .and_then(|s| {
                        // Shown as an error: the file is saved, but a coil
                        // cannot be built that way.
                        if let Some(note) = s.clash_note() {
                            return Err(format!("Saved {}, but {note}.", path.display()));
                        }
                        let mut message = format!(
                            "Saved {}: {} fin pack {}, {} tubes, {} return bends",
                            path.display(),
                            s.fin_packs,
                            if s.fin_packs == 1 { "body" } else { "bodies" },
                            s.tubes,
                            s.return_bends
                        );
                        if s.y_joints > 0 {
                            message.push_str(&format!(", {} Y-joints", s.y_joints));
                        }
                        if s.skipped_bends > 0 {
                            message.push_str(&format!(
                                ". {} bends were left out: those passes run the same way along the tubes",
                                s.skipped_bends
                            ));
                        }
                        Ok(message)
                    });
                let _ = send.send(result);
                ctx.request_repaint();
            })
            .map_err(|e| format!("Cannot start export thread: {e}"))?;
        self.export_finished = Some(received);
        self.status = "Exporting 3D geometry…".into();
        self.failed = false;
        Ok(())
    }

    fn export(&mut self, action: FileAction, path: &Path, ctx: &Context) -> Result<(), String> {
        self.current_rating()
            .ok_or("Run the current project before exporting.")?;
        check_output_paths(self.project_path.as_deref(), &[path]).map_err(|e| e.to_string())?;
        let rating = Arc::clone(self.rating.as_ref().expect("current rating"));
        let path = path.to_path_buf();
        let ctx = ctx.clone();
        let (send, received) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("rating-export".into())
            .spawn(move || {
                let result = match action {
                    FileAction::ExportJson => write_json(&path, rating.as_ref()),
                    FileAction::ExportCsv => write_segments_csv(&path, &rating),
                    FileAction::ExportHtml => write_rating_html(&path, &rating),
                    FileAction::ExportXlsx => write_rating_workbook(&path, &rating),
                    _ => unreachable!("not an export"),
                };
                let _ = send.send(
                    result
                        .map(|()| format!("Saved {}", path.display()))
                        .map_err(|e| e.to_string()),
                );
                ctx.request_repaint();
            })
            .map_err(|e| format!("Cannot start export thread: {e}"))?;
        self.export_finished = Some(received);
        self.status = format!("{}…", action.title());
        self.failed = false;
        Ok(())
    }

    /// The unsaved-edits question and file errors.
    pub(super) fn file_modals(&mut self, ctx: &Context) {
        if let Some((title, message)) = &self.files.problem {
            let dialog = egui::Modal::new(Id::new("file-problem")).show(ctx, |ui| {
                ui.set_width(430.0);
                ui.heading(*title);
                ui.label(message);
                ui.add_space(8.0);
                let close = primary(ui, "", "Close");
                ui.add(close).clicked()
            });
            if dialog.inner || dialog.should_close() {
                self.files.problem = None;
            }
            return;
        }
        let Some(step) = self.files.leaving.clone() else {
            return;
        };
        #[derive(Clone, Copy)]
        enum Answer {
            Save,
            Discard,
            Keep,
        }
        let dialog = egui::Modal::new(Id::new("unsaved-edits")).show(ctx, |ui| {
            ui.set_width(430.0);
            ui.heading("Save your changes?");
            let what = if rated_design(&self.saved_project, &self.project) {
                "results"
            } else {
                "changes"
            };
            ui.label(format!(
                "“{}” has {what} that are not saved.",
                self.project.name
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let save = primary(ui, icon::SAVE, "Save");
                let discard = action(ui, "", "Don't save");
                let keep = action(ui, "", "Cancel");
                if ui.add(save).clicked() {
                    Some(Answer::Save)
                } else if ui.add(discard).clicked() {
                    Some(Answer::Discard)
                } else if ui.add(keep).clicked() {
                    Some(Answer::Keep)
                } else {
                    None
                }
            })
            .inner
        });
        let answer = dialog
            .inner
            .or_else(|| dialog.should_close().then_some(Answer::Keep));
        match answer {
            None => return,
            Some(Answer::Keep) => {}
            Some(Answer::Discard) => self.proceed(step, ctx),
            Some(Answer::Save) => {
                if self.save(ctx) {
                    self.proceed(step, ctx);
                } else if self.files.busy() {
                    self.files.after_save = Some(step);
                }
            }
        }
        self.files.leaving = None;
        ctx.request_repaint();
    }
}
