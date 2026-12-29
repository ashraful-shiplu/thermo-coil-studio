mod about;
mod cabinet;
mod fan;
mod files;
mod flat;
mod layout;
mod rows;
mod segments;
mod shape;
mod startup;
mod studies;
mod style;

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::Duration,
};

use eframe::egui::{
    self, Align, Context, Frame, Key, Layout, Margin, Panel, RichText, ScrollArea, TextEdit, Ui,
};
use thermocoil_core::{
    Error,
    application::{Application, CoilFamily, Duty},
    correlation::REGISTRY,
    geometry::{
        Arrangement, EnhancedFinProfile, FinCut, FinSlits, Herringbone, InnerGrooves, Material,
        PlateFin, RoundDerived, RoundEnvelope, RoundTube,
    },
    model::{
        AirBackend, AirProperties, AirsideModel, Applicability, FluidBackend, FluidInput,
        HumidityInput, Project, RatingModel, WetMassTransfer,
    },
    units::{EnthalpyJKg, LengthM, MassFlowKgS, TemperatureK},
};
use thermocoil_io::{coolprop_path, materials::Catalog};
use thermocoil_properties::{CoolProp, IdealMoistAir, providers_for};
use thermocoil_solver::{
    Control, Progress, Rating, SolverStatus, rate,
    selection::{self, AirFilm, AirFilmMode, Fix, Selection},
};

use crate::viewport::{self, Plot, View};
use files::{FileAction, Leave, is_workbook};
use style::{
    accent, action, app_mark, bar_button, card, choice, colors, data, error_color, hint, icon,
    icon_button, integer, length, metrics, muted, nav_item, number, page_title, palette, pressure,
    primary, section, segmented, strong, temperature, text, warning_color,
};

/// Said when a project opens with models that automatic selection would change.
const KEEPS_MODELS: &str = "This project keeps its own models. If you change the coil, you can select models automatically in Simulation setup.";
/// Shown where a dimension or the airflow is entered and the film stays.
const FIXED_FILM: &str = "The air film is a fixed value, so it does not follow the dimensions or the airflow. To have it calculated, choose Correlation under Air film in Simulation setup.";
/// Shown with that value in Simulation setup.
const FIXED_FILM_SETUP: &str = "This is a fixed value. It does not follow the dimensions or the airflow. Choose Correlation to have the film calculated.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Geometry,
    Circuitry,
    Fluid,
    Air,
    Solver,
    Materials,
    Correlations,
    Results,
    Studies,
    About,
}

impl Page {
    const GROUPS: [(&'static str, &'static [Self]); 3] = [
        (
            "Design",
            &[
                Self::Geometry,
                Self::Circuitry,
                Self::Fluid,
                Self::Air,
                Self::Materials,
            ],
        ),
        ("Analysis", &[Self::Solver, Self::Results, Self::Studies]),
        ("Reference", &[Self::Correlations, Self::About]),
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Geometry => "Geometry",
            Self::Circuitry => "Circuitry",
            Self::Fluid => "Tube fluid",
            Self::Air => "Airside",
            Self::Solver => "Simulation setup",
            Self::Materials => "Materials",
            Self::Correlations => "Correlations",
            Self::Results => "Results",
            Self::Studies => "Design Discovery",
            Self::About => "About",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Geometry => icon::GEOMETRY,
            Self::Circuitry => icon::CIRCUITRY,
            Self::Fluid => icon::FLUID,
            Self::Air => icon::AIR,
            Self::Solver => icon::SOLVER,
            Self::Materials => icon::MATERIALS,
            Self::Correlations => icon::CORRELATIONS,
            Self::Results => icon::RESULTS,
            Self::Studies => icon::STUDIES,
            Self::About => icon::ABOUT,
        }
    }

    /// Whether the page fills the window beside the sidebar.
    fn is_reference(self) -> bool {
        matches!(self, Self::Correlations | Self::About)
    }
}

/// What the Results page draws.
#[derive(Clone, Copy, PartialEq)]
enum ResultView {
    Profile(Plot),
    Overlay,
    Airflow,
}

struct Job {
    finished: Receiver<Result<Rating, Error>>,
    done: Arc<AtomicUsize>,
    total: Arc<AtomicUsize>,
    /// Circuit flow-balancing trial, or zero for the recorded rating.
    trial: Arc<AtomicUsize>,
    cancel: Arc<AtomicBool>,
}

pub struct Studio {
    project: Project,
    saved_project: Project,
    startup: startup::Startup,
    files: files::Files,
    project_path: Option<PathBuf>,
    rating: Option<Arc<Rating>>,
    /// The results as last saved or opened: see [`Studio::results_key`].
    saved_results: (usize, u64),
    /// Whether the STEP export draws return bends.
    step_bends: bool,
    job: Option<Job>,
    export_finished: Option<Receiver<Result<String, String>>>,
    page: Page,
    view: View,
    geometry_3d: bool,
    results_3d: bool,
    results_airflow: bool,
    viewer: crate::viewport3d::Viewer,
    profile_tube: Option<thermocoil_core::scene::TubeId>,
    plot: Plot,
    dark: bool,
    status: String,
    failed: bool,
    library_path: String,
    fluid_names: Vec<String>,
    catalog_path: PathBuf,
    catalog: Option<Catalog>,
    materials: Vec<Material>,
    layout_editor: layout::Editor,
    flat_editor: flat::Editor,
    row_editor: rows::Editor,
    result_circuit: u32,
    /// The coil segment whose cells the result chart draws.
    result_segment: u32,
    /// The segment whose core Geometry and Circuitry edit: 0, or 1 for a
    /// second segment with a core of its own.
    editing_segment: usize,
    /// Whether the flat-tube geometry view shows where the segments stand.
    flat_segments: bool,
    studies: studies::Workbench,
    correlation_search: String,
    /// The coil family and duty chosen by the engineer.
    application: Application,
    air_film_mode: AirFilmMode,
    /// Whether the selector owns the rating and airside models.
    automatic_models: bool,
    selection: Option<Selection>,
}

impl Studio {
    pub fn new(creation: &eframe::CreationContext<'_>) -> Self {
        Self::with_catalog(creation, catalog_path())
    }

    /// The app with the material catalog at `catalog_path`.
    fn with_catalog(creation: &eframe::CreationContext<'_>, catalog_path: PathBuf) -> Self {
        style::install_fonts(&creation.egui_ctx);
        style::theme(&creation.egui_ctx, false);
        let catalog = open_catalog(&catalog_path);
        let (catalog, materials, status, failed) = match catalog {
            Ok(c) => match c.list() {
                Ok(rows) => (
                    Some(c),
                    rows,
                    "Enter coil dimensions and operating conditions to start a rating.".into(),
                    false,
                ),
                Err(error) => (None, vec![], error.to_string(), true),
            },
            Err(error) => (None, vec![], error, true),
        };
        let project = Project::blank(false);
        let mut studio = Self {
            application: Application::of_model(project.setup.model),
            air_film_mode: AirFilmMode::Automatic,
            automatic_models: true,
            selection: None,
            saved_project: project.clone(),
            project: project.clone(),
            startup: startup::Startup::new(creation),
            files: files::Files::default(),
            project_path: None,
            rating: None,
            saved_results: (0, 0),
            step_bends: true,
            job: None,
            export_finished: None,
            page: Page::Geometry,
            view: View::Isometric,
            geometry_3d: false,
            results_3d: false,
            results_airflow: false,
            viewer: crate::viewport3d::Viewer::new(creation.wgpu_render_state.as_ref()),
            profile_tube: None,
            plot: Plot::Temperature,
            dark: false,
            status,
            failed,
            library_path: coolprop_path(None)
                .map_or_else(String::new, |p| p.to_string_lossy().into_owned()),
            fluid_names: vec![],
            catalog_path,
            catalog,
            materials,
            layout_editor: layout::Editor::default(),
            flat_editor: flat::Editor::default(),
            row_editor: rows::Editor::default(),
            result_circuit: 0,
            result_segment: 0,
            editing_segment: 0,
            flat_segments: false,
            studies: studies::Workbench::default(),
            correlation_search: String::new(),
        };
        studio.replace_project(project, None);
        studio
    }

    fn current_rating(&self) -> Option<&Rating> {
        self.rating
            .as_deref()
            .filter(|r| rated_design(&r.inputs, &self.project))
    }

    /// Whether a rating, export or study is running.
    fn working(&self) -> bool {
        self.job.is_some() || self.export_finished.is_some() || self.studies.busy()
    }

    fn replace_project(&mut self, project: Project, path: Option<PathBuf>) {
        self.show_project(project);
        self.project_path = path;
        self.saved_project = self.project.clone();
        self.studies.reset();
        self.saved_results = self.results_key();
    }

    /// Opens an included example as its file describes it.
    fn open_example(&mut self, mut project: Project) {
        let (application, mode) = (
            Application::of_model(project.setup.model),
            film_mode(&project),
        );
        if selection::agrees_with(&project, application, mode, &IdealMoistAir) {
            // Automatic selection writes the film of a wet coil as a number
            // where the file names its correlation.
            selection::configure(&mut project, application, mode, &IdealMoistAir);
        }
        self.replace_project(project, None);
        self.say_opened("Example loaded.");
    }

    /// Says in the status bar what was opened, and whether it keeps models of
    /// its own.
    fn say_opened(&mut self, what: &str) {
        self.status = if self.automatic_models {
            what.into()
        } else {
            format!("{}. {KEEPS_MODELS}", what.trim_end_matches('.'))
        };
        self.failed = false;
    }

    /// Identifies the current rating and study results, so that the app can
    /// tell whether they were saved with the project.
    fn results_key(&self) -> (usize, u64) {
        let rating = self
            .current_rating()
            .map_or(0, |rating| std::ptr::from_ref(rating).addr());
        (rating, self.studies.revision())
    }

    /// Opens a design that a study rated as an unsaved project.
    fn open_design(&mut self, project: Project) {
        self.show_project(project);
        self.keep_rated_models();
        self.project_path = None;
        self.say_opened("Study design opened. Save it as a new project.");
    }

    /// Keeps the models of a project that they have rated already, where
    /// automatic selection would choose the same ones but refuse the rating.
    fn keep_rated_models(&mut self) {
        let refuses = self.selection.as_ref().is_some_and(|s| !s.is_ready());
        if refuses && self.project.validate_run().is_ok() {
            self.automatic_models = false;
        }
    }

    /// Shows a project as it is stored. Automatic selection goes on where it
    /// changes nothing. Any other project keeps its own models until the
    /// engineer asks for automatic selection, unless it cannot run with them.
    fn show_project(&mut self, mut project: Project) {
        // The Geometry page names what is wrong with row lengths that do not
        // make a coil.
        let _ = project.resolve_row_lengths();
        self.application = Application::of_model(project.setup.model);
        let unchanged = selection::unchanged(&project, self.application, &IdealMoistAir);
        self.automatic_models = unchanged.is_some() || project.validate_run().is_err();
        self.air_film_mode = unchanged.unwrap_or_else(|| film_mode(&project));
        self.selection = None;
        self.project = project;
        self.editing_segment = 0;
        self.auto_configure();
        self.layout_editor = layout::Editor::for_project(&self.project);
        self.flat_editor = flat::Editor::for_project(&self.project);
        self.row_editor = rows::Editor::default();
        self.result_circuit = 0;
        self.result_segment = 0;
        self.profile_tube = None;
        self.viewer.reset();
        self.rating = None;
        self.page = Page::Geometry;
    }

