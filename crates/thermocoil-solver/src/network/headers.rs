//! Sized inlet and outlet headers of round-tube circuits.
//!
//! Each header is a straight round pipe along the header end of the coil,
//! parallel to the tube positions. The inlet header carries the whole supply
//! from its connection and divides it among the circuit inlets. The outlet
//! header gathers the circuit outlets and discharges the whole flow at its
//! connection. A branch meets its header at the height of its first (inlet)
//! or last (outlet) tube.
//!
//! Between branch points the header loss follows the distributed-manifold
//! treatment of Bajura and Jones (1976, J. Fluids Eng. 98, 654–665) and of the
//! microchannel headers in this solver. It has three parts:
//!
//! - Wall friction of the flow that travels between the points, by Churchill
//!   (1977).
//! - An entered run loss coefficient times the larger dynamic head at each
//!   junction.
//! - The signed change of dynamic head. Static pressure recovers where a
//!   dividing header slows and falls where a combining header speeds up.
//!
//! Each header is adiabatic and has constant properties. Those of the inlet
//! header are taken at the coil inlet state, those of the outlet header at the
//! mixed outlet state. A two-phase header is homogeneous: it uses the
//! homogeneous density and the McAdams viscosity `1/μ = x/μv + (1 − x)/μl`
//! (McAdams, Woods and Heroman 1942, Trans. ASME 64, 193–200), and each branch
//! draws the local mixture, as the network has no phase separation. Gravity is
//! neglected, as in the circuits.

use std::f64::consts::PI;

use serde::{Deserialize, Serialize};
use thermocoil_core::{
    circuit::{CircuitHeader, CircuitHeaders, CircuitLayout},
    correlation::churchill_darcy,
    geometry::RoundTube,
};

use super::{
    BranchRating, CellModel, Error, FluidState, PathKind, PressureLoss, Result, Stream,
    add_pressure, positive,
};

/// Largest header path loss over the absolute pressure at the header, for the
/// constant-property header.
pub(super) const MAX_RELATIVE_LOSS: f64 = 0.05;

/// Constant fluid properties of one header.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct HeaderFluid {
    pub density_kg_m3: f64,
    pub viscosity_pa_s: f64,
}

impl HeaderFluid {
    /// Properties of a header state. A two-phase state without transport
    /// takes the McAdams homogeneous viscosity from its saturation endpoints.
    fn of(model: &CellModel<'_>, kind: PathKind, state: FluidState) -> Result<Self> {
        positive("header fluid density", state.density_kg_m3)?;
        let viscosity_pa_s = match (state.transport, kind.refrigerant()) {
            (Some(transport), _) => transport.viscosity_pa_s,
            (None, Some(refrigerant)) => {
                let saturation = model.path_saturation(kind, refrigerant, state.pressure_pa)?;
                let ends = saturation.endpoints;
                let x = ends
                    .quality_at_enthalpy(state.enthalpy_j_kg)
                    .clamp(0.0, 1.0);
                let (liquid, vapor) = (
                    ends.liquid.transport.viscosity_pa_s,
                    ends.vapor.transport.viscosity_pa_s,
                );
                (x / vapor + (1.0 - x) / liquid).recip()
            }
            (None, None) => {
                return Err(Error::Property("missing header fluid transport".into()));
            }
        };
        positive("header fluid viscosity", viscosity_pa_s)?;
        Ok(Self {
            density_kg_m3: state.density_kg_m3,
            viscosity_pa_s,
        })
    }
}

/// One header pipe with its fluid.
#[derive(Clone, Copy)]
struct Rail {
    pipe: CircuitHeader,
    area_m2: f64,
    fluid: HeaderFluid,
}

impl Rail {
    fn new(pipe: CircuitHeader, fluid: HeaderFluid) -> Result<Self> {
        let area_m2 = PI / 4.0 * pipe.inside_diameter_m.0.powi(2);
        positive("header flow area", area_m2)?;
        Ok(Self {
            pipe,
            area_m2,
            fluid,
        })
    }

    fn dynamic(&self, mass: f64) -> f64 {
        0.5 * (mass / self.area_m2).powi(2) / self.fluid.density_kg_m3
    }

    fn friction(&self, span_m: f64, mass: f64) -> Result<f64> {
        if span_m <= 0.0 || mass <= 0.0 {
            return Ok(0.0);
        }
        let diameter = self.pipe.inside_diameter_m.0;
        let re = (mass / self.area_m2) * diameter / self.fluid.viscosity_pa_s;
        let f = churchill_darcy(re, self.pipe.roughness_m.0 / diameter)?;
        Ok(f * (span_m / diameter) * self.dynamic(mass))
    }

    /// From the connection to the nearest branch point: the whole flow.
    fn lead(&self, span_m: f64, mass: f64) -> Result<PressureLoss> {
        Ok(PressureLoss {
            friction_pa: self.friction(span_m, mass)?,
            ..PressureLoss::default()
        })
    }

