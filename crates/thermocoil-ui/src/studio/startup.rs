use super::{
    Studio, error_color,
    files::{FileAction, Leave},
    style::{action, bar_button, hint, icon, icon_button, primary, section},
};
use eframe::egui::{self, Context, TextEdit, Ui};
use std::{path::PathBuf, sync::mpsc};
use thermocoil_core::{
    model::{
        AirProperties, CondenserFluid, FluidBackend, FluidInput, FluidProperties, HumidityInput,
        Phase, Project,
    },
    units::{PressurePa, TemperatureK},
};
use thermocoil_properties::{CoolProp, heos_fluid_reference};

type Example = fn() -> Project;
type CheckResult = Result<String, String>;

const REFRIGERANT: &[(&str, Example)] = &[
    ("R410A condenser · cabinet with the fan in front", || {
        serde_json::from_str(include_str!(
            "../../../../examples/r410a-front-fan-cabinet.thermocoil.json"
        ))
        .expect("included front-fan cabinet")
    }),
    (
        "R410A U-shaped condenser · cabinet with the fan on top",
        || {
            serde_json::from_str(include_str!(
                "../../../../examples/r410a-top-fan-cabinet.thermocoil.json"
            ))
            .expect("included top-fan cabinet")
        },
    ),
    ("R410A condenser · inner-grooved tube", || {
        serde_json::from_str(include_str!(
            "../../../../examples/grooved-r410a-condenser.thermocoil.json"
        ))
        .expect("included grooved-tube condenser")
    }),
    ("R410A wet evaporator · inner-grooved tube", || {
        serde_json::from_str(include_str!(
            "../../../../examples/grooved-r410a-wet-evaporator.thermocoil.json"
        ))
        .expect("included grooved-tube evaporator")
    }),
    ("R32 microchannel evaporator · subcooled inlet", || {
        serde_json::from_str(include_str!(
            "../../../../examples/r32-subcooled-microchannel-evaporator.thermocoil.json"
        ))
        .expect("included R32 subcooled-inlet case")
    }),
    ("R410A microchannel evaporator · subcooled inlet", || {
        serde_json::from_str(include_str!(
            "../../../../examples/r410a-subcooled-microchannel-evaporator.thermocoil.json"
        ))
        .expect("included R410A subcooled-inlet case")
    }),
    ("R32 microchannel evaporator · fully wet louvers", || {
        serde_json::from_str(include_str!(
            "../../../../examples/r32-predicted-wet-louver.thermocoil.json"
        ))
        .expect("included R32 wet louver case")
    }),
    ("R410A microchannel evaporator · fully wet louvers", || {
        serde_json::from_str(include_str!(
            "../../../../examples/r410a-predicted-wet-louver.thermocoil.json"
        ))
        .expect("included R410A wet louver case")
    }),
    ("R32 condenser · low flow", || {
        serde_json::from_str(include_str!(
            "../../../../examples/dry-r32-low-flow-condenser.thermocoil.json"
        ))
        .expect("included R32 low-flow case")
    }),
    ("R410A condenser · low flow", || {
        serde_json::from_str(include_str!(
            "../../../../examples/dry-r410a-low-flow-condenser.thermocoil.json"
        ))
        .expect("included R410A low-flow case")
    }),
    ("R32 microchannel condenser · full path", || {
        serde_json::from_str(include_str!(
            "../../../../examples/r32-full-microchannel-condenser.thermocoil.json"
        ))
        .expect("included R32 microchannel example")
    }),
    ("R410A microchannel condenser · full path", || {
        serde_json::from_str(include_str!(
            "../../../../examples/r410a-full-microchannel-condenser.thermocoil.json"
        ))
        .expect("included R410A microchannel example")
    }),
    ("R32 microchannel · saturated condensation", || {
        Project::illustrative_condensing_microchannel(CondenserFluid::R32)
    }),
    ("R410A microchannel · saturated condensation", || {
        Project::illustrative_condensing_microchannel(CondenserFluid::R410a)
    }),
    ("R32 microchannel · saturated boiling", || {
        Project::illustrative_boiling_microchannel(CondenserFluid::R32)
    }),
    ("R410A microchannel · saturated boiling", || {
        Project::illustrative_boiling_microchannel(CondenserFluid::R410a)
    }),
    ("R32 evaporator · full path", || {
        Project::illustrative_full_evaporator(CondenserFluid::R32)
    }),
    ("R410A evaporator · full path", || {
        Project::illustrative_full_evaporator(CondenserFluid::R410a)
    }),
    ("R32 condenser · predicted airside", || {
        Project::illustrative_predicted_condenser(CondenserFluid::R32)
    }),
    ("R410A condenser · predicted airside", || {
        Project::illustrative_predicted_condenser(CondenserFluid::R410a)
    }),
    ("R32 boiling · partly wet plain fin", || {
        Project::illustrative_boiling(CondenserFluid::R32, true)
    }),
    ("R410A boiling · partly wet plain fin", || {
        Project::illustrative_boiling(CondenserFluid::R410a, true)
    }),
    ("R32 condenser · fan operating point", || {
        Project::illustrative_condenser_fan(CondenserFluid::R32, false)
    }),
    ("R410A herringbone condenser · fan operating point", || {
        Project::illustrative_condenser_fan(CondenserFluid::R410a, true)
    }),
    ("R32 condenser · dry herringbone", || {
        Project::illustrative_herringbone_airside(Some(CondenserFluid::R32))
    }),
    ("R410A condenser · dry herringbone", || {
        Project::illustrative_herringbone_airside(Some(CondenserFluid::R410a))
    }),
    (
        "R134a condenser · complete path",
        Project::illustrative_condenser,
    ),
    ("R134a condenser · two segments in a V", || {
        serde_json::from_str(include_str!(
            "../../../../examples/dry-r134a-condenser-v-pair.thermocoil.json"
        ))
        .expect("included V-pair condenser")
    }),
    ("R134a condenser · sized inlet and outlet headers", || {
        serde_json::from_str(include_str!(
            "../../../../examples/dry-r134a-condenser-headers.thermocoil.json"
        ))
        .expect("included header condenser")
    }),
    (
        "R134a condenser · low flow",
        Project::illustrative_low_flow_condenser,
    ),
    (
        "R134a condensation · stratified section",
        Project::illustrative_stratified_condenser,
    ),
    (
        "R134a evaporator · dryout to superheat",
        Project::illustrative_evaporator,
    ),
];

