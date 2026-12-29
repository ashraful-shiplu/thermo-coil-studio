use thermocoil_core::{
    correlation::{
        churchill_darcy,
        condensing_port::{CondensingPortGeometry, KimMudawarPort},
        extended_surface_tension, round_tube_nusselt,
    },
    model::{CondenserFluid, CondenserSaturation, FluidProperties},
};

use crate::{
    AirState, CellModel, CellRating, CondenserZone, EnthalpyJKg, Error, EvaporatorZone, FluidState,
    Phase, PressureLoss, PressurePa, Result, close, condenser::saturation_at,
    crossflow_effectiveness, midpoint, port_condensation::zivi_momentum, positive,
    tube_surface_temperature, verify_dry_surface,
};

use super::{CELL_PRESSURE_TOL_PA, RectangularTransport};

const HEAT_TOL_W: f64 = 1e-8;
const EVENT_LENGTH_TOL_FRACTION: f64 = 1e-9;
/// Quality below which a saturated condenser state counts as liquid.
const BOUNDARY_QUALITY: f64 = 1e-9;

#[derive(Clone, Copy)]
enum Zone {
    Vapor,
    Condensing,
    Liquid,
}

impl Zone {
    fn at_inlet(fluid: FluidState, boiling: bool) -> Result<Self> {
        match (fluid.phase, fluid.molar_quality) {
            (Phase::TwoPhase, Some(x)) if boiling && (0.0..1.0).contains(&x) => Ok(Self::Condensing),
            (Phase::Gas, None) | (Phase::TwoPhase, Some(1.0)) if boiling => Err(Error::Unsupported("The pre-dryout microchannel path requires liquid or pre-dryout refrigerant. Use a post-dryout model for vapor.".into())),
            (Phase::Gas, None) => Ok(Self::Vapor),
            (Phase::Liquid, None) | (Phase::TwoPhase, Some(0.0)) => Ok(Self::Liquid),
            // A condensing portion that ends on the liquid line may carry a
            // rounding residue of quality. It must not open another portion.
            (Phase::TwoPhase, Some(x)) if x <= BOUNDARY_QUALITY => Ok(Self::Liquid),
            (Phase::TwoPhase, Some(x)) if x > 0.0 && x <= 1.0 => Ok(Self::Condensing),
            _ => Err(Error::Unsupported("A microchannel condenser requires subcritical vapor, liquid or a saturated mixture.".into())),
        }
    }

    fn report(self) -> CondenserZone {
        match self {
            Self::Vapor => CondenserZone::Desuperheating,
            Self::Condensing => CondenserZone::CondensingPort,
            Self::Liquid => CondenserZone::Subcooling,
        }
    }

    fn boundaries(self, sat: CondenserSaturation) -> (f64, f64) {
        let h_l = sat.endpoints.liquid.enthalpy_j_kg.0;
        let h_v = sat.endpoints.vapor.enthalpy_j_kg.0;
        match self {
            Self::Vapor => (h_v, f64::INFINITY),
            Self::Condensing => (h_l, h_v),
            Self::Liquid => (f64::NEG_INFINITY, h_l),
        }
    }
}

pub(super) struct Portion {
    pub fraction: f64,
    pub zone: Option<CondenserZone>,
    pub evaporator_zone: Option<EvaporatorZone>,
    pub cell: CellRating,
}

struct Point {
    state: FluidState,
    momentum_volume: f64,
    inventory_density: f64,
}

fn saturated_point(sat: CondenserSaturation, quality: f64, h: f64) -> Result<Point> {
    let mut state = sat.at_quality(quality)?;
    state.enthalpy_j_kg = EnthalpyJKg(h);
    let (alpha, momentum_volume) = zivi_momentum(sat.endpoints, quality);
    Ok(Point {
        state,
        momentum_volume,
        inventory_density: alpha * sat.endpoints.vapor.density_kg_m3
            + (1.0 - alpha) * sat.endpoints.liquid.density_kg_m3,
    })
}

pub(super) fn mixed_state(
    fluid: &dyn FluidProperties,
    mode: super::two_phase::Mode,
    p: PressurePa,
    h: EnthalpyJKg,
) -> Result<FluidState> {
    let input = thermocoil_core::model::FluidInput::Ph {
        pressure_pa: p,
        enthalpy_j_kg: h,
    };
    if mode.boiling {
        crate::evaporator::inlet(fluid, mode.fluid, input)
    } else {
        crate::condenser::inlet(fluid, mode.fluid, input)
    }
}

