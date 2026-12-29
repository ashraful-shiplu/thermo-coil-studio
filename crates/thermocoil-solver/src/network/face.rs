use std::sync::atomic::Ordering;

use thermocoil_core::circuit::AirFaceMap;

use super::super::{
    AirProperties, AirState, CellModel, Control, Error, PressurePa, Project, Result, allocate,
    close, positive,
};

#[derive(Clone, Copy)]
pub(crate) struct Lane {
    pub inlet: AirState,
    pub mass: f64,
}

pub(super) fn remap(
    model: &CellModel<'_>,
    reference: AirState,
    columns: usize,
    control: Option<&Control<'_>>,
) -> Result<Vec<Lane>> {
    let project = model.project;
    let Some(map) = &project.air_face_map else {
        let mass = project.air.dry_air_mass_flow_kg_s.0;
        let mut lanes = allocate(columns)?;
        lanes.resize(
            columns,
            Lane {
                inlet: reference,
                mass: mass / columns as f64,
            },
        );
        return Ok(lanes);
    };
    let nx = project.setup.segments_per_leg;
    remap_lanes(
        project,
        map,
        model.air,
        reference,
        (nx, model.rows.edges_m()),
        project.geometry.tubes_per_row,
        control,
    )
}

/// Remaps the face tiles onto `nx × ny` equal-area lanes by area overlap,
/// conserving dry-air mass, enthalpy and water vapor. X runs along the tubes
/// and Y across them; lane `y × nx + x`.
pub(crate) fn remap_grid(
    project: &Project,
    map: &AirFaceMap,
    air: &dyn AirProperties,
    reference: AirState,
    nx: u32,
    ny: u32,
    control: Option<&Control<'_>>,
) -> Result<Vec<Lane>> {
    remap_lanes(project, map, air, reference, (nx, None), ny, control)
}

/// `remap_grid` onto lanes whose edges along the tubes are given, where they
/// are not even.
fn remap_lanes(
    project: &Project,
    map: &AirFaceMap,
    air: &dyn AirProperties,
    reference: AirState,
    (nx, edges): (u32, Option<&[f64]>),
    ny: u32,
    control: Option<&Control<'_>>,
) -> Result<Vec<Lane>> {
    let mass = project.air.dry_air_mass_flow_kg_s.0;
    let mut lanes = allocate(nx as usize * ny as usize)?;

    let max_weight = map
        .tiles
        .iter()
        .map(|tile| tile.mass_flux_weight)
        .fold(0.0, f64::max);
    let weight_sum = map
        .tiles
        .iter()
        .map(|tile| tile.mass_flux_weight / max_weight)
        .sum::<f64>();
    let mut tiles = allocate(map.tiles.len())?;
    let mut source = DryAirMix::default();
    // Tiles without air of their own share the coil inlet.
    let mut shared = None;
    for (index, tile) in map.tiles.iter().enumerate() {
        if control.is_some_and(|c| c.cancelled.load(Ordering::Relaxed)) {
            return Err(Error::Cancelled);
        }
        let own_air = tile.dry_bulb_k.is_some() || tile.humidity.is_some();
        let inlet = match shared.filter(|_| !own_air) {
            Some(inlet) => inlet,
            None => air
                .at_temperature(
                    reference.pressure_pa,
                    tile.dry_bulb_k.unwrap_or(project.air.dry_bulb_k),
                    tile.humidity.unwrap_or(project.air.humidity),
                )
                .map_err(|error| {
                    Error::Property(format!(
                        "air face tile ({}, {}): {error}",
                        index % map.x_tiles as usize + 1,
                        index / map.x_tiles as usize + 1
                    ))
                })?,
        };
        if !own_air {
            shared = Some(inlet);
        }
        let flow = mass * ((tile.mass_flux_weight / max_weight) / weight_sum);
        positive("air face tile dry-air mass flow", flow)?;
        source.add(flow, inlet);
        tiles.push(Lane { inlet, mass: flow });
    }
    let across: Vec<Vec<(usize, f64)>> = (0..nx)
        .map(|x| match edges {
            None => overlaps(x, nx, map.x_tiles).collect(),
            Some(edges) => {
                let face = edges[nx as usize];
                let ends = [edges[x as usize] / face, edges[x as usize + 1] / face];
                width_overlaps(ends, map.x_tiles)
            }
        })
        .collect();
    let mut mapped = DryAirMix::default();
    for y in 0..ny {
        for x in 0..nx {
            if x.is_multiple_of(64) && control.is_some_and(|c| c.cancelled.load(Ordering::Relaxed))
            {
                return Err(Error::Cancelled);
            }
            let mut sum = DryAirMix::default();
            for (source_y, wy) in overlaps(y, ny, map.y_tiles) {
                for &(source_x, wx) in &across[x as usize] {
                    let tile = tiles[source_y * map.x_tiles as usize + source_x];
                    sum.add(tile.mass * wx * wy, tile.inlet);
                }
            }
            positive("remapped lane dry-air mass flow", sum.mass)?;
            let inlet = sum
                .state(air, reference.pressure_pa, sum.mass)
                .map_err(|error| {
                    Error::Property(format!("remapped air lane ({}, {}): {error}", x + 1, y + 1))
                })?;
            mapped.add(sum.mass, inlet);
            lanes.push(Lane {
                mass: sum.mass,
                inlet,
            });
        }
    }
    if !close(mapped.enthalpy - source.enthalpy, source.enthalpy, 1e-6)
        || !close(mapped.vapor - source.vapor, source.vapor, 1e-12)
    {
        return Err(Error::Numerical(
            "air face remap did not conserve enthalpy or water vapor".into(),
        ));
    }
    bend_air(project, &mut lanes, nx, edges)?;
    Ok(lanes)
}

