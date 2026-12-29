use eframe::egui::{self, Color32, RichText, Ui};
use thermocoil_core::{
    Error,
    circuit::{
        AirFaceMap, CircuitHeaders, CircuitLayout, CoilEnd, FaceTile, HeaderEnd, MAX_CIRCUITS,
        MAX_FACE_DIVISIONS, Subcooling, SubcoolingRow, YJoin, hairpin_partner,
    },
    model::{HumidityInput, Project},
};

use super::{choice, data, hint, length, number, page_title, section, temperature};

/// A loss coefficient, kept at zero or more. A layout with any other is not
/// valid, and the page would then hide the field that corrects it.
fn loss_k(ui: &mut Ui, label: &str, value: &mut f64, speed: f64) {
    if number(ui, label, value, "", speed) && !(value.is_finite() && *value >= 0.0) {
        *value = 0.0;
    }
}

/// Why an edit is refused, as a sentence without the kind of error.
fn reason(error: Error) -> String {
    let text = match error {
        Error::Input(text) | Error::Unsupported(text) => text,
        other => other.to_string(),
    };
    let mut letters = text.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).chain(['.']).collect()
}

/// The inlet and outlet headers of the circuits: ideal junctions, or pipes of
/// entered size whose pressure the solver calculates.
fn headers_section(ui: &mut Ui, headers: &mut Option<CircuitHeaders>, tube_m: f64) {
    section(ui, "Inlet and outlet headers");
    let mut sized = headers.is_some();
    if ui
        .checkbox(&mut sized, "Size the headers")
        .on_hover_text("Off: the circuits share ideal junctions with no pressure change.")
        .changed()
    {
        // A first guess of about three tube bores; enter the real sizes.
        *headers = sized.then(|| CircuitHeaders::illustrative(3.0 * tube_m, 3.0 * tube_m));
    }
    let Some(pipes) = headers else {
        hint(
            ui,
            "The circuits start and end at ideal junctions. Size the headers to calculate the pressure along them and its effect on each circuit's flow.",
        );
        return;
    };
    for (name, pipe) in [("Inlet", &mut pipes.inlet), ("Outlet", &mut pipes.outlet)] {
        ui.add_space(4.0);
        ui.label(RichText::new(format!("{name} header")).strong());
        length(
            ui,
            &format!("{name} inside diameter"),
            &mut pipe.inside_diameter_m,
        );
        let mut micrometers = pipe.roughness_m.0 * 1e6;
        if number(
            ui,
            &format!("{name} roughness"),
            &mut micrometers,
            "µm",
            0.1,
        ) {
            pipe.roughness_m.0 = micrometers.max(0.0) * 1e-6;
        }
        loss_k(
            ui,
            &format!("{name} run loss K"),
            &mut pipe.run_loss_k,
            0.01,
        );
        choice(ui, &format!("{name} connection"))
            .selected_text(match pipe.connection {
                HeaderEnd::Bottom => "Bottom",
                HeaderEnd::Top => "Top",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut pipe.connection, HeaderEnd::Bottom, "Bottom");
                ui.selectable_value(&mut pipe.connection, HeaderEnd::Top, "Top");
            });
    }
    hint(
        ui,
        "Each header runs along the header end. A circuit branches from the inlet header at its first tube and joins the outlet header at its last. The solver adds wall friction, the run loss K at each junction and the change of velocity along the header, then balances the circuit flows to one outlet pressure. The coil outlet pressure is that at the outlet connection.",
    );
}

pub(super) struct Editor {
    count: usize,
    selected_tube: Option<(u32, u32)>,
    target_circuit: usize,
    /// Generate circuits against the air: entering in the last row.
    against_air: bool,
    /// Join generated circuits in neighbouring pairs at Y-joints.
    pairs: bool,
    /// Where new Y-joints join: after this row, counted from 0, or at the
    /// outlet.
    y_row: Option<u32>,
    /// The circuit to join the selected one with.
    join_with: usize,
    /// Subcooling circuits to generate after the liquid header, none at 0.
    subcooling: usize,
    subcooling_row: SubcoolingRow,
    subcooling_end: CoilEnd,
    /// A note on the last generation, such as Y-joints moved to the outlet.
    note: Option<String>,
    x_tiles: u32,
    y_tiles: u32,
    selected_tile: usize,
    error: Option<String>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            count: 2,
            selected_tube: None,
            target_circuit: 0,
            against_air: false,
            pairs: false,
            y_row: None,
            join_with: 0,
            subcooling: 0,
            subcooling_row: SubcoolingRow::AirOutlet,
            subcooling_end: CoilEnd::Bottom,
            note: None,
            x_tiles: 2,
            y_tiles: 2,
            selected_tile: 0,
            error: None,
        }
    }
}

impl Editor {
    fn y_join(&self) -> YJoin {
        self.y_row.map_or(YJoin::Outlet, YJoin::AfterRow)
    }

