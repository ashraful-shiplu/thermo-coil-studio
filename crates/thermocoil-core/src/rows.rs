//! Tube rows of different length.
//!
//! [`RoundTube::row_lengths_m`](crate::geometry::RoundTube::row_lengths_m)
//! gives each tube row its own finned length, measured along the row's own
//! centre line as it is cut. Every row starts at the header end, `x = 0`, and a
//! shorter row ends before the others, with its hairpins at its own end.
//!
//! A place on the face is named by its distance `x` on the mid-depth line, as
//! the bends of a [`CoilShape`] are. On a bent coil, a row at radial offset `e`
//! from that line has run `x + e θ(x)` where the mid-depth line has run `x` and
//! turned by the angle `θ(x)`. Rows cut to one length therefore end at
//! different places, and rows cut to different lengths can end flush.
//!
//! The row ends divide the face into zones. Along one zone the air crosses the
//! same rows. The face reaches to the farthest row end.

use crate::{
    Error, Result,
    geometry::RoundTube,
    model::{AirsideModel, Project},
    positive,
    shape::CoilShape,
    units::LengthM,
};

/// Rows of a coil without fins that end within this distance (m) of each other
/// share one end. With fins the distance is one fin pitch.
const SAME_END_M: f64 = 0.001;

/// One tube row, from the header end to its own end.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowRun {
    /// Finned tube length along the row's own centre line.
    pub length_m: f64,
    /// Radial distance of the row from the mid-depth line, positive toward the
    /// outside of the bends. Zero for a flat coil.
    pub offset_m: f64,
    /// Where the row ends, on the mid-depth line.
    pub end_m: f64,
    /// The zones that the row crosses, counted from the header end.
    pub zones: usize,
}

/// A stretch of the face between two row ends.
#[derive(Debug, Clone, PartialEq)]
pub struct RowZone {
    /// Both ends on the mid-depth line.
    pub from_m: f64,
    pub to_m: f64,
    /// The rows that the air crosses here, counted from 0 at the air inlet.
    pub rows: Vec<u32>,
}

impl RowZone {
    pub fn length_m(&self) -> f64 {
        self.to_m - self.from_m
    }

    /// The rows here that lie directly behind one another, together.
    pub fn groups(&self) -> impl Iterator<Item = &[u32]> {
        self.rows.chunk_by(|a, b| *b == *a + 1)
    }

    /// Whether all rows here lie directly behind one another.
    pub fn is_compact(&self) -> bool {
        self.groups().count() == 1
    }

    /// Both faces of the fins on each of the [`groups`](Self::groups), across
    /// the depth from the air inlet face (m).
    pub fn fin_depths_m(&self, geometry: &RoundTube) -> Vec<[f64; 2]> {
        self.groups()
            .map(|rows| geometry.fin_depth_m(rows[0], rows[rows.len() - 1]))
            .collect()
    }
}

/// Where the tube rows of a coil end, and the zones between the ends. A coil
/// with rows of one length has one zone.
#[derive(Debug, Clone, PartialEq)]
pub struct RowPlan {
    pub rows: Vec<RowRun>,
    pub zones: Vec<RowZone>,
}

/// The axial cells of a rating along the tubes. Cells are equal within a zone,
/// and no cell reaches across the end of a row.
#[derive(Debug, Clone, PartialEq)]
pub struct RowMesh {
    /// Cell edges on the mid-depth line, from the header end.
    pub edges_m: Vec<f64>,
    /// The cells of each row, counted from the header end.
    pub row_cells: Vec<u32>,
    /// The first cell of each zone, then the number of cells.
    pub zone_starts: Vec<u32>,
}

impl RowMesh {
    /// Axial cells along the whole face.
    pub fn cells(&self) -> u32 {
        (self.edges_m.len() - 1) as u32
    }

    /// The zone of an axial cell.
    pub fn zone_of(&self, axial: u32) -> usize {
        self.zone_starts
            .partition_point(|&start| start <= axial)
            .saturating_sub(1)
            .min(self.zone_starts.len().saturating_sub(2))
    }
}

impl RowPlan {
    /// Whether some rows end at different places.
    pub fn differs(&self) -> bool {
        self.zones.len() > 1
    }

    /// The face length: the farthest row end on the mid-depth line.
    pub fn length_m(&self) -> f64 {
        self.zones.last().map_or(0.0, |zone| zone.to_m)
    }

