//! Cell dispatch and reporting shared by the serial march and parallel circuits.

use thermocoil_core::{
    correlation::Envelope,
    geometry::{Arrangement, RoundTube},
    model::{AirsideModel, CondenserFluid, Project, RatingModel},
};

use super::{
    AirState, AirsidePerformance, CellModel, FluidState, MAX_BOUNDARIES, Phase, RatedSpan, Result,
    airside, condensation,
    condenser::{self, CondenserPosition},
    evaporation, evaporator, wet,
};

/// Appends the notes on louvered and slit fins, which every kind of round-tube
/// rating shares.
pub(super) fn append_cut_fin_warnings(
    warnings: &mut Vec<&'static str>,
    project: &Project,
    performance: Option<&AirsidePerformance>,
) {
    let g = &project.geometry;
    if !g.fin.as_ref().is_some_and(|fin| fin.is_interrupted()) {
        return;
    }
    let derived = project.derive_geometry().ok();
    let collar = derived.map_or(0.0, |d| d.airside_tube_diameter_m);
    // Automatic selection changes the slit model at this collar.
    let large_collar = collar >= airside::WANG_SLIT_COLLAR_MIN_M;
    match project.setup.airside_model {
        AirsideModel::WangLouverDry if g.rows >= 3 => {
            warnings.push("The louvered-fin correlation uses separate equations below and above a collar Reynolds number of 1000. On three or more rows they can differ by 20–50% where they meet, so the film is less certain near 1000.");
        }
        AirsideModel::NasutaSlitDry => {
            warnings.push("The slit film is an estimate: the plain-fin film times 1.5, the mean gain of four production coils with 5 mm tubes. Their gains were 1.4–1.6, and four coils with suspected poor fin contact reached only 1.1–1.3.");
            if large_collar {
                warnings.push("The slit-fin correlation of Wang, Lee and Sheu (2001) suits tubes of this size better. Enter the slit width along the airflow and select the models automatically to use it.");
            }
        }
        AirsideModel::WangSlitDry => {
            warnings.push("The slit-fin correlation rests on 56 measured coils with fin collars of 7.52–16.4 mm. About 90% of their film and friction data lie within 15% of it.");
            if g.rows >= 3 {
                warnings.push("On three or more rows the slit-fin correlation uses separate film equations below and above a collar Reynolds number of 700. On its own test coils the second gives 0.8–2.3 times the first where they meet, so the film is less certain near 700.");
            }
            if !large_collar {
                warnings.push("The fin collar is far below the slit coils that this correlation was fitted to. On eight measured coils with 5.4 mm collars it gave 19–56% too little air pressure drop. Automatic selection uses another slit model for tubes of this size.");
            } else if airside::slits_lower_than_tested(g, collar) {
                warnings.push("Every tested coil with a fin collar below 8 mm had strips on both sides of the fin, 1.6–2.0 mm high overall. Lower strips were tested on larger tubes only, so the film and the air pressure drop are less certain here.");
            }
            let below = |(d, performance)| airside::slits_below_plain(g, d, performance);
            if derived.zip(performance).is_some_and(below) {
                warnings.push("The slit fins come out with less air pressure drop than plain fins of the same size. Strips cannot lower it, but the two correlations are separate fits. Take the pressure drop with plain fins as the lower limit.");
            }
        }
        _ => {}
    }
    warnings.push("Louvered and slit fins use the area, mass and conduction of the uncut sheet. Cut edges and the conduction break at the cuts are omitted.");
}

/// The tube-side model of a round-tube rating.
#[derive(Clone, Copy)]
pub(crate) struct PathKind {
    /// Saturated R134a condensing section.
    pub condensing: bool,
    pub condenser: Option<CondenserFluid>,
    /// Saturated boiling section.
    pub boiling: Option<CondenserFluid>,
    /// Complete evaporator from inlet to superheat.
    pub evaporator: Option<CondenserFluid>,
    pub wet: bool,
    pub dehumidifying: bool,
    pub partly_wet: bool,
    /// Inner-grooved round tubes.
    pub grooved: bool,
}