pub(super) fn quality(fluid: FluidState) -> f64 {
    fluid
        .molar_quality
        .unwrap_or(if fluid.phase == Phase::Gas { 1.0 } else { 0.0 })
}

struct Film {
    coefficient: f64,
    reynolds: f64,
    prandtl: f64,
    nusselt: f64,
    darcy: Option<f64>,
    friction_gradient: f64,
    cp: Option<f64>,
    dryout_quality: Option<f64>,
}

pub(super) struct PhaseChangeTube<'a, 'b> {
    model: &'a CellModel<'b>,
    kind: CondenserFluid,
    boiling: bool,
    geometry: CondensingPortGeometry,
    rectangle: RectangularTransport,
    tube_length: f64,
}

impl<'a, 'b> PhaseChangeTube<'a, 'b> {
    pub(super) fn new(model: &'a CellModel<'b>, mode: super::two_phase::Mode) -> Result<Self> {
        let tube = &model.project.active_microchannel()?.tube;
        let aspect = tube.port_height_m.0.min(tube.port_width_m.0)
            / tube.port_height_m.0.max(tube.port_width_m.0);
        Ok(Self {
            model,
            kind: mode.fluid,
            boiling: mode.boiling,
            geometry: CondensingPortGeometry::new(model.diameter, aspect, model.mass_flux)?,
            rectangle: model
                .rectangular
                .expect("rectangular transport for phase-change path"),
            tube_length: tube.length_m.0,
        })
    }

    // The two conservative interfaces can create at most three portions in a base cell.
    // Air crosses their areas in parallel. Only the refrigerant state is carried in series.
    pub(super) fn rate(
        &self,
        mut inlet: FluidState,
        air: AirState,
    ) -> Result<[Option<Portion>; 3]> {
        let mut portions = [None, None, None];
        let mut remaining = 1.0;
        for slot in &mut portions {
            let zone = Zone::at_inlet(inlet, self.boiling)?;
            let sat = self.saturation(inlet.pressure_pa)?;
            let (mut cell, margin) = self.trial(zone, inlet, sat, air, remaining)?;
            let mut fraction = remaining;
            if margin < -HEAT_TOL_W {
                // Bracket the interface with the upstream zone's heat balance.
                let (mut lo, mut hi) = (0.0, remaining);
                while hi - lo > EVENT_LENGTH_TOL_FRACTION {
                    let mid = midpoint(lo, hi);
                    let (candidate, margin) = self.trial(zone, inlet, sat, air, mid)?;
                    if margin > 0.0 {
                        lo = mid;
                    } else {
                        hi = mid;
                        cell = candidate;
                    }
                }
                fraction = hi;
                if cell.thermal_residual.abs() > 1e-6 {
                    return Err(Error::Numerical("Microchannel phase boundary did not close its heat balance. Refine the axial mesh.".into()));
                }
            }
            let cold = inlet.temperature_k.0.min(cell.fluid_out.temperature_k.0);
            let hot = inlet.temperature_k.0.max(cell.fluid_out.temperature_k.0);
            let pinched = if self.boiling {
                air.temperature_k.0 <= hot || cell.air_out.temperature_k.0 <= cold
            } else {
                air.temperature_k.0 >= cold || cell.air_out.temperature_k.0 >= hot
            };
            if pinched {
                return Err(Error::Unsupported(
                    "The microchannel reached a local temperature pinch.".into(),
                ));
            }
            if self.heat_to_air_sign() * (inlet.enthalpy_j_kg.0 - cell.fluid_out.enthalpy_j_kg.0)
                < 0.0
            {
                return Err(Error::Numerical(
                    "A microchannel portion reversed its refrigerant heat transfer.".into(),
                ));
            }
            inlet = cell.fluid_out;
            *slot = Some(Portion {
                fraction,
                zone: (!self.boiling).then(|| zone.report()),
                evaporator_zone: self.boiling.then_some(if matches!(zone, Zone::Liquid) {
                    EvaporatorZone::Subcooled
                } else {
                    EvaporatorZone::PreDryout
                }),
                cell,
            });
            if fraction == remaining {
                return Ok(portions);
            }
            remaining -= fraction;
        }
        Err(Error::Numerical(
            "Repeated phase transitions in a microchannel cell. Refine the axial mesh.".into(),
        ))
    }