    /// Where a row ends on the mid-depth line, together with the rows that end
    /// within a fin pitch of it.
    pub fn end_m(&self, row: u32) -> f64 {
        self.zones[self.rows[row as usize].zones - 1].to_m
    }

    /// The first and last of the rows beside each other that end together.
    pub fn blocks(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        let mut next = 0;
        self.rows
            .chunk_by(|a, b| a.zones == b.zones)
            .map(move |rows| {
                let first = next;
                next += rows.len() as u32;
                (first, next - 1)
            })
    }

    /// The outline of the core seen across its depth: its corners in order, as
    /// developed position and distance from the air inlet face (m). It runs
    /// from the header end along the air inlet, around the row ends and back
    /// along the air outlet. Where the position grows from one corner to the
    /// next the air enters, and where it falls the air leaves.
    pub fn outline_m(&self, geometry: &RoundTube) -> Vec<[f64; 2]> {
        let mut corners = vec![[0.0, 0.0]];
        for (first, last) in self.blocks() {
            let end = self.end_m(first);
            corners.extend(geometry.fin_depth_m(first, last).map(|z| [end, z]));
        }
        corners.push([0.0, geometry.envelope_dimensions().1]);
        corners
    }

    /// Divides the face into `segments` axial cells. Each zone gets cells in
    /// proportion to its length, and at least one.
    pub fn mesh(&self, segments: u32) -> Result<RowMesh> {
        let zones = self.zones.len();
        if (segments as usize) < zones {
            return Err(Error::Input(format!(
                "the tube rows end at {zones} different places along the coil, so a tube leg needs at least {zones} segments"
            )));
        }
        let length = self.length_m();
        positive("finned length", length)?;
        let cells = share_cells(
            &self.zones.iter().map(RowZone::length_m).collect::<Vec<_>>(),
            segments,
        );
        let mut edges_m = Vec::with_capacity(segments as usize + 1);
        let mut zone_starts = Vec::with_capacity(zones + 1);
        edges_m.push(0.0);
        for (zone, &cells) in self.zones.iter().zip(&cells) {
            zone_starts.push(edges_m.len() as u32 - 1);
            let width = zone.length_m() / f64::from(cells);
            edges_m.extend((1..cells).map(|i| zone.from_m + f64::from(i) * width));
            edges_m.push(zone.to_m);
        }
        zone_starts.push(segments);
        Ok(RowMesh {
            row_cells: self.rows.iter().map(|row| zone_starts[row.zones]).collect(),
            edges_m,
            zone_starts,
        })
    }

    /// The row's own tube length in each of its axial cells (m). They add up
    /// to its finned length.
    pub fn cell_lengths_m(
        &self,
        row: usize,
        mesh: &RowMesh,
        shape: Option<&CoilShape>,
        depth_m: f64,
    ) -> Vec<f64> {
        let run = self.rows[row];
        let own = |x: f64| run.own_length_m(shape, depth_m, x);
        let cells = mesh.row_cells[row] as usize;
        // Rows that end within a fin pitch of each other share one end, which
        // each row's own length then fills exactly.
        let scale = run.length_m / own(mesh.edges_m[cells]);
        mesh.edges_m[..=cells]
            .windows(2)
            .map(|edge| scale * (own(edge[1]) - own(edge[0])))
            .collect()
    }
}

impl RowRun {
    /// The row's own length from the header end to `x_m` on the mid-depth line.
    pub fn own_length_m(&self, shape: Option<&CoilShape>, depth_m: f64, x_m: f64) -> f64 {
        x_m + self.offset_m * shape.map_or(0.0, |shape| shape.turned_rad(depth_m, 0.0, x_m))
    }
}