impl PathKind {
    pub fn of(project: &Project, partly_wet: bool) -> Self {
        let model = project.setup.model;
        let wet = model == RatingModel::WetChilledWater;
        Self {
            condensing: model == RatingModel::DryR134aCondensation,
            condenser: model.condenser_fluid(),
            boiling: model.boiling_fluid(),
            evaporator: model.evaporator_fluid(),
            wet,
            dehumidifying: wet || project.setup.dehumidifying,
            partly_wet,
            grooved: project.geometry.grooves.is_some(),
        }
    }

    /// The refrigerant of a phase-change path. None for single-phase liquid.
    pub fn refrigerant(self) -> Option<CondenserFluid> {
        if self.condensing {
            return Some(CondenserFluid::R134a);
        }
        self.condenser.or(self.boiling).or(self.evaporator)
    }

    /// Checks the tube bore, mass flux and roughness against the boiling data.
    pub fn check_tube_envelope(
        self,
        geometry: &RoundTube,
        mass_flux: f64,
        envelope: Envelope,
    ) -> Result<()> {
        // The grooved-tube correlations check their own data range.
        if self.grooved {
            return Ok(());
        }
        let diameter = geometry.inside_diameter_m.0;
        let roughness = geometry.roughness_m.0 / diameter;
        if let Some(refrigerant) = self.boiling {
            evaporation::validate_geometry(refrigerant, diameter, mass_flux, roughness, envelope)?;
        }
        if let Some(refrigerant) = self.evaporator {
            evaporator::validate_geometry(refrigerant, diameter, mass_flux, roughness, envelope)?;
        }
        Ok(())
    }