    /// Through one junction, where the header flow changes from `incoming`
    /// to `outgoing`, and on over `span_m` to the next branch point. The
    /// smaller of the two flows travels the span.
    fn run(&self, span_m: f64, incoming: f64, outgoing: f64) -> Result<PressureLoss> {
        let (upstream, downstream) = (self.dynamic(incoming), self.dynamic(outgoing));
        let parts = PressureLoss {
            friction_pa: self.friction(span_m, incoming.min(outgoing))?,
            bends_pa: self.pipe.run_loss_k * upstream.max(downstream),
            acceleration_pa: downstream - upstream,
        };
        if !parts.total().is_finite() {
            return Err(Error::Numerical("nonfinite circuit header loss".into()));
        }
        Ok(parts)
    }

    /// Loss between the connection and each branch point, in the direction of
    /// flow: from the connection for a dividing header, toward it for a
    /// combining one. Points at one height form one junction.
    fn paths(
        &self,
        connection_m: f64,
        heights: &[f64],
        masses: &[f64],
        combining: bool,
    ) -> Result<Vec<PressureLoss>> {
        let distance = |i: usize| (heights[i] - connection_m).abs();
        let mut order: Vec<usize> = (0..heights.len()).collect();
        order.sort_by(|&a, &b| distance(a).total_cmp(&distance(b)).then(a.cmp(&b)));
        let mut paths = vec![PressureLoss::default(); heights.len()];
        let mut flow: f64 = masses.iter().sum();
        let mut path = self.lead(distance(order[0]), flow)?;
        let mut start = 0;
        while start < order.len() {
            let here = distance(order[start]);
            let end = start
                + order[start..]
                    .iter()
                    .take_while(|&&i| distance(i) == here)
                    .count();
            for &i in &order[start..end] {
                paths[i] = path;
            }
            let Some(&next) = order.get(end) else {
                break;
            };
            let beyond: f64 = order[end..].iter().map(|&i| masses[i]).sum();
            let span = distance(next) - here;
            let run = if combining {
                self.run(span, beyond, flow)?
            } else {
                self.run(span, flow, beyond)?
            };
            add_pressure(&mut path, run, 1.0);
            flow = beyond;
            start = end;
        }
        Ok(paths)
    }
}

/// Where the circuits meet their headers.
pub(super) struct Headers {
    pipes: CircuitHeaders,
    supply: Rail,
    /// Height of each stream's first tube.
    stream_heights: Vec<f64>,
    /// Height of each circuit's last tube.
    outlet_heights: Vec<f64>,
    inlet_end_m: f64,
    outlet_end_m: f64,
}

/// The outlet header at one set of circuit outlets.
pub(super) struct Collector {
    pub fluid: HeaderFluid,
    /// Loss from each circuit's branch point to the outlet connection.
    pub paths: Vec<PressureLoss>,
}

impl Headers {
    pub(super) fn new(
        model: &CellModel<'_>,
        kind: PathKind,
        geometry: &RoundTube,
        layout: &CircuitLayout,
        streams: &[Stream],
        inlet: FluidState,
    ) -> Result<Option<Self>> {
        let Some(pipes) = geometry.headers else {
            return Ok(None);
        };
        let height = |pass: &thermocoil_core::circuit::TubePass| {
            geometry.tube_center_yz(pass.row, pass.position)[0]
        };
        let mut stream_heights = Vec::with_capacity(streams.len());
        for stream in streams {
            let branch = &layout.branches[stream.circuit];
            let first = match (&branch.second_inlet, stream.second) {
                (Some(second), true) => second.passes.first(),
                _ => branch.passes.first(),
            };
            let first = first.ok_or_else(|| Error::Input("a circuit is empty".into()))?;
            stream_heights.push(height(first));
        }
        let outlet_heights = layout
            .branches
            .iter()
            .map(|branch| {
                branch
                    .passes
                    .last()
                    .map(height)
                    .ok_or_else(|| Error::Input("a circuit is empty".into()))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(Self {
            supply: Rail::new(pipes.inlet, HeaderFluid::of(model, kind, inlet)?)?,
            pipes,
            stream_heights,
            outlet_heights,
            inlet_end_m: geometry.header_end_height_m(pipes.inlet.connection),
            outlet_end_m: geometry.header_end_height_m(pipes.outlet.connection),
        }))
    }

    pub(super) fn pipes(&self) -> CircuitHeaders {
        self.pipes
    }

    pub(super) fn supply_fluid(&self) -> HeaderFluid {
        self.supply.fluid
    }

    /// Loss from the inlet connection to each stream's branch point, at the
    /// stream flows `masses`.
    pub(super) fn supply_paths(&self, masses: &[f64]) -> Result<Vec<PressureLoss>> {
        self.supply
            .paths(self.inlet_end_m, &self.stream_heights, masses, false)
    }

    /// The outlet header at the circuit outlets of `branches`, with the
    /// properties of their mixed outlet.
    pub(super) fn collector(
        &self,
        model: &CellModel<'_>,
        kind: PathKind,
        inlet: FluidState,
        branches: &[BranchRating],
    ) -> Result<Collector> {
        let total: f64 = branches.iter().map(|b| b.mass_flow_kg_s).sum();
        positive("circuit outlet flow", total)?;
        let (mut p, mut h) = (0.0, 0.0);
        for branch in branches {
            let share = branch.mass_flow_kg_s / total;
            p += share * branch.fluid_out.pressure_pa.0;
            h += share * branch.fluid_out.enthalpy_j_kg.0;
        }
        let mixed = model.mixed_outlet(kind, inlet.phase, p, h)?;
        let rail = Rail::new(self.pipes.outlet, HeaderFluid::of(model, kind, mixed)?)?;
        let masses: Vec<f64> = branches.iter().map(|b| b.mass_flow_kg_s).collect();
        Ok(Collector {
            fluid: rail.fluid,
            paths: rail.paths(self.outlet_end_m, &self.outlet_heights, &masses, true)?,
        })
    }
}

/// The headers of a rated coil.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CircuitHeaderRating {
    pub headers: CircuitHeaders,
    pub inlet_fluid: HeaderFluid,
    pub outlet_fluid: HeaderFluid,
    /// Inlet header loss from the connection to the branches, weighted by
    /// stream mass flow.
    pub inlet_header_pressure: PressureLoss,
    /// Outlet header loss from the branches to the connection, weighted by
    /// circuit mass flow.
    pub outlet_header_pressure: PressureLoss,
    pub branches: Vec<HeaderBranchRating>,
}