/// Divides `total` cells among stretches in proportion to their lengths, by
/// largest remainders, with at least one cell each.
fn share_cells(lengths: &[f64], total: u32) -> Vec<u32> {
    let sum: f64 = lengths.iter().sum();
    let aimed: Vec<f64> = lengths
        .iter()
        .map(|length| f64::from(total) * length / sum)
        .collect();
    let mut cells: Vec<u32> = aimed.iter().map(|aim| (*aim as u32).max(1)).collect();
    // The first stretch with the largest lack, or the largest surplus.
    let furthest = |cells: &[u32], lacking: bool| {
        let mut best: Option<(usize, f64)> = None;
        for (index, (&count, aim)) in cells.iter().zip(&aimed).enumerate() {
            let short = aim - f64::from(count);
            let by = if lacking { short } else { -short };
            if (lacking || count > 1) && best.is_none_or(|(_, most)| by > most) {
                best = Some((index, by));
            }
        }
        best.map(|(index, _)| index)
    };
    loop {
        let assigned: u32 = cells.iter().sum();
        let lacking = assigned < total;
        if assigned == total {
            return cells;
        }
        match furthest(&cells, lacking) {
            Some(index) if lacking => cells[index] += 1,
            Some(index) => cells[index] -= 1,
            None => return cells,
        }
    }
}

impl Project {
    /// The entered finned length of each tube row, when the rows have their
    /// own. A flat-tube core has none.
    pub fn own_row_lengths(&self) -> Option<&[LengthM]> {
        self.geometry
            .row_lengths_m
            .as_deref()
            .filter(|_| !self.setup.model.is_microchannel())
    }

    /// Whether a core of the coil has a finned length for each tube row.
    pub fn has_row_lengths(&self) -> bool {
        let second = self.second_segment.as_ref();
        let own = second.and_then(|second| second.own.as_ref());
        self.own_row_lengths().is_some()
            || !self.setup.model.is_microchannel()
                && own.is_some_and(|own| own.geometry.row_lengths_m.is_some())
    }

    /// Where each tube row ends, and the zones between the ends.
    pub fn row_plan(&self) -> Result<RowPlan> {
        let g = &self.geometry;
        g.check_row_count()?;
        let depth = g.envelope_dimensions().1;
        let shape = self.coil_shape.as_ref();
        let offset = |row: u32| {
            shape.map_or(0.0, |shape| {
                shape.offset_m(depth, g.tube_center_yz(row, 0)[1])
            })
        };
        let entered = match self.own_row_lengths() {
            Some(_) => g.checked_row_lengths()?,
            None => None,
        };
        let Some(lengths) = entered else {
            let length = g.finned_length_m.0;
            let rows = (0..g.rows)
                .map(|row| {
                    let offset_m = offset(row);
                    let turned = shape.map_or(0.0, CoilShape::total_angle_rad);
                    RowRun {
                        length_m: length + offset_m * turned,
                        offset_m,
                        end_m: length,
                        zones: 1,
                    }
                })
                .collect();
            return Ok(RowPlan {
                rows,
                zones: vec![RowZone {
                    from_m: 0.0,
                    to_m: length,
                    rows: (0..g.rows).collect(),
                }],
            });
        };
        let mut rows = Vec::with_capacity(lengths.len());
        for (row, length) in lengths.iter().enumerate() {
            let offset_m = offset(row as u32);
            let end_m = shape.map_or(length.0, |shape| {
                shape.mid_depth_position_m(depth, offset_m, length.0)
            });
            positive(&format!("end of tube row {}", row + 1), end_m)?;
            rows.push(RowRun {
                length_m: length.0,
                offset_m,
                end_m,
                zones: 0,
            });
        }
        let same = g.fin.as_ref().map_or(SAME_END_M, |fin| fin.pitch_m.0);
        let mut order: Vec<usize> = (0..rows.len()).collect();
        order.sort_by(|&a, &b| rows[a].end_m.total_cmp(&rows[b].end_m));
        // Ends that lie within one fin pitch of the first of them count as
        // one, at the last of them.
        let mut ends: Vec<f64> = Vec::new();
        let mut first = f64::NEG_INFINITY;
        for row in order {
            let end = rows[row].end_m;
            // An entered length can round to just beyond the limit.
            if ends.is_empty() || end - first > same * (1.0 + 1e-9) {
                first = end;
                ends.push(end);
            } else if let Some(last) = ends.last_mut() {
                *last = end;
            }
            rows[row].zones = ends.len();
        }
        let zones = ends
            .iter()
            .enumerate()
            .map(|(zone, &to_m)| RowZone {
                from_m: if zone == 0 { 0.0 } else { ends[zone - 1] },
                to_m,
                rows: (0..g.rows)
                    .filter(|&row| rows[row as usize].zones > zone)
                    .collect(),
            })
            .collect();
        Ok(RowPlan { rows, zones })
    }

