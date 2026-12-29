//! A second coil segment that shares the refrigerant supply with the first.
//!
//! By default the supply divides equally between the two segments, as from a
//! balanced distributor: each segment carries half of the entered refrigerant
//! mass flow from the same inlet state. A pressure-balanced split instead
//! feeds both from a common inlet into a common outlet, and the flows divide
//! so that both segments end at one outlet pressure. The two outlets join in a
//! common header. Each segment is a complete coil of its
//! own, rated with its own circuits or passes, and both face the inlet air in
//! parallel: neither sees the other's outlet air.
//!
//! The segments stand side by side along the tubes, one above the other, in a
//! V with an included angle between two flat slabs, or, for bent coils, as two
//! L or two U coils that face each other (`L ⅃` and `⊂ ⊃` in plan). Without a
//! cabinet the inlet air divides between the segments in proportion to their
//! face areas, so both have the same face velocity. The placement then sets
//! only the drawings: in particular the V angle does not change the rating.
//! The cabinet airflow takes two identical segments side by side, stacked,
//! facing or in a V under fans on top, and divides the air by the calculated
//! flow through each.

use std::f64::consts::{FRAC_PI_2, PI};

use serde::{Deserialize, Serialize};

use crate::{
    Error, Result,
    cabinet::CoilPair,
    circuit::CircuitLayout,
    geometry::RoundTube,
    microchannel::MicrochannelCore,
    model::{Project, RatingModel},
    nonnegative,
    units::{LengthM, MassFlowKgS},
};

/// Smallest and largest included angle of a V (rad): 10° and 170°.
pub const V_ANGLE_RANGE_RAD: [f64; 2] = [10.0 * PI / 180.0, 170.0 * PI / 180.0];
/// Tolerance of a 90° bend in a facing pair (rad).
const RIGHT_ANGLE_TOLERANCE_RAD: f64 = 0.01;

/// Where the second segment stands relative to the first.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SegmentPlacement {
    /// Beside the first along the tubes, in the same plane, `gap_m` from the
    /// first segment's far end.
    SideBySide { gap_m: LengthM },
    /// Above the first in the same plane, `gap_m` above its top.
    Stacked { gap_m: LengthM },
    /// Two flat slabs whose lower edges meet at the apex of a V, the tubes
    /// horizontal and parallel to the apex. `included_angle_rad` lies between
    /// the two faces; `apex_gap_m` separates their lower edges.
    V {
        included_angle_rad: f64,
        apex_gap_m: LengthM,
    },
    /// Two bent L or U coils whose open sides face each other, `L ⅃` or
    /// `⊂ ⊃` in plan, with `gap_m` between the ends of their legs.
    Facing { gap_m: LengthM },
}

impl SegmentPlacement {
    pub const fn label(self) -> &'static str {
        match self {
            Self::SideBySide { .. } => "Side by side",
            Self::Stacked { .. } => "Stacked",
            Self::V { .. } => "V",
            Self::Facing { .. } => "Facing each other",
        }
    }

    /// A V of 60° with touching lower edges.
    pub const fn usual_v() -> Self {
        Self::V {
            included_angle_rad: PI / 3.0,
            apex_gap_m: LengthM(0.0),
        }
    }

    /// The placement as the cabinet airflow takes it.
    pub const fn cabinet_pair(self) -> Option<CoilPair> {
        match self {
            Self::SideBySide { gap_m } => Some(CoilPair::Beside { gap_m: gap_m.0 }),
            Self::Stacked { gap_m } => Some(CoilPair::Stacked { gap_m: gap_m.0 }),
            Self::Facing { gap_m } => Some(CoilPair::Facing { gap_m: gap_m.0 }),
            Self::V {
                included_angle_rad,
                apex_gap_m,
            } => Some(CoilPair::V {
                included_angle_rad,
                apex_gap_m: apex_gap_m.0,
            }),
        }
    }
}

