use crate::{
    Result,
    geometry::RoundTube,
    model::{Project, RatedGeometry},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TubeId {
    pub row: u32,
    pub position: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct PhysicalTube {
    pub id: TubeId,
    pub center_m: [f64; 3],
    pub size_m: [f64; 3],
    pub shape: TubeShape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TubeShape {
    Round,
    Flat,
}

#[derive(Debug, Clone, Copy)]
pub struct Plate {
    pub center_x_m: f64,
    pub thickness_m: f64,
    /// Both edges across the depth, from the air inlet face. Beyond the end of
    /// a shorter tube row, a plate holds the other rows only.
    pub depth_m: [f64; 2],
}

#[derive(Debug, Clone, Copy)]
pub struct PathAssignment {
    pub tube: TubeId,
    pub group: u32,
    pub sequence: Option<u64>,
    pub reverse: bool,
    pub inlet_loss_k: f64,
}

pub fn explicit_assignments(project: &Project) -> impl Iterator<Item = PathAssignment> + '_ {
    let flat = project.setup.model.is_microchannel();
    let circuit = project.circuit_layout.as_ref().filter(move |_| !flat);
    let micro = project.microchannel.as_ref().filter(move |_| flat);
    circuit
        .into_iter()
        .flat_map(|layout| &layout.branches)
        .enumerate()
        .flat_map(|(group, branch)| {
            // Each inlet path counts its own passes; the shared passes after
            // a tee continue the first inlet's count.
            let second = branch
                .second_inlet
                .iter()
                .map(|s| (&s.passes, s.inlet_loss_k));
            [(&branch.passes, branch.inlet_loss_k)]
                .into_iter()
                .chain(second)
                .flat_map(move |(passes, entry_k)| {
                    passes
                        .iter()
                        .enumerate()
                        .map(move |(sequence, step)| PathAssignment {
                            tube: TubeId {
                                row: step.row,
                                position: step.position,
                            },
                            group: group as u32,
                            sequence: Some(sequence as u64),
                            reverse: step.reverse_axial,
                            inlet_loss_k: if sequence == 0 { entry_k } else { 0.0 },
                        })
                })
        })
        .chain(
            micro
                .into_iter()
                .flat_map(|core| &core.passes)
                .enumerate()
                .flat_map(|(group, pass)| {
                    pass.tubes.iter().map(move |tube| PathAssignment {
                        tube: TubeId {
                            row: 0,
                            position: tube.position,
                        },
                        group: group as u32,
                        sequence: None,
                        reverse: !group.is_multiple_of(2),
                        inlet_loss_k: tube.entry_loss_k,
                    })
                }),
        )
}

pub fn serial_round_assignment(geometry: &RoundTube, tube: TubeId) -> PathAssignment {
    let count = geometry.tubes_per_row;
    let offset = if tube.row.is_multiple_of(2) {
        tube.position
    } else {
        count - 1 - tube.position
    };
    let sequence = u64::from(tube.row) * u64::from(count) + u64::from(offset);
    PathAssignment {
        tube,
        group: 0,
        sequence: Some(sequence),
        reverse: !sequence.is_multiple_of(2),
        inlet_loss_k: 0.0,
    }
}

pub struct CoilScene {
    pub dimensions_m: [f64; 3],
    pub tubes: Vec<PhysicalTube>,
    pub plates: Vec<Plate>,
    pub total_tubes: u64,
    pub total_plates: u64,
}

impl CoilScene {
    /// Place representative instances on the original parametric grid.
    /// At least one tube is drawn. A zero plate budget hides plates. Only the
    /// geometry and bends must be valid: flows and films may still be missing.
    /// Positions are those of the developed core; the bends are not applied.
    pub fn build(project: &Project, tube_budget: u32, plate_budget: u32) -> Result<Self> {
        let geometry = if project.setup.model.is_microchannel() {
            RatedGeometry::Microchannel(project.active_microchannel()?.derive()?)
        } else {
            RatedGeometry::Round(project.derive_geometry()?)
        };
        if let Some(shape) = &project.coil_shape {
            let (length, depth) = project.face_extent()?;
            shape.validate(length, depth)?;
        }
        Ok(match geometry {
            RatedGeometry::Round(derived) => {
                let g = &project.geometry;
                let plan = project.row_plan()?;
                let length = g.finned_length_m.0;
                let dims = [length, derived.height_m, derived.depth_m];
                let diameter = derived.airside_tube_diameter_m;
                let limit = tube_budget.max(1);
                let preferred_rows = ((f64::from(limit) * f64::from(g.rows)
                    / f64::from(g.tubes_per_row))
                .sqrt() as u32)
                    .clamp(1, g.rows.min(limit));
                let columns = (limit / preferred_rows).min(g.tubes_per_row);
                let rows = (limit / columns).min(g.rows);
                let tubes = sample(u64::from(g.rows), u64::from(rows))
                    .flat_map(|row| {
                        let end = plan.end_m(row as u32);
                        sample(u64::from(g.tubes_per_row), u64::from(columns)).map(
                            move |position| {
                                let (row, position) = (row as u32, position as u32);
                                let [y, z] = g.tube_center_yz(row, position);
                                PhysicalTube {
                                    id: TubeId { row, position },
                                    center_m: [end * 0.5, y, z],
                                    size_m: [end, diameter, diameter],
                                    shape: TubeShape::Round,
                                }
                            },
                        )
                    })
                    .collect();
                let plates = g.fin.as_ref().map_or_else(Vec::new, |fin| {
                    // The depth of the plates along each zone.
                    let zones: Vec<Vec<[f64; 2]>> =
                        plan.zones.iter().map(|zone| zone.fin_depths_m(g)).collect();
                    let most = zones.iter().map(Vec::len).max().unwrap_or(1);
                    sample(derived.fin_count, u64::from(plate_budget) / most as u64)
                        .flat_map(|i| {
                            let center_x_m =
                                (i as f64).mul_add(fin.pitch_m.0, 0.5 * fin.thickness_m.0);
                            let zone = plan
                                .zones
                                .partition_point(|zone| zone.to_m < center_x_m)
                                .min(zones.len() - 1);
                            zones[zone].iter().map(move |depth_m| Plate {
                                center_x_m,
                                thickness_m: fin.thickness_m.0,
                                depth_m: *depth_m,
                            })
                        })
                        .collect()
                });
                Self {
                    dimensions_m: dims,
                    tubes,
                    plates,
                    total_tubes: derived.tube_legs,
                    total_plates: derived.fin_count,
                }
            }
            RatedGeometry::Microchannel(derived) => {
                let core = project.active_microchannel()?;
                let t = &core.tube;
                let dims = [t.length_m.0, derived.face_height_m, t.width_m.0];
                let first_center_y = if derived.louver.is_some() {
                    0.5 * t.height_m.0
                } else {
                    0.5 * core.transverse_pitch_m.0
                };
                let tubes = sample(u64::from(derived.tube_count), u64::from(tube_budget.max(1)))
                    .map(|pos| PhysicalTube {
                        id: TubeId {
                            row: 0,
                            position: pos as u32,
                        },
                        center_m: [
                            0.5 * t.length_m.0,
                            if derived.louver.is_some() {
                                first_center_y + pos as f64 * core.transverse_pitch_m.0
                            } else {
                                (pos as f64 + 0.5) * core.transverse_pitch_m.0
                            },
                            0.5 * t.width_m.0,
                        ],
                        size_m: [t.length_m.0, t.height_m.0, t.width_m.0],
                        shape: TubeShape::Flat,
                    })
                    .collect();
                Self {
                    dimensions_m: dims,
                    tubes,
                    plates: Vec::new(),
                    total_tubes: u64::from(derived.tube_count),
                    total_plates: 0,
                }
            }
        })
    }
}

fn sample(count: u64, budget: u64) -> impl Iterator<Item = u64> {
    let shown = count.min(budget);
    (0..shown).map(move |index| {
        if shown == 1 {
            (count - 1) / 2
        } else {
            (u128::from(index) * u128::from(count - 1) / u128::from(shown - 1)) as u64
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Arrangement;
    use crate::shape::{AirInletSide, CoilShape, ShapePreset};
    use crate::units::LengthM;

    #[test]
    fn analytical_staggered_positions_and_fin_planes_use_physical_dimensions() {
        let mut p = Project::illustrative();
        p.geometry.arrangement = Arrangement::Staggered;
        let s = CoilScene::build(&p, 1024, 5).unwrap();
        assert_eq!(s.tubes.len(), 24);
        assert_eq!(s.dimensions_m, [0.6, 0.2032, 0.066]);
        assert!((s.tubes[8].center_m[1] - 0.75 * 0.0254).abs() < 1e-15);
        assert!((s.tubes[8].center_m[2] - 1.5 * 0.022).abs() < 1e-15);
        let last = s.plates.last().unwrap();
        assert!((last.center_x_m - (236.0 * 0.00254 + 0.00006)).abs() < 1e-15);
        assert!(s.plates.iter().all(|plate| plate.depth_m == [0.0, 0.066]));
    }

    #[test]
    fn analytical_shorter_rows_have_shorter_tubes_and_no_fins_beyond() {
        let mut p = Project::illustrative();
        let lengths = |rows: [f64; 3]| Some(rows.map(LengthM).to_vec());
        p.geometry.row_lengths_m = lengths([0.6, 0.6, 0.36]);
        p.resolve_row_lengths().unwrap();
        let s = CoilScene::build(&p, 1024, 50).unwrap();
        assert_eq!((s.dimensions_m[0], s.plates.len()), (0.6, 50));
        for tube in &s.tubes {
            let end = if tube.id.row == 2 { 0.36 } else { 0.6 };
            assert_eq!((tube.size_m[0], tube.center_m[0]), (end, 0.5 * end));
        }
        for plate in &s.plates {
            let to = if plate.center_x_m > 0.36 {
                0.044
            } else {
                0.066
            };
            assert!((plate.depth_m[1] - to).abs() < 1e-15 && plate.depth_m[0] == 0.0);
        }
        // Two plates stand beside each other where the row between them ended.
        p.geometry.row_lengths_m = lengths([0.6, 0.36, 0.6]);
        let s = CoilScene::build(&p, 1024, 50).unwrap();
        assert!((25..=50).contains(&s.plates.len()));
        let [a, b] = &s.plates[s.plates.len() - 2..] else {
            panic!("two plates")
        };
        assert_eq!(a.center_x_m, b.center_x_m);
        assert!((a.depth_m[1] - 0.022).abs() < 1e-15 && (b.depth_m[0] - 0.044).abs() < 1e-15);
    }

    #[test]
    fn illustrative_scene_needs_valid_geometry_and_bends_but_no_operating_point() {
        let mut p = Project::illustrative();
        p.setup.air_film_w_m2k = 0.0;
        p.fluid.mass_flow_kg_s.0 = 0.0;
        assert!(p.validate_project().is_err());
        let (length, depth) = p.face_extent().unwrap();
        let shape = |radius| {
            let side = AirInletSide::Outside;
            Some(CoilShape::preset(
                ShapePreset::G,
                length,
                depth,
                radius,
                side,
            ))
        };
        p.coil_shape = shape(0.02);
        assert_eq!(CoilScene::build(&p, 1024, 5).unwrap().tubes.len(), 24);
        p.coil_shape = shape(1.0);
        assert!(CoilScene::build(&p, 1024, 5).is_err());
        p.coil_shape = None;
        p.geometry.finned_length_m.0 = 0.0;
        assert!(CoilScene::build(&p, 1024, 5).is_err());
    }

    #[test]
    fn illustrative_large_scene_keeps_preview_bounded_and_retains_edge_tubes() {
        let mut p = Project::illustrative();
        p.geometry.rows = 227;
        p.geometry.tubes_per_row = 311;
        let s = CoilScene::build(&p, 1000, 50).unwrap();
        assert_eq!(s.total_tubes, 70_597);
        assert!(s.tubes.len() <= 1000);
        assert_eq!(
            s.tubes[0].id,
            TubeId {
                row: 0,
                position: 0
            }
        );
        assert_eq!(
            s.tubes.last().unwrap().id,
            TubeId {
                row: 226,
                position: 310
            }
        );
        assert_eq!(s.plates.len(), 50);
        let s = CoilScene::build(&Project::illustrative_microchannel(), 100, 50).unwrap();
        assert_eq!(s.tubes.len(), 12);
        assert!(s.plates.is_empty());
        assert_eq!(s.tubes[11].shape, TubeShape::Flat);
        assert!((s.tubes[11].center_m[1] - 11.5 * 0.009).abs() < 1e-15);
    }
}