/// Scales each lane's dry-air mass by the mean air flow factor of the bends
/// it overlaps, then restores the entered total, so the air a bend passes
/// less goes through the rest of the face.
fn bend_air(project: &Project, lanes: &mut [Lane], nx: u32, edges: Option<&[f64]>) -> Result<()> {
    let Some(shape) = project.coil_shape.as_ref().filter(|s| !s.uniform_air()) else {
        return Ok(());
    };
    let (length, depth) = project.face_extent()?;
    let width = length / f64::from(nx);
    let weights: Vec<f64> = (0..nx)
        .map(|x| {
            let from = f64::from(x) * width;
            let (from, to) = edges.map_or((from, from + width), |edges| {
                (edges[x as usize], edges[x as usize + 1])
            });
            shape.air_weight(depth, from, to)
        })
        .collect();
    let mut total = 0.0;
    for (index, lane) in lanes.iter_mut().enumerate() {
        lane.mass *= weights[index % nx as usize];
        total += lane.mass;
    }
    positive("bend-weighted dry-air mass flow", total)?;
    let scale = project.air.dry_air_mass_flow_kg_s.0 / total;
    for lane in lanes {
        lane.mass *= scale;
    }
    Ok(())
}

/// Names the face lane, by tube position and axial cell, in a lane error.
pub(crate) fn lane_error(error: Error, position: usize, axial: usize) -> Error {
    let located = |reason: String| {
        format!(
            "air face lane at tube {}, axial cell {}: {reason}",
            position + 1,
            axial + 1
        )
    };
    match error {
        Error::Unsupported(reason) => Error::Unsupported(located(reason)),
        Error::Property(reason) => Error::Property(located(reason)),
        Error::Numerical(reason) => Error::Numerical(located(reason)),
        Error::Input(reason) => Error::Input(located(reason)),
        other => other,
    }
}

fn overlaps(
    target: u32,
    target_count: u32,
    source_count: u32,
) -> impl Iterator<Item = (usize, f64)> {
    let target_width = u64::from(source_count);
    let source_width = u64::from(target_count);
    let left = u64::from(target) * target_width;
    let right = left + target_width;
    (left / source_width..right.div_ceil(source_width)).map(move |source| {
        let overlap = right.min((source + 1) * source_width) - left.max(source * source_width);
        (source as usize, overlap as f64 / source_width as f64)
    })
}

/// The parts of `sources` equal tiles that a lane covers between its `ends`,
/// given as fractions of the whole width.
fn width_overlaps(ends: [f64; 2], sources: u32) -> Vec<(usize, f64)> {
    let [left, right] = ends.map(|end| end * f64::from(sources));
    (left as u32..sources)
        .map(|source| {
            let tile = f64::from(source);
            (source as usize, right.min(tile + 1.0) - left.max(tile))
        })
        .take_while(|(_, part)| *part > 0.0)
        .collect()
}

/// Dry-air-weighted sums of mixed air streams.
#[derive(Default)]
struct DryAirMix {
    mass: f64,
    enthalpy: f64,
    vapor: f64,
    /// The first stream, and whether every stream has its humidity ratio and
    /// its enthalpy. A weighted mean of equal values can round away from them.
    first: Option<AirState>,
    one_humidity: bool,
    one_enthalpy: bool,
}

impl DryAirMix {
    fn add(&mut self, mass: f64, state: AirState) {
        match &self.first {
            None => {
                self.first = Some(state);
                (self.one_humidity, self.one_enthalpy) = (true, true);
            }
            Some(first) => {
                self.one_humidity &= state.humidity_ratio_kg_kgda == first.humidity_ratio_kg_kgda;
                self.one_enthalpy &= state.enthalpy_j_kgda == first.enthalpy_j_kgda;
            }
        }
        self.mass += mass;
        self.enthalpy += mass * state.enthalpy_j_kgda;
        self.vapor += mass * state.humidity_ratio_kg_kgda;
    }

