//! The finned length of a round-tube coil, or one for each of its tube rows.

use eframe::egui::{Checkbox, Ui};
use thermocoil_core::{model::Project, units::LengthM};
use thermocoil_solver::Rating;

use super::{data, hint, integer, length, section, viewport::row_names};

/// Rows whose lengths the editor lists.
const MOST_ROWS: u32 = 64;

/// The finned length, the number of rows and the lengths of the rows.
#[derive(Default)]
pub(super) struct Editor {
    /// Lengths of rows that were taken away, the nearest row first. They come
    /// back when rows are added again.
    cut: Vec<LengthM>,
}

impl Editor {
    pub fn inspector(&mut self, ui: &mut Ui, project: &mut Project) {
        let mut own = project.geometry.row_lengths_m.is_some();
        if own {
            let farthest = project.geometry.finned_length_m.mm();
            data(ui, "Finned length", format!("{farthest:.1} mm"));
        } else {
            length(ui, "Finned length", &mut project.geometry.finned_length_m);
        }
        integer(ui, "Rows", &mut project.geometry.rows);
        let listed = format!("This page lists the lengths of up to {MOST_ROWS} rows.");
        if ui
            .add_enabled(
                own || project.geometry.rows <= MOST_ROWS,
                Checkbox::new(&mut own, "Rows have different lengths"),
            )
            .on_hover_text(
                "On: enter a finned length for each tube row.\nOff: all rows are as long as the coil. On a bent coil they then end flush.",
            )
            .on_disabled_hover_text(&listed)
            .changed()
        {
            // The rows start as long as they are now.
            project.geometry.row_lengths_m = project
                .row_plan()
                .ok()
                .filter(|_| own)
                .map(|plan| plan.rows.iter().map(|row| LengthM(row.length_m)).collect());
            self.cut.clear();
        }
        let g = &mut project.geometry;
        if let Some(lengths) = &mut g.row_lengths_m {
            self.fit(lengths, g.rows);
            for (row, row_length) in (1..=MOST_ROWS).zip(lengths.iter_mut()) {
                length(ui, &format!("Row {row} length"), row_length);
            }
            if g.rows > MOST_ROWS {
                hint(ui, listed);
            }
            hint(
                ui,
                "Enter the finned length each row is cut to, measured along the row itself, also around bends. Row 1 is at the air inlet. All rows start at the header end, x = 0, so a shorter row ends before the others. The finned length of the coil is the farthest row end.",
            );
        }
    }

    /// Gives each row a length. A new row takes back the length it had, or
    /// that of the row before it.
    fn fit(&mut self, lengths: &mut Vec<LengthM>, rows: u32) {
        if rows > MOST_ROWS {
            return;
        }
        let rows = rows as usize;
        if lengths.len() > rows {
            let cut = lengths.split_off(rows);
            self.cut.splice(0..0, cut);
        }
        while lengths.len() < rows {
            let last = lengths.last().copied().unwrap_or(LengthM(0.0));
            let again = (!self.cut.is_empty()).then(|| self.cut.remove(0));
            lengths.push(again.unwrap_or(last));
        }
    }
}

/// The air along each stretch between two row ends.
pub(super) fn results(ui: &mut Ui, r: &Rating) {
    let stretches = r.row_stretches();
    if stretches.is_empty() {
        return;
    }
    section(ui, "Between the row ends");
    for (segment, stretch) in stretches {
        let segment = segment.map_or_else(String::new, |n| format!("Segment {n}, "));
        let loss = stretch
            .air_pressure_loss_pa
            .map_or_else(String::new, |drop| format!(" · {drop:.1} Pa loss"));
        data(
            ui,
            &format!(
                "{segment}{:.0}–{:.0} mm, {}",
                1000.0 * stretch.from_m,
                1000.0 * stretch.to_m,
                row_names(&stretch.rows)
            ),
            format!(
                "{:.2} m/s · {:.3} kW · air out {:.2} °C{loss}",
                stretch.face_velocity_m_s,
                stretch.heat_to_air_w / 1000.0,
                stretch.air_out.temperature_k.celsius()
            ),
        );
    }
    hint(
        ui,
        "The tube rows end at different places. Along each stretch the air crosses only the rows named, and where there are fewer rows more air passes.",
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_rows_keep_their_lengths_while_their_number_changes() {
        let mut editor = Editor::default();
        let mut lengths = [1.2, 1.1, 0.7].map(LengthM).to_vec();
        let mut fitted = |rows| {
            editor.fit(&mut lengths, rows);
            lengths.iter().map(|length| length.0).collect::<Vec<_>>()
        };
        assert_eq!(fitted(3), [1.2, 1.1, 0.7]);
        // Typing 12 passes 1, and a drag passes the numbers between.
        assert_eq!(fitted(1), [1.2]);
        assert_eq!(fitted(2), [1.2, 1.1]);
        assert_eq!(fitted(5), [1.2, 1.1, 0.7, 0.7, 0.7]);
        assert_eq!(fitted(3), [1.2, 1.1, 0.7]);
        assert_eq!(fitted(2), [1.2, 1.1]);
        assert_eq!(fitted(1), [1.2]);
        assert_eq!(fitted(3), [1.2, 1.1, 0.7]);
        // A number that no coil has leaves the list alone.
        assert_eq!(fitted(u32::MAX), [1.2, 1.1, 0.7]);
    }
}