    fn run(&mut self, ctx: &Context) {
        if self.working() {
            return;
        }
        self.auto_configure();
        if let Some(issue) = self
            .selection
            .as_ref()
            .filter(|_| self.automatic_models)
            .and_then(|s| s.issues.first())
        {
            self.status = issue.message.clone();
            self.failed = true;
            self.page = Page::Solver;
            return;
        }
        if let Err(error) = self.project.validate_run() {
            self.refuse(&error);
            return;
        }
        let project = self.project.clone();
        let library = self.coolprop_library();
        let done = Arc::new(AtomicUsize::new(0));
        let total = Arc::new(AtomicUsize::new(0));
        let trial = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, finished) = mpsc::sync_channel(1);
        let (worker_done, worker_total, worker_cancel) =
            (Arc::clone(&done), Arc::clone(&total), Arc::clone(&cancel));
        let worker_trial = Arc::clone(&trial);
        let ctx = ctx.clone();
        let worker = std::thread::Builder::new()
            .name("dry-rating".into())
            .spawn(move || {
                let result = providers_for(&project, library.as_deref()).and_then(|providers| {
                    rate(
                        &project,
                        providers.fluid.as_ref(),
                        providers.air.as_ref(),
                        Some(Control {
                            cancelled: &worker_cancel,
                            progress: &|p| {
                                worker_trial.store(p.trial as usize, Ordering::Relaxed);
                                worker_total.store(p.total, Ordering::Relaxed);
                                worker_done.store(p.complete, Ordering::Relaxed);
                            },
                        }),
                    )
                });
                let _ = sender.send(result);
                ctx.request_repaint();
            });
        match worker {
            Ok(_) => {
                self.rating = None;
                self.viewer.clear_results();
                self.job = Some(Job {
                    finished,
                    done,
                    total,
                    trial,
                    cancel,
                });
                self.status = format!("Evaluating {}…", self.project.setup.model.label());
                self.failed = false;
            }
            Err(error) => {
                self.status = format!("Cannot start solver thread: {error}");
                self.failed = true;
            }
        }
    }

    /// Reports why the project was not rated. Models kept from a file can stop
    /// suiting a coil that was edited, so it says where to have others chosen.
    /// Not for an entry that automatic selection would stop at as well.
    fn refuse(&mut self, error: &Error) {
        let (project, application) = (&self.project, self.application);
        let mode = film_mode(project);
        let others = !self.automatic_models
            && !selection::agrees_with(project, application, mode, &IdealMoistAir)
            && (!matches!(error, Error::Input(_))
                || selection::select(project, application, mode, &IdealMoistAir).is_ready());
        let reason = error.to_string();
        self.status = if others {
            let reason = reason.trim_end_matches('.');
            format!(
                "{reason}. This project keeps its own models. You can select models automatically in Simulation setup."
            )
        } else {
            reason
        };
        self.failed = true;
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            app_mark(ui, 30.0);
            ui.add_space(2.0);
            ui.label(strong("ThermoCoil Studio", 17.0));
            ui.add_space(12.0);
            ui.spacing_mut().item_spacing.x = 2.0;
            let ready = !self.working() && !self.files.busy();
            ui.add_enabled_ui(ready, |ui| {
                if ui
                    .add(bar_button(ui, icon::ADD, "New"))
                    .on_hover_text("Ctrl+N")
                    .clicked()
                {
                    self.startup.new_open = true;
                }
                if ui
                    .add(bar_button(ui, icon::OPEN, "Open"))
                    .on_hover_text("Ctrl+O")
                    .clicked()
                {
                    self.leave(Leave::Open, ui.ctx());
                }
                if ui
                    .add(bar_button(ui, icon::SAVE, "Save"))
                    .on_hover_text("Ctrl+S")
                    .clicked()
                {
                    self.save(ui.ctx());
                }
                if ui
                    .add(bar_button(ui, icon::SAVE_AS, "Save as"))
                    .on_hover_text("Ctrl+Shift+S")
                    .clicked()
                {
                    self.files.ask(FileAction::Save);
                }
                self.example_menu(ui);
                let rated = self.current_rating().is_some();
                egui::containers::menu::MenuButton::from_button(bar_button(
                    ui,
                    icon::EXPORT,
                    "Export",
                ))
                .ui(ui, |ui| {
                    for (label, action) in [
                        ("Engineering report (HTML)", FileAction::ExportHtml),
                        ("Excel workbook (XLSX)", FileAction::ExportXlsx),
                        ("Segment table (CSV)", FileAction::ExportCsv),
                        ("Rating data (JSON)", FileAction::ExportJson),
                    ] {
                        if ui
                            .add_enabled(rated, egui::Button::new(label))
                            .on_disabled_hover_text("Run a rating first.")
                            .clicked()
                        {
                            self.files.ask(action);
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui
                        .button("3D geometry (STEP)")
                        .on_hover_text(
                            "The fin pack as one block with whole tubes through it, for CAD. \
                             Individual fins are not drawn.",
                        )
                        .clicked()
                    {
                        self.files.ask(FileAction::ExportStep);
                        ui.close();
                    }
                    ui.checkbox(&mut self.step_bends, "Draw return bends");
                });
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if let Some(job) = &self.job {
                    if ui.add(action(ui, icon::STOP, "Cancel")).clicked() {
                        job.cancel.store(true, Ordering::Relaxed);
                    }
                } else if ui
                    .add_enabled(ready, primary(ui, icon::RUN, "Run rating"))
                    .on_hover_text("Ctrl+Enter")
                    .clicked()
                {
                    self.run(ui.ctx());
                }
                if icon_button(ui, icon::SETTINGS, "Setup").clicked() {
                    self.startup.setup_open = true;
                }
                let (symbol, name) = if self.dark {
                    (icon::LIGHT, "Light mode")
                } else {
                    (icon::DARK, "Dark mode")
                };
                if icon_button(ui, symbol, name).clicked() {
                    self.dark = !self.dark;
                    style::theme(ui.ctx(), self.dark);
                }
            });
        });
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add(egui::Label::new(strong(&self.project.name, 15.0)).truncate())
                .on_hover_text(self.project_path.as_ref().map_or_else(
                    || "This project has no file yet.".to_owned(),
                    |path| path.display().to_string(),
                ));
            let (state, color) = if self.unsaved() {
                ("Unsaved changes", warning_color(self.dark))
            } else {
                let state = match self.project_path.as_deref() {
                    Some(path) if is_workbook(path) => "Workbook snapshot",
                    Some(_) => "Saved",
                    None if self.project.notes.starts_with("Illustrative") => {
                        "Illustrative example"
                    }
                    None => "New project",
                };
                (state, muted(self.dark))
            };
            ui.label(RichText::new(state).small().color(color));
        });
        ui.add_space(6.0);
        ScrollArea::vertical()
            .max_height((ui.available_height() - 26.0).max(0.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (group, pages) in Page::GROUPS {
                    ui.add_space(9.0);
                    hint(ui, group);
                    ui.add_space(2.0);
                    for &page in pages {
                        if nav_item(ui, page.icon(), page.label(), self.page == page).clicked() {
                            self.page = page;
                        }
                    }
                }
            });
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            hint(ui, format!("Version {}", env!("CARGO_PKG_VERSION")));
        });
    }

    fn inspector(&mut self, ui: &mut Ui) {
        ui.label(strong(self.page.label(), 19.0));
        ui.add_space(4.0);
        // Each page keeps its own scroll position.
        ScrollArea::vertical()
            .id_salt(self.page.label())
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Keeps fields clear of the scroll bar.
                Frame::new()
                    .inner_margin(Margin {
                        right: 10,
                        bottom: 16,
                        ..Margin::ZERO
                    })
                    .show(ui, |ui| self.inspect_page(ui));
            });
    }

    fn inspect_page(&mut self, ui: &mut Ui) {
        if self.page == Page::Studies {
            let free = self.job.is_none() && self.export_finished.is_none() && !self.files.busy();
            let (library, film) = (self.coolprop_library(), self.shown_film_mode());
            let asked = ui
                .add_enabled_ui(free, |ui| {
                    self.studies.inspect(ui, &self.project, film, library)
                })
                .inner;
            if let Some(action) = asked {
                self.files.ask(action);
            }
            return;
        }
        let free = self.job.is_none() && !self.studies.busy();
        ui.add_enabled_ui(free, |ui| match self.page {
            Page::Geometry | Page::Circuitry => {
                if segments::switch(ui, &self.project, &mut self.editing_segment) {
                    self.swap_segment();
                    self.layout_editor = layout::Editor::for_project(&self.project);
                    self.flat_editor = flat::Editor::for_project(&self.project);
                    self.row_editor = rows::Editor::default();
                    self.swap_segment();
                }
                self.swap_segment();
                if self.page == Page::Geometry {
                    self.edit_geometry(ui);
                } else if self.project.setup.model.is_microchannel() {
                    self.flat_editor.pass_inspector(ui, &mut self.project);
                } else {
                    self.layout_editor.circuit_inspector(ui, &mut self.project);
                }
                self.swap_segment();
            }
            Page::Fluid => self.edit_fluid(ui),
            Page::Air => self.edit_air(ui),
            Page::Solver => self.edit_solver(ui),
            Page::Materials => self.edit_materials(ui),
            Page::Results => self.results(ui),
            Page::Correlations | Page::Studies | Page::About => {
                unreachable!("not inspector pages")
            }
        });
        if free {
            cabinet::follow_coil(&mut self.project);
        }
    }

    /// Exchanges segment 1's core with the second segment's own core while
    /// segment 2 is edited. A second call puts them back.
    fn swap_segment(&mut self) {
        if self.editing_segment != 1 {
            return;
        }
        let Some(own) = self
            .project
            .second_segment
            .as_mut()
            .and_then(|second| second.own.as_mut())
        else {
            return;
        };
        std::mem::swap(&mut self.project.geometry, &mut own.geometry);
        std::mem::swap(&mut self.project.circuit_layout, &mut own.circuit_layout);
        std::mem::swap(&mut self.project.microchannel, &mut own.microchannel);
    }

    /// The second-segment section, or a note while segment 2 is edited.
    fn edit_segments(&mut self, ui: &mut Ui) {
        if self.editing_segment == 1 {
            section(ui, "Coil segments");
            hint(
                ui,
                "These are the core and circuits of segment 2. Select Segment 1 to change where it stands or to make it a copy again.",
            );
        } else {
            segments::inspector(ui, &mut self.project, self.dark);
        }
    }

    fn edit_geometry(&mut self, ui: &mut Ui) {
        text(ui, "Project name", &mut self.project.name, "Coil name");
        let fixed_film = self.film_stays_fixed();
        if self.project.setup.model.is_microchannel() {
            let setup = &mut self.project.setup;
            if let Some(core) = &mut self.project.microchannel
                && flat::geometry_inspector(
                    ui,
                    core,
                    &mut setup.airside_model,
                    self.application.duty == Duty::Evaporator,
                    fixed_film,
                )
            {
                // The stored film belongs to the previous fins.
                setup.air_film_w_m2k = 0.0;
                self.air_film_mode = AirFilmMode::Automatic;
            }
            shape::inspector(ui, &mut self.project, self.dark);
            self.edit_segments(ui);
            return;
        }
        section(ui, "Core envelope");
        self.row_editor.inspector(ui, &mut self.project);
        let g = &mut self.project.geometry;
        integer(ui, "Tubes per row", &mut g.tubes_per_row);
        length(ui, "Transverse pitch", &mut g.transverse_pitch_m);
        length(ui, "Longitudinal pitch", &mut g.longitudinal_pitch_m);
        choice(ui, "Arrangement")
            .selected_text(format!("{:?}", g.arrangement))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut g.arrangement, Arrangement::Inline, "Inline");
                ui.selectable_value(&mut g.arrangement, Arrangement::Staggered, "Staggered");
            });
        let mut measured = g.envelope.is_some();
        if ui
            .checkbox(&mut measured, "Specify fin-pack height and depth")
            .changed()
        {
            let (height, depth) = g.envelope_dimensions();
            g.envelope = measured.then_some(RoundEnvelope {
                height_m: LengthM(height),
                depth_m: LengthM(depth),
            });
        }
        if let Some(envelope) = &mut g.envelope {
            length(ui, "Fin-pack height", &mut envelope.height_m);
            length(ui, "Fin-pack depth", &mut envelope.depth_m);
        }
        section(ui, "Tube and fins");
        length(ui, "Tube outside diameter", &mut g.outside_diameter_m);
        let was_rateable = self.project.validate_rating().is_ok();
        let g = &mut self.project.geometry;
        if tube_bore(ui, g) && was_rateable && self.project.validate_rating().is_err() {
            // The tube model belongs to the other bore.
            self.automatic_models = true;
        }
        let g = &mut self.project.geometry;
        let mut has_fin = g.fin.is_some();
        if ui.checkbox(&mut has_fin, "Plate fins").changed() {
            g.fin = has_fin.then(|| PlateFin {
                pitch_m: LengthM(0.00254),
                thickness_m: LengthM(0.00012),
                material: Material::aluminum(),
                herringbone: None,
                enhanced: None,
                louver: None,
                slit: None,
            });
        }
        if let Some(fin) = &mut g.fin {
            length(ui, "Fin pitch", &mut fin.pitch_m);
            length(ui, "Fin thickness", &mut fin.thickness_m);
            // Supplier data remain selectable only in projects that carry them.
            let supplied = match fin.enhanced.as_ref().map(|fin| fin.profile) {
                Some(EnhancedFinProfile::Louvered) => Some("Louvered (supplier data)"),
                Some(EnhancedFinProfile::Bridge) => Some("Bridge (supplier data)"),
                None => None,
            };
            let labels = ["Plain", "Herringbone", "Louvered", "Slit (bridge)"];
            let old_profile = if supplied.is_some() {
                labels.len()
            } else if fin.slit.is_some() {
                3
            } else if fin.louver.is_some() {
                2
            } else {
                usize::from(fin.herringbone.is_some())
            };
            let mut profile = old_profile;
            choice(ui, "Fin profile")
                .selected_text(supplied.unwrap_or_else(|| labels[profile]))
                .show_ui(ui, |ui| {
                    for (index, label) in labels.into_iter().chain(supplied).enumerate() {
                        ui.selectable_value(&mut profile, index, label);
                    }
                });
            if profile != old_profile {
                fin.herringbone = (profile == 1).then(Herringbone::illustrative);
                fin.louver = (profile == 2).then_some(FinCut {
                    height_m: LengthM(0.0),
                    pitch_m: LengthM(0.0),
                });
                fin.slit = (profile == 3).then_some(FinSlits {
                    height_m: LengthM(0.0),
                    count_per_row: 1,
                    width_m: None,
                    both_sides: false,
                });
                fin.enhanced = None;
                // The stored film belongs to the previous fin, so an opened
                // project also needs a new selection.
                self.project.setup.airside_model = AirsideModel::Prescribed;
                self.project.setup.air_film_w_m2k = 0.0;
                self.air_film_mode = AirFilmMode::Automatic;
                self.automatic_models = true;
            }
            if fixed_film {
                hint(ui, FIXED_FILM);
            }
            if let Some(louver) = &mut fin.louver {
                length(ui, "Louver height", &mut louver.height_m);
                length(ui, "Louver pitch", &mut louver.pitch_m);
                hint(
                    ui,
                    "Height above the fin sheet, and the distance between louvers along the airflow. Test data cover 0.9–1.4 mm height and 1.7–3.75 mm pitch.",
                );
            }
            if let Some(slit) = &mut fin.slit
                && fin_slits(ui, slit)
                && matches!(
                    self.project.setup.airside_model,
                    AirsideModel::NasutaSlitDry | AirsideModel::WangSlitDry
                )
            {
                // The width decides between the two slit correlations.
                self.automatic_models = true;
            }
            if let Some(fin) = &mut fin.enhanced {
                number(
                    ui,
                    "Developed area per fin",
                    &mut fin.area_m2_per_fin,
                    "m²",
                    0.001,
                );
                number(
                    ui,
                    "Metal mass per fin",
                    &mut fin.mass_kg_per_fin,
                    "kg",
                    0.001,
                );
                number(ui, "Fin efficiency", &mut fin.efficiency, "", 0.01);
                let mut use_wet = fin.wet_mass_film_kg_m2s.is_some();
                if ui
                    .checkbox(&mut use_wet, "Specify wet mass coefficient")
                    .changed()
                {
                    fin.wet_mass_film_kg_m2s = use_wet.then_some(0.0);
                }
                if let Some(coefficient) = &mut fin.wet_mass_film_kg_m2s {
                    number(
                        ui,
                        "Effective wet mass coefficient",
                        coefficient,
                        "kg/(m²·s)",
                        0.001,
                    );
                }
                text(
                    ui,
                    "Airside data source",
                    &mut fin.source,
                    "Supplier and test report",
                );
            }
            if let Some(wave) = &mut fin.herringbone {
                length(ui, "Wave half-wavelength", &mut wave.half_wavelength_m);
                length(ui, "Wave peak-to-valley depth", &mut wave.peak_to_valley_m);
            }
        }
        let _ = self.project.resolve_row_lengths();
        match self.project.derive_geometry() {
            Ok(d) => {
                ui.add_space(6.0);
                let on = if self.project.rows_differ() {
                    " along the longest row"
                } else {
                    ""
                };
                hint(
                    ui,
                    format!(
                        "Straight legs {}  ·  Fin plates {}{on}",
                        d.tube_legs, d.fin_count,
                    ),
                );
                if self.project.geometry.grooves.is_some() {
                    hint(
                        ui,
                        format!(
                            "Inside area {:.2} m²  ·  {:.2} times a plain bore",
                            d.internal_area_m2, d.internal_area_ratio,
                        ),
                    );
                }
                if let Some(fpi) = d.fins_per_inch {
                    ui.label(format!("{fpi:.2} fins/in"));
                    hint(
                        ui,
                        format!(
                            "Calculated fin area {:.2} m²  ·  fin mass {:.2} kg",
                            d.secondary_area_m2, d.fin_mass_kg,
                        ),
                    );
                }
            }
            Err(_) if self.project.geometry.finned_length_m.0 == 0.0 => {
                ui.label("Enter the finned length and tube dimensions.");
            }
            Err(error) => {
                ui.colored_label(error_color(self.dark), error.to_string());
            }
        }
        shape::inspector(ui, &mut self.project, self.dark);
        self.edit_segments(ui);
    }

    fn edit_fluid(&mut self, ui: &mut Ui) {
        let boiling = self.project.setup.model.boiling_fluid();
        let evaporating = boiling.is_some();
        let evaporator = self.project.setup.model.evaporator_fluid().is_some();
        let two_phase = self.project.setup.model.condenser_fluid().is_some()
            || self
                .project
                .setup
                .model
                .microchannel_phase_fluid()
                .is_some()
            || evaporating
            || evaporator
            || self.project.setup.model == RatingModel::DryR134aCondensation;
        let fluid = &mut self.project.fluid;
        let old_backend = fluid.backend;
        choice(ui, "Provider")
            .selected_text(fluid_backend(fluid.backend))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut fluid.backend, FluidBackend::CoolProp, "CoolProp HEOS");
                ui.selectable_value(
                    &mut fluid.backend,
                    FluidBackend::WaterTable,
                    "HEOS liquid-water table",
                );
                ui.selectable_value(
                    &mut fluid.backend,
                    FluidBackend::R134aSaturationTable,
                    "HEOS R134a saturation table",
                );
                ui.selectable_value(
                    &mut fluid.backend,
                    FluidBackend::R134aCondenserTable,
                    "HEOS R134a phase-resolved table",
                );
                ui.selectable_value(
                    &mut fluid.backend,
                    FluidBackend::R134aEvaporatorTable,
                    "HEOS R134a low-pressure vapor table",
                );
                ui.selectable_value(
                    &mut fluid.backend,
                    FluidBackend::R32CondenserTable,
                    fluid_backend(FluidBackend::R32CondenserTable),
                );
                ui.selectable_value(
                    &mut fluid.backend,
                    FluidBackend::R410aCondenserTable,
                    fluid_backend(FluidBackend::R410aCondenserTable),
                );
            });
        if old_backend != fluid.backend
            && let Some(name) = embedded_fluid_name(fluid.backend)
        {
            fluid.name = name.into();
        }
        text(ui, "Refrigerant or liquid", &mut fluid.name, "R410A");
        if fluid.backend == FluidBackend::CoolProp && !self.fluid_names.is_empty() {
            choice(ui, "CoolProp fluids")
                .selected_text("Choose a fluid")
                .show_ui(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(260.0)
                        .show(ui, |ui| {
                            for name in &self.fluid_names {
                                ui.selectable_value(&mut fluid.name, name.clone(), name);
                            }
                        });
                });
        }
        number(
            ui,
            "Total fluid mass flow",
            &mut fluid.mass_flow_kg_s.0,
            "kg/s",
            0.001,
        );
        hint(
            ui,
            "The supply header flow. Parallel circuits share it, split so that \
                 every circuit ends at the same outlet pressure.",
        );
        let p = match fluid.state {
            FluidInput::Pt { pressure_pa, .. }
            | FluidInput::Ph { pressure_pa, .. }
            | FluidInput::Ps { pressure_pa, .. }
            | FluidInput::Pq { pressure_pa, .. } => pressure_pa,
        };
        choice(ui, "Inlet state")
            .selected_text(match fluid.state {
                FluidInput::Pt { .. } => "Pressure + temperature",
                FluidInput::Ph { .. } => "Pressure + enthalpy",
                FluidInput::Ps { .. } => "Pressure + entropy",
                FluidInput::Pq { .. } => "Pressure + quality",
            })
            .show_ui(ui, |ui| {
                if (!evaporating || matches!(fluid.state, FluidInput::Pt { .. }))
                    && ui
                        .selectable_label(
                            matches!(fluid.state, FluidInput::Pt { .. }),
                            "Pressure + temperature",
                        )
                        .clicked()
                {
                    fluid.state = FluidInput::Pt {
                        pressure_pa: p,
                        temperature_k: TemperatureK(333.15),
                    };
                }
                if ui
                    .selectable_label(
                        matches!(fluid.state, FluidInput::Ph { .. }),
                        "Pressure + enthalpy",
                    )
                    .clicked()
                {
                    fluid.state = FluidInput::Ph {
                        pressure_pa: p,
                        enthalpy_j_kg: EnthalpyJKg(250_000.0),
                    };
                }
                if (!(evaporating || evaporator) || matches!(fluid.state, FluidInput::Ps { .. }))
                    && ui
                        .selectable_label(
                            matches!(fluid.state, FluidInput::Ps { .. }),
                            "Pressure + entropy",
                        )
                        .clicked()
                {
                    fluid.state = FluidInput::Ps {
                        pressure_pa: p,
                        entropy_j_kgk: 830.0,
                    };
                }
                if (two_phase || fluid.backend == FluidBackend::CoolProp)
                    && !matches!(fluid.state, FluidInput::Pq { .. })
                    && ui.selectable_label(false, "Pressure + quality").clicked()
                {
                    fluid.state = FluidInput::Pq {
                        pressure_pa: p,
                        molar_quality: if evaporating {
                            0.16
                        } else if evaporator {
                            0.65
                        } else {
                            0.90
                        },
                    };
                }
            });
        match &mut fluid.state {
            FluidInput::Pt {
                pressure_pa,
                temperature_k,
            } => {
                pressure(ui, pressure_pa);
                temperature(ui, "Inlet temperature", temperature_k);
            }
            FluidInput::Ph {
                pressure_pa,
                enthalpy_j_kg,
            } => {
                pressure(ui, pressure_pa);
                number(ui, "Specific enthalpy", &mut enthalpy_j_kg.0, "J/kg", 100.0);
            }
            FluidInput::Ps {
                pressure_pa,
                entropy_j_kgk,
            } => {
                pressure(ui, pressure_pa);
                number(ui, "Specific entropy", entropy_j_kgk, "J/(kg·K)", 1.0);
            }
            FluidInput::Pq {
                pressure_pa,
                molar_quality,
            } => {
                pressure(ui, pressure_pa);
                let fluid_name = fluid.name.trim();
                let mixture = fluid.backend == FluidBackend::CoolProp
                    && (fluid_name.contains('[')
                        || fluid_name.to_ascii_lowercase().ends_with(".mix"));
                let quality_label = if mixture {
                    "Molar vapor quality"
                } else {
                    "Vapor mass quality"
                };
                number(ui, quality_label, molar_quality, "", 0.01);
            }
        }
        if evaporating {
            let range = if boiling == Some(thermocoil_core::model::CondenserFluid::R134a) {
                "350–600 kPa absolute"
            } else {
                "900–1200 kPa absolute"
            };
            ui.label(format!(
                "Saturated boiling · {range} · vapor quality 0.05–0.60"
            ));
        }
        if fluid.backend == FluidBackend::CoolProp {
            section(ui, "CoolProp connection");
            self.library_input(ui);
            if ui.button("Load refrigerant catalog").clicked() {
                let list = self
                    .coolprop_library()
                    .ok_or_else(|| {
                        thermocoil_core::Error::Property(
                            "Select a Windows x64 CoolProp DLL.".into(),
                        )
                    })
                    .and_then(|path| CoolProp::open(&path))
                    .and_then(|provider| {
                        let mut names = provider.fluids()?;
                        names.extend(provider.predefined_mixtures()?);
                        names.sort_unstable_by_key(|name| name.to_ascii_lowercase());
                        Ok(names)
                    });
                match list {
                    Ok(fluids) => {
                        self.status = format!("CoolProp reported {} fluids.", fluids.len());
                        self.fluid_names = fluids;
                        self.failed = false;
                    }
                    Err(error) => {
                        self.status = error.to_string();
                        self.fluid_names.clear();
                        self.failed = true;
                    }
                }
            }
            if ui.button("Create blend").clicked() {
                self.startup.open_blend();
            }
            self.fluid_probe_controls(ui);
        } else {
            hint(
                ui,
                match fluid.backend {
                    FluidBackend::R134aSaturationTable => "Saturation table · 350–1400 kPa abs",
                    FluidBackend::R134aCondenserTable => {
                        "600–1400 kPa abs · ≤60 K superheat · ≤30 K subcooling"
                    }
                    FluidBackend::R134aEvaporatorTable => {
                        "350–600 kPa abs · saturation and ≤60 K superheat"
                    }
                    FluidBackend::R32CondenserTable | FluidBackend::R410aCondenserTable => {
                        "2000–3000 kPa abs · ≤60 K superheat · ≤30 K subcooling"
                    }
                    _ => "Table domain 278–363 K · 100–500 kPa abs",
                },
            );
        }
    }

    fn coolprop_library(&self) -> Option<PathBuf> {
        let path = self.library_path.trim().trim_matches('"').trim();
        coolprop_path((!path.is_empty()).then(|| PathBuf::from(path)))
    }

    fn library_input(&mut self, ui: &mut Ui) {
        let before = self.library_path.clone();
        text(
            ui,
            "CoolProp library",
            &mut self.library_path,
            "libCoolProp.dll",
        );
        if self.library_path != before {
            self.library_changed();
        }
        let browse = action(ui, icon::OPEN, "Browse");
        if ui.add(browse).clicked() {
            self.files.ask(FileAction::Library);
        }
    }

    fn set_library(&mut self, path: String) {
        self.library_path = path;
        self.library_changed();
    }

    fn library_changed(&mut self) {
        self.fluid_names.clear();
        if self.project.fluid.backend == FluidBackend::CoolProp
            || self.project.air.backend == AirBackend::CoolProp
        {
            self.rating = None;
        }
    }

    fn edit_air(&mut self, ui: &mut Ui) {
        let fixed_film = self.film_stays_fixed();
        let air = &mut self.project.air;
        choice(ui, "Provider")
            .selected_text(air_backend(air.backend))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut air.backend, AirBackend::CoolProp, "CoolProp humid air");
                ui.selectable_value(
                    &mut air.backend,
                    AirBackend::IdealMoistAir,
                    "ASHRAE ideal humid air",
                );
            });
        temperature(ui, "Dry-bulb temperature", &mut air.dry_bulb_k);
        pressure(ui, &mut air.pressure_pa);
        if self.project.fan_system.is_none() {
            let mut volumetric = air.volume_flow_m3_s.is_some();
            section(ui, "Airflow");
            segmented(
                ui,
                &mut volumetric,
                &[(true, "Volume flow"), (false, "Dry-air mass flow")],
            );
            if volumetric != air.volume_flow_m3_s.is_some() {
                // Switch inputs while keeping the same airflow at the inlet state.
                let inlet = IdealMoistAir
                    .at_temperature(air.pressure_pa, air.dry_bulb_k, air.humidity)
                    .ok();
                air.volume_flow_m3_s = volumetric.then(|| {
                    inlet.map_or(0.0, |state| {
                        air.dry_air_mass_flow_kg_s.0 * state.volume_m3_kgda
                    })
                });
            }
            if let Some(volume) = &mut air.volume_flow_m3_s {
                number(ui, "Air volume flow", volume, "m³/s", 0.001);
            } else {
                number(
                    ui,
                    "Dry-air mass flow",
                    &mut air.dry_air_mass_flow_kg_s.0,
                    "kg/s",
                    0.001,
                );
            }
        }
        if fixed_film {
            hint(ui, FIXED_FILM);
        }
        let kind = match air.humidity {
            HumidityInput::RelativeHumidity(_) => "Relative humidity",
            HumidityInput::HumidityRatio(_) => "Humidity ratio",
            HumidityInput::DewPointK(_) => "Dew point",
            HumidityInput::WetBulbK(_) => "Wet bulb",
        };
        choice(ui, "Moisture input")
            .selected_text(kind)
            .show_ui(ui, |ui| {
                for (label, input) in [
                    ("Relative humidity", HumidityInput::RelativeHumidity(0.4)),
                    ("Humidity ratio", HumidityInput::HumidityRatio(0.007)),
                    ("Dew point", HumidityInput::DewPointK(TemperatureK(283.15))),
                    ("Wet bulb", HumidityInput::WetBulbK(TemperatureK(288.15))),
                ] {
                    ui.add_enabled_ui(
                        label != "Wet bulb" || air.backend == AirBackend::CoolProp,
                        |ui| {
                            if ui.selectable_label(kind == label, label).clicked() {
                                air.humidity = input;
                            }
                        },
                    );
                }
            });
        match &mut air.humidity {
            HumidityInput::RelativeHumidity(value) => {
                let mut percent = *value * 100.0;
                if number(ui, "Relative humidity", &mut percent, "%", 0.1) {
                    *value = percent / 100.0;
                }
            }
            HumidityInput::HumidityRatio(value) => {
                number(ui, "Humidity ratio", value, "kg/kg dry air", 0.0001);
            }
            HumidityInput::DewPointK(t) => temperature(ui, "Dew-point temperature", t),
            HumidityInput::WetBulbK(t) => temperature(ui, "Wet-bulb temperature", t),
        }
        if self.project.fan_system.is_none()
            && let Ok(inlet) =
                IdealMoistAir.at_temperature(air.pressure_pa, air.dry_bulb_k, air.humidity)
            && inlet.volume_m3_kgda > 0.0
        {
            let density = (1.0 + inlet.humidity_ratio_kg_kgda) / inlet.volume_m3_kgda;
            match air.volume_flow_m3_s {
                Some(volume) => {
                    // Keep the stored mass flow consistent with the entered volume.
                    air.dry_air_mass_flow_kg_s = MassFlowKgS(volume / inlet.volume_m3_kgda);
                    data(
                        ui,
                        "Dry-air mass flow",
                        format!("{:.5} kg/s", air.dry_air_mass_flow_kg_s.0),
                    );
                }
                None => data(
                    ui,
                    "Inlet volume flow",
                    format!(
                        "{:.5} m³/s",
                        air.dry_air_mass_flow_kg_s.0 * inlet.volume_m3_kgda
                    ),
                ),
            }
            // ASHRAE ideal humid air. A CoolProp-air rating re-derives the mass flow.
            data(ui, "Inlet moist-air density", format!("{density:.4} kg/m³"));
        }
        if air.backend == AirBackend::CoolProp {
            self.library_input(ui);
        }
        let flows: Vec<f64> = self.current_rating().map_or_else(Vec::new, |r| {
            match (&r.cabinet_airflow, r.fan_operating_point) {
                (Some(flow), Some(_)) => flow.fans.iter().map(|f| f.volume_flow_m3_s).collect(),
                (None, Some(point)) => vec![point.volume_flow_m3_s],
                _ => Vec::new(),
            }
        });
        let in_cabinet = self.project.cabinet.is_some();
        fan::edit(ui, &mut self.project.fan_system, &flows, in_cabinet);
        cabinet::edit(ui, &mut self.project, self.dark);
        if self.project.cabinet.is_some() {
            // The airflow in the cabinet sets the air over the face.
        } else if self.project.fan_system.is_some() {
            if self.project.air_face_map.is_some()
                && ui.button("Remove incompatible face map").clicked()
            {
                self.project.air_face_map = None;
            }
        } else {
            self.layout_editor.air_inspector(ui, &mut self.project);
        }
    }

    /// Applies automatic model selection when the selector owns the models.
    fn auto_configure(&mut self) {
        if !self.automatic_models || self.job.is_some() {
            return;
        }
        let had_core = self.project.microchannel.is_some();
        let selection = selection::reconfigure(
            &mut self.project,
            self.application,
            self.air_film_mode,
            &IdealMoistAir,
            self.selection.as_ref(),
        );
        if !had_core && self.project.microchannel.is_some() {
            self.flat_editor = flat::Editor::for_project(&self.project);
        }
        self.selection = Some(selection);
    }

    fn apply_fix(&mut self, fix: Fix) {
        fix.apply(&mut self.project);
        self.layout_editor = layout::Editor::for_project(&self.project);
        self.flat_editor = flat::Editor::for_project(&self.project);
        self.status = format!("Applied: {}.", fix.label());
        self.failed = false;
        self.auto_configure();
    }

    fn edit_solver(&mut self, ui: &mut Ui) {
        section(ui, "Coil type");
        let mut application = self.application;
        segmented(
            ui,
            &mut application.family,
            &CoilFamily::ALL.map(|family| (family, family.label())),
        );
        section(ui, "Duty");
        let duties: Vec<_> = application
            .family
            .duties()
            .iter()
            .map(|&duty| (duty, duty.label()))
            .collect();
        segmented(ui, &mut application.duty, &duties);
        if application != self.application {
            self.application = application;
            self.automatic_models = true;
            self.auto_configure();
        }

        if self.automatic_models {
            self.selection_summary(ui);
        } else {
            section(ui, "Models from the project file");
            data(ui, "Rating model", self.project.setup.model.label());
            data(ui, "Air side", self.project.setup.airside_model.label());
            if self.application.duty == Duty::Evaporator {
                condensation(ui, self.project.setup.dehumidifying);
            }
            if ui
                .button(format!(
                    "Select models automatically for a {}",
                    self.application.label().to_lowercase()
                ))
                .clicked()
            {
                self.automatic_models = true;
                self.air_film_mode = film_mode(&self.project);
                self.auto_configure();
            }
            if let Err(error) = self.project.validate_run() {
                ui.colored_label(error_color(self.dark), error.to_string());
            }
        }

        section(ui, "Air film");
        let shown = self.shown_film_mode();
        let mut mode = shown;
        segmented(
            ui,
            &mut mode,
            &[
                (AirFilmMode::Automatic, "Correlation"),
                (AirFilmMode::Entered, "Measured value"),
            ],
        );
        if mode != shown {
            self.air_film_mode = mode;
            self.automatic_models = true;
            self.auto_configure();
        }
        let needs_entry = self.project.setup.airside_model.is_prescribed()
            && (self.air_film_mode == AirFilmMode::Entered
                || !self.automatic_models
                || matches!(
                    self.selection.as_ref().map(|s| s.air_film),
                    Some(AirFilm::Entered { .. })
                ));
        if needs_entry {
            number(
                ui,
                "Air film coefficient",
                &mut self.project.setup.air_film_w_m2k,
                "W/(m²·K)",
                0.25,
            );
        }
        if self.film_stays_fixed() {
            hint(ui, FIXED_FILM_SETUP);
        }

        section(ui, "Correlation range");
        let mut extended = self.project.setup.applicability.is_extended();
        if ui
            .checkbox(
                &mut extended,
                "Allow extrapolation beyond published correlation ranges",
            )
            .on_hover_text(
                "On: bore, mass flux, pressure and heat flux may leave the source data. The same equations are applied, and every quantity outside its published range is listed with the results. Property limits and phase physics are still enforced.\nOff: the rating stops at the first published limit.",
            )
            .changed()
        {
            self.project.setup.applicability = if extended {
                Applicability::Extended
            } else {
                Applicability::Published
            };
        }

        let flat = self.project.setup.model.is_microchannel();
        egui::CollapsingHeader::new("Solver and surface details")
            .default_open(false)
            .show(ui, |ui| {
                let setup = &mut self.project.setup;
                integer(ui, "Segments per tube leg", &mut setup.segments_per_leg);
                if setup.model == RatingModel::WetChilledWater
                    || (setup.dehumidifying && !flat)
                    || setup.wet_mass_transfer.is_some()
                {
                    let mut specified = setup.wet_mass_transfer.is_some();
                    if ui
                        .checkbox(&mut specified, "Specify wet Lewis factor")
                        .changed()
                    {
                        setup.wet_mass_transfer = specified.then(|| WetMassTransfer {
                            lewis_factor: 1.0,
                            source: String::new(),
                        });
                    }
                    if let Some(transfer) = &mut setup.wet_mass_transfer {
                        number(ui, "Lewis factor", &mut transfer.lewis_factor, "", 0.01);
                        text(
                            ui,
                            "Lewis factor source",
                            &mut transfer.source,
                            "Test report",
                        );
                    }
                }
                number(
                    ui,
                    "Air fouling resistance",
                    &mut setup.air_fouling_m2k_w,
                    "m²·K/W",
                    0.00001,
                );
                if !flat {
                    number(ui, "Hairpin bend loss K", &mut setup.bend_loss_k, "", 0.01);
                    let mut u_joint = setup.u_joint_k();
                    if number(ui, "U-joint loss K", &mut u_joint, "", 0.01) {
                        setup.u_joint_loss_k = Some(u_joint);
                    }
                    if setup.u_joint_loss_k.is_none() {
                        ui.weak("U-joints follow the hairpin bend K until set.");
                    }
                    let mut y_joint = setup.y_joint_k();
                    if number(ui, "Y-joint loss K", &mut y_joint, "", 0.01) {
                        setup.y_joint_loss_k = Some(y_joint);
                    }
                    if setup.y_joint_loss_k.is_none() {
                        ui.weak("Y-joints follow the U-joint K until set. The K applies to the joined flow.");
                    }
                    let rough = &mut self.project.geometry.roughness_m;
                    let mut microns = rough.0 * 1e6;
                    if number(ui, "Tube roughness", &mut microns, "µm", 0.1) {
                        rough.0 = microns / 1e6;
                    }
                }
                let setup = &mut self.project.setup;
                integer(ui, "Cell iteration limit", &mut setup.iteration_limit);
                integer(ui, "Result memory limit (MiB)", &mut setup.result_budget_mb);
            });
        section(ui, "Engineering notes");
        ui.add(
            TextEdit::multiline(&mut self.project.notes)
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
    }

    /// Whether the air film is a fixed value where a correlation would
    /// calculate one.
    fn film_stays_fixed(&self) -> bool {
        let (project, calculated) = (&self.project, AirFilmMode::Automatic);
        self.shown_film_mode() == AirFilmMode::Entered
            && !matches!(
                selection::select(project, self.application, calculated, &IdealMoistAir).air_film,
                AirFilm::Entered { .. }
            )
    }

    /// The source of the air film that the setup page shows. A project with
    /// models of its own can hold a film as a number that automatic selection
    /// would calculate.
    fn shown_film_mode(&self) -> AirFilmMode {
        if self.automatic_models {
            self.air_film_mode
        } else if self.project.setup.airside_model.is_prescribed() {
            AirFilmMode::Entered
        } else {
            AirFilmMode::Automatic
        }
    }

    fn selection_summary(&mut self, ui: &mut Ui) {
        let Some(s) = self.selection.clone() else {
            return;
        };
        section(ui, "Selected automatically");
        data(ui, "Rating model", s.model.label());
        data(ui, "Air side", s.air_film.label());
        let film = s.air_film.film_w_m2k();
        data(
            ui,
            "Air film",
            if film.is_finite() && film > 0.0 {
                format!("{film:.1} W/(m²·K)")
            } else if matches!(s.air_film, AirFilm::Predicted { .. }) {
                "Solved during the rating".into()
            } else {
                "Enter below".into()
            },
        );
        if s.application.duty == Duty::Evaporator {
            condensation(ui, s.dehumidifying);
        }
        data(ui, "Fluid properties", fluid_backend(s.fluid_backend));
        data(ui, "Air properties", air_backend(s.air_backend));
        for note in &s.notes {
            hint(ui, format!("• {note}"));
        }
        if s.is_ready() {
            ui.colored_label(accent(self.dark), "Ready to run.");
            return;
        }
        let mut chosen = None;
        for issue in &s.issues {
            ui.add_space(4.0);
            ui.colored_label(error_color(self.dark), &issue.message);
            ui.horizontal_wrapped(|ui| {
                for &fix in &issue.fixes {
                    if ui.button(fix.label()).clicked() {
                        chosen = Some(fix);
                    }
                }
            });
        }
        if let Some(fix) = chosen {
            self.apply_fix(fix);
        }
    }

    fn edit_materials(&mut self, ui: &mut Ui) {
        hint(ui, self.catalog_path.display().to_string());
        section(ui, "Tube material");
        let flat = self.project.setup.model.is_microchannel();
        let tube = self
            .project
            .microchannel
            .as_mut()
            .filter(|_| flat)
            .map_or(&mut self.project.geometry.tube_material, |core| {
                &mut core.tube.material
            });
        let tube_saved = material_editor(
            ui,
            "tube-material",
            tube,
            &self.materials,
            self.catalog.is_some(),
        );
        let fin_saved = if let Some(fin) = self.project.geometry.fin.as_mut().filter(|_| !flat) {
            section(ui, "Fin material");
            material_editor(
                ui,
                "fin-material",
                &mut fin.material,
                &self.materials,
                self.catalog.is_some(),
            )
        } else {
            false
        };
        let entry = if tube_saved {
            Some(&*tube)
        } else if fin_saved {
            self.project.geometry.fin.as_ref().map(|f| &f.material)
        } else {
            None
        };
        if let (Some(material), Some(catalog)) = (entry, &self.catalog) {
            match catalog.upsert(material).and_then(|()| catalog.list()) {
                Ok(rows) => {
                    self.materials = rows;
                    self.status = format!("Saved {} to material catalog.", material.id);
                    self.failed = false;
                }
                Err(error) => {
                    self.status = error.to_string();
                    self.failed = true;
                }
            }
        }
    }

    fn results(&self, ui: &mut Ui) {
        let Some(r) = self.current_rating() else {
            ui.label(if self.rating.is_some() {
                "Inputs changed. Run the edited project to refresh results."
            } else {
                "Run a rating to inspect the solver output."
            });
            return;
        };
        if let Some(flow) = &r.cabinet_airflow {
            cabinet::results(ui, flow);
        }
        if let Some(point) = r.fan_operating_point {
            fan::results(ui, point, r.cabinet_airflow.is_some());
        }
        if !r.coil_segments.is_empty() {
            section(ui, "Coil segments");
            for (index, segment) in r.coil_segments.iter().enumerate() {
                data(
                    ui,
                    &format!("Segment {}", index + 1),
                    format!(
                        "{:.3} kW · {:.4} kg/s refrigerant · {:.3} kg/s dry air",
                        segment.heat_to_air_w / 1000.0,
                        segment.refrigerant_mass_flow_kg_s,
                        segment.dry_air_mass_flow_kg_s
                    ),
                );
                let state = segment
                    .fluid_out_subcooling_k
                    .map(|k| format!(" · {k:.2} K subcooled"))
                    .or_else(|| {
                        segment
                            .fluid_out_superheat_k
                            .map(|k| format!(" · {k:.2} K superheat"))
                    })
                    .unwrap_or_default();
                data(
                    ui,
                    &format!("Segment {} outlet", index + 1),
                    format!(
                        "{:.2} °C · {:.2} kPa abs · {:.3} kPa loss{state}",
                        segment.fluid_out.temperature_k.0 - 273.15,
                        segment.fluid_out.pressure_pa.kpa_absolute(),
                        segment.total_fluid_pressure_loss_pa / 1000.0
                    ),
                );
            }
            let balanced = r.inputs.second_segment.as_ref().is_some_and(|s| {
                s.split == thermocoil_core::segments::SegmentSplit::PressureBalanced
            });
            hint(
                ui,
                if balanced {
                    "The refrigerant divides until both outlets reach one pressure. Circuit, pass and airside details below are those of segment 1."
                } else {
                    "The outlets mix at the lower outlet pressure. Circuit, pass and airside details below are those of segment 1."
                },
            );
        }
        rows::results(ui, r);
        section(ui, "Pressure loss");
        if let Some(microchannel) = &r.microchannel {
            flat::results(ui, microchannel, self.result_circuit);
        }
        if let Some(circuits) = &r.circuits {
            // One path through every tube has no other outlet to compare.
            if r.inputs.circuit_layout.is_some() {
                data(
                    ui,
                    "Circuit outlet spread",
                    format!("{:.3e} Pa", circuits.outlet_pressure_spread_pa),
                );
            }
            if let Some(coupling) = &circuits.air_coupling {
                data(
                    ui,
                    "Air row interface residual",
                    format!(
                        "{:.2e} J/kg dry air · {} sweeps",
                        coupling.maximum_interface_residual_j_kgda, coupling.sweeps
                    ),
                );
            }
            let flow_area = match r.geometry {
                thermocoil_core::model::RatedGeometry::Round(d) => Some(d.flow_area_m2),
                thermocoil_core::model::RatedGeometry::Microchannel(_) => None,
            };
            for branch in &circuits.branches {
                let flux = flow_area.map_or_else(String::new, |area| {
                    format!(" · {:.0} kg/(m²·s)", branch.mass_flow_kg_s / area)
                });
                let name = if branch.subcooling {
                    format!("Circuit {} (subcooling)", branch.circuit_index + 1)
                } else {
                    format!("Circuit {}", branch.circuit_index + 1)
                };
                data(
                    ui,
                    &name,
                    format!(
                        "{:.5} kg/s{flux} · {:.3} kW",
                        branch.mass_flow_kg_s,
                        branch.heat_to_air_w / 1000.0
                    ),
                );
                if let Some(tee) = &branch.tee {
                    data(
                        ui,
                        &format!("Circuit {} paths 1 / 2", branch.circuit_index + 1),
                        format!(
                            "{:.5} / {:.5} kg/s · Y-joint {:.2} kPa abs",
                            tee.first_inlet_mass_flow_kg_s,
                            tee.second_inlet_mass_flow_kg_s,
                            tee.mixed_fluid.pressure_pa.kpa_absolute()
                        ),
                    );
                }
            }
            if let Some(liquid) = &circuits.liquid_header {
                let state = liquid.subcooling_k.map_or_else(
                    || {
                        liquid
                            .fluid
                            .molar_quality
                            .map_or_else(String::new, |x| format!(" · quality {x:.3}"))
                    },
                    |k| format!(" · {k:.2} K subcooled"),
                );
                data(
                    ui,
                    "Liquid header",
                    format!(
                        "{:.2} kPa abs · {:.2} °C{state}",
                        liquid.fluid.pressure_pa.kpa_absolute(),
                        liquid.fluid.temperature_k.celsius()
                    ),
                );
                if liquid.main_stage_ratings > 1 {
                    data(
                        ui,
                        "Liquid header iterations",
                        format!("{}", liquid.main_stage_ratings),
                    );
                }
            }
            if let Some(headers) = &circuits.headers {
                let kpa = |loss: &thermocoil_solver::PressureLoss| loss.total() / 1000.0;
                data(
                    ui,
                    "Inlet header loss",
                    format!(
                        "{:.3} kPa (flow-weighted) · {:.1} mm bore",
                        kpa(&headers.inlet_header_pressure),
                        headers.headers.inlet.inside_diameter_m.mm()
                    ),
                );
                data(
                    ui,
                    "Outlet header loss",
                    format!(
                        "{:.3} kPa (flow-weighted) · {:.1} mm bore",
                        kpa(&headers.outlet_header_pressure),
                        headers.headers.outlet.inside_diameter_m.mm()
                    ),
                );
                for ends in &headers.branches {
                    let second = ends
                        .second_inlet_header_pa
                        .map(|p| format!(" / {:.2}", p / 1000.0))
                        .unwrap_or_default();
                    data(
                        ui,
                        &format!("Circuit {} headers", ends.circuit_index + 1),
                        format!(
                            "in {:.2}{second} · out {:.2} kPa abs",
                            ends.inlet_header_pa / 1000.0,
                            ends.outlet_header_pa / 1000.0
                        ),
                    );
                }
            }
        }
        let circuit_headers = r.circuits.as_ref().is_some_and(|c| c.headers.is_some());
        let distributed_headers = circuit_headers
            || r.microchannel.as_ref().is_some_and(|m| {
                m.passes
                    .iter()
                    .any(|pass| pass.distributed_headers.is_some())
            });
        data(
            ui,
            if distributed_headers {
                "Tube and header friction"
            } else {
                "Straight tube friction"
            },
            format!("{:.3} kPa", r.pressure.friction_pa / 1000.0),
        );
        data(
            ui,
            if distributed_headers {
                "Junction and connector losses"
            } else {
                "Connector losses"
            },
            format!("{:.3} kPa", r.pressure.bends_pa / 1000.0),
        );
        data(
            ui,
            "Acceleration",
            format!("{:.3} kPa", r.pressure.acceleration_pa / 1000.0),
        );
        if let (Some(airside), Some(drop)) = (r.airside_performance, r.air_pressure_loss_pa) {
            section(ui, "Predicted airside performance");
            data(ui, "Air core static pressure drop", format!("{drop:.2} Pa"));
            data(
                ui,
                "Air friction",
                format!("{:.2} Pa", airside.friction_loss_pa),
            );
            data(
                ui,
                "Air acceleration",
                format!("{:.2} Pa", airside.acceleration_pa),
            );
            data(
                ui,
                "Air outlet pressure",
                format!("{:.4} kPa abs", r.air_out.pressure_pa.kpa_absolute()),
            );
            data(
                ui,
                "Air film",
                format!("{:.2} W/(m²·K)", airside.film_w_m2k),
            );
            data(
                ui,
                "Airside j / f",
                format!(
                    "{:.5} / {:.5}",
                    airside.colburn_j, airside.surface_friction_factor
                ),
            );
            data(
                ui,
                "Hydraulic diameter",
                format!("{:.3} mm", airside.hydraulic_diameter_m * 1000.0),
            );
            data(
                ui,
                "Collar Reynolds number",
                format!("{:.0}", airside.reynolds_collar),
            );
            data(
                ui,
                "Core mass flux",
                format!("{:.3} kg/(m²·s)", airside.inlet_moist_air_mass_flux_kg_m2s),
            );
        } else if let (Some(airside), Some(drop)) =
            (r.louver_airside_performance, r.air_pressure_loss_pa)
        {
            section(ui, "Predicted louver airside performance");
            data(ui, "Air core static pressure drop", format!("{drop:.2} Pa"));
            data(
                ui,
                "Louver Reynolds number",
                format!("{:.1}", airside.reynolds_louver),
            );
            data(
                ui,
                "Air film",
                format!("{:.2} W/(m²·K)", airside.film_w_m2k),
            );
            data(
                ui,
                "Fin efficiency",
                format!("{:.2}%", 100.0 * airside.fin_efficiency),
            );
            data(
                ui,
                "Air friction",
                format!("{:.2} Pa", airside.friction_loss_pa),
            );
            data(
                ui,
                "Air acceleration",
                format!("{:.2} Pa", airside.acceleration_pa),
            );
            data(
                ui,
                "Air face losses",
                format!("{:.2} Pa", airside.entrance_exit_loss_pa),
            );
        } else {
            data(ui, "Air pressure loss", "Unavailable");
            if r.channel_airside_performance.is_none()
                && r.partly_wet_airside_performance.is_none()
                && let Some(film) = r.mean_lane_film_w_m2k()
            {
                data(
                    ui,
                    "Air film, mean over the face",
                    format!("{film:.2} W/(m²·K)"),
                );
            }
        }
        if let Some(airside) = r.partly_wet_airside_performance {
            section(ui, "Predicted airside transfer");
            data(
                ui,
                "Sensible film",
                format!("{:.2} W/(m²·K)", airside.sensible_film_w_m2k),
            );
            data(
                ui,
                "Mass film",
                format!("{:.5} kg/(m²·s)", airside.mass_film_kg_m2s),
            );
            data(
                ui,
                "Heat-to-mass ratio",
                format!("{:.4}", airside.heat_to_mass_ratio),
            );
            data(
                ui,
                "Wet external area",
                format!("{:.2}%", 100.0 * airside.wet_area_fraction),
            );
            if let Some(lanes) = airside.face_lanes {
                let (low, high) = r
                    .air_face_lanes
                    .iter()
                    .filter_map(|lane| lane.wet_area_fraction)
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), area| {
                        (low.min(area), high.max(area))
                    });
                data(
                    ui,
                    "Face lanes",
                    format!(
                        "{lanes} · wet area {:.1}–{:.1}% · films are flow-weighted means",
                        100.0 * low,
                        100.0 * high
                    ),
                );
            }
        }
        if let Some(c) = r.channel_airside_performance {
            section(ui, "Calculated air film (plain-fin channel)");
            data(
                ui,
                "Clear fin spacing s",
                format!("{:.3} mm", c.clear_fin_spacing_m * 1000.0),
            );
            data(
                ui,
                "Hydraulic diameter 2s",
                format!("{:.3} mm", c.hydraulic_diameter_m * 1000.0),
            );
            data(
                ui,
                "Face velocity",
                format!("{:.3} m/s", c.face_velocity_m_s),
            );
            data(
                ui,
                "Channel velocity",
                format!("{:.3} m/s", c.channel_velocity_m_s),
            );
            data(
                ui,
                "Channel Reynolds number",
                format!("{:.0}", c.reynolds_hydraulic),
            );
            data(
                ui,
                "x* = L/(D_h Re Pr)",
                format!("{:.5}", c.axial_coordinate),
            );
            data(ui, "Mean Nusselt number", format!("{:.3}", c.nusselt));
            data(ui, "Air film", format!("{:.2} W/(m²·K)", c.film_w_m2k));
        }
        if !r.segments.is_empty() {
            section(ui, "Tube-side film");
            let length: f64 = r.segments.iter().map(|s| s.length_m).sum();
            let mean = r
                .segments
                .iter()
                .map(|s| s.fluid_film_w_m2k * s.length_m)
                .sum::<f64>()
                / length.max(f64::MIN_POSITIVE);
            let (low, high) = r
                .segments
                .iter()
                .fold((f64::INFINITY, 0.0_f64), |(lo, hi), s| {
                    (lo.min(s.fluid_film_w_m2k), hi.max(s.fluid_film_w_m2k))
                });
            data(ui, "Length-weighted mean", format!("{mean:.1} W/(m²·K)"));
            data(ui, "Range", format!("{low:.1}–{high:.1} W/(m²·K)"));
            ui.label("Hover a cell in the profile for its local film and Reynolds number. The segment export lists every cell.");
        }
        section(ui, "Thermal balance");
        data(ui, "Conductance", format!("{:.2} W/K", r.ua_w_k));
        if let Some(film) = r.dry_effective_air_film_w_m2k {
            data(ui, "Effective dry air film", format!("{film:.2} W/(m²·K)"));
        }
        if !r.inputs.setup.model.is_microchannel()
            && r.inputs.geometry.fin.is_some()
            && r.airside_condensation.is_none()
            && !r.segments.is_empty()
        {
            let mean =
                r.segments.iter().map(|s| s.fin_efficiency).sum::<f64>() / r.segments.len() as f64;
            data(ui, "Mean fin efficiency", format!("{:.2}%", 100.0 * mean));
        }
        if r.airside_condensation.is_some()
            && r.partly_wet_airside_performance.is_none()
            && r.inputs.setup.airside_model != AirsideModel::KimBullardLouverWet
        {
            let coefficient = if r.inputs.setup.model.is_microchannel() {
                r.inputs
                    .microchannel
                    .as_ref()
                    .and_then(|core| core.wet_airside.as_ref())
                    .map(|airside| airside.mass_film_kg_m2s)
            } else {
                r.inputs
                    .geometry
                    .fin
                    .as_ref()
                    .and_then(|fin| fin.enhanced.as_ref())
                    .and_then(|fin| fin.wet_mass_film_kg_m2s)
            };
            if let Some(coefficient) = coefficient {
                data(
                    ui,
                    "Effective wet mass coefficient",
                    format!("{coefficient:.4} kg/(m²·s)"),
                );
            } else {
                data(
                    ui,
                    "Wet Lewis factor",
                    format!("{:.4}", r.inputs.setup.wet_lewis_factor()),
                );
            }
        }
        data(
            ui,
            "Fluid inventory",
            format!("{:.3} kg", r.straight_tube_inventory_kg),
        );
        data(
            ui,
            "Energy residual",
            format!("{:.2e} W", r.energy_residual_w),
        );
        data(
            ui,
            "Momentum residual",
            format!("{:.2e} Pa", r.momentum_residual_pa),
        );
        if let Some(wet) = r.airside_condensation {
            section(ui, "Airside condensation");
            if r.partly_wet_airside_performance.is_none() {
                data(
                    ui,
                    "Wet contact",
                    format!("{:.2}%", 100.0 * wet.transfer.wet_contact_fraction),
                );
            }
            if let Some(fin) = wet.transfer.fin {
                data(
                    ui,
                    "Wet fin area",
                    format!("{:.2}%", 100.0 * fin.wet_area_fraction),
                );
                data(
                    ui,
                    "Fin efficiency",
                    format!("{:.2}%", 100.0 * fin.efficiency),
                );
            }
            data(
                ui,
                "Condensate",
                format!("{:.3} kg/h", 3600.0 * wet.transfer.condensate_kg_s),
            );
            data(
                ui,
                "Sensible to air",
                format!("{:.3} kW", r.sensible_heat_to_air_w / 1000.0),
            );
            data(
                ui,
                "Latent to air",
                format!("{:.3} kW", r.latent_heat_to_air_w / 1000.0),
            );
            data(
                ui,
                "Fluid heat gain",
                format!("{:.3} kW", wet.coolant_heat_gain_w / 1000.0),
            );
            data(
                ui,
                "Outlet humidity ratio",
                format!(
                    "{:.3} g/kg dry air",
                    1000.0 * r.air_out.humidity_ratio_kg_kgda
                ),
            );
        }
        if let Some(quality) = r.fluid_out.molar_quality {
            section(ui, "Refrigerant phase change");
            data(
                ui,
                "Outlet vapor quality",
                format!("{:.2}%", 100.0 * quality),
            );
        }
        if let Some(condensing) = r.condensing {
            if r.fluid_out.molar_quality.is_none() {
                section(ui, "Refrigerant phase change");
            }
            data(
                ui,
                "Inlet dew temperature",
                format!(
                    "{:.2} °C",
                    TemperatureK(condensing.inlet_dew_temperature_k).celsius()
                ),
            );
            data(
                ui,
                "Outlet dew temperature",
                format!(
                    "{:.2} °C",
                    TemperatureK(condensing.outlet_dew_temperature_k).celsius()
                ),
            );
            data(
                ui,
                "Dew drop from pressure loss",
                format!(
                    "{:.2} K · {:.0}% of the {:.2} K inlet difference to air",
                    condensing.inlet_dew_temperature_k - condensing.outlet_dew_temperature_k,
                    100.0 * condensing.pressure_drop_share,
                    condensing.inlet_temperature_difference_k
                ),
            );
        }
        if let Some(mass_flow) = r.refrigerant_condensed_kg_s {
            data(
                ui,
                &format!("{} condensed", r.inputs.fluid.name),
                format!("{:.3} g/s", 1000.0 * mass_flow),
            );
        }
        if let Some(subcooling) = r.fluid_out_subcooling_k {
            data(ui, "Outlet subcooling", format!("{subcooling:.2} K"));
        }
        if let Some(mass_flow) = r.refrigerant_evaporated_kg_s {
            data(
                ui,
                &format!("{} evaporated", r.inputs.fluid.name),
                format!("{:.3} g/s", mass_flow * 1000.0),
            );
        }
        if let Some(superheat) = r.fluid_out_superheat_k {
            data(ui, "Outlet superheat", format!("{superheat:.2} K"));
        }
        if let Some(boundary) = r.saturated_vapor_boundary {
            data(
                ui,
                "Saturated-vapor boundary",
                format!("{:.3} m", boundary.path_distance_m),
            );
        }
        if !r.condenser_boundaries.is_empty() {
            section(ui, "Refrigerant path boundaries");
            for boundary in &r.condenser_boundaries {
                data(
                    ui,
                    boundary.boundary.label(),
                    format!("{:.3} m", boundary.path_distance_m),
                );
            }
        }
        section(ui, "Providers");
        ui.label(format!("Fluid · {}", r.fluid_provider_version));
        ui.label(format!("Air · {}", r.air_provider_version));
        section(ui, "Model warnings");
        for warning in &r.warnings {
            ui.label(*warning);
        }
        if !r.extrapolations.is_empty() {
            section(ui, "Outside published correlation ranges");
            for excursion in &r.extrapolations {
                ui.colored_label(warning_color(self.dark), excursion.to_string());
            }
        }
    }

    fn center(&mut self, ui: &mut Ui) {
        if self.page == Page::About {
            about::page(ui);
            return;
        }
        if self.page == Page::Correlations {
            self.correlations(ui);
            return;
        }
        if self.page == Page::Studies {
            let opened = ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let rating = self
                        .rating
                        .as_deref()
                        .filter(|r| rated_design(&r.inputs, &self.project));
                    // Keeps the cards clear of the scroll bar.
                    Frame::new()
                        .inner_margin(Margin {
                            right: 12,
                            ..Margin::ZERO
                        })
                        .show(ui, |ui| self.studies.show(ui, &self.project, rating))
                        .inner
                })
                .inner;
            if let Some(project) = opened
                && self.job.is_none()
                && self.export_finished.is_none()
            {
                self.leave(Leave::Design(Box::new(project)), ui.ctx());
            }
            return;
        }
        let results = self.page == Page::Results;
        let three_d = self.viewer.available()
            && if results {
                self.results_3d
            } else {
                self.geometry_3d
            };
        let source = egui::scroll_area::ScrollSource {
            drag: !three_d,
            ..Default::default()
        };
        let page_height = ui.available_height();
        // Geometry and Circuitry draw the segment being edited.
        let design = matches!(self.page, Page::Geometry | Page::Circuitry);
        if design {
            self.swap_segment();
        }
        ScrollArea::vertical()
            .scroll_source(source)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let top = ui.cursor().top();
                // The height left for a drawing above `below` points of content.
                let rest = |ui: &Ui, below: f32| {
                    (page_height - (ui.cursor().top() - top) - below).clamp(240.0, 1200.0)
                };
                let flat = self.project.setup.model.is_microchannel();
                let free = self.job.is_none();
                match self.page {
                    Page::Circuitry if flat => {
                        ui.add_enabled_ui(free, |ui| self.flat_editor.pass_view(ui, &self.project));
                    }
                    Page::Circuitry => {
                        ui.add_enabled_ui(free, |ui| {
                            self.layout_editor.circuit_view(ui, &self.project)
                        });
                    }
                    Page::Air if self.project.air_face_map.is_some() => {
                        ui.add_enabled_ui(free, |ui| {
                            self.layout_editor.air_view(ui, &self.project)
                        });
                    }
                    Page::Air if self.project.cabinet.is_some() => {
                        page_title(
                            ui,
                            "Cabinet airflow",
                            "The fans, the coil and the parts between them",
                        );
                        let height = rest(ui, 4.0);
                        self.cabinet_view(ui, height);
                    }
                    Page::Results => {
                        self.results_header(ui);
                        let height = rest(ui, 4.0);
                        if self.shows_airflow() {
                            self.cabinet_view(ui, height);
                        } else if three_d {
                            self.show_3d(ui, height);
                        } else {
                            self.profile(ui, height);
                        }
                    }
                    _ if flat => {
                        page_title(ui, "Microchannel coil", "Rectangular ports in flat tubes");
                        let two = self.project.second_segment.is_some();
                        if two {
                            segmented(
                                ui,
                                &mut self.flat_segments,
                                &[(false, "Core"), (true, "Segments")],
                            );
                            ui.add_space(4.0);
                        }
                        if two && self.flat_segments {
                            let height = rest(ui, 4.0);
                            viewport::segments(ui, &self.project, height);
                            return;
                        }
                        if self.viewer.available() {
                            segmented(
                                ui,
                                &mut self.geometry_3d,
                                &[(false, "Port section"), (true, "3D core")],
                            );
                            ui.add_space(4.0);
                        }
                        if three_d {
                            let height = rest(ui, 4.0);
                            self.show_3d(ui, height);
                        } else {
                            let height = rest(ui, 96.0);
                            flat::geometry_view(ui, &self.project, height);
                        }
                    }
                    _ => self.round_view(ui, three_d, rest(ui, 0.0)),
                }
            });
        if design {
            self.swap_segment();
        }
    }

    fn round_view(&mut self, ui: &mut Ui, three_d: bool, page_height: f32) {
        let top = ui.cursor().top();
        page_title(
            ui,
            "Round-tube coil",
            match (
                self.project.coil_shape.is_some(),
                self.project.geometry.grooves.is_some(),
            ) {
                (true, true) => "Bent core with inner-grooved tubes",
                (true, false) => "Bent core with plain tubes",
                (false, true) => "Flat core with inner-grooved tubes",
                (false, false) => "Flat core with plain tubes",
            },
        );
        let mut view = (!three_d).then_some(self.view);
        let mut views = vec![
            (Some(View::Isometric), "Isometric"),
            (Some(View::Front), "Front"),
            (Some(View::TubeBank), "Tube bank"),
        ];
        if self.viewer.available() {
            views.push((None, "3D core"));
        }
        if self.project.second_segment.is_some() {
            views.push((Some(View::Segments), "Segments"));
        } else if view == Some(View::Segments) {
            view = Some(View::Isometric);
        }
        segmented(ui, &mut view, &views);
        self.geometry_3d = view.is_none();
        self.view = view.unwrap_or(self.view);
        ui.add_space(4.0);
        let used = ui.cursor().top() - top;
        let geometry = self.project.derive_geometry();
        let below = if geometry.is_ok() { 96.0 } else { 4.0 };
        let height = (page_height - used - below).max(240.0);
        if three_d {
            self.show_3d(ui, height);
        } else {
            viewport::geometry(ui, &self.project, self.view, height);
        }
        if let Ok(d) = geometry {
            ui.add_space(6.0);
            geometry_metrics(ui, d);
        }
    }

    fn results_header(&mut self, ui: &mut Ui) {
        page_title(ui, "Rating results", "Thermal and hydraulic performance");
        if let Some(r) = self.current_rating() {
            metrics(
                ui,
                [
                    ("Heat to air", format!("{:.2} kW", r.heat_to_air_w / 1000.0)),
                    (
                        "Air outlet",
                        format!("{:.1} °C", r.air_out.temperature_k.celsius()),
                    ),
                    (
                        "Tube pressure loss",
                        format!("{:.1} kPa", r.total_fluid_pressure_loss_pa / 1000.0),
                    ),
                    (
                        "Air pressure loss",
                        r.air_pressure_loss_pa
                            .map_or_else(|| "–".into(), |drop| format!("{drop:.1} Pa")),
                    ),
                ],
            );
            ui.add_space(6.0);
        }
        let mut shown = if self.shows_airflow() {
            ResultView::Airflow
        } else if self.results_3d && self.viewer.available() {
            ResultView::Overlay
        } else {
            ResultView::Profile(self.plot)
        };
        let mut views = vec![
            (ResultView::Profile(Plot::Temperature), "Temperature"),
            (ResultView::Profile(Plot::Pressure), "Pressure"),
        ];
        if self.viewer.available() {
            views.push((ResultView::Overlay, "3D overlay"));
        }
        if self.project.cabinet.is_some() {
            views.push((ResultView::Airflow, "Cabinet airflow"));
        }
        let pieces = self
            .current_rating()
            .map_or(0, |r| r.coil_segments.len() as u32);
        self.result_segment = self.result_segment.min(pieces.saturating_sub(1));
        let profiles = self.current_rating().and_then(|r| {
            if pieces > 1 {
                // Each segment numbers its own circuits or flat tubes from 1.
                let cells = viewport::segment_cells(r, self.result_segment);
                let count = |index: fn(&thermocoil_solver::Segment) -> Option<u32>| {
                    cells.iter().filter_map(index).max().map(|last| last + 1)
                };
                if r.microchannel.is_some() {
                    count(|s| Some(s.position)).map(|n| ("Flat tube", n))
                } else {
                    count(|s| s.circuit_index).map(|n| ("Circuit", n))
                }
            } else if let thermocoil_core::model::RatedGeometry::Microchannel(d) = r.geometry {
                Some(("Flat tube", d.tube_count))
            } else {
                r.circuits
                    .as_ref()
                    .map(|c| ("Circuit", c.branches.len() as u32))
            }
        });
        ui.horizontal(|ui| {
            segmented(ui, &mut shown, &views);
            if !matches!(shown, ResultView::Profile(_)) {
                return;
            }
            if pieces > 1 {
                egui::ComboBox::from_id_salt("result-segment")
                    .selected_text(format!("Segment {}", self.result_segment + 1))
                    .show_ui(ui, |ui| {
                        for s in 0..pieces {
                            ui.selectable_value(
                                &mut self.result_segment,
                                s,
                                format!("Segment {}", s + 1),
                            );
                        }
                    });
            }
            if let Some(id) = self.profile_tube {
                ui.label(format!("Row {}, tube {}", id.row + 1, id.position + 1));
                if ui.button("Show the full path").clicked() {
                    self.profile_tube = None;
                }
            } else if let Some((name, count)) = profiles {
                self.result_circuit = self.result_circuit.min(count - 1);
                egui::ComboBox::from_id_salt("result-profile")
                    .selected_text(format!("{name} {}", self.result_circuit + 1))
                    .show_ui(ui, |ui| {
                        for c in 0..count {
                            ui.selectable_value(
                                &mut self.result_circuit,
                                c,
                                format!("{name} {}", c + 1),
                            );
                        }
                    });
            }
        });
        self.results_airflow = shown == ResultView::Airflow;
        if !self.results_airflow {
            self.results_3d = shown == ResultView::Overlay;
        }
        if let ResultView::Profile(plot) = shown {
            self.plot = plot;
        }
        ui.add_space(4.0);
    }

    fn shows_airflow(&self) -> bool {
        self.results_airflow && self.project.cabinet.is_some()
    }

    fn cabinet_view(&self, ui: &mut Ui, height: f32) {
        let result = self
            .current_rating()
            .and_then(|r| r.cabinet_airflow.as_ref());
        let headline = self.page == Page::Air;
        cabinet::view(
            ui,
            &self.project,
            result,
            self.job.is_some(),
            headline,
            height,
        );
    }

    fn profile(&self, ui: &mut Ui, height: f32) {
        if let Some(rating) = self.current_rating() {
            viewport::result_chart(
                ui,
                rating,
                self.result_segment,
                self.result_circuit,
                self.profile_tube,
                self.plot,
                height,
            );
        } else {
            viewport::message(
                ui,
                if self.job.is_some() {
                    "The rating is running."
                } else if self.rating.is_some() {
                    "The inputs changed. Run the rating again to update the results."
                } else {
                    "Run the rating to show temperature and pressure along the tubes."
                },
                height,
            );
        }
    }

    fn correlations(&mut self, ui: &mut Ui) {
        page_title(
            ui,
            "Correlations",
            "Published models used by the solver, with their limits and sources",
        );
        ui.add(
            TextEdit::singleline(&mut self.correlation_search)
                .hint_text("Search by name, author or use")
                .margin(Margin::symmetric(10, 7))
                .desired_width(340.0),
        );
        ui.add_space(6.0);
        let search = self.correlation_search.trim().to_lowercase();
        let found: Vec<_> = REGISTRY
            .iter()
            .filter(|m| {
                [m.name, m.authors, m.applicability]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&search))
            })
            .collect();
        if found.is_empty() {
            hint(ui, "No correlation matches this search.");
        }
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for model in found {
                    card(ui, |ui| {
                        ui.label(strong(model.name, 15.0));
                        ui.label(model.applicability);
                        ui.label(
                            RichText::new(model.equation)
                                .monospace()
                                .color(muted(self.dark)),
                        );
                        ui.hyperlink_to(format!("{}, {}", model.authors, model.year), model.source);
                    });
                    ui.add_space(3.0);
                }
            });
    }

    fn show_3d(&mut self, ui: &mut Ui, height: f32) {
        let rating = self
            .rating
            .as_ref()
            .filter(|r| rated_design(&r.inputs, &self.project));
        self.viewer.show(ui, &self.project, rating, height);
        if let Some(tube) = self.viewer.selected()
            && rating.is_some()
            && ui.button("Show the profile of this tube").clicked()
        {
            self.profile_tube = Some(tube);
            self.page = Page::Results;
            self.results_3d = false;
        }
    }

    /// The status on as many lines as it needs in a bar `width` wide, beside
    /// the name of the model. A failure says what to change, so none of it may
    /// be cut off.
    fn status_text(&self, ui: &Ui, width: f32) -> Arc<egui::Galley> {
        let color = if self.failed {
            error_color(self.dark)
        } else {
            muted(self.dark)
        };
        egui::WidgetText::from(RichText::new(&self.status).small().color(color)).into_galley(
            ui,
            Some(egui::TextWrapMode::Wrap),
            width - 290.0,
            egui::TextStyle::Small,
        )
    }

    fn footer(&self, ui: &mut Ui, status: Arc<egui::Galley>) {
        ui.horizontal_centered(|ui| {
            let (indicator, _) = ui.allocate_exact_size(egui::vec2(9.0, 9.0), egui::Sense::hover());
            ui.painter().circle_filled(
                indicator.center(),
                3.2,
                if self.failed {
                    error_color(self.dark)
                } else {
                    accent(self.dark)
                },
            );
            ui.label(status);
            if let Some(job) = &self.job {
                let total = job.total.load(Ordering::Relaxed);
                let done = job.done.load(Ordering::Relaxed);
                let trial = job.trial.load(Ordering::Relaxed);
                if total > 0 {
                    // Balancing trials re-rate only circuits whose flow changed.
                    let airflow = trial == Progress::AIRFLOW as usize;
                    let text = if airflow {
                        format!("Cabinet airflow · {done}%")
                    } else if trial > 0 {
                        format!("Balancing circuit flows · trial {trial} · {done}/{total} cells")
                    } else {
                        format!("{done}/{total}")
                    };
                    ui.add(
                        egui::ProgressBar::new(done as f32 / total as f32)
                            .desired_width(if trial > 0 { 330.0 } else { 125.0 })
                            .text(text),
                    );
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(
                        self.current_rating()
                            .map_or(self.project.setup.model.label(), |r| r.model_version),
                    )
                    .small()
                    .color(muted(self.dark)),
                );
            });
        });
    }
}