    /// Where new Y-joints join: after a middle row, or at the outlet.
    fn y_join_choice(&mut self, ui: &mut Ui, rows: u32, label: &str) {
        let name = |row: Option<u32>| {
            row.map_or("At the outlet".to_string(), |r| {
                format!("After row {}", r + 1)
            })
        };
        if self.y_row.is_some_and(|r| r == 0 || r + 1 >= rows) {
            self.y_row = None;
        }
        choice(ui, &format!("{label} join"))
            .selected_text(name(self.y_row))
            .show_ui(ui, |ui| {
                for row in 1..rows.saturating_sub(1) {
                    ui.selectable_value(&mut self.y_row, Some(row), name(Some(row)));
                }
                ui.selectable_value(&mut self.y_row, None, name(None));
            })
            .response
            .on_hover_text("After a middle row, rows counted from the air inlet, the joined flow carries on through both circuits' remaining hairpins. At the outlet it leaves to the outlet header, and the two circuits may lie in different rows.");
    }

    /// Subcooling circuits after the liquid header: how many, in which outer
    /// row and at which end of the coil height.
    fn subcooling_choice(&mut self, ui: &mut Ui, rows: u32, hairpins: usize) {
        let most = hairpins.saturating_sub(1).min(MAX_CIRCUITS - 1);
        self.subcooling = self.subcooling.min(most);
        ui.horizontal(|ui| {
            ui.label("Subcooling circuits");
            ui.add(egui::DragValue::new(&mut self.subcooling).range(0..=most))
                .on_hover_text("0 for none. Every other circuit leaves to a liquid header, which feeds these circuits of one hairpin each, side by side in one outer row.");
        });
        if self.subcooling == 0 {
            return;
        }
        let row_name = |row: SubcoolingRow| match row {
            SubcoolingRow::AirInlet => "Row 1, air inlet".to_string(),
            SubcoolingRow::AirOutlet => format!("Row {rows}, air outlet"),
        };
        choice(ui, "Subcooling row")
            .selected_text(row_name(self.subcooling_row))
            .show_ui(ui, |ui| {
                for row in [SubcoolingRow::AirInlet, SubcoolingRow::AirOutlet] {
                    ui.selectable_value(&mut self.subcooling_row, row, row_name(row));
                }
            })
            .response
            .on_hover_text("An outer row only: the other circuits cross the middle rows.");
        let end_name = |end: CoilEnd| match end {
            CoilEnd::Bottom => "Bottom, from tube 1",
            CoilEnd::Top => "Top, from the last tube",
        };
        choice(ui, "Subcooling at")
            .selected_text(end_name(self.subcooling_end))
            .show_ui(ui, |ui| {
                for end in [CoilEnd::Bottom, CoilEnd::Top] {
                    ui.selectable_value(&mut self.subcooling_end, end, end_name(end));
                }
            });
    }

    pub fn for_project(project: &Project) -> Self {
        let mut editor = Self::default();
        if let Some(layout) = &project.circuit_layout {
            let main = layout.branches.iter().filter(|c| !c.subcooling);
            editor.count = main.count().max(1);
            editor.against_air = layout.flows_against_air();
            if let Some(spec) = layout.subcooling(&project.geometry) {
                editor.subcooling = spec.circuits;
                editor.subcooling_row = spec.row;
                editor.subcooling_end = spec.end;
            }
        }
        // Rows 2 to n − 1 are middle rows.
        editor.y_row = (project.geometry.rows > 2).then_some(1);
        if let Some(map) = &project.air_face_map {
            editor.x_tiles = map.x_tiles;
            editor.y_tiles = map.y_tiles;
        }
        editor
    }