    fn saturation(&self, p: PressurePa) -> Result<CondenserSaturation> {
        if self.boiling {
            crate::evaporator::path_saturation(self.model.fluid, self.kind, p)
        } else {
            saturation_at(self.model.fluid, self.kind, p)
        }
    }

    fn heat_to_air_sign(&self) -> f64 {
        if self.boiling { -1.0 } else { 1.0 }
    }

    fn point(&self, sat: CondenserSaturation, h: f64, zone: Zone) -> Result<Point> {
        let (min, max) = zone.boundaries(sat);
        let h = h.clamp(min, max);
        if matches!(zone, Zone::Condensing) || h == min || h == max {
            let x = sat
                .endpoints
                .quality_at_enthalpy(EnthalpyJKg(h))
                .clamp(0.0, 1.0);
            return saturated_point(sat, x, h);
        }
        let state = self
            .model
            .refrigerant_ph(self.kind.name(), sat.endpoints.pressure_pa, h)?;
        let phase = if matches!(zone, Zone::Vapor) {
            Phase::Gas
        } else {
            Phase::Liquid
        };
        if state.phase != phase {
            return Err(Error::Property(
                "Microchannel P–H phase disagrees with the saturation boundary.".into(),
            ));
        }
        positive("microchannel refrigerant density", state.density_kg_m3)?;
        Ok(Point {
            state,
            momentum_volume: state.density_kg_m3.recip(),
            inventory_density: state.density_kg_m3,
        })
    }

    fn film(
        &self,
        sat: CondenserSaturation,
        zone: Zone,
        midpoint: &Point,
        wall_flux: f64,
    ) -> Result<Film> {
        let model = self.model;
        let diameter = model.diameter;
        let liquid = sat.endpoints.liquid;
        if matches!(zone, Zone::Condensing) {
            let liquid_only_re = model.mass_flux * diameter / liquid.transport.viscosity_pa_s;
            let limits = if self.boiling {
                57.0..=49_820.0
            } else {
                276.0..=89_798.0
            };
            if !limits.contains(&liquid_only_re) {
                return Err(Error::Unsupported(format!(
                    "Microchannel liquid-only Re={liquid_only_re:.1} is outside {:.0}–{:.0}.",
                    limits.start(),
                    limits.end(),
                )));
            }
            let closure = KimMudawarPort::for_geometry(
                sat.endpoints,
                self.geometry,
                extended_surface_tension(self.kind, sat.endpoints.temperature_k.0)?,
            )?;
            // Only trial points can land exactly on an endpoint. Take the
            // nearest resolvable interior quality to start those iterations.
            let q = quality(midpoint.state).clamp(f64::EPSILON, 1.0 - f64::EPSILON);
            let (coefficient, reynolds, nusselt, friction_gradient, dryout_quality) =
                if self.boiling {
                    let transport = closure.evaluate_boiling_interior(q, wall_flux)?;
                    (
                        transport.film_w_m2k,
                        transport.liquid_reynolds,
                        transport.film_w_m2k * diameter / liquid.transport.conductivity_w_mk,
                        transport.friction_gradient_pa_m,
                        Some(transport.dryout_quality),
                    )
                } else {
                    let transport = closure.evaluate_interior(q)?;
                    (
                        transport.film_w_m2k,
                        transport.liquid_reynolds,
                        transport.nusselt,
                        transport.friction_gradient_pa_m,
                        None,
                    )
                };
            let glide = sat.glide_k();
            return Ok(Film {
                coefficient,
                reynolds,
                prandtl: liquid.transport.prandtl(),
                nusselt,
                darcy: None,
                friction_gradient,
                dryout_quality,
                cp: (glide > 0.0).then(|| {
                    (sat.endpoints.vapor.enthalpy_j_kg.0 - liquid.enthalpy_j_kg.0) / glide
                }),
            });
        }

        let limiting = if matches!(zone, Zone::Vapor) {
            sat.endpoints.vapor
        } else {
            liquid
        };
        let transport = midpoint.state.transport.unwrap_or(limiting.transport);
        positive("refrigerant heat capacity", transport.cp_j_kgk)?;
        positive("refrigerant viscosity", transport.viscosity_pa_s)?;
        positive(
            "refrigerant thermal conductivity",
            transport.conductivity_w_mk,
        )?;
        let re = model.mass_flux * diameter / transport.viscosity_pa_s;
        let pr = transport.prandtl();
        let pe = re * pr;
        let (nu, darcy) = if re <= 2000.0 && pe >= 50.0 && (0.5..=20.0).contains(&pr) {
            // Reject ports dominated by developing flow. Each sensible zone
            // uses a fully developed approximation within that port.
            if re.max(pe) * diameter / self.tube_length > 2.0 {
                return Err(Error::Unsupported("The rectangular port is too short for developed laminar sensible heat transfer.".into()));
            }
            (
                self.rectangle.coefficients.nusselt,
                self.rectangle.coefficients.darcy_poiseuille / re,
            )
        } else if re >= 4000.0 {
            // Jones (1976) Re* for turbulent friction in smooth rectangular
            // ducts. For film, use the hydraulic-diameter Gnielinski estimate.
            let re_equivalent = 64.0 * re / self.rectangle.coefficients.darcy_poiseuille;
            (
                round_tube_nusselt(re, pr)?,
                churchill_darcy(re_equivalent, 0.0)?,
            )
        } else {
            return Err(Error::Unsupported(format!(
                "No applicable single-phase microchannel film at Re={re:.1}, Pr={pr:.3}."
            )));
        };
        let coefficient = nu * transport.conductivity_w_mk / diameter;
        self.rectangle.check_wall_biot(coefficient)?;
        Ok(Film {
            coefficient,
            reynolds: re,
            prandtl: pr,
            nusselt: nu,
            darcy: Some(darcy),
            friction_gradient: darcy * model.mass_flux.powi(2) * midpoint.momentum_volume
                / (2.0 * diameter),
            cp: Some(transport.cp_j_kgk),
            dryout_quality: None,
        })
    }