impl eframe::App for Studio {
    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        if let Some(job) = &self.job {
            match job.finished.try_recv() {
                Ok(Ok(rating)) => {
                    let outside = match rating.extrapolations.len() {
                        0 => String::new(),
                        n => format!(" · {n} quantities outside published correlation ranges"),
                    };
                    let solved = match rating.solver_status() {
                        SolverStatus::Converged => "Converged with".to_owned(),
                        status => format!("Rated, {status} ·"),
                    };
                    self.status = format!(
                        "{solved} {} model warnings · {} segments{outside}",
                        rating.warnings.len(),
                        rating.segments.len()
                    );
                    self.rating = Some(Arc::new(rating));
                    self.profile_tube = None;
                    self.job = None;
                    self.page = Page::Results;
                }
                Ok(Err(error)) => {
                    let cancelled = job.cancel.load(Ordering::Relaxed);
                    self.job = None;
                    if cancelled {
                        self.status = error.to_string();
                        self.failed = true;
                    } else {
                        self.refuse(&error);
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.status = "Solver thread closed before returning a result.".into();
                    self.failed = true;
                    self.job = None;
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(40)),
            }
        }
        if let Some(export) = &self.export_finished {
            match export.try_recv() {
                Ok(result) => {
                    self.failed = result.is_err();
                    self.status = result.unwrap_or_else(|message| message);
                    self.export_finished = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.failed = true;
                    self.status = "Export worker closed without a result.".into();
                    self.export_finished = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        self.studies.poll(ctx);
        self.startup.poll();
        self.poll_fluid_probe();
        self.auto_configure();
        self.poll_files(ctx, frame);
        if !self.working()
            && !self.files.busy()
            && !self.files.modal_open()
            && !self.startup.dialog_open()
        {
            let pressed = |modifiers, key| {
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | modifiers, key))
            };
            let none = egui::Modifiers::NONE;
            if pressed(none, Key::O) {
                self.leave(Leave::Open, ctx);
            }
            if pressed(none, Key::N) {
                self.startup.new_open = true;
            }
            // The longer shortcut first: a plain Ctrl+S also matches it.
            if pressed(egui::Modifiers::SHIFT, Key::S) {
                self.files.ask(FileAction::Save);
            } else if pressed(none, Key::S) {
                self.save(ctx);
            }
            if pressed(none, Key::Enter) {
                self.run(ctx);
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let frame = |fill, horizontal, vertical| {
            Frame::new()
                .fill(fill)
                .inner_margin(Margin::symmetric(horizontal, vertical))
        };
        let c = palette(self.dark);
        Panel::top("toolbar")
            .exact_size(54.0)
            .frame(frame(c.surface, 14, 0))
            .show_inside(ui, |ui| self.toolbar(ui));
        let status = self.status_text(ui, ui.available_width());
        Panel::bottom("status")
            .exact_size((status.size().y + 14.0).max(30.0))
            .frame(frame(c.surface, 15, 0))
            .show_inside(ui, |ui| self.footer(ui, status));
        Panel::left("project")
            .default_size(204.0)
            .min_size(176.0)
            .max_size(300.0)
            .resizable(true)
            .frame(frame(c.surface, 12, 14))
            .show_inside(ui, |ui| self.sidebar(ui));
        if !self.page.is_reference() {
            Panel::right("inspector")
                .default_size(344.0)
                .min_size(290.0)
                .max_size(560.0)
                .resizable(true)
                .frame(Frame::new().fill(c.surface).inner_margin(Margin {
                    left: 18,
                    right: 6,
                    top: 14,
                    bottom: 0,
                }))
                .show_inside(ui, |ui| self.inspector(ui));
        }
        egui::CentralPanel::default()
            .frame(frame(c.page, 22, 16))
            .show_inside(ui, |ui| self.center(ui));
        self.startup_dialogs(ui.ctx());
        self.file_modals(ui.ctx());
    }
}

/// The bore of a round tube: plain or inner-grooved, and its dimensions.
/// Returns whether the type changed.
fn tube_bore(ui: &mut Ui, g: &mut RoundTube) -> bool {
    let was_grooved = g.grooves.is_some();
    let mut grooved = was_grooved;
    ui.add_space(2.0);
    ui.label(RichText::new("Inside surface").color(colors(ui).muted));
    segmented(
        ui,
        &mut grooved,
        &[(false, "Plain"), (true, "Inner grooved (IGT)")],
    );
    if grooved != was_grooved {
        // Usual dimensions of the size, to replace with the supplier's.
        let small = g.outside_diameter_m.0 < 0.0085;
        g.grooves = grooved.then_some(InnerGrooves {
            height_m: LengthM(if small { 0.000_15 } else { 0.000_2 }),
            count: if small { 54 } else { 60 },
            helix_deg: 18.0,
            apex_deg: if small { 40.0 } else { 50.0 },
        });
    }
    let Some(grooves) = &mut g.grooves else {
        length(ui, "Tube inside diameter", &mut g.inside_diameter_m);
        return grooved != was_grooved;
    };
    let mut wall = LengthM(0.5 * (g.outside_diameter_m.0 - g.inside_diameter_m.0));
    let before = wall;
    length(ui, "Bottom wall thickness", &mut wall);
    if wall != before {
        g.inside_diameter_m = LengthM(g.outside_diameter_m.0 - 2.0 * wall.0);
    }
    length(
        ui,
        "Inside diameter at groove root",
        &mut g.inside_diameter_m,
    );
    let mut height = grooves.height_m.mm();
    if number(ui, "Groove fin height", &mut height, "mm", 0.005) {
        grooves.height_m = LengthM::from_mm(height);
    }
    integer(ui, "Number of grooves", &mut grooves.count);
    number(ui, "Helix angle", &mut grooves.helix_deg, "°", 0.5);
    number(ui, "Fin apex angle", &mut grooves.apex_deg, "°", 0.5);
    hint(
        ui,
        "Take these from the data sheet of your tube. New grooves start from usual values. The wall is measured under the grooves, without the fins.",
    );
    grooved != was_grooved
}

/// The dimensions of slit fins. Returns whether the slit width became known
/// or unknown. A width of zero stands for an unknown one.
fn fin_slits(ui: &mut Ui, slits: &mut FinSlits) -> bool {
    length(ui, "Slit height", &mut slits.height_m);
    let mut width = slits.width_m.unwrap_or(LengthM(0.0));
    length(ui, "Slit width", &mut width);
    let known = (width.0 != 0.0).then_some(width);
    let changed = known.is_some() != slits.width_m.is_some();
    slits.width_m = known;
    integer(ui, "Slits per tube row", &mut slits.count_per_row);
    ui.checkbox(&mut slits.both_sides, "Strips on both sides of the fin");
    hint(
        ui,
        "Height of a raised strip above the fin sheet, its width along the airflow, and the slits the air crosses over one tube row. Strips side by side count once. For strips on both sides, enter the height on one side.",
    );
    hint(
        ui,
        "Tubes of about 7 mm and larger use a correlation from 56 measured coils, which needs the slit width. Leave the width at 0 if you do not know it. The film is then an estimate, as it is for smaller tubes.",
    );
    changed
}

/// How automatic selection treats the air film of a stored project. A
/// flat-tube project that states its own film keeps it, because a calculated
/// louver film can take an evaporator past its dryout limit.
fn film_mode(project: &Project) -> AirFilmMode {
    let setup = &project.setup;
    if setup.model.is_microchannel()
        && setup.airside_model.is_prescribed()
        && setup.air_film_w_m2k > 0.0
    {
        AirFilmMode::Entered
    } else {
        AirFilmMode::Automatic
    }
}

fn condensation(ui: &mut Ui, modelled: bool) {
    let state = if modelled { "Resolved" } else { "Not modelled" };
    data(ui, "Air-side condensation", state);
}

/// Whether a rating's inputs are the project being edited. An entered volume
/// flow governs the airflow: the rating resolves its dry-air mass flow with
/// the project's air provider, while the Airside page shows the ideal-gas
/// value, so the stored mass flow alone does not make a rating stale.
fn rated_design(rated: &Project, project: &Project) -> bool {
    if rated == project {
        return true;
    }
    if project.air.volume_flow_m3_s.is_none()
        || rated.air.volume_flow_m3_s != project.air.volume_flow_m3_s
    {
        return false;
    }
    let mut resolved = project.clone();
    resolved.air.dry_air_mass_flow_kg_s = rated.air.dry_air_mass_flow_kg_s;
    resolved == *rated
}

fn material_editor(
    ui: &mut Ui,
    id: &str,
    material: &mut Material,
    catalog: &[Material],
    enabled: bool,
) -> bool {
    ui.push_id(id, |ui| {
        choice(ui, "Material")
            .selected_text(material.name.clone())
            .show_ui(ui, |ui| {
                for entry in catalog {
                    if ui
                        .selectable_label(material == entry, &entry.name)
                        .clicked()
                    {
                        *material = entry.clone();
                    }
                }
            });
        number(ui, "Density", &mut material.density_kg_m3, "kg/m³", 1.0);
        number(
            ui,
            "Conductivity",
            &mut material.conductivity_w_mk,
            "W/(m·K)",
            0.1,
        );
        egui::CollapsingHeader::new("Name and source")
            .show(ui, |ui| {
                text(ui, "Name", &mut material.name, "");
                text(ui, "Catalog ID", &mut material.id, "");
                text(ui, "Source", &mut material.source, "");
                ui.add_space(4.0);
                ui.add_enabled(enabled, egui::Button::new("Save to catalog"))
                    .clicked()
            })
            .body_returned
            .unwrap_or(false)
    })
    .inner
}

fn geometry_metrics(ui: &mut Ui, d: RoundDerived) {
    metrics(
        ui,
        [
            ("Face area", format!("{:.3} m²", d.frontal_area_m2)),
            (
                "Airside area",
                format!("{:.2} m²", d.primary_area_m2 + d.secondary_area_m2),
            ),
            (
                "Core metal mass",
                format!("{:.2} kg", d.tube_mass_kg + d.fin_mass_kg),
            ),
        ],
    );
}

fn catalog_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(dir).join("ThermoCoilStudio/materials.sqlite");
    }
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(dir).join("thermocoil-studio/materials.sqlite");
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local/share/thermocoil-studio/materials.sqlite")
}
fn open_catalog(path: &Path) -> Result<Catalog, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    Catalog::open(path).map_err(|e| e.to_string())
}
fn embedded_fluid_name(backend: FluidBackend) -> Option<&'static str> {
    match backend {
        FluidBackend::CoolProp => None,
        FluidBackend::WaterTable => Some("Water"),
        FluidBackend::R134aSaturationTable
        | FluidBackend::R134aCondenserTable
        | FluidBackend::R134aEvaporatorTable => Some("R134a"),
        FluidBackend::R32CondenserTable => Some("R32"),
        FluidBackend::R410aCondenserTable => Some("R410A"),
    }
}