    /// The outline of the core seen across its depth, as
    /// [`RowPlan::outline_m`] gives it. A flat-tube core is a rectangle.
    pub fn outline_m(&self) -> Result<Vec<[f64; 2]>> {
        if self.setup.model.is_microchannel() {
            let (length, depth) = self.face_extent()?;
            return Ok(vec![
                [0.0, 0.0],
                [length, 0.0],
                [length, depth],
                [0.0, depth],
            ]);
        }
        Ok(self.row_plan()?.outline_m(&self.geometry))
    }

    /// Whether some tube rows end at different places.
    pub fn rows_differ(&self) -> bool {
        self.own_row_lengths().is_some() && self.row_plan().is_ok_and(|plan| plan.differs())
    }

    /// Writes the finned length that the entered row lengths imply: the
    /// farthest row end on the mid-depth line. The second segment's own core
    /// is resolved with it. Nothing changes without row lengths.
    pub fn resolve_row_lengths(&mut self) -> Result<()> {
        if self.own_row_lengths().is_some() {
            self.geometry.finned_length_m = LengthM(self.row_plan()?.length_m());
        }
        if self.setup.model.is_microchannel() {
            return Ok(());
        }
        let own = self
            .second_segment
            .as_ref()
            .and_then(|second| second.own.as_ref())
            .filter(|own| own.geometry.row_lengths_m.is_some())
            .map(|own| own.geometry.clone());
        if let Some(geometry) = own {
            let mut segment = self.clone();
            segment.second_segment = None;
            segment.geometry = geometry;
            let length = segment.row_plan()?.length_m();
            if let Some(own) = self
                .second_segment
                .as_mut()
                .and_then(|second| second.own.as_mut())
            {
                own.geometry.finned_length_m = LengthM(length);
            }
        }
        Ok(())
    }

    /// Gives the coil a finned length. Entered row lengths all change by the
    /// same amount, so that the farthest row end lies there.
    pub fn set_finned_length(&mut self, length: LengthM) {
        if self.own_row_lengths().is_some()
            && let Ok(plan) = self.row_plan()
            && let Some(rows) = self.geometry.row_lengths_m.as_mut()
        {
            let more = length.0 - plan.length_m();
            rows.iter_mut().for_each(|row| row.0 += more);
        }
        self.geometry.finned_length_m = length;
    }

    /// Checks the entered row lengths and the finned length derived from them.
    pub(crate) fn validate_rows(&self) -> Result<()> {
        if self.own_row_lengths().is_none() {
            return Ok(());
        }
        let length = self.row_plan()?.length_m();
        let finned = self.geometry.finned_length_m.0;
        if (finned - length).abs() > 1e-9 * length {
            return Err(Error::Input(format!(
                "with a finned length for each tube row, the finned length of the coil is the farthest row end, {length:.4} m, not {finned:.4} m. Resolve the row lengths first"
            )));
        }
        Ok(())
    }

    /// Without circuits, one serial path ends its odd legs at the far end. It
    /// can change rows there only where they end together.
    pub(crate) fn validate_serial_rows(&self, plan: &RowPlan) -> Result<()> {
        if self.circuit_layout.is_some() {
            return Ok(());
        }
        let per_row = self.geometry.tubes_per_row;
        for (row, pair) in plan.rows.windows(2).enumerate() {
            let legs = (row as u64 + 1) * u64::from(per_row);
            if !legs.is_multiple_of(2) && pair[0].zones != pair[1].zones {
                return Err(Error::Unsupported(format!(
                    "without circuits the fluid follows one path through all rows, and with {per_row} tubes per row it changes from row {} to row {} at the far end, where these rows end at different places. Use an even number of tubes per row, or draw the circuits",
                    row + 1,
                    row + 2
                )));
            }
        }
        Ok(())
    }