    // For trial lengths beyond a boundary, limit enthalpy at the interface
    // and return the unused heat-transfer potential as a signed residual.
    fn trial(
        &self,
        zone: Zone,
        inlet: FluidState,
        initial: CondenserSaturation,
        air: AirState,
        fraction: f64,
    ) -> Result<(CellRating, f64)> {
        let model = self.model;
        let pin = inlet.pressure_pa.0;
        let hin = inlet.enthalpy_j_kg.0;
        let inlet_volume = if let Some(x) = inlet.molar_quality {
            zivi_momentum(initial.endpoints, x).1
        } else {
            inlet.density_kg_m3.recip()
        };
        let (min_p, max_p) = if self.boiling {
            (900_000.0, 1_200_000.0)
        } else {
            self.kind.pressure_limits()
        };
        let air_mass = model.air_mass * fraction;
        let area = model.internal_area * fraction;
        let air_resistance = (model.air_conductance * fraction).recip();
        let ca = air_mass * air.cp_j_kgda_k;
        positive("air thermal capacity", ca)?;
        let sign = self.heat_to_air_sign();
        let mut q = if self.boiling && matches!(zone, Zone::Condensing) {
            5_000.0 * area
        } else {
            0.0
        };
        let mut dp = 0.0;
        for iteration in 1..=model.project.setup.iteration_limit {
            let pout = (pin - dp).clamp(min_p, max_p);
            let (sat_out, sat_mid) = if pin == pout {
                (initial, initial)
            } else {
                (
                    self.saturation(PressurePa(pout))?,
                    self.saturation(PressurePa(midpoint(pin, pout)))?,
                )
            };
            let (lower, upper) = zone.boundaries(sat_out);
            let boundary = if self.boiling { upper } else { lower };
            let event_heat = model.fluid_mass * sign * (hin - boundary);
            // The snap is tighter than the heat tolerance. Otherwise a relaxed heat
            // just short of the boundary would snap back to it without closing.
            let hout = if q >= event_heat || close(2.0 * (q - event_heat), q, HEAT_TOL_W) {
                boundary
            } else {
                (hin - sign * q / model.fluid_mass).clamp(lower, upper)
            };
            let mid = self.point(sat_mid, midpoint(hin, hout), zone)?;
            let out = self.point(sat_out, hout, zone)?;
            let actual_heat = model.fluid_mass * sign * (hin - hout);
            let wall_flux = actual_heat / area;
            let film = self.film(sat_mid, zone, &mid, wall_flux.max(0.0))?;
            let ua = (air_resistance
                + model.tube_resistance / fraction
                + (film.coefficient * model.internal_area * fraction).recip())
            .recip();
            let cf = film.cp.map_or(f64::INFINITY, |cp| model.fluid_mass * cp);
            let cmin = cf.min(ca);
            let dt = sign * (inlet.temperature_k.0 - air.temperature_k.0);
            if dt <= 0.0 {
                return Err(Error::Unsupported(
                    "Inlet air temperature reverses the selected microchannel duty.".into(),
                ));
            }
            let proposed = crossflow_effectiveness(ua / cmin, cmin / cf.max(ca)) * cmin * dt;
            let margin = event_heat - proposed;
            let dq = actual_heat - proposed.min(event_heat);
            let pressure = PressureLoss {
                friction_pa: film.friction_gradient * model.cell_dx * fraction,
                acceleration_pa: model.mass_flux.powi(2) * (out.momentum_volume - inlet_volume),
                bends_pa: 0.0,
            };
            let dp_residual = pin - pout - pressure.total();
            if !dq.is_finite() || !dp_residual.is_finite() || !proposed.is_finite() {
                return Err(Error::Numerical(
                    "Nonfinite microchannel condenser residual.".into(),
                ));
            }
            if close(dq, proposed, HEAT_TOL_W) && close(dp_residual, dp, CELL_PRESSURE_TOL_PA) {
                if let Some(dryout) = film.dryout_quality {
                    let maximum_quality = quality(inlet)
                        .max(quality(mid.state))
                        .max(quality(out.state));
                    if maximum_quality >= dryout || maximum_quality > 0.92 {
                        return Err(Error::Unsupported(format!(
                            "Microchannel boiling leaves its pre-dryout envelope at quality {maximum_quality:.4} (predicted dryout at {dryout:.4})."
                        )));
                    }
                    if !(5_000.0..=35_000.0).contains(&wall_flux) {
                        return Err(Error::Unsupported(format!(
                            "Microchannel boiling heat flux {:.3} kW/m² is outside 5–35 kW/m².",
                            wall_flux / 1000.0
                        )));
                    }
                }
                let air_out = model.air.at_enthalpy(
                    air.pressure_pa,
                    air.enthalpy_j_kgda + sign * actual_heat / air_mass,
                    air.humidity_ratio_kg_kgda,
                )?;
                let coldest_refrigerant = inlet.temperature_k.0.min(out.state.temperature_k.0);
                let wall =
                    |t_air, t_fluid| tube_surface_temperature(t_air, t_fluid, ua * air_resistance);
                verify_dry_surface(
                    air,
                    wall(
                        air.temperature_k.0.min(air_out.temperature_k.0),
                        coldest_refrigerant,
                    ),
                )?;
                return Ok((
                    CellRating {
                        fluid_out: out.state,
                        air_out,
                        q: sign * actual_heat,
                        ua,
                        pressure,
                        h_i: film.coefficient,
                        reynolds: film.reynolds,
                        prandtl: film.prandtl,
                        nusselt: film.nusselt,
                        friction: film.darcy,
                        tube_surface_k: wall(
                            midpoint(air.temperature_k.0, air_out.temperature_k.0),
                            mid.state.temperature_k.0,
                        ),
                        inventory: model.volume * fraction * mid.inventory_density,
                        iteration,
                        momentum_residual: dp_residual,
                        thermal_residual: sign * (actual_heat - proposed),
                        airside_condensation: None,
                    },
                    margin,
                ));
            }
            if (pout == min_p && dp_residual < -CELL_PRESSURE_TOL_PA)
                || (pout == max_p && dp_residual > CELL_PRESSURE_TOL_PA)
            {
                return Err(Error::Unsupported(
                    "Microchannel momentum balance leaves the absolute pressure range.".into(),
                ));
            }
            q = 0.2 * actual_heat + 0.8 * proposed.min(event_heat);
            dp = pin - pout - 0.8 * dp_residual;
        }
        Err(Error::Numerical(
            "Microchannel phase-change cell did not converge. Refine the axial mesh.".into(),
        ))
    }
}