fn fluid_backend(value: FluidBackend) -> &'static str {
    match value {
        FluidBackend::CoolProp => "CoolProp HEOS",
        FluidBackend::WaterTable => "HEOS water table",
        FluidBackend::R134aSaturationTable => "HEOS R134a saturation table",
        FluidBackend::R134aCondenserTable => "HEOS R134a phase-resolved table",
        FluidBackend::R134aEvaporatorTable => "HEOS R134a low-pressure vapor table",
        FluidBackend::R32CondenserTable => "HEOS R32 phase-resolved table",
        FluidBackend::R410aCondenserTable => "HEOS R410A phase-resolved table",
    }
}
fn air_backend(value: AirBackend) -> &'static str {
    match value {
        AirBackend::CoolProp => "CoolProp humid air",
        AirBackend::IdealMoistAir => "ASHRAE ideal humid air",
    }
}

#[cfg(test)]
mod tests {
    use eframe::App as _;
    use egui::{Event, PointerButton, Rect, Shape, epaint::TextShape};
    use thermocoil_core::{microchannel::LouverFin, model::CondenserFluid};
    use thermocoil_solver::study::{StudyReport, StudySpec};

    use super::*;

    /// The whole app without a window, worked with a pointer as on screen.
    pub(super) struct App {
        pub(super) studio: Studio,
        ctx: Context,
        frame: eframe::Frame,
        folder: PathBuf,
        time_s: f64,
    }