    /// Checks that a rating can follow rows that end at different places.
    pub(crate) fn validate_row_rating(&self) -> Result<()> {
        if self.own_row_lengths().is_none() {
            return Ok(());
        }
        let plan = self.row_plan()?;
        if !plan.differs() {
            return Ok(());
        }
        plan.mesh(self.setup.segments_per_leg)?;
        self.validate_serial_rows(&plan)?;
        let model = self.setup.airside_model;
        if model == AirsideModel::PirompugdPartlyWet {
            return Err(Error::Unsupported(
                "the partly wet film of Pirompugd et al. (2007) is for coils with the same four tube rows along their whole length. Choose another air film for tube rows that end at different places".into(),
            ));
        }
        if model == AirsideModel::WangHerringboneDry
            && let Some(zone) = plan.zones.iter().find(|zone| zone.rows.len() < 2)
        {
            return Err(Error::Unsupported(format!(
                "from {:.3} m to {:.3} m the coil has one tube row, and the herringbone fin correlation starts at two. Enter the air film, or make another row as long",
                zone.from_m, zone.to_m
            )));
        }
        if !model.is_prescribed()
            && let Some(zone) = plan.zones.iter().find(|zone| !zone.is_compact())
        {
            let rows: Vec<String> = zone.rows.iter().map(|row| (row + 1).to_string()).collect();
            return Err(Error::Unsupported(format!(
                "from {:.3} m to {:.3} m the coil has tube rows {} with a gap between them. The air-film correlations are for rows directly behind one another: make the row between them as long, or enter the air film",
                zone.from_m,
                zone.to_m,
                rows.join(", ")
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::{AirInletSide, ShapePreset};

    /// A flat coil of three rows, 1.0 m long, with the given row lengths.
    fn coil(lengths: &[f64]) -> Project {
        let mut project = Project::illustrative();
        project.geometry.rows = lengths.len() as u32;
        project.geometry.row_lengths_m = Some(lengths.iter().map(|&l| LengthM(l)).collect());
        project.resolve_row_lengths().unwrap();
        project
    }

    #[test]
    fn analytical_flat_rows_divide_the_face_at_their_ends() {
        let project = coil(&[1.0, 0.6, 0.6]);
        assert_eq!(project.geometry.finned_length_m.0, 1.0);
        let plan = project.row_plan().unwrap();
        assert!(plan.differs() && project.rows_differ());
        assert_eq!(plan.zones.len(), 2);
        assert_eq!(plan.zones[0].rows, [0, 1, 2]);
        assert_eq!(plan.zones[1].rows, [0]);
        assert_eq!((plan.zones[1].from_m, plan.zones[1].to_m), (0.6, 1.0));
        assert_eq!(
            plan.rows.iter().map(|r| r.zones).collect::<Vec<_>>(),
            [2, 1, 1]
        );
        // A shorter first row leaves the rows behind it, next to each other.
        let plan = coil(&[0.5, 0.8, 1.0]).row_plan().unwrap();
        assert_eq!(plan.zones[1].rows, [1, 2]);
        assert_eq!(plan.zones[2].rows, [2]);
        assert!(plan.zones.iter().all(RowZone::is_compact));
        assert_eq!(plan.blocks().collect::<Vec<_>>(), [(0, 0), (1, 1), (2, 2)]);
        let project = coil(&[1.0, 0.5, 1.0]);
        let plan = project.row_plan().unwrap();
        assert!(!plan.zones[1].is_compact());
        assert_eq!(plan.zones[1].groups().collect::<Vec<_>>(), [[0], [2]]);
        assert_eq!([0, 1, 2].map(|row| plan.end_m(row)), [1.0, 0.5, 1.0]);
        // Rows 22 mm apart in a core of 66 mm.
        let g = &project.geometry;
        for (rows, by_hand) in [((0, 2), [0.0, 0.066]), ((1, 1), [0.022, 0.044])] {
            let faces = g.fin_depth_m(rows.0, rows.1);
            assert!((faces[0] - by_hand[0]).abs() < 1e-15);
            assert!((faces[1] - by_hand[1]).abs() < 1e-15);
        }
        // Rows that end together lie in one block.
        let plan = coil(&[1.0, 0.6, 0.6]).row_plan().unwrap();
        assert_eq!(plan.blocks().collect::<Vec<_>>(), [(0, 0), (1, 2)]);
        let plan = Project::illustrative().row_plan().unwrap();
        assert_eq!(plan.blocks().collect::<Vec<_>>(), [(0, 2)]);
        // Every row is listed, so their number has a limit.
        let mut project = Project::illustrative();
        project.geometry.rows = u32::MAX;
        assert!(project.row_plan().is_err() && project.row_parts().is_err());
    }

    #[test]
    fn analytical_the_outline_steps_at_the_row_ends() {
        // Rows 22 mm apart in a core of 66 mm.
        let outline = |lengths: &[f64]| coil(lengths).outline_m().unwrap();
        let close = |found: Vec<[f64; 2]>, by_hand: &[[f64; 2]]| {
            assert_eq!(found.len(), by_hand.len(), "{found:?}");
            for (a, b) in found.iter().zip(by_hand) {
                let same = (a[0] - b[0]).abs() < 1e-15 && (a[1] - b[1]).abs() < 1e-15;
                assert!(same, "{found:?}");
            }
        };
        close(
            outline(&[1.0, 1.0, 1.0]),
            &[[0.0, 0.0], [1.0, 0.0], [1.0, 0.066], [0.0, 0.066]],
        );
        close(
            outline(&[1.0, 0.6, 0.6]),
            &[
                [0.0, 0.0],
                [1.0, 0.0],
                [1.0, 0.022],
                [0.6, 0.022],
                [0.6, 0.066],
                [0.0, 0.066],
            ],
        );
        // Air enters row 3 beyond the shorter rows in front of it.
        close(
            outline(&[0.8, 0.5, 1.0]),
            &[
                [0.0, 0.0],
                [0.8, 0.0],
                [0.8, 0.022],
                [0.5, 0.022],
                [0.5, 0.044],
                [1.0, 0.044],
                [1.0, 0.066],
                [0.0, 0.066],
            ],
        );
    }

    #[test]
    fn analytical_ends_within_one_fin_pitch_count_as_one() {
        let mut project = coil(&[1.0, 0.998, 0.997]);
        let plan = project.row_plan().unwrap();
        // 0.997 and 0.998 lie within 2.54 mm of 0.997, and 1.000 does not.
        assert_eq!(plan.zones.len(), 2);
        assert_eq!(plan.zones[0].to_m, 0.998);
        project.geometry.fin = None;
        assert_eq!(project.row_plan().unwrap().zones.len(), 2);
        project.geometry.row_lengths_m = Some(vec![LengthM(1.0), LengthM(0.9995), LengthM(1.0)]);
        project.resolve_row_lengths().unwrap();
        let plan = project.row_plan().unwrap();
        assert!(!plan.differs());
        // Each row's cells still add up to its own length.
        let mesh = plan.mesh(16).unwrap();
        for (row, length) in [1.0, 0.9995, 1.0].into_iter().enumerate() {
            let own: f64 = plan.cell_lengths_m(row, &mesh, None, 0.066).iter().sum();
            assert!((own - length).abs() < 1e-14);
        }
    }

    #[test]
    fn analytical_bent_rows_of_their_developed_lengths_end_flush() {
        let (length, inner) = (2.4, 0.05);
        for side in AirInletSide::ALL {
            for preset in ShapePreset::ALL {
                let mut project = coil(&[1.0, 1.0, 1.0]);
                let depth = project.geometry.envelope_dimensions().1;
                let shape = CoilShape::preset(preset, length, depth, inner, side);
                let developed: Vec<LengthM> = (0..3)
                    .map(|row| {
                        let z = project.geometry.tube_center_yz(row, 0)[1];
                        LengthM(shape.row_length_m(length, depth, z))
                    })
                    .collect();
                project.coil_shape = Some(shape);
                project.geometry.row_lengths_m = Some(developed);
                project.resolve_row_lengths().unwrap();
                assert!((project.geometry.finned_length_m.0 - length).abs() < 1e-12);
                assert!(!project.rows_differ());
                // Rows cut to one length end one row pitch times the turned
                // angle apart.
                project.geometry.row_lengths_m = Some(vec![LengthM(length); 3]);
                project.resolve_row_lengths().unwrap();
                let plan = project.row_plan().unwrap();
                assert_eq!(plan.zones.len(), 3);
                let step = 0.022 * preset.bends() as f64 * std::f64::consts::FRAC_PI_2;
                assert!((plan.zones[1].length_m() - step).abs() < 1e-12);
                assert!((plan.zones[2].length_m() - step).abs() < 1e-12);
                // The middle row lies on the mid-depth line and keeps its length.
                assert!((plan.rows[1].end_m - length).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn analytical_row_cells_follow_the_row_around_a_bend() {
        // One bend from 0.4 m on, with the rows at 22 mm pitch around it.
        let mut project = coil(&[1.0, 0.7, 0.52]);
        let depth = project.geometry.envelope_dimensions().1;
        project.coil_shape = Some(CoilShape::preset(
            ShapePreset::L,
            1.0,
            depth,
            0.05,
            AirInletSide::Outside,
        ));
        project.resolve_row_lengths().unwrap();
        let shape = project.coil_shape.clone().unwrap();
        let plan = project.row_plan().unwrap();
        assert!(plan.differs());
        let mesh = plan.mesh(40).unwrap();
        assert_eq!(mesh.cells(), 40);
        for (row, run) in plan.rows.iter().enumerate() {
            let cells = plan.cell_lengths_m(row, &mesh, Some(&shape), depth);
            assert_eq!(cells.len(), mesh.row_cells[row] as usize);
            assert!((cells.iter().sum::<f64>() - run.length_m).abs() < 1e-13);
            assert!(cells.iter().all(|cell| *cell > 0.0));
            // The end on the mid-depth line gives the row's own length back.
            let own = run.own_length_m(Some(&shape), depth, run.end_m);
            assert!((own - run.length_m).abs() < 1e-13);
        }
        // Inside the bend, the outer row runs over a wider arc.
        let middle = shape.bends[0].start_m.0 + 0.5 * CoilShape::arc_m(&shape.bends[0], depth);
        let cell = mesh.edges_m.partition_point(|x| *x <= middle) - 1;
        let width = mesh.edges_m[cell + 1] - mesh.edges_m[cell];
        let mid = 0.05 + 0.5 * depth;
        let outer = plan.cell_lengths_m(0, &mesh, Some(&shape), depth)[cell];
        assert!((outer / width - (mid + 0.022) / mid).abs() < 1e-12);
    }

    #[test]
    fn analytical_cells_are_shared_in_proportion_to_the_zones() {
        assert_eq!(share_cells(&[0.6, 0.4], 10), [6, 4]);
        assert_eq!(share_cells(&[0.62, 0.38], 10), [6, 4]);
        assert_eq!(share_cells(&[0.98, 0.01, 0.01], 10), [8, 1, 1]);
        assert_eq!(share_cells(&[1.0, 1.0, 1.0], 3), [1, 1, 1]);
        assert_eq!(share_cells(&[1.0, 1.0, 1.0], 5), [2, 2, 1]);
        let plan = coil(&[1.0, 0.6, 0.6]).row_plan().unwrap();
        let mesh = plan.mesh(10).unwrap();
        assert_eq!(mesh.row_cells, [10, 6, 6]);
        assert_eq!(mesh.zone_starts, [0, 6, 10]);
        assert_eq!(
            (0..10).map(|i| mesh.zone_of(i)).collect::<Vec<_>>(),
            [0, 0, 0, 0, 0, 0, 1, 1, 1, 1]
        );
        assert!((mesh.edges_m[3] - 0.3).abs() < 1e-15 && mesh.edges_m[10] == 1.0);
        assert!(plan.mesh(1).is_err());
        // Rows of one length keep equal cells.
        let mesh = Project::illustrative().row_plan().unwrap().mesh(4).unwrap();
        for (edge, by_hand) in mesh.edges_m.iter().zip([0.0, 0.15, 0.3, 0.45, 0.6]) {
            assert!((edge - by_hand).abs() < 1e-15);
        }
        assert_eq!(mesh.row_cells, [4, 4, 4]);
    }

    #[test]
    fn illustrative_rows_that_cannot_be_rated_are_refused_with_the_reason() {
        let reason = |project: &Project| project.validate_rating().unwrap_err().to_string();
        // The number of lengths, and the derived finned length.
        let mut project = coil(&[1.0, 0.6, 0.6]);
        project.validate_rating().unwrap();
        project.geometry.rows = 2;
        assert!(reason(&project).contains("each of the 2 tube rows"));
        project.geometry.rows = 3;
        project.geometry.finned_length_m.0 = 0.8;
        assert!(reason(&project).contains("farthest row end, 1.0000 m"));
        // Seven tubes per row: the path leaves row 1 at the far end.
        let mut project = coil(&[1.0, 0.6, 0.6]);
        project.geometry.tubes_per_row = 7;
        assert!(reason(&project).contains("from row 1 to row 2 at the far end"));
        // It then leaves row 2 at the header end.
        let mut project = coil(&[0.6, 0.6, 1.0]);
        project.geometry.tubes_per_row = 7;
        project.validate_rating().unwrap();
        // Fewer cells than zones.
        let mut project = coil(&[1.0, 0.8, 0.6]);
        project.setup.segments_per_leg = 2;
        assert!(reason(&project).contains("at least 3 segments"));
        // A gap between the rows of a zone matters to a correlation only.
        let mut project = coil(&[1.0, 0.6, 1.0]);
        project.validate_rating().unwrap();
        project.setup.airside_model = AirsideModel::FinChannel;
        assert!(reason(&project).contains("tube rows 1, 3 with a gap"));
        // Films that need more rows than a stretch has.
        let mut project = coil(&[1.0, 1.0, 0.6]);
        project.setup.airside_model = AirsideModel::PirompugdPartlyWet;
        assert!(reason(&project).contains("the same four tube rows"));
        project.setup.airside_model = AirsideModel::WangHerringboneDry;
        assert!(!reason(&project).contains("starts at two"));
        project.geometry.row_lengths_m = Some(vec![LengthM(1.0), LengthM(0.6), LengthM(0.6)]);
        assert!(reason(&project).contains("from 0.600 m to 1.000 m the coil has one tube row"));
    }

    #[test]
    fn analytical_a_new_finned_length_moves_every_row_end_alike() {
        let mut project = coil(&[1.0, 0.7, 0.52]);
        project.set_finned_length(LengthM(1.25));
        let lengths = project.own_row_lengths().unwrap();
        for (length, by_hand) in lengths.iter().zip([1.25, 0.95, 0.77]) {
            assert!((length.0 - by_hand).abs() < 1e-12);
        }
        // Around a bend, the farthest end lies there on the mid-depth line.
        let depth = project.geometry.envelope_dimensions().1;
        project.coil_shape = Some(CoilShape::preset(
            ShapePreset::L,
            1.25,
            depth,
            0.05,
            AirInletSide::Outside,
        ));
        project.resolve_row_lengths().unwrap();
        assert!(project.geometry.finned_length_m.0 < 1.25);
        project.set_finned_length(LengthM(1.5));
        let plan = project.row_plan().unwrap();
        assert!((plan.length_m() - 1.5).abs() < 1e-12);
        assert!((plan.rows[0].length_m - plan.rows[2].length_m - 0.48).abs() < 1e-12);
        // Without row lengths it is the entered length.
        let mut project = Project::illustrative();
        project.set_finned_length(LengthM(0.8));
        assert_eq!(project.geometry.finned_length_m.0, 0.8);
        assert_eq!(project.geometry.row_lengths_m, None);
    }

    #[test]
    fn analytical_the_second_segment_resolves_its_own_rows() {
        use crate::segments::{SecondSegment, SegmentPlacement, SegmentSplit};
        let mut project = Project::illustrative_condenser();
        let rows = project.geometry.rows as usize;
        let mut own = SecondSegment::own_from(&project);
        let mut lengths = vec![LengthM(0.7); rows];
        lengths[rows - 1] = LengthM(0.4);
        own.geometry.row_lengths_m = Some(lengths);
        project.second_segment = Some(SecondSegment {
            placement: SegmentPlacement::Stacked {
                gap_m: LengthM(0.0),
            },
            own: Some(own),
            split: SegmentSplit::Equal,
        });
        let first = project.geometry.finned_length_m;
        project.resolve_row_lengths().unwrap();
        assert_eq!(project.geometry.finned_length_m, first);
        let second = project.segment_project(1).unwrap();
        assert_eq!(second.geometry.finned_length_m.0, 0.7);
        assert!(second.rows_differ() && !project.rows_differ());
    }

    #[test]
    fn analytical_projects_without_row_lengths_save_unchanged() {
        let project = Project::illustrative();
        let text = serde_json::to_string(&project).unwrap();
        assert!(!text.contains("row_lengths_m"));
        let project = coil(&[1.0, 0.6, 0.6]);
        let text = serde_json::to_string(&project).unwrap();
        assert!(text.contains(r#""row_lengths_m":[1.0,0.6,0.6]"#));
        assert_eq!(serde_json::from_str::<Project>(&text).unwrap(), project);
    }
}
