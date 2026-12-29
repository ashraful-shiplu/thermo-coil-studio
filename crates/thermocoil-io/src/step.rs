//! STEP export of a coil's solids (ISO 10303-21, application protocol 214).
//!
//! One part holds every solid: the fin pack as one block, each tube as one
//! body and each return bend as one body. CAD programs open it as a single
//! multi-body part rather than an assembly of hundreds of fins. Lengths are
//! written in millimetres, and the boundaries are exact planes, cylinders and
//! tori. See [`thermocoil_core::solid`] for what is drawn.

use std::{
    collections::BTreeSet,
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use thermocoil_core::{
    model::Project,
    solid::{Clash, CoilSolids, CoilSolidsOptions, Curve, Part, Solid, Surface, Vec3, coil_solids},
};

use crate::{Result, atomic_write};

/// What a STEP file holds.
#[derive(Debug, Clone, PartialEq)]
pub struct StepSummary {
    pub fin_packs: usize,
    pub tubes: usize,
    pub return_bends: usize,
    /// Y-joints, each drawn as two branches and a stem, and after a middle
    /// row a connecting tube to the joined tube.
    pub y_joints: usize,
    /// Bends left out between passes that run the same way along the tubes.
    pub skipped_bends: usize,
    /// Tubes, bends and Y-joint bodies that run through each other.
    pub clashes: Vec<Clash>,
}

impl StepSummary {
    /// How many pairs of parts run through each other, where, and what to
    /// do about it, as the end of a sentence. `None` when none do.
    pub fn clash_note(&self) -> Option<String> {
        let count = self.clashes.len();
        if count == 0 {
            return None;
        }
        let circuits: BTreeSet<usize> = self
            .clashes
            .iter()
            .filter_map(|clash| clash.circuits)
            .flat_map(|(a, b)| [a, b])
            .collect();
        let mut note = if count == 1 {
            "1 pair of parts runs through each other".to_owned()
        } else {
            format!("{count} pairs of parts run through each other")
        };
        if !circuits.is_empty() {
            let numbers: Vec<String> = circuits.iter().map(usize::to_string).collect();
            let named = match numbers.as_slice() {
                [one] => format!("circuit {one}"),
                [first @ .., last] => format!("circuits {} and {last}", first.join(", ")),
                [] => unreachable!("not empty"),
            };
            note.push_str(&format!(
                ", in {named}. Use Tidy hairpin order there and export again, or reroute them in the CAD program"
            ));
        }
        if self.clashes.iter().any(|clash| clash.circuits.is_none()) {
            note.push_str(". Leave a wider gap between the segments, so that their tube ends and bends stand clear");
        }
        Some(note)
    }
}

/// Writes the coil's solids to a STEP file.
pub fn write_step(
    path: &Path,
    project: &Project,
    options: CoilSolidsOptions,
) -> Result<StepSummary> {
    let solids = coil_solids(project, options)?;
    let summary = StepSummary {
        fin_packs: solids.count(Part::FinPack),
        tubes: solids.count(Part::Tube),
        return_bends: solids.count(Part::ReturnBend),
        y_joints: solids
            .solids
            .iter()
            .filter(|s| s.part == Part::YJoint && s.name.ends_with("stem"))
            .count(),
        skipped_bends: solids.skipped_bends,
        clashes: solids.clashes.clone(),
    };
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let text = step_text(&solids, &project.name, &file_name);
    atomic_write(path, |out| {
        out.write_all(text.as_bytes())?;
        Ok(())
    })?;
    Ok(summary)
}

/// Millimetres per metre.
const MM: f64 = 1000.0;

/// A STEP real: always with a decimal point, to a nanometre in millimetres.
fn real(value: f64) -> String {
    let mut text = format!("{value:.9}");
    while text.ends_with('0') {
        text.pop();
    }
    if text == "-." || text == "." || text == "-0." {
        "0.".into()
    } else {
        text
    }
}

/// A STEP string: quotes doubled, and other than printable ASCII written as
/// UTF-16 code units.
fn string(text: &str) -> String {
    let mut out = String::from("'");
    let mut wide = Vec::new();
    let flush = |out: &mut String, wide: &mut Vec<u16>| {
        if !wide.is_empty() {
            out.push_str("\\X2\\");
            for unit in wide.drain(..) {
                out.push_str(&format!("{unit:04X}"));
            }
            out.push_str("\\X0\\");
        }
    };
    for c in text.chars() {
        if c.is_ascii() && !c.is_ascii_control() {
            flush(&mut out, &mut wide);
            match c {
                '\'' => out.push_str("''"),
                '\\' => out.push_str("\\\\"),
                c => out.push(c),
            }
        } else if !c.is_ascii_control() {
            let mut buffer = [0; 2];
            wide.extend_from_slice(c.encode_utf16(&mut buffer));
        }
    }
    flush(&mut out, &mut wide);
    out.push('\'');
    out
}

struct Writer {
    data: String,
    next: usize,
}

impl Writer {
    fn add(&mut self, entity: impl AsRef<str>) -> usize {
        let id = self.next;
        self.next += 1;
        self.data.push_str(&format!("#{id}={};\n", entity.as_ref()));
        id
    }

    fn point(&mut self, p: Vec3) -> usize {
        self.add(format!(
            "CARTESIAN_POINT('',({},{},{}))",
            real(p[0] * MM),
            real(p[1] * MM),
            real(p[2] * MM)
        ))
    }

    fn direction(&mut self, d: Vec3) -> usize {
        let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        self.add(format!(
            "DIRECTION('',({},{},{}))",
            real(d[0] / length),
            real(d[1] / length),
            real(d[2] / length)
        ))
    }

    fn placement(&mut self, origin: Vec3, axis: Vec3, reference: Vec3) -> usize {
        let (o, a, r) = (
            self.point(origin),
            self.direction(axis),
            self.direction(reference),
        );
        self.add(format!("AXIS2_PLACEMENT_3D('',#{o},#{a},#{r})"))
    }

    fn curve(&mut self, curve: &Curve) -> usize {
        match *curve {
            Curve::Line { origin, direction } => {
                let p = self.point(origin);
                let d = self.direction(direction);
                let v = self.add(format!("VECTOR('',#{d},1.)"));
                self.add(format!("LINE('',#{p},#{v})"))
            }
            Curve::Circle {
                center,
                axis,
                reference,
                radius,
            } => {
                let a = self.placement(center, axis, reference);
                self.add(format!("CIRCLE('',#{a},{})", real(radius * MM)))
            }
        }
    }

    fn surface(&mut self, surface: &Surface) -> usize {
        match *surface {
            Surface::Plane {
                origin,
                normal,
                reference,
            } => {
                let a = self.placement(origin, normal, reference);
                self.add(format!("PLANE('',#{a})"))
            }
            Surface::Cylinder {
                origin,
                axis,
                reference,
                radius,
            } => {
                let a = self.placement(origin, axis, reference);
                self.add(format!(
                    "CYLINDRICAL_SURFACE('',#{a},{})",
                    real(radius * MM)
                ))
            }
            Surface::Torus {
                center,
                axis,
                reference,
                major,
                minor,
            } => {
                let a = self.placement(center, axis, reference);
                self.add(format!(
                    "TOROIDAL_SURFACE('',#{a},{},{})",
                    real(major * MM),
                    real(minor * MM)
                ))
            }
        }
    }

    fn solid(&mut self, solid: &Solid) -> usize {
        let vertices: Vec<usize> = solid
            .vertices
            .iter()
            .map(|v| {
                let p = self.point(*v);
                self.add(format!("VERTEX_POINT('',#{p})"))
            })
            .collect();
        let edges: Vec<usize> = solid
            .edges
            .iter()
            .map(|e| {
                let c = self.curve(&e.curve);
                self.add(format!(
                    "EDGE_CURVE('',#{},#{},#{c},{})",
                    vertices[e.start],
                    vertices[e.end],
                    flag(e.same_sense)
                ))
            })
            .collect();
        let mut faces = Vec::with_capacity(solid.faces.len());
        for face in &solid.faces {
            let mut bounds = Vec::with_capacity(1 + face.holes.len());
            for (index, boundary) in std::iter::once(&face.outer).chain(&face.holes).enumerate() {
                let oriented: Vec<String> = boundary
                    .iter()
                    .map(|&(edge, forward)| {
                        let id = self.add(format!(
                            "ORIENTED_EDGE('',*,*,#{},{})",
                            edges[edge],
                            flag(forward)
                        ));
                        format!("#{id}")
                    })
                    .collect();
                let l = self.add(format!("EDGE_LOOP('',({}))", oriented.join(",")));
                let kind = if index == 0 {
                    "FACE_OUTER_BOUND"
                } else {
                    "FACE_BOUND"
                };
                bounds.push(format!("#{}", self.add(format!("{kind}('',#{l},.T.)"))));
            }
            let s = self.surface(&face.surface);
            let f = self.add(format!(
                "ADVANCED_FACE('',({}),#{s},{})",
                bounds.join(","),
                flag(face.same_sense)
            ));
            faces.push(format!("#{f}"));
        }
        let shell = self.add(format!("CLOSED_SHELL('',({}))", faces.join(",")));
        self.add(format!(
            "MANIFOLD_SOLID_BREP({},#{shell})",
            string(&solid.name)
        ))
    }
}

fn flag(value: bool) -> &'static str {
    if value { ".T." } else { ".F." }
}