    impl App {
        /// `test` keeps the material catalogs of tests that run at the same
        /// time apart.
        pub(super) fn new(test: &str) -> Self {
            let folder = format!("thermocoil-{test}-{}", std::process::id());
            let folder = std::env::temp_dir().join(folder);
            let ctx = Context::default();
            let creation = eframe::CreationContext::_new_kittest(ctx.clone());
            Self {
                studio: Studio::with_catalog(&creation, folder.join("materials.sqlite")),
                ctx,
                frame: eframe::Frame::_new_kittest(),
                folder,
                time_s: 0.0,
            }
        }

        pub(super) fn close(self) {
            drop(self.studio);
            std::fs::remove_dir_all(self.folder).unwrap();
        }

        /// Saves the project to a file and opens that file, as the dialogs do.
        pub(super) fn reopen(&mut self) {
            let path = self.folder.join("coil.thermocoil.json");
            for action in [FileAction::Save, FileAction::Open] {
                assert!(self.studio.finish(action, &path, &self.ctx));
            }
        }

        /// Exports the rating as a workbook and opens that. Returns its path.
        fn reopen_workbook(&mut self) -> PathBuf {
            let path = self.folder.join("report.xlsx");
            let rating = self.studio.current_rating().unwrap();
            thermocoil_io::write_rating_workbook(&path, rating).unwrap();
            assert!(self.studio.finish(FileAction::Open, &path, &self.ctx));
            path
        }