    pub fn model_version(self, model: &CellModel) -> &'static str {
        let setup = &model.project.setup;
        let g = &model.project.geometry;
        if let Some(kind) = self.condenser {
            condenser::version(setup.model, kind, self.grooved)
        } else if self.condensing {
            condensation::MODEL_VERSION
        } else if let Some(kind) = self.evaporator.filter(|_| self.grooved) {
            match (kind, setup.dehumidifying) {
                (CondenserFluid::R134a, false) => "grooved-dry-r134a-evaporator/2",
                (CondenserFluid::R32, false) => "grooved-dry-r32-evaporator/2",
                (CondenserFluid::R410a, false) => "grooved-dry-r410a-evaporator/2",
                (CondenserFluid::R134a, true) => "grooved-wet-r134a-evaporator/1",
                (CondenserFluid::R32, true) => "grooved-wet-r32-evaporator/1",
                (CondenserFluid::R410a, true) => "grooved-wet-r410a-evaporator/1",
            }
        } else if self.grooved && self.dehumidifying {
            "grooved-wet-chilled-water/1"
        } else if self.grooved {
            "grooved-dry-single-phase/2"
        } else if let Some(kind) = self.evaporator {
            match (kind, setup.dehumidifying) {
                (CondenserFluid::R134a, _) => evaporator::MODEL_VERSION,
                (CondenserFluid::R32, false) => "dry-r32-evaporator/2",
                (CondenserFluid::R410a, false) => "dry-r410a-evaporator/2",
                (CondenserFluid::R32, true) => "wet-r32-evaporator/1",
                (CondenserFluid::R410a, true) => "wet-r410a-evaporator/1",
            }
        } else if let Some(refrigerant) = self.boiling {
            evaporation::version(refrigerant, setup.dehumidifying)
        } else if setup.airside_model == AirsideModel::WangWet {
            "wet-chilled-water-staggered-plate-fin/1"
        } else if self.partly_wet {
            "wet-chilled-water-staggered-partly-wet/1"
        } else if self.wet && g.arrangement == Arrangement::Staggered {
            "wet-chilled-water-staggered-prescribed/1"
        } else if model.plate_fin.is_some() {
            wet::PLATE_FIN_MODEL_VERSION
        } else if self.wet {
            wet::MODEL_VERSION
        } else if setup.airside_model == AirsideModel::WangHerringboneDry {
            "dry-round-herringbone/2"
        } else if setup.airside_model == AirsideModel::WangLouverDry {
            "dry-round-louver/2"
        } else if setup.airside_model == AirsideModel::NasutaSlitDry {
            "dry-round-slit/2"
        } else if setup.airside_model == AirsideModel::WangSlitDry {
            "dry-round-wang-slit/1"
        } else if setup.airside_model == AirsideModel::WangDry {
            "dry-round-staggered/2"
        } else if setup.airside_model == AirsideModel::FinChannel {
            "dry-round-fin-channel/2"
        } else if g.arrangement == Arrangement::Staggered {
            "dry-round-staggered-prescribed/2"
        } else {
            super::MODEL_VERSION
        }
    }

    /// Appends the fin, entrance and tube-side model notes in report order.
    pub fn append_warnings(
        self,
        warnings: &mut Vec<&'static str>,
        model: &CellModel,
        performance: Option<&AirsidePerformance>,
        laminar_entry: bool,
    ) {
        let setup = &model.project.setup;
        let g = &model.project.geometry;
        if model.plate_fin.is_some() {
            warnings.push("Plain fins use an area-equivalent circular conduction model with an adiabatic outer boundary.");
        } else if setup.airside_model == AirsideModel::WangHerringboneDry {
            warnings.push("Dry herringbone fin conduction uses Schmidt's equivalent disc on the unfolded sheet. The friction correlation includes the core entry and exit effects of the source data.");
        } else if g.fin.as_ref().is_some_and(|fin| fin.enhanced.is_none()) {
            warnings.push(super::dry_fin::PLATE_FIN_NOTE);
        }
        append_cut_fin_warnings(warnings, model.project, performance);
        if laminar_entry {
            warnings.push(
                "Laminar thermal or hydraulic entrance length may exceed the straight leg length.",
            );
        }
        if self.grooved {
            warnings.push("Inner-grooved tubes: the inside area counts the groove fins as sharp triangles. Single-phase convection comes from water data, so refrigerant vapor and liquid extrapolate it. It predicted the measured water films of seven tubes about 11% low on average and within 21%.");
            if self.condenser.is_some() {
                warnings.push("Grooved-tube condensation uses Kedzierski and Goncalves (1999), measured in one 9.52 mm tube with 60 grooves. Other tube sizes extrapolate it. Phase boundaries are resolved in straight tubes. Bends are adiabatic.");
            }
            if self.evaporator.is_some() {
                warnings.push("Grooved-tube boiling uses Kedzierski and Lin (2022) to vapor quality 0.986, then falls linearly to the vapor film at the dew point.");
            }
            if self.condenser.is_some() || self.evaporator.is_some() {
                warnings.push("Grooved-tube two-phase friction uses Choi, Kedzierski and Domanski (1999), with homogeneous phase velocity for inventory and acceleration. The complete coil still requires independent capacity and pressure-loss measurements.");
            }
        }
        if self.condensing {
            warnings.push("R134a remains inside the saturation dome. Shah horizontal Regime I and homogeneous phase velocity are used.");
        }
        if self.condenser.is_some() && !self.grooved {
            warnings.push("Phase and Shah regime boundaries are resolved in straight tubes. Bends are adiabatic, and their pressure loss sets the zone that follows.");
        }
        if model.flow_need.get().is_some_and(|need| need.slow_vapor) {
            warnings.push(condenser::SLOW_VAPOR_NOTE);
        }
        if setup.model == RatingModel::DryR134aLowFlowCondenser {
            warnings.push("Low-flow R134a uses Shah's 2022 small-tube film. The estimated pressure loss uses Müller–Steinhagen–Heck friction and homogeneous acceleration. Matched low-flow pressure validation remains open.");
        } else if setup.model.is_low_flow_condenser() {
            warnings.push("Low-flow condensation uses Shah's small-tube film. Pressure loss uses Müller–Steinhagen–Heck and homogeneous acceleration. Matched low-flow pressure and coil measurements remain open.");
        }
        if setup.model == RatingModel::DryR134aStratifiedCondenser {
            warnings.push("Shah's Regime II and III films apply within vapor quality 0.10–0.90. Müller–Steinhagen–Heck overpredicted straight friction at nearby published conditions. Acceleration and inventory use homogeneous phase velocity.");
        }
        if setup.model == RatingModel::DryR410aCondenser {
            warnings.push("R410A uses pseudo-pure equilibrium properties and homogeneous phase velocity. The model resolves the dew-to-bubble glide at fixed nominal composition.");
        }
        if self.boiling == Some(CondenserFluid::R134a) {
            warnings.push("Saturated R134a boiling uses Shah (2022) within a bounded quality range. Inventory and acceleration assume homogeneous phase velocity.");
        }
        if matches!(
            self.boiling,
            Some(CondenserFluid::R32 | CondenserFluid::R410a)
        ) {
            warnings.push("Saturated boiling uses Shah (2022) within a bounded quality range. Inventory and acceleration assume homogeneous phase velocity.");
        }
        if self.boiling == Some(CondenserFluid::R410a) {
            warnings.push("R410A boiling uses pseudo-pure equilibrium properties and a linear bubble-to-dew glide at nominal composition.");
        }
        if setup.model == RatingModel::DryR134aEvaporator && !self.grooved {
            warnings.push("The dry evaporator uses equilibrium annular boiling, partial dryout and mist models, followed by bulk vapor convection. Phase velocity is homogeneous for inventory and momentum.");
        }
        if matches!(
            setup.model,
            RatingModel::R32Evaporator | RatingModel::R410aEvaporator
        ) && !self.grooved
        {
            warnings.push("The evaporator uses bulk liquid convection to the bubble point, Shah saturated boiling, Wojtan partial dryout and mist, and bulk vapor convection. Phase velocity is homogeneous for inventory and momentum.");
            warnings.push("The integrated evaporator has illustrative numerical verification. Capacity and pressure loss still require independent whole-coil validation.");
        }
        if model.characterized_wet_mass_conductance.is_some() {
            warnings.push("Enhanced-fin air contact uses the supplied effective sensible and mass conductances at one interface temperature per air integration point. Wet contact is an equivalent area fraction.");
        } else if self.partly_wet {
            warnings.push("Airside condensation uses the predicted mass film at a liquid-water interface. Condensate drains locally. Reported UA is the dry sensible conductance.");
        } else if self.dehumidifying {
            warnings.push("Airside condensation uses the Lewis relation at a liquid-water interface. Condensate drains locally. Reported UA is the dry sensible conductance.");
        }
        if !model.excursions.borrow().is_empty() {
            warnings.push(super::EXTRAPOLATION_WARNING);
        }
    }

    fn quality(self, state: FluidState) -> Option<f64> {
        state.molar_quality.or_else(|| {
            if self.condenser.is_none() && self.evaporator.is_none() {
                return None;
            }
            match state.phase {
                Phase::Gas => Some(1.0),
                Phase::Liquid => Some(0.0),
                _ => None,
            }
        })
    }

    /// Phase change, subcooling and superheat between two states of one stream.
    pub fn outlet(
        self,
        model: &CellModel,
        inlet: FluidState,
        outlet: FluidState,
        mass: f64,
    ) -> Result<OutletConditions> {
        let phase_change = self
            .quality(inlet)
            .zip(self.quality(outlet))
            .map(|(inlet, outlet)| mass * (inlet - outlet));
        let evaporating = self.boiling.is_some() || self.evaporator.is_some();
        let subcooling_k = match self.condenser {
            Some(kind) if outlet.phase == Phase::Liquid => {
                let sat = condenser::saturation_in(
                    model.fluid,
                    kind,
                    outlet.pressure_pa,
                    model.envelope(),
                )?;
                Some(sat.endpoints.temperature_k.0 - outlet.temperature_k.0)
            }
            _ => None,
        };
        let superheat_k = match self.evaporator {
            Some(kind) if outlet.phase == Phase::Gas => Some(
                outlet.temperature_k.0
                    - evaporator::path_saturation_in(
                        model.fluid,
                        kind,
                        self.grooved,
                        outlet.pressure_pa,
                        model.envelope(),
                    )?
                    .dew_temperature_k
                    .0,
            ),
            _ => None,
        };
        Ok(OutletConditions {
            condensed_kg_s: phase_change.filter(|_| !evaporating),
            evaporated_kg_s: phase_change.filter(|_| evaporating).map(|mass| -mass),
            subcooling_k,
            superheat_k,
        })
    }
}