fn colour(part: Part) -> [f64; 3] {
    match part {
        // Aluminium fins, copper tubes.
        Part::FinPack => [0.78, 0.80, 0.83],
        Part::Tube => [0.80, 0.50, 0.25],
        Part::ReturnBend => [0.70, 0.42, 0.20],
        // Y-joints a shade darker, to tell them from the bends.
        Part::YJoint => [0.62, 0.34, 0.16],
    }
}

/// Coordinated universal time as `YYYY-MM-DDThh:mm:ss`.
fn timestamp() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rest) = ((seconds / 86_400) as i64, seconds % 86_400);
    // Civil date from days since 1970-01-01 (Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

fn step_text(solids: &CoilSolids, product: &str, file_name: &str) -> String {
    let mut w = Writer {
        data: String::new(),
        next: 1,
    };
    let application = w.add("APPLICATION_CONTEXT('automotive design')");
    w.add(format!(
        "APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#{application})"
    ));
    let product_context = w.add(format!("PRODUCT_CONTEXT('',#{application},'mechanical')"));
    let name = string(if product.trim().is_empty() {
        "Coil"
    } else {
        product
    });
    let product = w.add(format!("PRODUCT({name},{name},'',(#{product_context}))"));
    w.add(format!(
        "PRODUCT_RELATED_PRODUCT_CATEGORY('part',$,(#{product}))"
    ));
    let formation = w.add(format!("PRODUCT_DEFINITION_FORMATION('','',#{product})"));
    let definition_context = w.add(format!(
        "PRODUCT_DEFINITION_CONTEXT('part definition',#{application},'design')"
    ));
    let definition = w.add(format!(
        "PRODUCT_DEFINITION('design','',#{formation},#{definition_context})"
    ));
    let shape = w.add(format!("PRODUCT_DEFINITION_SHAPE('','',#{definition})"));
    let millimetre = w.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
    let radian = w.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
    let steradian = w.add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())");
    let uncertainty = w.add(format!(
        "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-06),#{millimetre},'distance_accuracy_value','confusion accuracy')"
    ));
    let context = w.add(format!(
        "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{uncertainty}))GLOBAL_UNIT_ASSIGNED_CONTEXT((#{millimetre},#{radian},#{steradian}))REPRESENTATION_CONTEXT('Context3D','3D'))"
    ));
    let origin = w.placement([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    let mut items = vec![format!("#{origin}")];
    let mut styled = Vec::new();
    let mut styles = std::collections::HashMap::new();
    for solid in &solids.solids {
        let id = w.solid(solid);
        items.push(format!("#{id}"));
        let style = *styles.entry(solid.part).or_insert_with(|| {
            let [r, g, b] = colour(solid.part);
            let c = w.add(format!(
                "COLOUR_RGB('',{},{},{})",
                real(r),
                real(g),
                real(b)
            ));
            let fill = w.add(format!("FILL_AREA_STYLE_COLOUR('',#{c})"));
            let area = w.add(format!("FILL_AREA_STYLE('',(#{fill}))"));
            let surface = w.add(format!("SURFACE_STYLE_FILL_AREA(#{area})"));
            let side = w.add(format!("SURFACE_SIDE_STYLE('',(#{surface}))"));
            let usage = w.add(format!("SURFACE_STYLE_USAGE(.BOTH.,#{side})"));
            w.add(format!("PRESENTATION_STYLE_ASSIGNMENT((#{usage}))"))
        });
        let item = w.add(format!("STYLED_ITEM('',(#{style}),#{id})"));
        styled.push(format!("#{item}"));
    }
    let representation = w.add(format!(
        "ADVANCED_BREP_SHAPE_REPRESENTATION({name},({}),#{context})",
        items.join(",")
    ));
    w.add(format!(
        "SHAPE_DEFINITION_REPRESENTATION(#{shape},#{representation})"
    ));
    w.add(format!(
        "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',({}),#{context})",
        styled.join(",")
    ));
    let mut text = String::with_capacity(w.data.len() + 512);
    text.push_str("ISO-10303-21;\nHEADER;\n");
    text.push_str("FILE_DESCRIPTION(('ThermoCoil Studio coil solids'),'2;1');\n");
    text.push_str(&format!(
        "FILE_NAME({},'{}',(''),(''),'ThermoCoil Studio {}','ThermoCoil Studio','');\n",
        string(file_name),
        timestamp(),
        env!("CARGO_PKG_VERSION")
    ));
    text.push_str(
        "FILE_SCHEMA(('AUTOMOTIVE_DESIGN { 1 0 10303 214 1 1 1 1 }'));\nENDSEC;\nDATA;\n",
    );
    text.push_str(&w.data);
    text.push_str("ENDSEC;\nEND-ISO-10303-21;\n");
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_reals_and_strings_follow_part_21() {
        assert_eq!(real(1.0), "1.");
        assert_eq!(real(-0.0), "0.");
        assert_eq!(real(1e-12), "0.");
        assert_eq!(real(25.4), "25.4");
        assert_eq!(real(-0.5), "-0.5");
        assert_eq!(string("Coil 'A'"), "'Coil ''A'''");
        assert_eq!(string("“V” 1"), "'\\X2\\201C\\X0\\V\\X2\\201D\\X0\\ 1'");
        let stamp = timestamp();
        assert_eq!(stamp.len(), 19, "{stamp}");
        assert!(stamp.starts_with("20"), "{stamp}");
    }

    #[test]
    fn analytical_summary_says_which_circuits_have_parts_in_each_other() {
        let clash = |circuits| Clash {
            parts: ["Return bend 1".into(), "Return bend 2".into()],
            circuits,
            depth_m: 0.001,
        };
        let mut summary = StepSummary {
            fin_packs: 1,
            tubes: 48,
            return_bends: 40,
            y_joints: 2,
            skipped_bends: 0,
            clashes: vec![],
        };
        assert_eq!(summary.clash_note(), None);
        summary.clashes = vec![clash(Some((2, 2)))];
        let note = summary.clash_note().unwrap();
        assert!(
            note.starts_with("1 pair of parts runs through each other, in circuit 2. Use Tidy"),
            "{note}"
        );
        assert!(!note.contains("segments"), "{note}");
        summary.clashes = vec![clash(Some((4, 1))), clash(Some((2, 4))), clash(None)];
        let note = summary.clash_note().unwrap();
        assert!(
            note.starts_with(
                "3 pairs of parts run through each other, in circuits 1, 2 and 4. Use Tidy"
            ),
            "{note}"
        );
        assert!(note.contains("a wider gap between the segments"), "{note}");
    }

    #[test]
    fn illustrative_coil_writes_every_solid() {
        let project = Project::illustrative();
        let solids = coil_solids(&project, CoilSolidsOptions::default()).unwrap();
        let text = step_text(&solids, &project.name, "coil.step");
        assert!(text.starts_with("ISO-10303-21;"));
        assert!(text.ends_with("END-ISO-10303-21;\n"));
        let breps = text.matches("MANIFOLD_SOLID_BREP(").count();
        assert_eq!(breps, solids.solids.len());
        assert_eq!(text.matches("STYLED_ITEM(").count(), breps);
        // Every reference names an entity that the file defines.
        let defined = text.matches("\n#").count();
        let highest = text
            .split(|c: char| !(c.is_ascii_digit() || c == '#'))
            .filter_map(|word| word.strip_prefix('#')?.parse::<usize>().ok())
            .max()
            .unwrap();
        assert_eq!(highest, defined);
    }
}