        /// Opens an example as its menu entry does.
        pub(super) fn open(&mut self, example: fn() -> Project) {
            assert!(!self.studio.unsaved());
            self.studio.leave(Leave::Example(example), &self.ctx);
        }

        fn rate(&mut self) {
            self.studio.run(&self.ctx);
            while self.studio.job.is_some() {
                std::thread::sleep(Duration::from_millis(5));
                self.studio.logic(&self.ctx, &mut self.frame);
            }
        }

        /// Runs the study that the page shows and returns its report.
        fn study(&mut self) -> StudyReport {
            self.click_on(Page::Studies, "Run study");
            while self.studio.studies.busy() {
                std::thread::sleep(Duration::from_millis(5));
                self.studio.logic(&self.ctx, &mut self.frame);
            }
            let film = self.studio.shown_film_mode();
            let (setup, report) = self.studio.studies.to_save(&self.studio.project, film);
            let report = report.unwrap().clone();
            assert!(report.complete);
            assert_eq!(setup.unwrap(), report.spec);
            report
        }

        /// The texts in a window of this size and where each may show.
        fn draw(&mut self, size: [f32; 2], events: Vec<Event>) -> Vec<(TextShape, Rect)> {
            self.time_s += 0.15;
            let input = egui::RawInput {
                time: Some(self.time_s),
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                events,
                ..Default::default()
            };
            let (studio, frame) = (&mut self.studio, &mut self.frame);
            let drawn = self.ctx.run_ui(input, |ui| studio.ui(ui, frame));
            drawn
                .shapes
                .into_iter()
                .filter_map(|clipped| match clipped.shape {
                    Shape::Text(text) => Some((text, clipped.clip_rect)),
                    _ => None,
                })
                .collect()
        }