pub(crate) struct OutletConditions {
    pub condensed_kg_s: Option<f64>,
    pub evaporated_kg_s: Option<f64>,
    pub subcooling_k: Option<f64>,
    pub superheat_k: Option<f64>,
}

impl CellModel<'_> {
    /// Rates one axial cell of a tube path. Condensers and complete evaporators
    /// may split the cell at phase or regime boundaries.
    pub(crate) fn rate_spans(
        &self,
        kind: PathKind,
        fluid: FluidState,
        air: AirState,
        condensing: Option<&mut CondenserPosition>,
        bend: bool,
    ) -> Result<[Option<RatedSpan>; MAX_BOUNDARIES + 1]> {
        if let Some(position) = condensing {
            return self.rate_condenser_cell(fluid, air, position, bend);
        }
        if kind.evaporator.is_some() {
            return self.rate_evaporator_cell(fluid, air, bend);
        }
        let cell = if kind.condensing {
            self.condense_cell(fluid, air, bend)
        } else if kind.boiling.is_some() {
            self.evaporate_cell(fluid, air, bend)
        } else if kind.wet {
            self.rate_wet_cell(fluid, air, bend)
        } else {
            self.rate_cell(fluid, air, bend)
        }?;
        let mut spans = [const { None }; MAX_BOUNDARIES + 1];
        spans[0] = Some(RatedSpan {
            cell,
            fraction: 1.0,
            zone: None,
            boundary: None,
            evaporator_zone: None,
            vapor_boundary: false,
        });
        Ok(spans)
    }

    /// Saturation of a phase-change path's refrigerant at a pressure.
    pub(crate) fn path_saturation(
        &self,
        kind: PathKind,
        refrigerant: CondenserFluid,
        pressure: thermocoil_core::units::PressurePa,
    ) -> Result<thermocoil_core::model::CondenserSaturation> {
        let envelope = self.envelope();
        if kind.condenser.is_some() || kind.condensing {
            condenser::saturation_in(self.fluid, refrigerant, pressure, envelope)
        } else {
            evaporator::path_saturation_in(
                self.fluid,
                refrigerant,
                kind.grooved,
                pressure,
                envelope,
            )
        }
    }

    /// The mixed state leaving ideal junctions at a pressure and enthalpy.
    pub(crate) fn mixed_outlet(
        &self,
        kind: PathKind,
        inlet_phase: Phase,
        pressure_pa: f64,
        enthalpy_j_kg: f64,
    ) -> Result<FluidState> {
        let Some(refrigerant) = kind.refrigerant() else {
            return self.outlet_fluid(pressure_pa, enthalpy_j_kg, inlet_phase);
        };
        let p = thermocoil_core::units::PressurePa(pressure_pa);
        let saturation = self.path_saturation(kind, refrigerant, p)?;
        let h = thermocoil_core::units::EnthalpyJKg(enthalpy_j_kg);
        let quality = saturation.endpoints.quality_at_enthalpy(h);
        if (0.0..=1.0).contains(&quality) {
            let mut state = saturation.at_quality(quality)?;
            state.enthalpy_j_kg = h;
            return Ok(state);
        }
        self.refrigerant_ph(refrigerant.name(), p, enthalpy_j_kg)
    }
}