/// The second segment's own geometry, in the fields of a project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SegmentGeometry {
    /// Round-tube core. A microchannel segment keeps it unused, as a project does.
    pub geometry: RoundTube,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub circuit_layout: Option<CircuitLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microchannel: Option<MicrochannelCore>,
}

/// How the refrigerant divides between the two segments.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentSplit {
    /// Half to each, as from a balanced distributor. The outlets may end at
    /// different pressures; the higher one throttles to the lower.
    #[default]
    Equal,
    /// A common inlet and outlet: the flows adjust until both segments, their
    /// headers included, end at one outlet pressure.
    PressureBalanced,
}

impl SegmentSplit {
    pub fn is_equal(&self) -> bool {
        *self == Self::Equal
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Equal => "Equal (distributor)",
            Self::PressureBalanced => "Pressure balanced (common header)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecondSegment {
    pub placement: SegmentPlacement,
    /// Own core of the second segment. `None` copies the first segment's core,
    /// circuits or passes and bends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<SegmentGeometry>,
    #[serde(default, skip_serializing_if = "SegmentSplit::is_equal")]
    pub split: SegmentSplit,
}

impl SecondSegment {
    /// A copy of the first segment, placed for the project's coil shape.
    pub fn copy_for(project: &Project) -> Self {
        Self {
            placement: if project.coil_shape.is_some() {
                SegmentPlacement::Facing {
                    gap_m: LengthM(0.0),
                }
            } else {
                SegmentPlacement::SideBySide {
                    gap_m: LengthM(0.0),
                }
            },
            own: None,
            split: SegmentSplit::Equal,
        }
    }

    /// The first segment's core as the start of an own core.
    pub fn own_from(project: &Project) -> SegmentGeometry {
        SegmentGeometry {
            geometry: project.geometry.clone(),
            circuit_layout: project.circuit_layout.clone(),
            microchannel: project.microchannel.clone(),
        }
    }
}

/// Whether a rating model may have two segments: the refrigerant condensers
/// and evaporators, round tube and microchannel.
pub const fn takes_two_segments(model: RatingModel) -> bool {
    !matches!(
        model,
        RatingModel::DrySinglePhase | RatingModel::WetChilledWater | RatingModel::DryMicrochannel
    )
}

impl Project {
    /// One segment, or two.
    pub fn segment_count(&self) -> usize {
        1 + usize::from(self.second_segment.is_some())
    }

    /// The project of one segment (`index` 0 or 1) as a coil of its own: half
    /// of the refrigerant mass flow with the second segment's own core, and
    /// no second segment, cabinet or fan. An entered airflow stays as entered,
    /// for the caller to divide. With a fan curve the stored airflow is not an
    /// input and may be zero, so the segment gets 1 kg/s of dry air, which the
    /// cabinet airflow replaces before any rating.
    pub fn segment_project(&self, index: usize) -> Result<Project> {
        self.segment_project_at(index, 0.5)
    }

    /// The project of one segment carrying `share` of the refrigerant mass
    /// flow, as `segment_project` describes.
    pub fn segment_project_at(&self, index: usize, share: f64) -> Result<Project> {
        if !(share.is_finite() && share > 0.0 && share < 1.0) {
            return Err(Error::Input(
                "a coil segment carries a share of the refrigerant between 0 and 1".into(),
            ));
        }
        let Some(second) = &self.second_segment else {
            return Err(Error::Input("the project has one coil segment".into()));
        };
        if index > 1 {
            return Err(Error::Input(format!(
                "there is no coil segment {}",
                index + 1
            )));
        }
        let mut project = self.clone();
        project.second_segment = None;
        project.cabinet = None;
        if project.fan_system.take().is_some() {
            project.air.volume_flow_m3_s = None;
            project.air.dry_air_mass_flow_kg_s = MassFlowKgS(1.0);
        }
        project.fluid.mass_flow_kg_s = MassFlowKgS(share * self.fluid.mass_flow_kg_s.0);
        if index == 1
            && let Some(own) = &second.own
        {
            project.geometry = own.geometry.clone();
            project.circuit_layout = own.circuit_layout.clone();
            project.microchannel = own.microchannel.clone();
        }
        project.name = format!("{} · segment {}", self.name, index + 1);
        Ok(project)
    }