/// Where one circuit meets the headers.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct HeaderBranchRating {
    pub circuit_index: u32,
    /// Absolute inlet header pressure where the circuit's first inlet leaves.
    pub inlet_header_pa: f64,
    /// The same, where a second inlet leaves.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub second_inlet_header_pa: Option<f64>,
    /// Absolute outlet header pressure where the circuit joins.
    pub outlet_header_pa: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use thermocoil_core::{circuit::HeaderEnd, units::LengthM};

    fn rail(k: f64) -> Rail {
        Rail::new(
            CircuitHeader {
                inside_diameter_m: LengthM(0.02),
                roughness_m: LengthM(0.0),
                run_loss_k: k,
                connection: HeaderEnd::Bottom,
            },
            HeaderFluid {
                density_kg_m3: 1000.0,
                viscosity_pa_s: 1e-3,
            },
        )
        .unwrap()
    }

    #[test]
    fn analytical_dividing_header_recovers_the_dynamic_head_it_loses() {
        // Frictionless dividing header: each branch sees the connection
        // pressure raised by the dynamic head lost up to it, less K heads.
        let mut r = rail(0.0);
        r.pipe.roughness_m = LengthM(0.0);
        let masses = [0.2, 0.2, 0.2];
        let heights = [0.0, 0.0, 0.0];
        let paths = r.paths(0.0, &heights, &masses, false).unwrap();
        for path in &paths {
            assert_eq!(path.total(), 0.0);
        }
        let heights = [0.1, 0.2, 0.3];
        let paths = r.paths(0.0, &heights, &masses, false).unwrap();
        let q = |m: f64| r.dynamic(m);
        let acceleration = paths[2].acceleration_pa;
        assert!((acceleration - (q(0.2) - q(0.6))).abs() < 1e-9 * q(0.6));
        assert!(paths[2].friction_pa > paths[1].friction_pa);
        assert!(paths[1].friction_pa > paths[0].friction_pa);
        // The combining header loses what the dividing one recovers.
        let combining = r.paths(0.0, &heights, &masses, true).unwrap();
        assert!((combining[2].acceleration_pa + acceleration).abs() < 1e-9 * q(0.6));
        assert!((combining[2].friction_pa - paths[2].friction_pa).abs() < 1e-12);
        // Run losses use the larger head of each junction.
        let k = rail(0.5).paths(0.0, &heights, &masses, false).unwrap();
        assert!((k[2].bends_pa - 0.5 * (q(0.6) + q(0.4))).abs() < 1e-9 * q(0.6));
    }

    #[test]
    fn analytical_lead_carries_the_whole_flow() {
        let r = rail(0.0);
        let paths = r.paths(0.5, &[0.1, 0.1], &[0.1, 0.3], false).unwrap();
        let expected = r.friction(0.4, 0.4).unwrap();
        assert!(expected > 0.0);
        assert_eq!(paths[0].friction_pa, expected);
        assert_eq!(paths[1].friction_pa, expected);
        assert_eq!(paths[0].acceleration_pa, 0.0);
    }
}