        /// A page in a window that shows all of it.
        fn page(&mut self, page: Page, events: Vec<Event>) -> Vec<TextShape> {
            self.studio.page = page;
            let texts = self.draw([1440.0, 1800.0], events);
            texts.into_iter().map(|(text, _)| text).collect()
        }

        /// Whether the pages with the dimensions, the airflow and the air film
        /// say that the film is a fixed value.
        pub(super) fn says_that_the_film_stays(&mut self) -> bool {
            let said = [
                (Page::Geometry, FIXED_FILM),
                (Page::Air, FIXED_FILM),
                (Page::Solver, FIXED_FILM_SETUP),
            ]
            .map(|(page, note)| find(&self.page(page, Vec::new()), note).is_some());
            assert!(said == [said[0]; 3], "the pages disagree: {said:?}");
            said[0]
        }

        /// Presses a button or a choice of Simulation setup.
        fn click(&mut self, label: &str) {
            self.click_on(Page::Solver, label);
        }

        fn click_on(&mut self, page: Page, label: &str) {
            // A button writes its icon and its label as one text.
            let texts = self.page(page, Vec::new());
            let named = |text: &&TextShape| {
                let text = text.galley.text();
                text.trim_start_matches(|c: char| !c.is_ascii()) == label
            };
            let text = texts.iter().find(named);
            let text = text.unwrap_or_else(|| panic!("no {label} to click"));
            self.press(page, text.visual_bounding_rect().center());
        }

        fn press(&mut self, page: Page, at: egui::Pos2) {
            let button = |pressed| Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            for event in [Event::PointerMoved(at), button(true), button(false)] {
                self.page(page, vec![event]);
            }
        }

        /// The field or value beside a label, if the page has that label.
        fn beside(&mut self, page: Page, label: &str) -> Option<TextShape> {
            let texts = self.page(page, Vec::new());
            let place = |text: &TextShape| text.visual_bounding_rect();
            let label = place(find(&texts, label)?);
            let left = |text: &TextShape| place(text).left();
            texts
                .iter()
                .filter(|text| left(text) > label.right())
                .filter(|text| (place(text).center().y - label.center().y).abs() < 6.0)
                .min_by(|a, b| left(a).total_cmp(&left(b)))
                .cloned()
        }

        /// Types a number into the field beside a label. Returns what the page
        /// says meanwhile.
        fn enter(&mut self, page: Page, label: &str, number: &str) -> Vec<TextShape> {
            let field = self.beside(page, label);
            let field = field.unwrap_or_else(|| panic!("no field {label}"));
            self.press(page, field.visual_bounding_rect().center());
            let done = Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            [vec![], vec![Event::Text(number.into())], vec![done]]
                .into_iter()
                .flat_map(|events| self.page(page, events))
                .collect()
        }
    }