    pub fn circuit_inspector(&mut self, ui: &mut Ui, project: &mut Project) {
        hint(
            ui,
            "Hairpin circuits from a common inlet header to a common outlet header. Every tube is one leg of a hairpin that joins tubes 1–2, 3–4, … of a row at the far end. Inlets, outlets, U-joints and Y-joints are at the header end. Two circuits can join at a Y-joint after a middle row, and carry on together through the remaining hairpins, or at the outlet. The solver splits the header flow until every circuit ends at the same outlet pressure, with both paths of a Y-joint at one pressure where they join. Water, refrigerant condensers and evaporators, and wet coils are supported.",
        );
        let hairpins = (project.geometry.tubes_per_row / 2) as usize;
        let max = hairpins.clamp(1, MAX_CIRCUITS);
        self.count = self.count.clamp(1, max);
        ui.horizontal(|ui| {
            ui.label("Circuits to generate");
            ui.add(egui::DragValue::new(&mut self.count).range(1..=max));
        });
        let rows = project.geometry.rows;
        if rows > 1 {
            choice(ui, "Refrigerant enters")
                .selected_text(if self.against_air {
                    format!("Row {rows}, against the air")
                } else {
                    "Row 1, with the air".to_string()
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.against_air, false, "Row 1, with the air");
                    ui.selectable_value(
                        &mut self.against_air,
                        true,
                        format!("Row {rows}, against the air"),
                    );
                });
        }
        ui.checkbox(&mut self.pairs, "Join neighbouring circuits in pairs at Y-joints")
            .on_hover_text("Circuits 1 and 2, 3 and 4, … join at a Y-joint. An odd last circuit stays on its own. Circuits to generate counts the inlet paths.");
        if self.pairs {
            self.y_join_choice(ui, rows, "Y-joints");
        }
        if rows > 1 {
            self.subcooling_choice(ui, rows, hairpins);
        }
        if ui.button("Generate hairpin circuits").clicked() {
            let geometry = &project.geometry;
            let spec = Subcooling {
                circuits: self.subcooling,
                row: self.subcooling_row,
                end: self.subcooling_end,
            };
            let generated = CircuitLayout::parallel(geometry, self.count).and_then(|mut layout| {
                if spec.circuits > 0 {
                    layout.reserve_subcooling(geometry, spec)?;
                }
                if self.against_air {
                    layout.reverse_flow();
                }
                let mut moved = 0;
                if self.pairs {
                    moved = layout.join_pairs_or_at_outlet(geometry, self.y_join())?;
                }
                Ok((layout, moved))
            });
            match generated {
                Ok((layout, moved)) => {
                    project.circuit_layout = Some(layout);
                    self.selected_tube = None;
                    self.error = None;
                    self.note = (moved > 0).then(|| {
                        format!(
                            "{moved} pair{} lost the hairpins after the Y-joint to the subcooling circuits and join{} at the outlet instead.",
                            if moved == 1 { "" } else { "s" },
                            if moved == 1 { "s" } else { "" }
                        )
                    });
                }
                Err(error) => self.error = Some(error.to_string()),
            }
        }
        if let Some(error) = &self.error {
            ui.label(error);
        }
        if let Some(note) = &self.note {
            hint(ui, note);
        }
        let Some(layout) = &mut project.circuit_layout else {
            return;
        };
        if ui.button("Restore serial path").clicked() {
            project.circuit_layout = None;
            // The headers feed the circuits, so they go with them.
            project.geometry.headers = None;
            self.selected_tube = None;
            return;
        }
        if let Err(error) = layout.validate(&project.geometry) {
            ui.label(error.to_string());
            ui.label("This layout is not a hairpin layout. Generate hairpin circuits to replace it, or correct it in the project JSON.");
            return;
        }
        let tube = project.geometry.inside_diameter_m.0;
        headers_section(ui, &mut project.geometry.headers, tube);
        let joints = layout.branches.iter().any(|c| c.second_inlet.is_some());
        if project.geometry.rows > 1
            && ui
                .add_enabled(!joints, egui::Button::new("Reverse flow in all circuits"))
                .on_disabled_hover_text(
                    "Circuits joined at a Y-joint cannot be reversed: the joined flow would split. Generate the circuits again with the refrigerant entering in the other row.",
                )
                .clicked()
        {
            layout.reverse_flow();
        }
        let Some((row, position)) = self.selected_tube else {
            hint(ui, "Select a tube to edit its hairpin and circuit.");
            return;
        };
        let Some((circuit, second, index)) = layout.locate(row, position) else {
            return;
        };
        section(ui, "Selected circuit");
        data(ui, "Circuit", format!("{}", circuit + 1));
        if project.geometry.rows > 1
            && ui
                .button("Reverse flow")
                .on_hover_text("The refrigerant enters where it left. A circuit joined at a Y-joint keeps its joint and is mirrored across the rows instead: row 1 swaps with the last row.")
                .clicked()
        {
            match layout.reverse_circuit(&project.geometry, circuit) {
                // The selected tube may now be another pass: read it again
                // on the next frame.
                Ok(()) => {
                    self.error = None;
                    return;
                }
                Err(error) => self.error = Some(error.to_string()),
            }
        }
        if ui
            .button("Tidy hairpin order")
            .on_hover_text("Orders the hairpins of each row along the tube positions, so that the U-joints at the header end join neighbouring tubes. The rows keep their order and the circuit keeps entering at the same end where it can. At a Y-joint the two paths run along their rows so that they end beside each other where they can, and the Y fitting joins neighbouring tubes. Use it after moving hairpins into a circuit.")
            .clicked()
        {
            match layout.tidy_circuit(&project.geometry, circuit) {
                Ok(()) => {
                    self.error = None;
                    return;
                }
                Err(error) => self.error = Some(error.to_string()),
            }
        }
        let mut subcooling = layout.branches[circuit].subcooling;
        if ui
            .checkbox(&mut subcooling, "Subcooling circuit")
            .on_hover_text("Fed from the liquid header, where every other circuit leaves. Subcooling circuits stay in one row, row 1 or the last row, not a middle row, and do not join at Y-joints.")
            .changed()
        {
            let mut next = layout.clone();
            next.branches[circuit].subcooling = subcooling;
            match next.validate(&project.geometry) {
                Ok(()) => {
                    *layout = next;
                    self.error = None;
                }
                Err(error) => self.error = Some(error.to_string()),
            }
        }
        section(ui, "Selected hairpin");
        let partner = hairpin_partner(position);
        data(
            ui,
            "Row / tubes",
            format!(
                "{} / {}–{}",
                row + 1,
                position.min(partner) + 1,
                position.max(partner) + 1
            ),
        );
        let branch = &mut layout.branches[circuit];
        let path = if second {
            "path 2".to_string()
        } else {
            match branch.tee() {
                Some(tee) if index >= tee => "after the Y-joint".to_string(),
                Some(_) => "path 1".to_string(),
                None => "single path".to_string(),
            }
        };
        data(
            ui,
            "Circuit / path / hairpin",
            format!("{} / {path} / {}", circuit + 1, index / 2 + 1),
        );
        let entry = if second {
            branch
                .second_path()
                .map_or(position, |p| p[index & !1].position)
        } else {
            branch.passes[index & !1].position
        };
        data(ui, "Entered through tube", format!("{}", entry + 1));
        if ui.button("Swap hairpin inlet leg").clicked() {
            branch.swap_hairpin_legs(second, index);
        }
        // A button is off where the layout rules leave no such move.
        ui.horizontal(|ui| {
            for (label, later) in [("Earlier", false), ("Later", true)] {
                let mut next = layout.clone();
                let moved = next.shift_hairpin(&project.geometry, circuit, second, index, later);
                let button = ui.add_enabled(moved.is_ok(), egui::Button::new(label));
                match moved {
                    Ok(()) if button.clicked() => {
                        *layout = next;
                        self.error = None;
                    }
                    Ok(()) => {}
                    Err(error) => {
                        button.on_disabled_hover_text(reason(error));
                    }
                }
            }
        });
        let branch = &mut layout.branches[circuit];
        loss_k(ui, "Circuit inlet loss K", &mut branch.inlet_loss_k, 0.1);
        section(ui, "Y-joint");
        if branch.subcooling {
            hint(
                ui,
                "A subcooling circuit starts at the liquid header and leaves to the outlet on its own: it does not join at a Y-joint.",
            );
        } else if let Some(inlet) = &mut branch.second_inlet {
            let at = inlet.joins_at_pass;
            loss_k(ui, "Path 2 inlet loss K", &mut inlet.inlet_loss_k, 0.1);
            let place = if at == branch.passes.len() {
                "at the outlet".to_string()
            } else {
                format!("after row {}", branch.passes[at - 1].row + 1)
            };
            data(ui, "Joined", place);
            data(
                ui,
                "Hairpins: path 1 / path 2 / joined",
                format!(
                    "{} / {} / {}",
                    at / 2,
                    inlet.passes.len() / 2,
                    (branch.passes.len() - at) / 2
                ),
            );
            if ui
                .button("Separate into two circuits")
                .on_hover_text("Path 1 keeps the joined hairpins. Path 2 becomes a circuit ending where the joint was.")
                .clicked()
                && let Err(error) = layout.separate(circuit)
            {
                self.error = Some(error.to_string());
            }
        } else {
            hint(
                ui,
                "Join this circuit with another at a Y-joint at the header end. Each keeps its own hairpins up to the joint. After a middle row, both circuits' remaining hairpins carry the joined flow in air-row order. At the outlet, the joined flow leaves to the outlet header, and the two circuits may lie in different rows. Either can be selected first.",
            );
            let count = layout.branches.len();
            if self.join_with == circuit || self.join_with >= count {
                self.join_with = (circuit + 1) % count;
            }
            choice(ui, "Join with")
                .selected_text(format!("Circuit {}", self.join_with + 1))
                .show_ui(ui, |ui| {
                    for i in (0..count).filter(|&i| i != circuit) {
                        ui.selectable_value(&mut self.join_with, i, format!("Circuit {}", i + 1));
                    }
                });
            self.y_join_choice(ui, project.geometry.rows, "Y-joint");
            if ui
                .add_enabled(count > 1, egui::Button::new("Join at a Y-joint"))
                .clicked()
            {
                match layout.join_y(&project.geometry, circuit, self.join_with, self.y_join()) {
                    Ok(()) => self.error = None,
                    Err(error) => self.error = Some(error.to_string()),
                }
            }
        }
        // Joining or separating renumbers the circuits.
        let Some((circuit, second, index)) = layout.locate(row, position) else {
            return;
        };
        section(ui, "Move hairpin");
        // One past the last circuit stands for a new circuit.
        let new = layout.branches.len();
        self.target_circuit = self.target_circuit.min(new);
        let label = |i: usize| {
            if i == new {
                "New circuit".to_owned()
            } else {
                format!("Circuit {}", i + 1)
            }
        };
        choice(ui, "To circuit")
            .selected_text(label(self.target_circuit))
            .show_ui(ui, |ui| {
                for i in 0..=new {
                    ui.selectable_value(&mut self.target_circuit, i, label(i));
                }
            });
        let alone = layout.branches[circuit].passes.len() <= 2
            && layout.branches[circuit].second_inlet.is_none();
        let room = new < MAX_CIRCUITS;
        if ui
            .add_enabled(
                self.target_circuit != circuit
                    && (self.target_circuit < new || (room && !alone)),
                egui::Button::new("Move hairpin"),
            )
            .on_hover_text(if self.target_circuit == new {
                "The hairpin becomes a circuit of its own, numbered last, entering and leaving at the header end. Move more hairpins into it, or join it to another circuit at a Y-joint."
            } else {
                "The hairpin joins the target's passes after its Y-joint, or its path 1 when the joint is at the outlet, in air-row order; Tidy hairpin order then lines them up. A circuit's last hairpin may move: the circuit is removed and the circuits after it are renumbered. A Y-joint that loses a path becomes a plain circuit."
            })
            .on_disabled_hover_text(if alone {
                "This hairpin is already a circuit of its own."
            } else if room {
                "Choose another circuit."
            } else {
                "A layout has at most 64 circuits."
            })
            .clicked()
        {
            let target = (self.target_circuit < new).then_some(self.target_circuit);
            match layout.move_hairpin(&project.geometry, circuit, second, index, target) {
                // Keep moving hairpins into the same circuit, renumbered if
                // the circuit the hairpin left was removed.
                Ok(receiving) => {
                    self.target_circuit = receiving;
                    self.error = None;
                }
                Err(error) => self.error = Some(error.to_string()),
            }
        }
    }

    pub fn circuit_view(&mut self, ui: &mut Ui, project: &Project) {
        page_title(
            ui,
            "Tube circuitry",
            "The path of each circuit through the tube bank",
        );
        let Some(layout) = &project.circuit_layout else {
            ui.label("The project uses the default serial path. Generate hairpin circuits to edit tube assignments.");
            return;
        };
        if let Err(error) = layout.validate(&project.geometry) {
            ui.label(error.to_string());
            return;
        }
        let g = &project.geometry;
        if u64::from(g.rows) * u64::from(g.tubes_per_row) > 512 {
            ui.label("Edit layouts above 512 tubes in project JSON.");
            return;
        }
        hint(
            ui,
            "Rows are shown in airflow order. Each pair of tiles is a hairpin, bent at the far end. Tiles give the circuit, its path (b for path 2 of a Y-joint), the pass, and where the fluid enters, reaches the Y-joint (Y) or leaves. Subcooling circuits, fed from the liquid header, have a blue outline.",
        );
        let width = g.tubes_per_row as usize;
        let mut tiles = vec![Tile::default(); width * g.rows as usize];
        for (branch, c) in layout.branches.iter().enumerate() {
            let mut mark = |passes: &[thermocoil_core::circuit::TubePass], second: bool| {
                for (pass, tube) in passes.iter().enumerate() {
                    let last = pass + 1 == passes.len();
                    let role = if pass == 0 {
                        "in"
                    } else if last && c.joins_at_outlet() {
                        "Y out"
                    } else if last && !second {
                        "out"
                    } else if (second && last) || (!second && c.tee() == Some(pass + 1)) {
                        "Y"
                    } else if tube.reverse_axial {
                        "−X"
                    } else {
                        "+X"
                    };
                    tiles[tube.row as usize * width + tube.position as usize] = Tile {
                        circuit: branch,
                        second,
                        pass,
                        role,
                        subcooling: c.subcooling,
                    };
                }
            };
            mark(&c.passes, false);
            if let Some(inlet) = &c.second_inlet {
                mark(&inlet.passes, true);
            }
        }
        egui::ScrollArea::both().show(ui, |ui| {
            for (row, line) in tiles.chunks_exact(width).enumerate() {
                ui.horizontal(|ui| {
                    ui.add_sized([48.0, 30.0], egui::Label::new(format!("Row {}", row + 1)));
                    for (pair, hairpin) in line.chunks(2).enumerate() {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 1.0;
                            for (leg, tile) in hairpin.iter().enumerate() {
                                let position = (2 * pair + leg) as u32;
                                let tube = (row as u32, position);
                                let color = egui::ecolor::Hsva::new(
                                    (tile.circuit as f32 * 0.618).fract(),
                                    0.55,
                                    if tile.second { 0.30 } else { 0.20 },
                                    1.0,
                                );
                                let inlet = if tile.second { "b" } else { "" };
                                let mut button = egui::Button::new(
                                    RichText::new(format!(
                                        "{}{inlet}.{} {}",
                                        tile.circuit + 1,
                                        tile.pass + 1,
                                        tile.role
                                    ))
                                    .color(Color32::WHITE),
                                )
                                .fill(Color32::from(color))
                                .selected(self.selected_tube == Some(tube));
                                if tile.subcooling {
                                    button = button.stroke(egui::Stroke::new(
                                        2.0_f32,
                                        Color32::from_rgb(90, 170, 255),
                                    ));
                                }
                                let hover = if tile.subcooling {
                                    format!(
                                        "Tube {}: subcooling circuit, fed from the liquid header",
                                        position + 1
                                    )
                                } else {
                                    format!("Tube {}", position + 1)
                                };
                                if ui
                                    .add_sized([62.0, 30.0], button)
                                    .on_hover_text(hover)
                                    .clicked()
                                {
                                    self.selected_tube = Some(tube);
                                }
                            }
                        });
                        ui.add_space(6.0);
                    }
                });
            }
        });
    }

    pub fn air_inspector(&mut self, ui: &mut Ui, project: &mut Project) {
        section(ui, "Inlet face map");
        ui.horizontal(|ui| {
            ui.label("Tiles X × Y");
            for value in [&mut self.x_tiles, &mut self.y_tiles] {
                ui.add(egui::DragValue::new(value).range(1..=MAX_FACE_DIVISIONS));
            }
        });
        if ui.button("Create uniform map").clicked() {
            project.air_face_map = Some(AirFaceMap {
                x_tiles: self.x_tiles,
                y_tiles: self.y_tiles,
                tiles: vec![FaceTile::default(); (self.x_tiles * self.y_tiles) as usize],
            });
            self.selected_tile = 0;
        }
        let Some(map) = &mut project.air_face_map else {
            return;
        };
        if ui.button("Remove face map").clicked() {
            project.air_face_map = None;
            return;
        }
        self.selected_tile = self.selected_tile.min(map.tiles.len() - 1);
        let tile = &mut map.tiles[self.selected_tile];
        data(
            ui,
            "Tile X / Y",
            format!(
                "{} / {}",
                self.selected_tile % map.x_tiles as usize + 1,
                self.selected_tile / map.x_tiles as usize + 1
            ),
        );
        number(
            ui,
            "Relative mass flux",
            &mut tile.mass_flux_weight,
            "",
            0.01,
        );
        let mut t_override = tile.dry_bulb_k.is_some();
        if ui
            .checkbox(&mut t_override, "Override tile dry bulb")
            .changed()
        {
            tile.dry_bulb_k = t_override.then_some(project.air.dry_bulb_k);
        }
        if let Some(t) = &mut tile.dry_bulb_k {
            temperature(ui, "Tile dry bulb", t);
        }
        match &mut tile.humidity {
            Some(HumidityInput::RelativeHumidity(rh)) => {
                let mut pct = *rh * 100.0;
                if number(ui, "Tile relative humidity", &mut pct, "%", 0.1) {
                    *rh = pct / 100.0;
                }
            }
            Some(humidity) => {
                ui.label(format!("Tile humidity · {humidity:?}"));
            }
            None => {
                if ui.button("Override tile relative humidity").clicked() {
                    tile.humidity = Some(match project.air.humidity {
                        HumidityInput::RelativeHumidity(rh) => HumidityInput::RelativeHumidity(rh),
                        _ => HumidityInput::RelativeHumidity(0.40),
                    });
                }
            }
        }
        if tile.humidity.is_some() && ui.button("Inherit inlet humidity").clicked() {
            tile.humidity = None;
        }
    }

    pub fn air_view(&mut self, ui: &mut Ui, project: &Project) {
        page_title(
            ui,
            "Air inlet face",
            "Relative dry-air mass flux by tile. X follows the tubes and Y points up.",
        );
        let Some(map) = &project.air_face_map else {
            return;
        };
        let peak = map
            .tiles
            .iter()
            .map(|t| t.mass_flux_weight)
            .fold(0.0_f64, f64::max);
        egui::ScrollArea::horizontal().show(ui, |ui| {
            egui::Grid::new("inlet-face-tiles")
                .spacing([4.0, 4.0])
                .show(ui, |ui| {
                    for y in (0..map.y_tiles).rev() {
                        ui.label(format!("Y {}", y + 1));
                        for x in 0..map.x_tiles {
                            let index = (y * map.x_tiles + x) as usize;
                            let tile = map.tiles[index];
                            let mix = (tile.mass_flux_weight / peak).clamp(0.0, 1.0);
                            let fill = Color32::from_rgb(
                                25,
                                (58.0 + 61.0 * mix) as u8,
                                (76.0 + 33.0 * mix) as u8,
                            );
                            let button = egui::Button::new(
                                RichText::new(format!("{:.2}", tile.mass_flux_weight))
                                    .color(Color32::WHITE),
                            )
                            .fill(fill)
                            .selected(self.selected_tile == index);
                            let t = tile.dry_bulb_k.unwrap_or(project.air.dry_bulb_k).celsius();
                            if ui
                                .add_sized([62.0, 40.0], button)
                                .on_hover_text(format!("X {} · Y {} · {t:.1} °C", x + 1, y + 1))
                                .clicked()
                            {
                                self.selected_tile = index;
                            }
                        }
                        ui.end_row();
                    }
                });
        });
    }
}