const WATER: &[(&str, Example)] = &[
    ("Chilled water · inner-grooved tube", || {
        serde_json::from_str(include_str!(
            "../../../../examples/grooved-chilled-water.thermocoil.json"
        ))
        .expect("included grooved-tube water coil")
    }),
    ("Hot water · dry plain fin", || {
        Project::illustrative_predicted_airside(false)
    }),
    ("Hot water · dry herringbone", || {
        Project::illustrative_herringbone_airside(None)
    }),
    (
        "Chilled water · partly wet plain fin",
        Project::illustrative_wet_plate_fin,
    ),
    (
        "Chilled water · predicted partly wet airside",
        Project::illustrative_partly_wet_airside,
    ),
    ("Chilled water · fully wet plain fin", || {
        Project::illustrative_predicted_airside(true)
    }),
    (
        "Hot water · balanced circuits",
        Project::illustrative_balanced_circuits,
    ),
    (
        "Water · multiport liquid microchannel",
        Project::illustrative_microchannel,
    ),
    (
        "Hot water · dry louvered microchannel",
        Project::illustrative_louvered_microchannel,
    ),
    (
        "Hot water · distributed microchannel headers",
        Project::illustrative_distributed_headers,
    ),
    (
        "Hot water · same-end microchannel headers",
        Project::illustrative_same_end_headers,
    ),
];

pub(super) struct Startup {
    renderer: String,
    pub(super) setup_open: bool,
    pub(super) new_open: bool,
    check_worker: Option<(String, mpsc::Receiver<CheckResult>)>,
    check_result: Option<(String, CheckResult)>,
    fluid_probe: Option<mpsc::Receiver<CheckResult>>,
    blend: Option<Blend>,
}

struct Blend {
    components: Vec<(String, f64)>,
    error: Option<String>,
}

impl Startup {
    pub(super) fn new(creation: &eframe::CreationContext<'_>) -> Self {
        let renderer = creation.wgpu_render_state.as_ref().map_or_else(
            || "OpenGL compatibility mode (2D)".into(),
            |state| {
                let adapter = state.adapter.get_info();
                format!("{:?} · {}", adapter.backend, adapter.name)
            },
        );
        Self {
            renderer,
            setup_open: false,
            new_open: false,
            check_worker: None,
            check_result: None,
            fluid_probe: None,
            blend: None,
        }
    }