    /// Frontal area of a single coil (m²).
    pub fn frontal_area_m2(&self) -> Result<f64> {
        if self.setup.model.is_microchannel() {
            Ok(self.active_microchannel()?.derive()?.frontal_area_m2)
        } else {
            Ok(self.derive_geometry()?.frontal_area_m2)
        }
    }

    /// Frontal areas of both segments (m²).
    pub fn segment_face_areas(&self) -> Result<[f64; 2]> {
        Ok([
            self.segment_project(0)?.frontal_area_m2()?,
            self.segment_project(1)?.frontal_area_m2()?,
        ])
    }

    /// Checks the second segment against the model, the coil shape and the
    /// other inputs. Nothing to check without one.
    pub fn validate_segments(&self) -> Result<()> {
        let Some(second) = &self.second_segment else {
            return Ok(());
        };
        let input = |text: &str| Err(Error::Input(text.into()));
        if !takes_two_segments(self.setup.model) {
            return Err(Error::Unsupported(
                "two coil segments need a refrigerant condenser or evaporator model".into(),
            ));
        }
        match (second.placement, &self.coil_shape) {
            (SegmentPlacement::Facing { gap_m }, Some(shape)) => {
                nonnegative("gap between the facing segments", gap_m.0)?;
                let right = shape
                    .bends
                    .iter()
                    .all(|bend| (bend.angle_rad - FRAC_PI_2).abs() <= RIGHT_ANGLE_TOLERANCE_RAD);
                if !right || !(1..=2).contains(&shape.bends.len()) {
                    return input(
                        "segments that face each other are two L or two U coils: one or two 90° bends",
                    );
                }
            }
            (SegmentPlacement::Facing { .. }, None) => {
                return input(
                    "flat segments stand side by side, stacked or in a V. Facing segments are two L or two U coils",
                );
            }
            (_, Some(_)) => {
                return input(
                    "two bent segments are two L or two U coils that face each other. Select Facing each other",
                );
            }
            (
                SegmentPlacement::SideBySide { gap_m } | SegmentPlacement::Stacked { gap_m },
                None,
            ) => {
                nonnegative("gap between the segments", gap_m.0)?;
            }
            (
                SegmentPlacement::V {
                    included_angle_rad,
                    apex_gap_m,
                },
                None,
            ) => {
                let [low, high] = V_ANGLE_RANGE_RAD;
                if !(included_angle_rad.is_finite() && (low..=high).contains(&included_angle_rad)) {
                    return input("the included angle of a V must be 10°–170°");
                }
                nonnegative("gap between the lower edges of the V", apex_gap_m.0)?;
            }
        }
        if self.air_face_map.is_some() {
            return input(
                "an entered face map covers one coil face. Remove it for two segments, or calculate the airflow in a cabinet",
            );
        }
        if self.fan_system.is_some() && self.cabinet.is_none() {
            return Err(Error::Unsupported(
                "a fan curve with two segments needs the cabinet airflow, which divides the air between them".into(),
            ));
        }
        if let Some(own) = &second.own {
            if self.cabinet.is_some() {
                return input(
                    "the cabinet airflow takes two identical segments. Make the second segment a copy of the first",
                );
            }
            if self.setup.model.is_microchannel() && own.microchannel.is_none() {
                return input("the second segment needs its own microchannel core");
            }
        }
        // The second segment as a coil of its own.
        self.segment_project(1)?
            .validate_run()
            .map_err(|error| match error {
                Error::Input(text) => Error::Input(format!("second segment: {text}")),
                Error::Unsupported(text) => Error::Unsupported(format!("second segment: {text}")),
                other => other,
            })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::{AirInletSide, CoilShape, ShapePreset};

    fn condenser() -> Project {
        Project::illustrative_condenser()
    }

    #[test]
    fn analytical_placements_round_trip_through_json() {
        for placement in [
            SegmentPlacement::SideBySide {
                gap_m: LengthM(0.01),
            },
            SegmentPlacement::Stacked {
                gap_m: LengthM(0.0),
            },
            SegmentPlacement::usual_v(),
            SegmentPlacement::Facing {
                gap_m: LengthM(0.02),
            },
        ] {
            let second = SecondSegment {
                placement,
                own: None,
                split: SegmentSplit::Equal,
            };
            let text = serde_json::to_string(&second).unwrap();
            let back: SecondSegment = serde_json::from_str(&text).unwrap();
            assert_eq!(back, second, "{text}");
        }
        let unknown = r#"{"placement":{"kind":"stacked","gap_m":0.0,"angle":1.0}}"#;
        assert!(serde_json::from_str::<SecondSegment>(unknown).is_err());
    }

    #[test]
    fn analytical_segment_projects_carry_half_the_refrigerant() {
        let mut project = condenser();
        project.second_segment = Some(SecondSegment::copy_for(&project));
        project.validate_rating().unwrap();
        for index in 0..2 {
            let part = project.segment_project(index).unwrap();
            assert_eq!(
                part.fluid.mass_flow_kg_s.0,
                0.5 * project.fluid.mass_flow_kg_s.0
            );
            assert!(part.second_segment.is_none());
            assert_eq!(part.geometry, project.geometry);
        }
        let [a, b] = project.segment_face_areas().unwrap();
        assert_eq!(a, b);
        assert!(project.segment_project(2).is_err());
    }

    #[test]
    fn illustrative_own_geometry_changes_only_the_second_segment() {
        let mut project = condenser();
        let mut own = SecondSegment::own_from(&project);
        own.geometry.finned_length_m = LengthM(0.55);
        project.second_segment = Some(SecondSegment {
            placement: SegmentPlacement::Stacked {
                gap_m: LengthM(0.0),
            },
            own: Some(own),
            split: SegmentSplit::Equal,
        });
        project.validate_rating().unwrap();
        let [a, b] = project.segment_face_areas().unwrap();
        assert!((b / a - 0.5).abs() < 1e-12);
        assert_eq!(
            project.segment_project(0).unwrap().geometry,
            project.geometry
        );
    }

    #[test]
    fn illustrative_placements_must_suit_the_coil_shape_and_model() {
        let mut project = condenser();
        project.second_segment = Some(SecondSegment {
            placement: SegmentPlacement::Facing {
                gap_m: LengthM(0.0),
            },
            own: None,
            split: SegmentSplit::Equal,
        });
        assert!(project.validate_rating().is_err());
        let (length, depth) = project.face_extent().unwrap();
        for (preset, accepted) in [
            (ShapePreset::L, true),
            (ShapePreset::U, true),
            (ShapePreset::G, false),
        ] {
            project.coil_shape = Some(CoilShape::preset(
                preset,
                length,
                depth,
                0.03,
                AirInletSide::Outside,
            ));
            assert_eq!(project.validate_rating().is_ok(), accepted, "{preset:?}");
        }
        project.second_segment = Some(SecondSegment {
            placement: SegmentPlacement::usual_v(),
            own: None,
            split: SegmentSplit::Equal,
        });
        assert!(project.validate_rating().is_err());
        project.coil_shape = None;
        project.validate_rating().unwrap();
        project.second_segment = Some(SecondSegment {
            placement: SegmentPlacement::V {
                included_angle_rad: 0.05,
                apex_gap_m: LengthM(0.0),
            },
            own: None,
            split: SegmentSplit::Equal,
        });
        assert!(project.validate_rating().is_err());
        let mut water = Project::illustrative();
        water.second_segment = Some(SecondSegment::copy_for(&water));
        assert!(water.validate_rating().is_err());
    }
}