#[derive(Clone, Copy, Default)]
struct Tile {
    circuit: usize,
    second: bool,
    pass: usize,
    role: &'static str,
    subcooling: bool,
}

#[cfg(test)]
mod tests {
    use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};
    use thermocoil_core::geometry::RoundTube;

    use super::{super::style, *};

    /// The circuit editor beside its grid, drawn without a window and worked
    /// with a pointer as on screen.
    struct Page {
        ctx: egui::Context,
        editor: Editor,
        project: Project,
        /// Every text on the page and where it is.
        texts: Vec<(String, Rect)>,
        time_s: f64,
    }

    impl Page {
        fn new(
            rows: u32,
            tubes_per_row: u32,
            arrange: impl FnOnce(&RoundTube) -> CircuitLayout,
        ) -> Self {
            let mut project = Project::illustrative();
            project.geometry.rows = rows;
            project.geometry.tubes_per_row = tubes_per_row;
            project.circuit_layout = Some(arrange(&project.geometry));
            let ctx = egui::Context::default();
            style::install_fonts(&ctx);
            style::theme(&ctx, false);

            let mut page = Self {
                ctx,
                editor: Editor::for_project(&project),
                project,
                texts: Vec::new(),
                time_s: 0.0,
            };
            page.frame(Vec::new());
            page
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time_s += 0.15;
            let input = RawInput {
                time: Some(self.time_s),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1800.0, 2400.0))),
                events,
                ..Default::default()
            };
            let (editor, project) = (&mut self.editor, &mut self.project);
            let drawn = self.ctx.run_ui(input, |ui| {
                ui.columns(2, |sides| {
                    editor.circuit_inspector(&mut sides[0], project);
                    editor.circuit_view(&mut sides[1], project);
                });
            });
            self.texts = drawn
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    Shape::Text(text) => {
                        Some((text.galley.text().to_owned(), text.visual_bounding_rect()))
                    }
                    _ => None,
                })
                .collect();
        }

        /// Presses the pointer at `from` and lets go at `to`.
        fn drag(&mut self, from: Pos2, to: Pos2) {
            let button = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(from)]);
            self.frame(vec![button(from, true)]);
            self.frame(vec![Event::PointerMoved(to)]);
            self.frame(vec![button(to, false)]);
            // What the page shows after the edit.
            self.frame(Vec::new());
        }

        /// Replaces the number at `at` by typing.
        fn enter(&mut self, at: Pos2, number: &str) {
            self.drag(at, at);
            self.frame(vec![Event::Text(number.to_owned())]);
            self.frame(vec![Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
            self.frame(Vec::new());
        }

        fn shows(&self, text: &str) -> bool {
            self.texts.iter().any(|(shown, _)| shown == text)
        }

        fn find(&self, text: &str) -> Rect {
            let found = self.texts.iter().find(|(shown, _)| shown == text);
            found
                .unwrap_or_else(|| panic!("{text:?} in {:?}", self.texts))
                .1
        }

        fn click(&mut self, text: &str) {
            let at = self.find(text).center();
            self.drag(at, at);
        }

        /// Rests the pointer on a text until its hover text shows.
        fn hover(&mut self, text: &str) {
            let at = self.find(text).center() + vec2(2.0, 0.0);
            self.frame(vec![Event::PointerMoved(at)]);
            for _ in 0..8 {
                self.frame(Vec::new());
            }
        }

        /// The number beside a label.
        fn field(&self, label: &str) -> Pos2 {
            let label = self.find(label);
            let beside = self.texts.iter().find(|(_, at)| {
                at.left() > label.right() && (at.center().y - label.center().y).abs() < 8.0
            });
            beside.expect("a number beside the label").1.center()
        }

        fn layout(&self) -> &CircuitLayout {
            self.project.circuit_layout.as_ref().unwrap()
        }
    }

    /// Two rows against the air, where the subcooling circuit leaves circuit 1
    /// in row 2 only. The page offers the settings of the open project, so
    /// generating again changes nothing, and circuits 1 and 2 join too when
    /// pairs are asked for.
    #[test]
    fn analytical_generating_again_keeps_the_direction_and_joins_the_pairs() {
        let mut page = Page::new(2, 12, |g| {
            let mut layout = CircuitLayout::parallel(g, 5).unwrap();
            let spec = Subcooling {
                circuits: 1,
                row: SubcoolingRow::AirInlet,
                end: CoilEnd::Bottom,
            };
            layout.reserve_subcooling(g, spec).unwrap();
            layout.reverse_flow();
            layout
        });
        let generated = page.layout().clone();
        assert!(page.shows("Row 2, against the air"));
        page.click("Generate hairpin circuits");
        assert_eq!(page.layout(), &generated);
        page.click("Join neighbouring circuits in pairs at Y-joints");
        page.click("Generate hairpin circuits");
        assert!(page.layout().flows_against_air());
        let joints = page.layout().branches.iter();
        assert_eq!(joints.filter(|c| c.joins_at_outlet()).count(), 2);
    }

    /// The last hairpin of a row cannot go past the first of the next row:
    /// the page would then show an error in place of the editor.
    #[test]
    fn analytical_earlier_and_later_leave_a_layout_the_page_shows() {
        let mut page = Page::new(2, 16, |g| CircuitLayout::parallel(g, 4).unwrap());
        let generated = page.layout().clone();
        // Circuit 1 has two hairpins in each row. This is its second one.
        page.click("1.3 +X");
        assert!(page.shows("Selected hairpin"));
        page.click("Later");
        assert_eq!(page.layout(), &generated);
        page.hover("Later");
        assert!(page.shows(
            "The next hairpin is in row 2, and a circuit crosses the rows in one direction."
        ));
        // Within the row it changes places, and stays selected.
        page.click("Earlier");
        let moved: Vec<_> = page.layout().branches[0]
            .passes
            .iter()
            .map(|p| p.position)
            .collect();
        assert_eq!(moved, [2, 3, 0, 1, 3, 2, 1, 0]);
        page.layout().validate(&page.project.geometry).unwrap();
        page.hover("Earlier");
        assert!(page.shows("This is the first hairpin of the circuit."));
        page.click("Later");
        assert_eq!(page.layout(), &generated);
        // The first hairpin of row 2 cannot go back into row 1.
        page.click("1.5 +X");
        page.click("Earlier");
        assert_eq!(page.layout(), &generated);
        page.hover("Earlier");
        assert!(page.shows(
            "The hairpin before it is in row 1, and a circuit crosses the rows in one direction."
        ));
        assert!(page.shows("Selected hairpin"));
    }

    /// A layout with a loss coefficient below zero is not valid, and the page
    /// would hide the field that corrects it.
    #[test]
    fn analytical_loss_coefficients_stay_at_zero_or_more() {
        let mut page = Page::new(3, 8, |g| {
            let mut layout = CircuitLayout::parallel(g, 2).unwrap();
            layout.join_pairs(g, YJoin::AfterRow(1)).unwrap();
            layout
        });
        page.click("1.1 in");
        let entered = |page: &Page| {
            let circuit = &page.layout().branches[0];
            [
                circuit.inlet_loss_k,
                circuit.second_inlet.as_ref().unwrap().inlet_loss_k,
            ]
        };
        for (which, label) in ["Circuit inlet loss K", "Path 2 inlet loss K"]
            .into_iter()
            .enumerate()
        {
            let field = page.field(label);
            page.drag(field, field - vec2(40.0, 0.0));
            assert_eq!(entered(&page)[which], 0.0, "{label}");
            for (typed, taken) in [("1.5", 1.5), ("-2", 0.0), ("inf", 0.0), ("nan", 0.0)] {
                let field = page.field(label);
                page.enter(field, typed);
                assert_eq!(entered(&page)[which], taken, "{label} {typed}");
            }
            let field = page.field(label);
            page.drag(field, field + vec2(40.0, 0.0));
            assert!(entered(&page)[which] > 0.0, "{label}");
        }
        page.layout().validate(&page.project.geometry).unwrap();
        assert!(page.shows("Selected hairpin"));
    }

    /// Whatever is pressed, dragged or typed here, the layout stays one that
    /// the page can show.
    #[test]
    fn analytical_random_presses_never_lock_the_circuit_editor() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut below = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as usize % n
        };
        let mut edits = 0;
        for coil in 0..24 {
            let (rows, hairpins) = (1 + below(4) as u32, 1 + below(5) as u32);
            let circuits = 1 + below(hairpins as usize);
            let mut page = Page::new(rows, 2 * hairpins, |g| {
                CircuitLayout::parallel(g, circuits).unwrap()
            });
            for press in 0..100 {
                let before = page.project.circuit_layout.clone();
                let (text, place) = page.texts[below(page.texts.len())].clone();
                let at = place.center();
                match below(5) {
                    0 => page.drag(at, at - vec2(50.0, 0.0)),
                    1 => page.enter(at, "-3"),
                    _ => page.drag(at, at),
                }
                if let Some(layout) = &page.project.circuit_layout {
                    let checked = layout.validate(&page.project.geometry);
                    assert!(
                        checked.is_ok(),
                        "coil {coil}, {press}: {text:?}: {checked:?}"
                    );
                    edits += usize::from(page.project.circuit_layout != before);
                }
            }
        }
        assert!(edits > 60, "only {edits} edits");
    }
}