    pub(super) fn dialog_open(&self) -> bool {
        self.setup_open || self.new_open || self.blend.is_some()
    }

    pub(super) fn open_blend(&mut self) {
        self.blend = Some(Blend {
            components: vec![(String::new(), 0.5), (String::new(), 0.5)],
            error: None,
        });
    }

    pub(super) fn poll(&mut self) {
        if let Some((_, received)) = &self.check_worker {
            let result = match received.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err("The CoolProp check closed before returning a result.".into())
                }
            };
            let (name, _) = self.check_worker.take().expect("active check");
            self.check_result = Some((name, result));
        }
    }

    fn check_coolprop(&mut self, name: String, ctx: Context) {
        let path = PathBuf::from(&name);
        let (sender, received) = mpsc::sync_channel(1);
        match std::thread::Builder::new()
            .name("coolprop-setup-check".into())
            .spawn(move || {
                let _ = sender.send(probe(path));
                ctx.request_repaint();
            }) {
            Ok(_) => {
                self.check_result = None;
                self.check_worker = Some((name, received));
            }
            Err(error) => {
                self.check_result = Some((
                    name,
                    Err(format!("Could not start CoolProp check. {error}")),
                ))
            }
        }
    }
}

fn probe(path: PathBuf) -> CheckResult {
    let run = || -> thermocoil_core::Result<String> {
        let provider = CoolProp::open(&path)?;
        let pressure_pa = PressurePa(101_325.0);
        let temperature_k = TemperatureK(298.15);
        let water = provider.flash(
            "Water",
            FluidInput::Pt {
                pressure_pa,
                temperature_k,
            },
        )?;
        let air = provider.at_temperature(
            pressure_pa,
            temperature_k,
            HumidityInput::RelativeHumidity(0.50),
        )?;
        if water.phase != Phase::Liquid
            || !(990.0..1000.0).contains(&water.density_kg_m3)
            || !(0.009..0.011).contains(&air.humidity_ratio_kg_kgda)
        {
            return Err(thermocoil_core::Error::Property("CoolProp returned an unexpected result for the water or humid-air reference state.".into()));
        }
        for name in ["R32", "R410A"] {
            let state = provider.flash(
                name,
                FluidInput::Pq {
                    pressure_pa: PressurePa(2_450_000.0),
                    molar_quality: 0.5,
                },
            )?;
            if state.phase != Phase::TwoPhase {
                return Err(thermocoil_core::Error::Property(format!(
                    "CoolProp did not return a saturated {name} state."
                )));
            }
        }
        Ok(format!(
            "CoolProp {} connected. R32, R410A, water and humid air verified.",
            FluidProperties::version(&provider)
        ))
    };
    run().map_err(|error| error.to_string())
}