    /// The mixed state. Streams of one humidity ratio keep it exactly, so the
    /// mix stays on the tabulated line of a slow air provider; streams of one
    /// state stay in it.
    fn state(&self, air: &dyn AirProperties, pressure: PressurePa, mass: f64) -> Result<AirState> {
        match self.first {
            Some(first)
                if self.one_humidity && self.one_enthalpy && first.pressure_pa == pressure =>
            {
                Ok(first)
            }
            Some(first) if self.one_humidity => {
                air.at_enthalpy(pressure, self.enthalpy / mass, first.humidity_ratio_kg_kgda)
            }
            _ => air.at_enthalpy(pressure, self.enthalpy / mass, self.vapor / mass),
        }
    }
}

pub(crate) fn mix(
    air: &dyn AirProperties,
    pressure: PressurePa,
    lanes: impl Iterator<Item = (f64, AirState)>,
    mass: f64,
) -> Result<AirState> {
    let mut sum = DryAirMix::default();
    for (flow, state) in lanes {
        sum.add(flow, state);
    }
    sum.state(air, pressure, mass)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_equal_streams_mix_without_rounding() {
        // A weighted mean of equal values can round off them, which would take
        // a lane off the tabulated line of a slow humid-air provider.
        use thermocoil_core::{model::HumidityInput, units::TemperatureK};
        use thermocoil_properties::IdealMoistAir;
        let p = PressurePa(101_325.0);
        let at = |t: f64, w: f64| {
            IdealMoistAir
                .at_temperature(p, TemperatureK(t), HumidityInput::HumidityRatio(w))
                .unwrap()
        };
        let inlet = at(308.15, 0.015_973_1);
        let weights: Vec<f64> = (1..40).map(|k| 0.017 * f64::from(k).sqrt()).collect();
        let total: f64 = weights.iter().sum();
        let same = mix(
            &IdealMoistAir,
            p,
            weights.iter().map(|&m| (m, inlet)),
            total,
        )
        .unwrap();
        assert_eq!(same, inlet);
        // Streams of one humidity at several temperatures keep the humidity
        // and conserve enthalpy.
        let warmer = |k: usize| at(308.15 + 0.3 * k as f64, inlet.humidity_ratio_kg_kgda);
        let streams = || weights.iter().enumerate().map(|(k, &m)| (m, warmer(k)));
        let mixed = mix(&IdealMoistAir, p, streams(), total).unwrap();
        assert_eq!(mixed.humidity_ratio_kg_kgda, inlet.humidity_ratio_kg_kgda);
        let enthalpy: f64 = streams().map(|(m, air)| m * air.enthalpy_j_kgda).sum();
        assert!((mixed.enthalpy_j_kgda * total / enthalpy - 1.0).abs() < 1e-14);
        // Two humidities mix to their weighted mean.
        let two = mix(
            &IdealMoistAir,
            p,
            [(1.0, at(300.0, 0.008)), (3.0, at(300.0, 0.012))].into_iter(),
            4.0,
        )
        .unwrap();
        assert!((two.humidity_ratio_kg_kgda - 0.011).abs() < 1e-15);
    }

    #[test]
    fn analytical_two_by_three_overlap_conserves_each_source_cell() {
        assert_eq!(overlaps(0, 3, 2).collect::<Vec<_>>(), [(0, 2.0 / 3.0)]);
        assert_eq!(
            overlaps(1, 3, 2).collect::<Vec<_>>(),
            [(0, 1.0 / 3.0), (1, 1.0 / 3.0)]
        );
        assert_eq!(overlaps(2, 3, 2).collect::<Vec<_>>(), [(1, 2.0 / 3.0)]);
    }

    #[test]
    fn analytical_lanes_of_any_width_share_out_every_tile() {
        // Lanes that end at 0.6 and at 1/8 steps of the rest, over 2 to 5 tiles.
        let edges = [0.0, 0.2, 0.4, 0.6, 0.7, 0.8, 0.9, 1.0];
        for tiles in 2..=5 {
            let mut covered = vec![0.0; tiles as usize];
            for ends in edges.windows(2) {
                let parts = width_overlaps([ends[0], ends[1]], tiles);
                let width: f64 = parts.iter().map(|(_, part)| part).sum();
                assert!((width / f64::from(tiles) - (ends[1] - ends[0])).abs() < 1e-15);
                for (tile, part) in parts {
                    covered[tile] += part;
                }
            }
            assert!(covered.iter().all(|part| (part - 1.0).abs() < 1e-14));
        }
        // Even lanes give the parts of the exact division.
        for (x, by_hand) in [(0, vec![(0, 0.75)]), (1, vec![(0, 0.25), (1, 0.5)])] {
            let ends = [f64::from(x) / 4.0, f64::from(x + 1) / 4.0];
            assert_eq!(width_overlaps(ends, 3), by_hand);
            assert_eq!(overlaps(x, 4, 3).collect::<Vec<_>>(), by_hand);
        }
    }
}
