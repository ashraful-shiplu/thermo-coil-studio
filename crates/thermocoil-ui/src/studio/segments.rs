//! Editor of a second coil segment, which shares the refrigerant with the
//! first.

use eframe::egui::Ui;
use thermocoil_core::{
    model::Project,
    segments::{
        SecondSegment, SegmentPlacement, SegmentSplit, V_ANGLE_RANGE_RAD, takes_two_segments,
    },
    units::LengthM,
};

use super::{choice, error_color, hint, length, number, section, segmented};

/// The segment whose core the Geometry and Circuitry pages edit. Shown when
/// the second segment has a core of its own. Returns whether it changed.
pub(super) fn switch(ui: &mut Ui, project: &Project, editing: &mut usize) -> bool {
    let own = project
        .second_segment
        .as_ref()
        .is_some_and(|second| second.own.is_some());
    if !own {
        let changed = *editing != 0;
        *editing = 0;
        return changed;
    }
    let before = *editing;
    segmented(ui, editing, &[(0, "Segment 1"), (1, "Segment 2")]);
    ui.add_space(4.0);
    *editing != before
}

/// Placements that suit the coil shape.
fn placements(project: &Project) -> Vec<SegmentPlacement> {
    if project.coil_shape.is_some() {
        vec![SegmentPlacement::Facing {
            gap_m: LengthM(0.0),
        }]
    } else {
        vec![
            SegmentPlacement::SideBySide {
                gap_m: LengthM(0.0),
            },
            SegmentPlacement::Stacked {
                gap_m: LengthM(0.0),
            },
            SegmentPlacement::usual_v(),
        ]
    }
}

/// The second-segment section of the Geometry page, while segment 1 is edited.
pub(super) fn inspector(ui: &mut Ui, project: &mut Project, dark: bool) {
    section(ui, "Coil segments");
    if !takes_two_segments(project.setup.model) && project.second_segment.is_none() {
        hint(
            ui,
            "A second segment is available for refrigerant condensers and evaporators.",
        );
        return;
    }
    let mut two = project.second_segment.is_some();
    if ui
        .checkbox(&mut two, "Two segments sharing the refrigerant")
        .changed()
    {
        project.second_segment = two.then(|| SecondSegment::copy_for(project));
    }
    let options = placements(project);
    let Some(second) = &mut project.second_segment else {
        hint(
            ui,
            "A second segment shares the refrigerant from the same inlet: half each, or as the pressures balance. Place it beside, above or in a V with a flat coil, or facing a bent L or U coil.",
        );
        return;
    };
    let current = second.placement;
    choice(ui, "Position of segment 2")
        .selected_text(current.label())
        .show_ui(ui, |ui| {
            for option in &options {
                let same = std::mem::discriminant(option) == std::mem::discriminant(&current);
                if ui.selectable_label(same, option.label()).clicked() && !same {
                    second.placement = *option;
                }
            }
        });
    match &mut second.placement {
        SegmentPlacement::SideBySide { gap_m } => {
            length(ui, "Gap along the tubes", gap_m);
            hint(
                ui,
                "Segment 2 continues the face beyond the far end of segment 1.",
            );
        }
        SegmentPlacement::Stacked { gap_m } => {
            length(ui, "Gap above segment 1", gap_m);
            hint(ui, "Segment 2 stands above segment 1 in the same plane.");
        }
        SegmentPlacement::V {
            included_angle_rad,
            apex_gap_m,
        } => {
            let mut degrees = included_angle_rad.to_degrees();
            if number(ui, "Included angle", &mut degrees, "°", 0.5) {
                let [low, high] = V_ANGLE_RANGE_RAD;
                *included_angle_rad = degrees.to_radians().clamp(low, high);
            }
            length(ui, "Gap between the lower edges", apex_gap_m);
            hint(
                ui,
                "Two slabs lean apart from their lower edges, the tubes along the apex. The air divides by face area, so the angle sets the drawing and the footprint, not the rating.",
            );
        }
        SegmentPlacement::Facing { gap_m } => {
            length(ui, "Gap between the leg ends", gap_m);
            hint(
                ui,
                "Two equal L coils (L ⅃) or U coils (⊂ ⊃) whose open sides face each other.",
            );
        }
    }
    let mut own = second.own.is_some();
    let before = own;
    choice(ui, "Core of segment 2")
        .selected_text(if own { "Own core" } else { "Copy of segment 1" })
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut own, false, "Copy of segment 1");
            ui.selectable_value(&mut own, true, "Own core");
        });
    if own != before {
        let core = own.then(|| SecondSegment::own_from(project));
        if let Some(second) = &mut project.second_segment {
            second.own = core;
        }
    }
    if own {
        hint(
            ui,
            "Select Segment 2 at the top of this page and of Circuitry to edit its core and circuits. The bends stay common.",
        );
    }
    if let Some(second) = &mut project.second_segment {
        choice(ui, "Refrigerant split")
            .selected_text(second.split.label())
            .show_ui(ui, |ui| {
                for split in [SegmentSplit::Equal, SegmentSplit::PressureBalanced] {
                    ui.selectable_value(&mut second.split, split, split.label());
                }
            });
        hint(
            ui,
            match second.split {
                SegmentSplit::Equal => {
                    "Each segment takes half of the refrigerant, as from a balanced distributor. If their losses differ, the higher outlet throttles to the lower one where they mix."
                }
                SegmentSplit::PressureBalanced => {
                    "Both segments draw from one inlet and discharge into one outlet. The flows adjust until both end at one outlet pressure, their own headers included. Each balancing step rates both segments, so a rating takes several times longer."
                }
            },
        );
    }
    if project.cabinet.is_some() {
        hint(
            ui,
            "In the cabinet the calculated airflow divides the air between the segments. It needs two equal segments: side by side, stacked, facing, or in a V under fans on top.",
        );
    } else {
        hint(
            ui,
            "Without a cabinet the inlet air divides between the segments by face area.",
        );
    }
    // Only the faults of the pair: those of segment 1 show on their own pages.
    let first = project
        .segment_project(0)
        .is_ok_and(|first| first.validate_run().is_ok());
    if first && let Err(error) = project.validate_segments() {
        ui.colored_label(error_color(dark), error.to_string());
    }
}