    fn find<'a>(texts: &'a [TextShape], label: &str) -> Option<&'a TextShape> {
        texts.iter().find(|text| text.galley.text() == label)
    }

    /// The box of the Geometry page that gives each tube row its own length.
    const OWN_ROWS: &str = "Rows have different lengths";

    #[test]
    fn analytical_resolved_air_mass_keeps_a_volume_flow_rating_current() {
        let mut project = Project::illustrative();
        project.air.volume_flow_m3_s = Some(0.2);
        let mut rated = project.clone();
        // The rating's air provider resolves a slightly different mass flow.
        rated.air.dry_air_mass_flow_kg_s.0 *= 1.0002;
        assert!(rated_design(&rated, &project));
        rated.air.volume_flow_m3_s = Some(0.21);
        assert!(!rated_design(&rated, &project));
        let mut edited = project.clone();
        edited.geometry.rows += 1;
        assert!(!rated_design(&project, &edited));
        // An entered mass flow is the input itself.
        project.air.volume_flow_m3_s = None;
        let mut rated = project.clone();
        rated.air.dry_air_mass_flow_kg_s.0 *= 1.0002;
        assert!(!rated_design(&rated, &project));
    }

    /// A condenser with too little refrigerant flow, whose refusal is longer
    /// than one line. With less than 55 kg/(m²·s) the app would select the
    /// low-flow model instead.
    #[test]
    fn illustrative_refusal_is_shown_in_full_in_the_smallest_window() {
        let mut app = App::new("refusal");
        let mut project = Project::illustrative_predicted_condenser(CondenserFluid::R410a);
        project.fluid.mass_flow_kg_s.0 *= 0.15;
        app.studio.replace_project(project, None);
        app.rate();
        let refusal = app.studio.status.clone();
        assert!(app.studio.failed, "{refusal}");
        assert!(
            refusal.contains("Raise the total fluid mass flow"),
            "{refusal}"
        );
        for size in [[1000.0, 665.0], [1440.0, 860.0]] {
            let screen = Rect::from_min_size(egui::Pos2::ZERO, size.into());
            let texts = app.draw(size, Vec::new());
            let (status, clip) = texts
                .iter()
                .find(|(text, _)| text.galley.text() == refusal)
                .expect("the status bar shows the refusal");
            assert!(!status.galley.elided);
            assert!(status.galley.rows.len() > 1);
            let area = status.visual_bounding_rect();
            assert!(clip.contains_rect(area) && screen.contains_rect(area));
            for (other, _) in &texts {
                let apart = !other.visual_bounding_rect().intersects(area);
                assert!(
                    apart || other.galley.text() == refusal,
                    "{} covers the refusal",
                    other.galley.text()
                );
            }
        }
        app.close();
    }

    /// The example names the model of a stratified section, which automatic
    /// selection does not choose. That model refuses another refrigerant before
    /// the rating starts, and a tenth of the flow during the rating. Both times
    /// the app says where to have the models selected, but not for a bore of
    /// zero, which no model takes. The low-flow model then rates the coil with
    /// a tenth of the flow.
    #[test]
    fn illustrative_example_keeps_its_models_until_automatic_selection_is_asked_for() {
        type Edit = fn(&mut Project);
        const OTHERS: &str = "This project keeps its own models. You can select models automatically in Simulation setup.";
        let example = Project::illustrative_stratified_condenser;
        let mut app = App::new("own-models");
        app.open(example);
        assert!(!app.studio.automatic_models);
        assert_eq!(
            app.studio.status,
            "Example loaded. This project keeps its own models. If you change the coil, you can select models automatically in Simulation setup."
        );
        app.rate();
        assert!(!app.studio.failed, "{}", app.studio.status);
        let rating = app.studio.current_rating().unwrap();
        assert_eq!(rating.inputs, example());

        let edits: [(Edit, bool, bool); 3] = [
            (|p| p.geometry.inside_diameter_m.0 = 0.0, true, false),
            (|p| p.fluid.name = "R32".into(), true, true),
            (|p| p.fluid.mass_flow_kg_s.0 /= 10.0, false, true),
        ];
        for (edit, before_the_start, others) in edits {
            app.studio.project = example();
            edit(&mut app.studio.project);
            assert_eq!(app.studio.project.validate_run().is_err(), before_the_start);
            app.rate();
            let refusal = &app.studio.status;
            assert!(app.studio.failed, "{refusal}");
            assert_eq!(refusal.ends_with(OTHERS), others, "{refusal}");
            assert!(!refusal.contains(".."), "{refusal}");
        }

        let page = app.page(Page::Solver, Vec::new());
        for text in [
            "Models from the project file",
            RatingModel::DryR134aStratifiedCondenser.label(),
            AirsideModel::Prescribed.label(),
            "Air film coefficient",
        ] {
            assert!(find(&page, text).is_some(), "{text}");
        }
        app.click("Select models automatically for a fin-and-tube condenser");
        assert!(app.studio.automatic_models);
        assert_eq!(
            app.studio.project.setup.model,
            RatingModel::DryR134aLowFlowCondenser
        );
        app.rate();
        assert!(!app.studio.failed, "{}", app.studio.status);
        app.close();
    }

    /// The film that the first example enters counts as a measured value on the
    /// setup page. The other choice has the app calculate it. The second one
    /// keeps a model of its own and enters the film of bare flat tubes, which
    /// stays when another duty has the models selected. With louvers it names a
    /// correlation, as **Geometry** stores it, and keeps it under automatic
    /// selection.
    #[test]
    fn illustrative_setup_page_shows_where_the_air_film_of_an_example_comes_from() {
        let chosen = |app: &mut App| {
            let page = app.page(Page::Solver, Vec::new());
            ["Correlation", "Measured value"].map(|label| {
                let format = &find(&page, label).expect(label).galley.job.sections[0].format;
                format.color == accent(false)
            })
        };
        let mut app = App::new("air-film");
        app.open(Project::illustrative_condenser);
        assert!(app.studio.automatic_models);
        assert_eq!(chosen(&mut app), [false, true]);
        assert_eq!(app.studio.project, Project::illustrative_condenser());
        app.click("Correlation");
        assert_eq!(chosen(&mut app), [true, false]);
        assert!(!app.studio.project.setup.airside_model.is_prescribed());
        app.studio.saved_project = app.studio.project.clone();

        let flat = || Project::illustrative_condensing_microchannel(CondenserFluid::R32);
        app.open(flat);
        app.click("Evaporator");
        assert!(app.studio.automatic_models);
        assert_eq!(chosen(&mut app), [false, true]);
        let film = |project: &Project| project.setup.air_film_w_m2k;
        assert_eq!(film(&app.studio.project), film(&flat()));
        app.studio.saved_project = app.studio.project.clone();

        app.open(flat);
        assert_eq!(chosen(&mut app), [false, true]);
        app.click("Measured value");
        assert!(!app.studio.automatic_models);
        assert_eq!(app.studio.project, flat());
        let project = &mut app.studio.project;
        project.microchannel.as_mut().unwrap().louver_fin = Some(LouverFin::illustrative());
        project.setup.airside_model = AirsideModel::KimBullardLouverDry;
        for automatic in [false, true] {
            assert_eq!(app.studio.automatic_models, automatic);
            assert_eq!(chosen(&mut app), [true, false]);
            assert!(!app.says_that_the_film_stays());
            if !automatic {
                app.click("Select models automatically for a microchannel (mche) condenser");
            }
        }
        app.close();
    }

    /// Automatic selection writes the film of this wet coil as a number. The
    /// saved project opens with its rating, and the film then follows the
    /// airflow as if the project had never been closed. A measured film stays,
    /// and the app says so.
    #[test]
    fn illustrative_reopened_wet_coil_follows_the_airflow_unless_its_film_was_measured() {
        let mut app = App::new("reopened-wet-coil");
        app.open(|| {
            serde_json::from_str(include_str!(
                "../../../examples/grooved-chilled-water.thermocoil.json"
            ))
            .unwrap()
        });
        app.studio.project.setup.segments_per_leg = 4;
        let more_air = |studio: &mut Studio| {
            studio.project.air.dry_air_mass_flow_kg_s.0 *= 1.5;
            studio.auto_configure();
            studio.project.setup.air_film_w_m2k
        };
        for (choice, measured) in [("Correlation", None), ("Measured value", Some(61.3))] {
            app.click(choice);
            let stays = measured.is_some();
            if let Some(film) = measured {
                app.studio.project.setup.air_film_w_m2k = film;
            }
            app.rate();
            let studio = &mut app.studio;
            assert!(!studio.failed, "{}", studio.status);
            let heat = studio.current_rating().unwrap().heat_to_air_w;
            let saved = studio.project.clone();
            assert!(saved.setup.airside_model.is_prescribed());
            let never_closed = more_air(studio);
            studio.project = saved.clone();
            studio.auto_configure();

            app.reopen();
            let studio = &app.studio;
            assert!(studio.automatic_models && !studio.unsaved(), "{choice}");
            assert_eq!(studio.project, saved, "{choice}");
            assert!(studio.status.ends_with(" with its rating."));
            assert_eq!(studio.current_rating().unwrap().heat_to_air_w, heat);
            assert_eq!(app.says_that_the_film_stays(), stays, "{choice}");
            let reopened = more_air(&mut app.studio);
            assert_eq!(reopened, never_closed, "{choice}");
            assert_eq!(reopened == saved.setup.air_film_w_m2k, stays, "{choice}");
        }
        app.close();
    }

    /// The film of this wet coil follows from a correlation, so a study
    /// calculates it for each design, and a design opens with its own film. The
    /// engineer can keep the film of the open coil instead. A measured film
    /// stays in every design, also one with the calculated number.
    #[test]
    fn illustrative_study_calculates_the_film_of_each_design_unless_it_is_kept_or_measured() {
        const KEEP: &str = "Keep the air film of the open coil";
        const NOTES: [&str; 4] = [
            "The air film is calculated for each design by Wang et al. (2000) · dry plain fin, as for the open coil.",
            "Every design keeps the air film of the open coil, even when the fins or the airflow change.",
            "This project uses a fixed air film coefficient. Every design keeps it, even when the fins or the airflow change.",
            KEEP,
        ];
        let mut app = App::new("study-film");
        app.open(|| {
            serde_json::from_str(include_str!(
                "../../../examples/grooved-chilled-water.thermocoil.json"
            ))
            .unwrap()
        });
        let mut coil = app.studio.project.clone();
        coil.setup.segments_per_leg = 4;
        let mut measured = coil.clone();
        measured.setup.air_film_w_m2k = 61.3;
        let says = |app: &mut App| {
            // The first look at the page sets up the study.
            app.page(Page::Studies, Vec::new());
            let page = app.page(Page::Studies, Vec::new());
            NOTES.map(|note| find(&page, note).is_some())
        };
        let [follows, kept, fixed] = [
            [true, false, false, true],
            [false, true, false, true],
            [false, false, true, false],
        ];
        // The last column is what the page says once the file is reopened. The
        // file cannot tell that the calculated number was measured, but keeps
        // it for every design. Another number needs no such note in the file.
        let setup = Page::Solver;
        for (open, page, choice, before, after, reopened) in [
            (&coil, setup, "Correlation", follows, follows, follows),
            (&coil, Page::Studies, KEEP, follows, kept, kept),
            (&coil, setup, "Measured value", follows, fixed, kept),
            (&measured, setup, "Measured value", fixed, fixed, fixed),
        ] {
            app.studio.replace_project(open.clone(), None);
            assert_eq!(says(&mut app), before, "{choice}");
            app.click_on(page, choice);
            assert_eq!(app.studio.project, *open, "{choice}");
            let calculated = after == follows;
            assert_eq!(says(&mut app), after, "{choice}");
            let report = app.study();
            assert_eq!(report.spec.keep_air_film, reopened == kept, "{choice}");
            let model = calculated.then_some(AirsideModel::WangDry);
            assert_eq!(report.air_film_model, model, "{choice}");
            let path = app.folder.join("study.json");
            assert!(app.studio.finish(FileAction::StudySetup, &path, &app.ctx));
            let setup: StudySpec = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(setup, report.spec, "{choice}");
            app.reopen();
            assert_eq!(says(&mut app), reopened, "{choice}");

            app.click_on(Page::Studies, "Open this design");
            let design = app.studio.project.clone();
            assert_ne!(design.geometry, open.geometry, "{choice}");
            let films = [&design, open].map(|project| project.setup.air_film_w_m2k);
            assert_eq!(films[0] != films[1], calculated, "{choice}: {films:?}");
            let listed = report.cases.iter().map(|case| case.air_film_w_m2k);
            let found = listed.flatten().any(|film| film == films[0]);
            assert_eq!(found, calculated, "{choice}");
            assert_eq!(app.says_that_the_film_stays(), !calculated, "{choice}");
            let status = "Study design opened. Save it as a new project.";
            assert_eq!(app.studio.status, status, "{choice}");
        }
        app.close();
    }

    /// A project whose models automatic selection would change keeps them, and
    /// the status bar says so after what was opened: a project file, a report
    /// in a workbook, or a design. The designs are those of studies that varied
    /// the refrigerant flow and the airflow.
    #[test]
    fn illustrative_status_says_when_an_opened_project_keeps_its_own_models() {
        let mut app = App::new("keeps-models");
        app.open(Project::illustrative_stratified_condenser);
        app.rate();
        app.reopen();
        let file = app.studio.project_path.clone().unwrap();
        assert!(!app.studio.automatic_models);
        assert_eq!(
            app.studio.status,
            format!("Opened {} with its rating. {KEEPS_MODELS}", file.display())
        );
        let workbook = app.reopen_workbook();
        let studio = &mut app.studio;
        assert!(!studio.automatic_models);
        assert_eq!(
            studio.status,
            format!("Opened {}. {KEEPS_MODELS}", workbook.display())
        );
        let mut less_flow = Project::illustrative_condenser();
        less_flow.fluid.mass_flow_kg_s.0 /= 10.0;
        let mut more_air = Project::illustrative_condenser();
        more_air.air.dry_air_mass_flow_kg_s.0 *= 1.5;
        for (design, keeps) in [(less_flow, true), (more_air, false)] {
            studio.open_design(design.clone());
            assert_eq!(studio.project, design);
            assert_eq!(studio.automatic_models, !keeps);
            let opened = "Study design opened. Save it as a new project.";
            let models = if keeps {
                format!(" {KEEPS_MODELS}")
            } else {
                String::new()
            };
            assert_eq!(studio.status, format!("{opened}{models}"));
        }
        app.close();
    }

    /// With extrapolation off, automatic selection refuses this coil, because
    /// it takes the flow of both segments for that of one. The stored models
    /// rate it, so a design, a file with a rating and a workbook keep them. A
    /// coil without a rating goes on as if it had never been closed.
    #[test]
    fn illustrative_refused_project_keeps_its_models_only_if_they_have_rated_it() {
        let mut project: Project = serde_json::from_str(include_str!(
            "../../../examples/dry-r134a-condenser-v-pair.thermocoil.json"
        ))
        .unwrap();
        project.setup.applicability = Applicability::Published;
        let mut app = App::new("refused");
        app.studio.replace_project(project.clone(), None);
        app.reopen();
        app.rate();
        assert!(app.studio.failed && app.studio.automatic_models);
        assert!(app.studio.status.starts_with("No published tube-side"));

        app.studio.open_design(project.clone());
        assert!(!app.studio.automatic_models);
        app.rate();
        assert!(!app.studio.failed, "{}", app.studio.status);
        app.reopen();
        assert!(app.studio.current_rating().is_some());
        assert!(!app.studio.automatic_models);
        assert!(app.studio.status.ends_with(KEEPS_MODELS));
        assert_eq!(app.studio.project, project);
        app.reopen_workbook();
        assert!(!app.studio.automatic_models);
        assert_eq!(app.studio.project, project);

        // A saved rating can be of inputs that no model takes.
        project.geometry.inside_diameter_m.0 = 0.0;
        app.studio.open_design(project);
        assert!(app.studio.automatic_models);
        app.close();
    }

    /// A file that asks for an entered air film but holds none cannot run. It
    /// opens with a film from a correlation.
    #[test]
    fn illustrative_project_that_cannot_run_opens_with_other_models() {
        let mut project = Project::illustrative_condenser();
        project.setup.air_film_w_m2k = 0.0;
        assert!(project.validate_run().is_err());
        let mut app = App::new("cannot-run");
        app.studio.replace_project(project, None);
        app.rate();
        assert!(app.studio.automatic_models);
        assert!(app.studio.current_rating().is_some());
        app.close();
    }

    /// A coil that still lacks its tube pitch opens with the film that was
    /// entered for it. The pitch does not replace that film later.
    #[test]
    fn illustrative_unfinished_project_keeps_the_film_that_was_entered() {
        let coil = || Project::illustrative_predicted_airside(false);
        let pitch = coil().geometry.transverse_pitch_m;
        let mut app = App::new("unfinished");
        for mode in [AirFilmMode::Automatic, AirFilmMode::Entered] {
            app.open(coil);
            let studio = &mut app.studio;
            studio.air_film_mode = mode;
            studio.project.geometry.transverse_pitch_m.0 = 0.0;
            studio.auto_configure();
            let entered = mode == AirFilmMode::Entered;
            if entered {
                studio.project.setup.air_film_w_m2k = 61.3;
            }
            app.reopen();
            let studio = &mut app.studio;
            assert!(studio.automatic_models && studio.project.validate_run().is_err());
            assert_eq!(studio.air_film_mode, mode);
            studio.project.geometry.transverse_pitch_m = pitch;
            studio.auto_configure();
            assert!(studio.selection.as_ref().unwrap().is_ready());
            let setup = &studio.project.setup;
            assert_eq!(setup.airside_model.is_prescribed(), entered);
            assert!(!entered || setup.air_film_w_m2k == 61.3);
            studio.saved_project = studio.project.clone();
        }
        app.close();
    }

    /// These plain-fin coils were saved with an estimated air film, although
    /// the correlation covers their airflow. The project of a dry coil names
    /// the estimate, and that of a fouled one holds the film as a number. Both
    /// are rated as they were saved, and the app says how to have the film
    /// calculated. That then uses the correlation.
    #[test]
    fn illustrative_projects_saved_with_the_estimate_keep_it_until_it_is_replaced() {
        let mut dry = Project::illustrative_predicted_airside(false);
        dry.air.dry_air_mass_flow_kg_s.0 /= 4.0;
        dry.setup.airside_model = AirsideModel::FinChannel;
        let mut app = App::new("saved-with-the-estimate");
        app.studio.replace_project(dry.clone(), None);
        app.rate();
        let rating = app.studio.current_rating().unwrap();
        let channel = rating.channel_airside_performance.unwrap();
        let mut fouled = dry.clone();
        fouled.setup.airside_model = AirsideModel::Prescribed;
        fouled.setup.air_film_w_m2k = channel.film_w_m2k;
        fouled.setup.air_fouling_m2k_w = 1e-4;
        for (saved, replace) in [
            (
                dry,
                "Select models automatically for a fin-and-tube water coil",
            ),
            (fouled, "Correlation"),
        ] {
            app.studio.replace_project(saved.clone(), None);
            app.rate();
            let heat = app.studio.current_rating().unwrap().heat_to_air_w;
            app.reopen();
            let studio = &app.studio;
            assert_eq!(studio.project, saved, "{replace}");
            assert_eq!(studio.current_rating().unwrap().heat_to_air_w, heat);
            let named = !saved.setup.airside_model.is_prescribed();
            assert_eq!(studio.status.ends_with(KEEPS_MODELS), named, "{replace}");
            assert_eq!(app.says_that_the_film_stays(), !named, "{replace}");

            app.click(replace);
            assert!(!app.says_that_the_film_stays(), "{replace}");
            let film = &app.studio.selection.as_ref().unwrap().air_film;
            let correlation = AirsideModel::WangDry.label();
            assert!(film.label().contains(correlation), "{}", film.label());
            app.rate();
            let rating = app.studio.current_rating().unwrap();
            assert_ne!(rating.heat_to_air_w, heat, "{replace}");
            app.studio.saved_project = app.studio.project.clone();
        }
        app.close();
    }

    /// A measured film belongs to the fins that it was measured on. For another
    /// fin profile, the app calculates the film as soon as it can.
    #[test]
    fn illustrative_another_fin_profile_replaces_a_measured_film() {
        let measured = |mut project: Project| {
            project.setup.airside_model = AirsideModel::Prescribed;
            project.setup.air_film_w_m2k = 61.3;
            project
        };
        let round = measured(Project::illustrative_herringbone_airside(None));
        let flat = measured(Project::illustrative_louvered_microchannel());
        let mut app = App::new("other-fins");
        for (coil, profiles, correlation) in [
            (
                round,
                ["Herringbone", "Slit (bridge)", "Louvered"],
                AirsideModel::WangLouverDry,
            ),
            (
                flat,
                ["Louvered", "Bare tubes", "Louvered"],
                AirsideModel::KimBullardLouverDry,
            ),
        ] {
            let path = Some("coil.thermocoil.json".into());
            app.studio.replace_project(coil, path);
            assert!(app.studio.automatic_models);
            assert_eq!(app.studio.air_film_mode, AirFilmMode::Entered);
            for shown_and_next in profiles.windows(2) {
                for label in shown_and_next {
                    app.click_on(Page::Geometry, label);
                }
                assert_eq!(app.studio.air_film_mode, AirFilmMode::Automatic);
                assert_ne!(app.studio.project.setup.air_film_w_m2k, 61.3);
            }
            if let Some(fin) = &mut app.studio.project.geometry.fin
                && let Some(louver) = &mut fin.louver
            {
                (louver.height_m, louver.pitch_m) = (LengthM(0.0011), LengthM(0.0024));
            }
            app.studio.auto_configure();
            let studio = &mut app.studio;
            assert_eq!(studio.project.setup.airside_model, correlation);
            assert!(studio.selection.as_ref().unwrap().is_ready());
            studio.saved_project = studio.project.clone();
        }
        app.close();
    }

    /// Ticking the box gives each row the length it has, so the coil stays the
    /// same coil. Each row then has a field, and the finned length follows the
    /// farthest row end. Lengths that leave with their rows come back with
    /// them, and the page says when there are too many rows to list.
    #[test]
    fn illustrative_geometry_page_takes_a_length_for_each_tube_row() {
        const PAGE: Page = Page::Geometry;
        const MOST: &str = "This page lists the lengths of up to 64 rows.";
        let shown = |app: &App| {
            let g = &app.studio.project.geometry;
            let rows = g.row_lengths_m.iter().flatten();
            let rows: Vec<f64> = rows.map(|row| row.mm().round()).collect();
            (rows, g.finned_length_m.mm().round())
        };
        let mut app = App::new("row-lengths");
        app.open(Project::illustrative);
        app.rate();
        let heat = |app: &App| app.studio.current_rating().unwrap().heat_to_air_w;
        let equal = heat(&app);
        assert!(app.beside(PAGE, "Row 1 length").is_none());

        app.click_on(PAGE, OWN_ROWS);
        assert_eq!(shown(&app), (vec![600.0; 3], 600.0));
        assert!(app.studio.unsaved() && app.studio.current_rating().is_none());
        app.rate();
        assert_eq!(heat(&app), equal);

        app.enter(PAGE, "Row 3 length", "360");
        assert_eq!(shown(&app), (vec![600.0, 600.0, 360.0], 600.0));
        let plates = |texts: Vec<TextShape>| -> Vec<String> {
            let count = |text: &TextShape| {
                let text = text.galley.text();
                text.split("Fin plates ").nth(1).map(str::to_owned)
            };
            texts.iter().filter_map(count).collect()
        };
        let before = plates(app.page(PAGE, Vec::new()));
        let typed = plates(app.enter(PAGE, "Row 1 length", "700"));
        assert_eq!(shown(&app), (vec![700.0, 600.0, 360.0], 700.0));
        // The fin plates of a typed length count at once, not a frame later.
        let after = plates(app.page(PAGE, Vec::new()));
        assert_ne!(before, after);
        assert_eq!(typed, [before, after.clone(), after].concat());
        let farthest = app.beside(PAGE, "Finned length").unwrap();
        assert_eq!(farthest.galley.text(), "700.0 mm");

        for (rows, lengths) in [
            ("2", vec![700.0, 600.0]),
            ("4", vec![700.0, 600.0, 360.0, 360.0]),
            ("100", vec![700.0, 600.0, 360.0, 360.0]),
            ("3", vec![700.0, 600.0, 360.0]),
        ] {
            app.enter(PAGE, "Rows", rows);
            assert_eq!(shown(&app), (lengths, 700.0), "{rows} rows");
            let page = app.page(PAGE, Vec::new());
            assert_eq!(find(&page, MOST).is_some(), rows == "100");
            let refusal = "enter one finned length for each of the 100 tube rows (4 given)";
            let refused = page.iter().any(|text| text.galley.text().contains(refusal));
            assert_eq!(refused, rows == "100");
        }

        app.click_on(PAGE, OWN_ROWS);
        assert_eq!(shown(&app), (vec![], 700.0));
        app.enter(PAGE, "Finned length", "600");
        app.rate();
        assert_eq!(heat(&app), equal);
        app.close();
    }

    /// The last of three rows ends 240 mm before the others. The page shows
    /// the air along both stretches, and no spread of one path's outlet. The
    /// file and the workbook keep the row lengths.
    #[test]
    fn illustrative_results_page_lists_the_air_between_the_row_ends() {
        const TEXTS: [&str; 3] = [
            "Between the row ends",
            "0–360 mm, rows 1–3",
            "360–600 mm, rows 1–2",
        ];
        let mut app = App::new("row-ends");
        app.open(Project::illustrative);
        app.rate();
        let lists = |app: &mut App| {
            let page = app.page(Page::Results, Vec::new());
            assert!(find(&page, "Straight tube friction").is_some());
            assert!(find(&page, "Circuit outlet spread").is_none());
            TEXTS.map(|text| find(&page, text).is_some())
        };
        assert_eq!(lists(&mut app), [false; 3]);
        app.click_on(Page::Geometry, OWN_ROWS);
        app.enter(Page::Geometry, "Row 3 length", "360");
        app.rate();
        assert!(!app.studio.failed, "{}", app.studio.status);
        assert_eq!(lists(&mut app), [true; 3]);

        let coil = app.studio.project.clone();
        app.reopen();
        assert_eq!(app.studio.project, coil);
        assert!(!app.studio.unsaved());
        assert_eq!(lists(&mut app), [true; 3]);
        app.reopen_workbook();
        assert_eq!(app.studio.project, coil);
        app.close();
    }

    /// Segment 2 has a core of its own here, whose last row is shorter.
    #[test]
    fn illustrative_second_segment_takes_row_lengths_of_its_own() {
        const PAGE: Page = Page::Geometry;
        let mut project: Project = serde_json::from_str(include_str!(
            "../../../examples/dry-r134a-condenser-v-pair.thermocoil.json"
        ))
        .unwrap();
        project.setup.segments_per_leg = 4;
        let own = thermocoil_core::segments::SecondSegment::own_from(&project);
        project.second_segment.as_mut().unwrap().own = Some(own);
        let mut app = App::new("segment-rows");
        app.studio.replace_project(project.clone(), None);
        app.click_on(PAGE, "Segment 2");
        app.click_on(PAGE, OWN_ROWS);
        app.enter(PAGE, "Row 3 length", "900");
        let edited = &app.studio.project;
        assert_eq!(edited.geometry, project.geometry);
        let second = edited.second_segment.as_ref().unwrap();
        let g = &second.own.as_ref().unwrap().geometry;
        let lengths = [1.1, 1.1, 0.9].map(LengthM).to_vec();
        assert_eq!(g.row_lengths_m, Some(lengths));
        assert_eq!(g.finned_length_m, LengthM(1.1));
        app.click_on(PAGE, "Segment 1");
        assert!(app.beside(PAGE, "Row 1 length").is_none());

        app.rate();
        assert!(!app.studio.failed, "{}", app.studio.status);
        let page = app.page(Page::Results, Vec::new());
        for text in [
            "Segment 2, 0–900 mm, rows 1–3",
            "Segment 2, 900–1100 mm, rows 1–2",
        ] {
            assert!(find(&page, text).is_some(), "{text}");
        }
        app.close();
    }

    #[test]
    fn illustrative_cancelled_rating_says_nothing_about_the_models() {
        let mut app = App::new("cancelled");
        app.open(Project::illustrative_stratified_condenser);
        for (cancelled, status) in [
            (true, "Simulation cancelled"),
            (
                false,
                "Simulation cancelled. This project keeps its own models. You can select models automatically in Simulation setup.",
            ),
        ] {
            let (sender, finished) = mpsc::sync_channel(1);
            sender.send(Err(Error::Cancelled)).unwrap();
            let count = || Arc::new(AtomicUsize::new(0));
            app.studio.job = Some(Job {
                finished,
                done: count(),
                total: count(),
                trial: count(),
                cancel: Arc::new(AtomicBool::new(cancelled)),
            });
            app.studio.logic(&app.ctx, &mut app.frame);
            assert_eq!(app.studio.status, status);
        }
        app.close();
    }

    /// Without the width, the slit fins of larger tubes keep the estimate, so
    /// the page must ask for it and tell an unknown width from a real one.
    #[test]
    fn illustrative_slit_fins_ask_for_the_width_and_keep_it_unknown_at_zero() {
        let mut slits = FinSlits {
            height_m: LengthM(0.0007),
            count_per_row: 7,
            width_m: None,
            both_sides: false,
        };
        let page = |slits: &mut FinSlits| {
            let ctx = egui::Context::default();
            style::install_fonts(&ctx);
            style::theme(&ctx, false);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(420.0, 800.0),
                )),
                ..Default::default()
            };
            let mut changed = false;
            let drawn = ctx.run_ui(input, |ui| changed |= fin_slits(ui, slits));
            let mut texts = Vec::new();
            for clipped in &drawn.shapes {
                if let egui::Shape::Text(text) = &clipped.shape {
                    texts.push(text.galley.text().to_owned());
                }
            }
            (texts, changed)
        };
        let before = slits;
        let (texts, changed) = page(&mut slits);
        for label in ["Slit height", "Slit width", "Slits per tube row"] {
            assert!(texts.iter().any(|text| text == label), "{label}: {texts:?}");
        }
        assert_eq!((slits, changed), (before, false));
        slits.width_m = Some(LengthM(0.001));
        let entered = slits;
        let (_, changed) = page(&mut slits);
        assert_eq!((slits, changed), (entered, false));
        // A width set back to zero is unknown again.
        slits.width_m = Some(LengthM(0.0));
        let (_, changed) = page(&mut slits);
        assert_eq!((slits, changed), (before, true));
    }
}