impl Studio {
    pub(super) fn poll_fluid_probe(&mut self) {
        if let Some(received) = &self.startup.fluid_probe {
            let result = match received.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err("The CoolProp inlet check ended before returning a result.".into())
                }
                Err(mpsc::TryRecvError::Empty) => return,
            };
            self.startup.fluid_probe = None;
            self.failed = result.is_err();
            self.status = result.unwrap_or_else(|message| message);
        }
    }

    pub(super) fn fluid_probe_controls(&mut self, ui: &mut Ui) {
        let library = self.coolprop_library();
        if !ui
            .add_enabled(
                self.startup.fluid_probe.is_none() && library.is_some(),
                egui::Button::new("Check inlet state"),
            )
            .clicked()
        {
            return;
        }
        let Some(library) = library else { return };
        let name = self.project.fluid.name.clone();
        let input = self.project.fluid.state;
        let ctx = ui.ctx().clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        match std::thread::Builder::new()
            .name("coolprop-fluid-probe".into())
            .spawn(move || {
                let result = CoolProp::open(&library)
                    .and_then(|provider| provider.flash(&name, input))
                    .map(|state| {
                        let phase = match state.phase {
                            Phase::Liquid => "Liquid",
                            Phase::Gas => "Vapor",
                            Phase::TwoPhase => "Two-phase",
                            Phase::Supercritical => "Supercritical",
                            Phase::SupercriticalGas => "Supercritical vapor",
                            Phase::SupercriticalLiquid => "Supercritical liquid",
                            Phase::CriticalPoint => "Critical point",
                        };
                        format!(
                            "{} · {} · {:.2} °C · {:.4} kg/m³",
                            name,
                            phase,
                            state.temperature_k.celsius(),
                            state.density_kg_m3,
                        )
                    })
                    .map_err(|error| error.to_string());
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(_) => {
                self.startup.fluid_probe = Some(receiver);
                self.status = "Checking refrigerant state…".into();
                self.failed = false;
            }
            Err(error) => {
                self.status = format!("Cannot start the CoolProp inlet check. {error}");
                self.failed = true;
            }
        }
    }

    pub(super) fn example_menu(&mut self, ui: &mut Ui) {
        egui::containers::menu::MenuButton::from_button(bar_button(ui, icon::EXAMPLES, "Examples"))
            .ui(ui, |ui| {
                for (label, examples) in
                    [("Refrigerant coils", REFRIGERANT), ("Water coils", WATER)]
                {
                    ui.menu_button(label, |ui| {
                        for (label, make) in examples {
                            if ui.button(*label).clicked() {
                                self.leave(Leave::Example(*make), ui.ctx());
                                ui.close();
                            }
                        }
                    });
                }
            });
    }

    pub(super) fn startup_dialogs(&mut self, ctx: &Context) {
        self.new_project_dialog(ctx);
        self.blend_dialog(ctx);
        if !self.startup.setup_open {
            return;
        }
        let dialog = egui::Modal::new(egui::Id::new("setup")).show(ctx, |ui| {
            ui.set_width(500.0);
            ui.heading("Setup");
            section(ui, "Refrigerant and air properties");
            let busy = self.startup.check_worker.is_some();
            ui.add_enabled_ui(!busy && !self.files.busy(), |ui| {
                ui.horizontal(|ui| {
                    let browse = action(ui, icon::OPEN, "Browse");
                    let width = ui.available_width() - 108.0;
                    let before = self.library_path.clone();
                    ui.add(
                        TextEdit::singleline(&mut self.library_path)
                            .margin(egui::Margin::symmetric(8, 5))
                            .desired_width(width - 16.0)
                            .hint_text("CoolProp library, such as libCoolProp.dll"),
                    );
                    if self.library_path != before {
                        self.library_changed();
                    }
                    if ui.add(browse).clicked() {
                        self.files.ask(FileAction::Library);
                    }
                });
            });
            hint(ui, "Use only a CoolProp library from a source that you trust.");
            let library = self
                .coolprop_library()
                .map(|path| path.to_string_lossy().into_owned());
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !busy && library.is_some(),
                        egui::Button::new("Check CoolProp"),
                    )
                    .clicked()
                    && let Some(name) = &library
                {
                    self.startup.check_coolprop(name.clone(), ctx.clone());
                }
                ui.hyperlink_to(
                    "CoolProp downloads",
                    "https://coolprop.org/coolprop/wrappers/SharedLibrary/",
                );
            });
            if busy {
                ui.label("Checking CoolProp…");
            } else if let Some((_, result)) = self
                .startup
                .check_result
                .as_ref()
                .filter(|(checked, _)| library.as_ref() == Some(checked))
            {
                match result {
                    Ok(message) => {
                        ui.label(message);
                    }
                    Err(error) => {
                        ui.colored_label(error_color(self.dark), error);
                    }
                }
            }
            section(ui, "Graphics");
            ui.label(&self.startup.renderer);
            if cfg!(windows) {
                hint(
                    ui,
                    "For a graphics problem, start ThermoCoil Studio (Compatibility) from the Start menu.",
                );
            }
            ui.add_space(8.0);
            let close = primary(ui, "", "Close");
            ui.add(close).clicked()
        });
        // A click in the file dialog must not close this one.
        if dialog.inner || (dialog.should_close() && !self.files.busy()) {
            self.startup.setup_open = false;
        }
    }
    fn new_project_dialog(&mut self, ctx: &Context) {
        if !self.startup.new_open {
            return;
        }
        let dialog = egui::Modal::new(egui::Id::new("new-coil-project")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("New project");
            ui.label("Choose the type of coil.");
            ui.add_space(6.0);
            let size = egui::vec2(ui.available_width(), 40.0);
            let round = action(ui, icon::GEOMETRY, "Round-tube coil").min_size(size);
            let flat = action(ui, icon::GEOMETRY, "Microchannel coil").min_size(size);
            if ui.add(round).clicked() {
                return Some(false);
            }
            if ui.add(flat).clicked() {
                return Some(true);
            }
            ui.add_space(6.0);
            if ui.button("Cancel").clicked() {
                ui.close();
            }
            None
        });
        if let Some(microchannel) = dialog.inner {
            self.startup.new_open = false;
            self.leave(Leave::New(microchannel), ctx);
        } else if dialog.should_close() {
            self.startup.new_open = false;
        }
    }
    fn blend_dialog(&mut self, ctx: &Context) {
        let Some(blend) = &mut self.startup.blend else {
            return;
        };
        let dialog = egui::Modal::new(egui::Id::new("coolprop-blend")).show(ctx, |ui| {
            ui.heading("Refrigerant blend");
            let mut remove = None;
            let can_remove = blend.components.len() > 2;
            for (index, (component, fraction)) in blend.components.iter_mut().enumerate() {
                ui.push_id(index, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(component)
                                .desired_width(145.0)
                                .hint_text("Component"),
                        );
                        ui.add(
                            egui::DragValue::new(fraction)
                                .speed(0.001)
                                .range(0.0..=1.0)
                                .fixed_decimals(6),
                        );
                        ui.label("Mole fraction");
                        if can_remove
                            && icon_button(ui, icon::REMOVE, "Remove this component").clicked()
                        {
                            remove = Some(index);
                        }
                    });
                });
            }
            if let Some(index) = remove {
                blend.components.remove(index);
            }
            if ui.button("Add component").clicked() {
                blend.components.push((String::new(), 0.0));
            }
            if let Some(error) = &blend.error {
                ui.colored_label(error_color(self.dark), error);
            }
            ui.add_space(6.0);
            let accept = primary(ui, "", "Use blend");
            if ui.add(accept).clicked() {
                let name = blend
                    .components
                    .iter()
                    .map(|(component, fraction)| format!("{}[{fraction}]", component.trim()))
                    .collect::<Vec<_>>()
                    .join("&");
                match heos_fluid_reference(&name) {
                    Ok(name) => return Some(name),
                    Err(error) => blend.error = Some(error.to_string()),
                }
            }
            if ui.button("Cancel").clicked() {
                ui.close();
            }
            None
        });
        if let Some(name) = dialog.inner {
            self.project.fluid.name = name;
            self.project.fluid.backend = FluidBackend::CoolProp;
            self.startup.blend = None;
        } else if dialog.should_close() {
            self.startup.blend = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use thermocoil_core::model::Applicability;
    use thermocoil_solver::selection::{AirFilm, AirFilmMode};

    use super::{
        super::{KEEPS_MODELS, tests::App},
        *,
    };

    /// These examples name another rating model than automatic selection
    /// chooses for their coils, or none of the condensation it expects there.
    const OWN_MODELS: [&str; 9] = [
        "R32 microchannel · saturated condensation",
        "R410A microchannel · saturated condensation",
        "R32 microchannel · saturated boiling",
        "R410A microchannel · saturated boiling",
        "R32 evaporator · full path",
        "R410A evaporator · full path",
        "R32 boiling · partly wet plain fin",
        "R410A boiling · partly wet plain fin",
        "R134a condensation · stratified section",
    ];

    /// Automatic selection writes the film of these wet coils as a number. It
    /// follows from the correlation that the file names.
    const WRITTEN_FILM: [&str; 2] = [
        "R410A wet evaporator · inner-grooved tube",
        "Chilled water · inner-grooved tube",
    ];

    /// The film of these examples is a number where a correlation would
    /// calculate one, so it does not follow the dimensions or the airflow.
    const FIXED_FILM: [&str; 16] = [
        "R32 microchannel evaporator · subcooled inlet",
        "R410A microchannel evaporator · subcooled inlet",
        "R32 condenser · low flow",
        "R410A condenser · low flow",
        "R32 microchannel condenser · full path",
        "R410A microchannel condenser · full path",
        "R32 boiling · partly wet plain fin",
        "R410A boiling · partly wet plain fin",
        "R134a condenser · complete path",
        "R134a condenser · two segments in a V",
        "R134a condenser · sized inlet and outlet headers",
        "R134a condenser · low flow",
        "R134a condensation · stratified section",
        "R134a evaporator · dryout to superheat",
        "Chilled water · partly wet plain fin",
        "Hot water · balanced circuits",
    ];

    /// Saved, every example opens in the same way again.
    #[test]
    fn illustrative_every_example_opens_as_its_file_describes_it() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
        let files: Vec<Project> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.to_string_lossy().ends_with(".thermocoil.json"))
            .map(|path| serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap())
            .collect();
        let mut app = App::new("examples");
        let (mut own_models, mut written_film, mut fixed_film) = (vec![], vec![], vec![]);
        for (label, example) in REFRIGERANT.iter().chain(WATER) {
            let project = example();
            assert_eq!(
                files.iter().filter(|file| **file == project).count(),
                1,
                "{label} has a file of its own"
            );
            app.open(*example);
            let studio = &app.studio;
            assert!(!studio.failed && !studio.unsaved(), "{label}");
            if !studio.automatic_models {
                own_models.push(*label);
                assert_eq!(studio.project, project, "{label}");
            } else if studio.project != project {
                written_film.push(*label);
                let mut opened = studio.project.clone();
                opened.setup.airside_model = project.setup.airside_model;
                opened.setup.air_film_w_m2k = project.setup.air_film_w_m2k;
                assert_eq!(opened, project, "{label}");
            }
            if app.says_that_the_film_stays() {
                fixed_film.push(*label);
            }
            let state = |studio: &Studio| {
                let keeps = studio.status.ends_with(KEEPS_MODELS);
                assert_eq!(keeps, !studio.automatic_models, "{label}");
                (keeps, studio.air_film_mode, studio.project.clone())
            };
            let opened = state(&app.studio);
            app.reopen();
            assert_eq!(state(&app.studio), opened, "{label}");
        }
        assert_eq!(own_models, OWN_MODELS);
        assert_eq!(written_film, WRITTEN_FILM);
        assert_eq!(fixed_film, FIXED_FILM);
        app.close();
    }

    /// The coils of all examples on automatic selection, with both choices of
    /// the air film: clean, fouled at an entered volume flow, and with too much
    /// tube-side flow for the published ranges. Saved, each one opens with the
    /// same models, film and issues, also where it cannot be rated yet.
    #[test]
    fn illustrative_saved_coils_open_again_on_automatic_selection() {
        type Edit = fn(&mut Project);
        const EDITS: [(&str, Edit); 3] = [
            ("clean", |_| {}),
            ("fouled", |project| {
                project.setup.air_fouling_m2k_w = 1e-4;
                if project.fan_system.is_none() {
                    let mass = project.air.dry_air_mass_flow_kg_s.0;
                    project.air.volume_flow_m3_s = Some(0.87 * mass);
                }
            }),
            ("beyond the published range", |project| {
                project.setup.applicability = Applicability::Published;
                project.fluid.mass_flow_kg_s.0 *= 3.0;
            }),
        ];
        let mut app = App::new("saved-coils");
        let (mut films, mut refused) = ([0; 4], [0; 2]);
        for (label, example) in REFRIGERANT.iter().chain(WATER) {
            for (mode, (state, edit)) in [AirFilmMode::Automatic, AirFilmMode::Entered]
                .into_iter()
                .flat_map(|mode| EDITS.map(|edit| (mode, edit)))
            {
                app.open(*example);
                let studio = &mut app.studio;
                studio.automatic_models = true;
                studio.air_film_mode = mode;
                let project = &mut studio.project;
                project.air.dry_air_mass_flow_kg_s.0 *= 1.1_f64.sqrt();
                edit(project);
                if mode == AirFilmMode::Entered {
                    project.setup.air_film_w_m2k = 61.3;
                }
                // The app selects again on every frame.
                studio.auto_configure();
                studio.auto_configure();
                let selection = studio.selection.clone().unwrap();
                films[match selection.air_film {
                    AirFilm::Predicted { .. } => 0,
                    AirFilm::DrySurfaceEstimate { .. } => 1,
                    AirFilm::Calculated { .. } => 2,
                    AirFilm::Entered { .. } => 3,
                }] += 1;
                if !selection.is_ready() {
                    refused[usize::from(studio.project.validate_run().is_ok())] += 1;
                }
                let saved = studio.project.clone();

                app.reopen();
                let studio = &app.studio;
                let coil = format!("{label}, {mode:?}, {state}");
                assert!(studio.automatic_models && !studio.unsaved(), "{coil}");
                assert_eq!(studio.project, saved, "{coil}");
                let issues = &studio.selection.as_ref().unwrap().issues;
                assert_eq!(issues, &selection.issues, "{coil}");
                let entered = matches!(selection.air_film, AirFilm::Entered { .. });
                assert_eq!(studio.air_film_mode == AirFilmMode::Entered, entered);
            }
        }
        let every_kind = films.iter().chain(&refused).all(|count| *count > 0);
        assert!(every_kind, "{films:?} {refused:?}");
        app.close();
    }
}
