//! Solids of a coil for exchange with CAD programs.
//!
//! The fin pack is one solid block with a bore for each tube, not one solid
//! per fin: a coil has hundreds of fins, and a CAD model of each is large and
//! slow without changing the outline. Each tube is one solid along its whole
//! length, and each return bend joins two tube ends. A flat-tube core is a
//! fin layer between each pair of tubes, and solid bars for the tubes: the
//! ports are not drawn.
//!
//! Every solid is a cross-section swept along straight lines and circular
//! arcs, so its boundary is exact: planes, cylinders and tori, bounded by
//! lines and circles. A bent coil sweeps the core's cross-section along the
//! mid-depth line of its bends, so each tube row follows its own arc, as in
//! [`crate::shape`]. Lengths are in metres.
//!
//! Tube rows that end at different places, as in [`crate::rows`], have a fin
//! pack for each group of rows that end together, and their own return bends.
//!
//! Return bends and Y-joints depend on the circuit layout, which can bring
//! them together. A Y-joint is drawn as far out as it must be to stand clear
//! of the others, and bodies that still run through each other are listed in
//! [`CoilSolids::clashes`].

mod clearance;

use std::f64::consts::{FRAC_PI_2, PI};

use crate::{
    Error, Result,
    model::Project,
    scene::serial_round_assignment,
    segments::SegmentPlacement,
    shape::{AirInletSide, CoilShape},
};
use clearance::{Body, Route, clashes, clashes_between, lowest_clear};

pub type Vec3 = [f64; 3];

/// A curve that bounds a face, in its natural direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Curve {
    Line {
        origin: Vec3,
        direction: Vec3,
    },
    /// Runs counterclockwise about `axis`, starting from `reference`.
    Circle {
        center: Vec3,
        axis: Vec3,
        reference: Vec3,
        radius: f64,
    },
}

/// A surface with its natural normal: the plane's normal, and away from the
/// axis of a cylinder or the centre circle of a torus.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Surface {
    Plane {
        origin: Vec3,
        normal: Vec3,
        reference: Vec3,
    },
    Cylinder {
        origin: Vec3,
        axis: Vec3,
        reference: Vec3,
        radius: f64,
    },
    Torus {
        center: Vec3,
        axis: Vec3,
        reference: Vec3,
        major: f64,
        minor: f64,
    },
}

impl Surface {
    /// The natural normal at a point on the surface.
    pub fn normal_at(&self, point: Vec3) -> Vec3 {
        match *self {
            Self::Plane { normal, .. } => normal,
            Self::Cylinder { origin, axis, .. } => unit(off_axis(sub(point, origin), axis)),
            Self::Torus {
                center,
                axis,
                major,
                ..
            } => {
                let ring = add(
                    center,
                    scale(unit(off_axis(sub(point, center), axis)), major),
                );
                unit(sub(point, ring))
            }
        }
    }

    /// Distance of a point from the surface.
    pub fn distance(&self, point: Vec3) -> f64 {
        match *self {
            Self::Plane { origin, normal, .. } => dot(sub(point, origin), normal).abs(),
            Self::Cylinder {
                origin,
                axis,
                radius,
                ..
            } => (norm(off_axis(sub(point, origin), axis)) - radius).abs(),
            Self::Torus {
                center,
                axis,
                major,
                minor,
                ..
            } => {
                let q = sub(point, center);
                let along = dot(q, axis);
                let across = norm(off_axis(q, axis)) - major;
                (along.hypot(across) - minor).abs()
            }
        }
    }
}

/// An edge from one vertex to another along a curve. `same_sense` is false
/// when the edge runs against the curve's natural direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edge {
    pub start: usize,
    pub end: usize,
    pub curve: Curve,
    pub same_sense: bool,
}

/// Edges in order around a face, each with whether it is used forward.
pub type Loop = Vec<(usize, bool)>;

/// A face with its outward normal the surface's natural normal, reversed when
/// `same_sense` is false. The outer loop runs counterclockwise seen against
/// the outward normal, and holes run clockwise.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    pub surface: Surface,
    pub same_sense: bool,
    pub outer: Loop,
    pub holes: Vec<Loop>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    FinPack,
    Tube,
    ReturnBend,
    /// A leg of a Y-joint where two circuits join: a branch from each path
    /// and the joined stem.
    YJoint,
}

/// A closed solid bounded by faces, with its own vertices and edges.
#[derive(Debug, Clone, PartialEq)]
pub struct Solid {
    pub name: String,
    pub part: Part,
    pub vertices: Vec<Vec3>,
    pub edges: Vec<Edge>,
    pub faces: Vec<Face>,
}

impl Solid {
    /// Moves the solid by a rotation, given as the images of the axes, and
    /// then a translation.
    fn transform(&mut self, rotation: [Vec3; 3], shift: Vec3) {
        let turn = |d: Vec3| {
            add(
                add(scale(rotation[0], d[0]), scale(rotation[1], d[1])),
                scale(rotation[2], d[2]),
            )
        };
        let place = |p: Vec3| add(turn(p), shift);
        for vertex in &mut self.vertices {
            *vertex = place(*vertex);
        }
        for edge in &mut self.edges {
            edge.curve = match edge.curve {
                Curve::Line { origin, direction } => Curve::Line {
                    origin: place(origin),
                    direction: turn(direction),
                },
                Curve::Circle {
                    center,
                    axis,
                    reference,
                    radius,
                } => Curve::Circle {
                    center: place(center),
                    axis: turn(axis),
                    reference: turn(reference),
                    radius,
                },
            };
        }
        for face in &mut self.faces {
            face.surface = match face.surface {
                Surface::Plane {
                    origin,
                    normal,
                    reference,
                } => Surface::Plane {
                    origin: place(origin),
                    normal: turn(normal),
                    reference: turn(reference),
                },
                Surface::Cylinder {
                    origin,
                    axis,
                    reference,
                    radius,
                } => Surface::Cylinder {
                    origin: place(origin),
                    axis: turn(axis),
                    reference: turn(reference),
                    radius,
                },
                Surface::Torus {
                    center,
                    axis,
                    reference,
                    major,
                    minor,
                } => Surface::Torus {
                    center: place(center),
                    axis: turn(axis),
                    reference: turn(reference),
                    major,
                    minor,
                },
            };
        }
    }

    /// Checks that the boundary is closed and consistently oriented: every
    /// loop is closed, every edge bounds two faces in opposite directions,
    /// every vertex lies on its edges' curves and faces' surfaces, and the
    /// Euler–Poincaré formula holds for one solid. Returns the genus.
    pub fn check(&self) -> std::result::Result<usize, String> {
        let tolerance = 1e-9 * (1.0 + self.size());
        let mut uses = vec![[0_u32; 2]; self.edges.len()];
        let ends = |(edge, forward): (usize, bool)| {
            let e = &self.edges[edge];
            if forward {
                [e.start, e.end]
            } else {
                [e.end, e.start]
            }
        };
        let mut loops = 0;
        for (index, face) in self.faces.iter().enumerate() {
            for boundary in std::iter::once(&face.outer).chain(&face.holes) {
                loops += 1;
                for (k, &used) in boundary.iter().enumerate() {
                    let next = boundary[(k + 1) % boundary.len()];
                    if ends(used)[1] != ends(next)[0] {
                        return Err(format!("face {index} has an open loop"));
                    }
                    uses[used.0][usize::from(!used.1)] += 1;
                    for vertex in ends(used) {
                        let point = self.vertices[vertex];
                        if face.surface.distance(point) > tolerance {
                            return Err(format!("vertex {vertex} is off face {index}"));
                        }
                    }
                }
            }
        }
        if let Some(edge) = uses.iter().position(|u| *u != [1, 1]) {
            return Err(format!("edge {edge} is not shared by two faces"));
        }
        for (index, edge) in self.edges.iter().enumerate() {
            for vertex in [edge.start, edge.end] {
                if curve_distance(&edge.curve, self.vertices[vertex]) > tolerance {
                    return Err(format!("vertex {vertex} is off edge {index}"));
                }
            }
        }
        // V − E + F − (L − F) = 2 (1 − G) for one shell.
        let euler = self.vertices.len() as i64 - self.edges.len() as i64
            + 2 * self.faces.len() as i64
            - loops as i64;
        if euler > 2 || euler % 2 != 0 {
            return Err(format!("the boundary has Euler characteristic {euler}"));
        }
        Ok(((2 - euler) / 2) as usize)
    }

    fn size(&self) -> f64 {
        self.vertices
            .iter()
            .flat_map(|v| v.iter())
            .fold(0.0_f64, |m, c| m.max(c.abs()))
    }
}

fn curve_distance(curve: &Curve, point: Vec3) -> f64 {
    match *curve {
        Curve::Line { origin, direction } => norm(off_axis(sub(point, origin), direction)),
        Curve::Circle {
            center,
            axis,
            radius,
            ..
        } => {
            let q = sub(point, center);
            dot(q, axis).hypot(norm(off_axis(q, axis)) - radius)
        }
    }
}

// Vector arithmetic.

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: Vec3, s: f64) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

fn unit(a: Vec3) -> Vec3 {
    scale(a, 1.0 / norm(a))
}

/// The part of `a` across a unit axis.
fn off_axis(a: Vec3, axis: Vec3) -> Vec3 {
    sub(a, scale(axis, dot(a, axis)))
}

/// Rotates a direction by `angle` about a unit axis (Rodrigues).
fn rotate(v: Vec3, axis: Vec3, angle: f64) -> Vec3 {
    let (sin, cos) = angle.sin_cos();
    add(
        add(scale(v, cos), scale(cross(axis, v), sin)),
        scale(axis, dot(axis, v) * (1.0 - cos)),
    )
}

// Cross-sections.

#[derive(Debug, Clone, Copy)]
enum Side {
    Line,
    Arc {
        center: [f64; 2],
        radius: f64,
        counterclockwise: bool,
    },
}

/// A closed contour: side `k` runs from point `k` to the next.
#[derive(Debug, Clone)]
struct Contour {
    points: Vec<[f64; 2]>,
    sides: Vec<Side>,
}

impl Contour {
    /// Counterclockwise, or clockwise for a hole.
    fn rectangle(low: [f64; 2], high: [f64; 2], hole: bool) -> Self {
        let mut points = vec![low, [high[0], low[1]], high, [low[0], high[1]]];
        if hole {
            points.reverse();
        }
        Self {
            points,
            sides: vec![Side::Line; 4],
        }
    }

    /// Two half circles, counterclockwise, or clockwise for a hole.
    fn circle(center: [f64; 2], radius: f64, hole: bool) -> Self {
        let arc = Side::Arc {
            center,
            radius,
            counterclockwise: !hole,
        };
        Self {
            points: vec![
                [center[0] + radius, center[1]],
                [center[0] - radius, center[1]],
            ],
            sides: vec![arc; 2],
        }
    }

    /// The middle of side `k` and the direction it runs there.
    fn middle(&self, k: usize) -> ([f64; 2], [f64; 2]) {
        let a = self.points[k];
        let b = self.points[(k + 1) % self.points.len()];
        match self.sides[k] {
            Side::Line => {
                let d = [b[0] - a[0], b[1] - a[1]];
                let length = d[0].hypot(d[1]);
                (
                    [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])],
                    [d[0] / length, d[1] / length],
                )
            }
            Side::Arc {
                center,
                radius,
                counterclockwise,
            } => {
                let from = (a[1] - center[1]).atan2(a[0] - center[0]);
                let to = (b[1] - center[1]).atan2(b[0] - center[0]);
                let sign = if counterclockwise { 1.0 } else { -1.0 };
                let mut sweep = (sign * (to - from)).rem_euclid(2.0 * PI);
                if sweep == 0.0 {
                    sweep = 2.0 * PI;
                }
                let middle = from + sign * 0.5 * sweep;
                let (sin, cos) = middle.sin_cos();
                (
                    [center[0] + radius * cos, center[1] + radius * sin],
                    [-sign * sin, sign * cos],
                )
            }
        }
    }
}

/// An outer contour, counterclockwise, and holes, clockwise.
#[derive(Debug, Clone)]
struct Profile {
    contours: Vec<Contour>,
}

// Paths.

/// A place on a path: `t` along the path and the cross-section's axes `u`
/// and `v`, with `u × v = t`.
#[derive(Debug, Clone, Copy)]
struct Frame {
    origin: Vec3,
    t: Vec3,
    u: Vec3,
    v: Vec3,
}

impl Frame {
    fn at(&self, p: [f64; 2]) -> Vec3 {
        add(self.origin, self.direction(p))
    }

    fn direction(&self, d: [f64; 2]) -> Vec3 {
        add(scale(self.u, d[0]), scale(self.v, d[1]))
    }

    fn advance(&self, piece: Piece, fraction: f64) -> Self {
        match piece {
            Piece::Line(length) => Self {
                origin: add(self.origin, scale(self.t, length * fraction)),
                ..*self
            },
            Piece::Arc {
                center,
                axis,
                angle,
            } => {
                let angle = angle * fraction;
                let turn = |d| rotate(d, axis, angle);
                Self {
                    origin: add(center, turn(sub(self.origin, center))),
                    t: turn(self.t),
                    u: turn(self.u),
                    v: turn(self.v),
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Piece {
    Line(f64),
    /// A turn by `angle` about the line through `center` along `axis`,
    /// which lies across the path.
    Arc {
        center: Vec3,
        axis: Vec3,
        angle: f64,
    },
}

/// The foot of a point on the line through `center` along `axis`.
fn on_axis(point: Vec3, center: Vec3, axis: Vec3) -> Vec3 {
    add(center, scale(axis, dot(sub(point, center), axis)))
}

/// Sweeps a cross-section along a path into a solid.
fn sweep(
    name: String,
    part: Part,
    profile: &Profile,
    start: Frame,
    pieces: &[Piece],
) -> Result<Solid> {
    let mut frames = vec![start];
    for piece in pieces {
        frames.push(frames.last().unwrap().advance(*piece, 1.0));
    }
    let offsets: Vec<usize> = profile
        .contours
        .iter()
        .scan(0, |sum, c| {
            let at = *sum;
            *sum += c.points.len();
            Some(at)
        })
        .collect();
    let per_station: usize = profile.contours.iter().map(|c| c.points.len()).sum();
    let stations = frames.len();
    let vertex = |s: usize, c: usize, k: usize| s * per_station + offsets[c] + k;
    let station_edge = vertex;
    let path_edge =
        |i: usize, c: usize, k: usize| stations * per_station + i * per_station + offsets[c] + k;

    let mut vertices = Vec::with_capacity(stations * per_station);
    for frame in &frames {
        for contour in &profile.contours {
            vertices.extend(contour.points.iter().map(|p| frame.at(*p)));
        }
    }
    let mut edges = Vec::with_capacity((2 * stations - 1) * per_station);
    for (s, frame) in frames.iter().enumerate() {
        for (c, contour) in profile.contours.iter().enumerate() {
            let n = contour.points.len();
            for (k, side) in contour.sides.iter().enumerate() {
                let (start, end) = (vertex(s, c, k), vertex(s, c, (k + 1) % n));
                let (curve, same_sense) = match *side {
                    Side::Line => (
                        Curve::Line {
                            origin: vertices[start],
                            direction: unit(sub(vertices[end], vertices[start])),
                        },
                        true,
                    ),
                    Side::Arc {
                        center,
                        radius,
                        counterclockwise,
                    } => (
                        Curve::Circle {
                            center: frame.at(center),
                            axis: frame.t,
                            reference: frame.u,
                            radius,
                        },
                        counterclockwise,
                    ),
                };
                edges.push(Edge {
                    start,
                    end,
                    curve,
                    same_sense,
                });
            }
        }
    }
    for (i, piece) in pieces.iter().enumerate() {
        for (c, contour) in profile.contours.iter().enumerate() {
            for k in 0..contour.points.len() {
                let (start, end) = (vertex(i, c, k), vertex(i + 1, c, k));
                let point = vertices[start];
                let curve = match *piece {
                    Piece::Line(_) => Curve::Line {
                        origin: point,
                        direction: frames[i].t,
                    },
                    Piece::Arc { center, axis, .. } => {
                        let foot = on_axis(point, center, axis);
                        let radial = sub(point, foot);
                        let radius = norm(radial);
                        if radius < 1e-9 {
                            return Err(Error::Input(format!(
                                "{name}: a bend is too tight for the cross-section"
                            )));
                        }
                        Curve::Circle {
                            center: foot,
                            axis,
                            reference: scale(radial, 1.0 / radius),
                            radius,
                        }
                    }
                };
                edges.push(Edge {
                    start,
                    end,
                    curve,
                    same_sense: true,
                });
            }
        }
    }

    let mut faces = Vec::with_capacity(pieces.len() * per_station + 2);
    for (i, piece) in pieces.iter().enumerate() {
        let (frame, middle) = (frames[i], frames[i].advance(*piece, 0.5));
        for (c, contour) in profile.contours.iter().enumerate() {
            let n = contour.points.len();
            for k in 0..n {
                let (point, tangent) = contour.middle(k);
                let position = middle.at(point);
                let outward = unit(cross(middle.direction(tangent), middle.t));
                let surface = side_surface(&name, *piece, frame, contour, k, outward)?;
                let along = dot(surface.normal_at(position), outward);
                if along.abs() < 0.5 {
                    return Err(Error::Numerical(format!(
                        "{name}: a face normal could not be oriented"
                    )));
                }
                faces.push(Face {
                    surface,
                    same_sense: along > 0.0,
                    outer: vec![
                        (station_edge(i, c, k), true),
                        (path_edge(i, c, (k + 1) % n), true),
                        (station_edge(i + 1, c, k), false),
                        (path_edge(i, c, k), false),
                    ],
                    holes: vec![],
                });
            }
        }
    }
    let last = stations - 1;
    for (station, outward, forward) in [
        (0, scale(frames[0].t, -1.0), false),
        (last, frames[last].t, true),
    ] {
        let frame = frames[station];
        let mut loops: Vec<Loop> = profile
            .contours
            .iter()
            .enumerate()
            .map(|(c, contour)| {
                let order: Vec<usize> = if forward {
                    (0..contour.points.len()).collect()
                } else {
                    (0..contour.points.len()).rev().collect()
                };
                order
                    .into_iter()
                    .map(|k| (station_edge(station, c, k), forward))
                    .collect()
            })
            .collect();
        let outer = loops.remove(0);
        faces.push(Face {
            surface: Surface::Plane {
                origin: frame.origin,
                normal: outward,
                reference: frame.u,
            },
            same_sense: true,
            outer,
            holes: loops,
        });
    }
    Ok(Solid {
        name,
        part,
        vertices,
        edges,
        faces,
    })
}

/// The surface that side `k` of a contour sweeps along a piece of path.
fn side_surface(
    name: &str,
    piece: Piece,
    frame: Frame,
    contour: &Contour,
    k: usize,
    outward: Vec3,
) -> Result<Surface> {
    let a = contour.points[k];
    let b = contour.points[(k + 1) % contour.points.len()];
    Ok(match (piece, contour.sides[k]) {
        (Piece::Line(_), Side::Line) => Surface::Plane {
            origin: frame.at(a),
            normal: outward,
            reference: unit(frame.direction([b[0] - a[0], b[1] - a[1]])),
        },
        (Piece::Line(_), Side::Arc { center, radius, .. }) => Surface::Cylinder {
            origin: frame.at(center),
            axis: frame.t,
            reference: frame.u,
            radius,
        },
        (Piece::Arc { center, axis, .. }, Side::Line) => {
            let along = unit(frame.direction([b[0] - a[0], b[1] - a[1]]));
            let start = frame.at(a);
            let across = dot(along, axis);
            if across.abs() > 1.0 - 1e-9 {
                let foot = on_axis(start, center, axis);
                let radial = sub(start, foot);
                Surface::Cylinder {
                    origin: foot,
                    axis,
                    reference: unit(radial),
                    radius: norm(radial),
                }
            } else if across.abs() < 1e-9 {
                Surface::Plane {
                    origin: start,
                    normal: if dot(outward, axis) > 0.0 {
                        axis
                    } else {
                        scale(axis, -1.0)
                    },
                    reference: along,
                }
            } else {
                return Err(Error::Unsupported(format!(
                    "{name}: a straight side that is neither along nor across a bend axis"
                )));
            }
        }
        (
            Piece::Arc { center, axis, .. },
            Side::Arc {
                center: c, radius, ..
            },
        ) => {
            let middle = frame.at(c);
            let foot = on_axis(middle, center, axis);
            let w = sub(middle, foot);
            let major = norm(w);
            if major <= radius * (1.0 + 1e-6) {
                return Err(Error::Input(format!(
                    "{name}: a bend radius must exceed the tube radius"
                )));
            }
            Surface::Torus {
                center: foot,
                axis,
                reference: scale(w, 1.0 / major),
                major,
                minor: radius,
            }
        }
    })
}

// Coils.

/// What the coil export draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoilSolidsOptions {
    /// Return bends between the passes of each circuit.
    pub return_bends: bool,
    /// How far round tubes reach past the fin pack at each end (m). `None`
    /// takes one and a half outside diameters.
    pub tube_extension_m: Option<f64>,
}

impl Default for CoilSolidsOptions {
    fn default() -> Self {
        Self {
            return_bends: true,
            tube_extension_m: None,
        }
    }
}

/// Two round tubes, return bends or Y-joint bodies that run through each
/// other.
#[derive(Debug, Clone, PartialEq)]
pub struct Clash {
    /// The names of the two solids.
    pub parts: [String; 2],
    /// Their circuits in one layout, counted from 1. `None` between two
    /// segments, and without a circuit layout.
    pub circuits: Option<(usize, usize)>,
    /// How far they overlap (m), counted up to an outside radius.
    pub depth_m: f64,
}

/// The coil's solids, the return bends that were left out because two passes
/// in a row run the same way along the tubes, and the solids that run through
/// each other. Fin packs and flat tubes are not compared.
#[derive(Debug, Clone)]
pub struct CoilSolids {
    pub solids: Vec<Solid>,
    pub skipped_bends: usize,
    pub clashes: Vec<Clash>,
}

impl CoilSolids {
    pub fn count(&self, part: Part) -> usize {
        self.solids.iter().filter(|s| s.part == part).count()
    }
}

/// Builds the solids of a coil, both segments of a two-segment coil placed
/// as the project places them. A flat core starts at the origin: `x` along
/// the tubes, `y` up and `z` downstream with the air. A bent core starts with
/// its mid-depth line at the origin, along `x`, and bends toward `+z`.
pub fn coil_solids(project: &Project, options: CoilSolidsOptions) -> Result<CoilSolids> {
    if let Some(extension) = options.tube_extension_m
        && !(extension.is_finite() && extension >= 0.0)
    {
        return Err(Error::Input(
            "the tube extension must be zero or more".into(),
        ));
    }
    let Some(second) = project
        .second_segment
        .as_ref()
        .filter(|_| project.segment_count() > 1)
    else {
        let drawn = segment_solids(project, options, "")?;
        return Ok(CoilSolids {
            clashes: clashes(&drawn.routes),
            solids: drawn.solids,
            skipped_bends: drawn.skipped_bends,
        });
    };
    let segments = [project.segment_project(0)?, project.segment_project(1)?];
    let mut sizes = [[0.0; 3]; 2];
    for (size, segment) in sizes.iter_mut().zip(&segments) {
        let s = segment.coil_size()?;
        *size = [s.length_m, s.height_m, s.depth_m];
    }
    let mut all = CoilSolids {
        solids: Vec::new(),
        skipped_bends: 0,
        clashes: Vec::new(),
    };
    let mut routes: Vec<Vec<Route>> = Vec::with_capacity(2);
    for (index, segment) in segments.iter().enumerate() {
        let prefix = format!("Segment {} ", index + 1);
        let mut part = segment_solids(segment, options, &prefix)?;
        let (rotation, shift) = segment_placement(project, second.placement, index, sizes)?;
        for solid in &mut part.solids {
            solid.transform(rotation, shift);
        }
        for route in &mut part.routes {
            route.transform(rotation, shift);
        }
        all.solids.append(&mut part.solids);
        all.skipped_bends += part.skipped_bends;
        all.clashes.append(&mut clashes(&part.routes));
        routes.push(part.routes);
    }
    all.clashes
        .append(&mut clashes_between(&routes[0], &routes[1]));
    Ok(all)
}

/// What one segment is drawn as: its solids, and the centrelines of those
/// that are round tubes.
struct Drawn {
    solids: Vec<Solid>,
    routes: Vec<Route>,
    skipped_bends: usize,
}

const IDENTITY: [Vec3; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// Where a segment stands: the images of its axes and its shift. These are
/// the placements of the app's segment drawing, made solid. The first slab of
/// a V is the second turned half a turn about the vertical, as two equal
/// slabs are built.
fn segment_placement(
    project: &Project,
    placement: SegmentPlacement,
    index: usize,
    sizes: [[f64; 3]; 2],
) -> Result<([Vec3; 3], Vec3)> {
    let [length, height, depth] = sizes[0];
    let first = index == 0;
    Ok(match placement {
        SegmentPlacement::SideBySide { gap_m } if !first => {
            (IDENTITY, [length + gap_m.0, 0.0, 0.0])
        }
        SegmentPlacement::Stacked { gap_m } if !first => (IDENTITY, [0.0, height + gap_m.0, 0.0]),
        SegmentPlacement::SideBySide { .. } | SegmentPlacement::Stacked { .. } => {
            (IDENTITY, [0.0; 3])
        }
        SegmentPlacement::V {
            included_angle_rad,
            apex_gap_m,
        } => {
            let (sin, cos) = (0.5 * included_angle_rad).sin_cos();
            let gap = 0.5 * apex_gap_m.0;
            // The second slab rises from its lower edge and leans outward.
            let up = [0.0, cos, sin];
            let out = [0.0, -sin, cos];
            if first {
                let half_turn = |d: Vec3| [-d[0], d[1], -d[2]];
                (
                    [half_turn(IDENTITY[0]), half_turn(up), half_turn(out)],
                    [length, 0.0, -gap],
                )
            } else {
                ([IDENTITY[0], up, out], [0.0, 0.0, gap])
            }
        }
        SegmentPlacement::Facing { .. } if !first => (IDENTITY, [0.0; 3]),
        SegmentPlacement::Facing { gap_m } => {
            let shape = project.coil_shape.as_ref().ok_or_else(|| {
                Error::Input("segments that face each other must be bent coils".into())
            })?;
            let turn = -FRAC_PI_2 * shape.bends.len() as f64;
            let (sin, cos) = turn.sin_cos();
            let ([x, z], _) = shape.plan_position(depth, length);
            let end = [cos * x - sin * z, sin * x + cos * z];
            (
                [[cos, 0.0, sin], IDENTITY[1], [-sin, 0.0, cos]],
                [-gap_m.0 - end[0], 0.0, -end[1]],
            )
        }
    })
}

/// The path of a core of developed length and depth, as far as `end`: its first
/// frame, its pieces, and whether the cross-section's `v` runs against the air.
///
/// The cross-section has `u` up and `v` across the core. A bent core's `v`
/// points to the inside of the bends, and its air enters on the outside
/// unless the shape says otherwise.
fn core_path(
    project: &Project,
    [length, depth]: [f64; 2],
    end: f64,
) -> Result<(Frame, Vec<Piece>, bool)> {
    let flat = Frame {
        origin: [0.0; 3],
        t: IDENTITY[0],
        u: IDENTITY[1],
        v: IDENTITY[2],
    };
    let Some(shape) = project.coil_shape.as_ref() else {
        return Ok((flat, vec![Piece::Line(end)], false));
    };
    shape.validate(length, depth)?;
    let start = Frame {
        origin: [0.0, 0.0, -0.5 * depth],
        ..flat
    };
    let mut pieces = Vec::with_capacity(2 * shape.bends.len() + 1);
    let mut frame = start;
    let mut at = 0.0;
    let mut push = |piece: Piece, frame: &mut Frame| {
        *frame = frame.advance(piece, 1.0);
        pieces.push(piece);
    };
    for bend in &shape.bends {
        let left = end - bend.start_m.0;
        if left < 1e-9 {
            break;
        }
        let straight = bend.start_m.0 - at;
        if straight > 1e-12 {
            push(Piece::Line(straight), &mut frame);
        }
        let radius = CoilShape::mid_radius_m(bend, depth);
        let arc = CoilShape::arc_m(bend, depth);
        // A shorter tube row may end within the bend.
        let share = if left > arc - 1e-9 { 1.0 } else { left / arc };
        let turn = Piece::Arc {
            center: add(frame.origin, scale(frame.v, 0.5 * depth + radius)),
            axis: cross(frame.t, frame.v),
            angle: bend.angle_rad * share,
        };
        push(turn, &mut frame);
        at = bend.start_m.0 + arc * share;
    }
    if end - at > 1e-12 {
        push(Piece::Line(end - at), &mut frame);
    }
    Ok((start, pieces, shape.air_inlet == AirInletSide::Inside))
}

fn segment_solids(project: &Project, options: CoilSolidsOptions, prefix: &str) -> Result<Drawn> {
    if project.setup.model.is_microchannel() {
        flat_tube_solids(project, prefix)
    } else {
        round_tube_solids(project, options, prefix)
    }
}

/// A pass of a circuit: the tube and whether it runs toward `x = 0`.
#[derive(Debug, Clone, Copy)]
struct Step {
    row: u32,
    position: u32,
    reverse: bool,
}

/// The passes joined by return bends, in order, with their circuit counted
/// from 1. A Y-joint breaks its circuit into path 1, path 2 and the joined
/// passes; the joint itself is drawn by `y_joint`.
fn chains(project: &Project) -> Vec<(Option<usize>, Vec<Step>)> {
    let step = |p: &crate::circuit::TubePass| Step {
        row: p.row,
        position: p.position,
        reverse: p.reverse_axial,
    };
    if let Some(layout) = &project.circuit_layout {
        let mut chains = Vec::new();
        for (index, circuit) in layout.branches.iter().enumerate() {
            let number = Some(index + 1);
            let at = circuit.tee().unwrap_or(circuit.passes.len());
            let (path, joined) = circuit.passes.split_at(at.min(circuit.passes.len()));
            chains.push((number, path.iter().map(step).collect()));
            if !joined.is_empty() {
                chains.push((number, joined.iter().map(step).collect()));
            }
            if let Some(second) = &circuit.second_inlet {
                chains.push((number, second.passes.iter().map(step).collect()));
            }
        }
        return chains;
    }
    let g = &project.geometry;
    let mut serial: Vec<(u64, Step)> = (0..g.rows)
        .flat_map(|row| (0..g.tubes_per_row).map(move |position| (row, position)))
        .map(|(row, position)| {
            let pass = serial_round_assignment(g, crate::scene::TubeId { row, position });
            let sequence = pass.sequence.unwrap_or_default();
            (
                sequence,
                Step {
                    row,
                    position,
                    reverse: pass.reverse,
                },
            )
        })
        .collect();
    serial.sort_by_key(|(sequence, _)| *sequence);
    vec![(None, serial.into_iter().map(|(_, step)| step).collect())]
}

fn round_tube_solids(project: &Project, options: CoilSolidsOptions, prefix: &str) -> Result<Drawn> {
    let g = &project.geometry;
    let derived = project.derive_geometry()?;
    let (length, depth) = project.face_extent()?;
    let height = derived.height_m;
    let plan = project.row_plan()?;
    let row_path = |row: u32| core_path(project, [length, depth], plan.end_m(row));
    let (start, _, against_air) = row_path(0)?;
    let (outer, inner) = (0.5 * g.outside_diameter_m.0, 0.5 * g.inside_diameter_m.0);
    if !(inner > 0.0 && inner < outer) {
        return Err(Error::Input(
            "the tube inside diameter must be above zero and below the outside diameter".into(),
        ));
    }
    let across = |z: f64| if against_air { depth - z } else { z };
    let tubes: Vec<(u32, u32, [f64; 2])> = (0..g.rows)
        .flat_map(|row| (0..g.tubes_per_row).map(move |position| (row, position)))
        .map(|(row, position)| {
            let [y, z] = g.tube_center_yz(row, position);
            (row, position, [y, across(z)])
        })
        .collect();
    let mut solids = Vec::with_capacity(2 * tubes.len() + 1);
    if g.fin.is_some() {
        let margin = 1e-6;
        for (first, last) in plan.blocks() {
            let faces = g.fin_depth_m(first, last).map(across);
            let [near, far] = [faces[0].min(faces[1]), faces[0].max(faces[1])];
            let held = || {
                tubes
                    .iter()
                    .filter(|(row, ..)| (first..=last).contains(row))
            };
            if let Some((row, position, _)) = held().find(|(_, _, c)| {
                c[0] - outer < margin
                    || c[0] + outer > height - margin
                    || c[1] - outer < near + margin
                    || c[1] + outer > far - margin
            }) {
                return Err(Error::Input(format!(
                    "{prefix}tube row {} position {} reaches the edge of the fin pack, so the fin pack cannot be drawn around it",
                    row + 1,
                    position + 1
                )));
            }
            let mut contours = vec![Contour::rectangle([0.0, near], [height, far], false)];
            contours.extend(held().map(|(_, _, c)| Contour::circle(*c, outer, true)));
            let rows = if last + 1 - first == g.rows {
                String::new()
            } else if first == last {
                format!(" row {}", first + 1)
            } else {
                format!(" rows {} to {}", first + 1, last + 1)
            };
            solids.push(sweep(
                format!("{prefix}Fin pack{rows}"),
                Part::FinPack,
                &Profile { contours },
                start,
                &row_path(first)?.1,
            )?);
        }
    }

    let extension = options
        .tube_extension_m
        .unwrap_or(1.5 * g.outside_diameter_m.0);
    let tube_start = Frame {
        origin: sub(start.origin, scale(start.t, extension)),
        ..start
    };
    // The path of each row's tubes and the frame at its end.
    let mut rows = Vec::with_capacity(g.rows as usize);
    for row in 0..g.rows {
        let mut path = row_path(row)?.1;
        if extension > 0.0 {
            path.insert(0, Piece::Line(extension));
            path.push(Piece::Line(extension));
        }
        let end = path.iter().fold(tube_start, |f, p| f.advance(*p, 1.0));
        rows.push((path, end));
    }
    let mut routes = Vec::with_capacity(2 * tubes.len());
    for (row, position, c) in &tubes {
        let profile = Profile {
            contours: vec![
                Contour::circle(*c, outer, false),
                Contour::circle(*c, inner, true),
            ],
        };
        let name = format!("{prefix}Tube row {} position {}", row + 1, position + 1);
        let path = &rows[*row as usize].0;
        routes.push(Route::new(
            name.clone(),
            Body::Tube,
            None,
            outer,
            Frame {
                origin: tube_start.at(*c),
                ..tube_start
            },
            path,
        ));
        solids.push(sweep(name, Part::Tube, &profile, tube_start, path)?);
    }

    let mut skipped_bends = 0;
    if options.return_bends {
        project.validate_serial_rows(&plan)?;
        let centre = |row: u32, position: u32| {
            tubes
                .iter()
                .find(|(r, p, _)| *r == row && *p == position)
                .map(|(_, _, c)| *c)
        };
        let annulus = Profile {
            contours: vec![
                Contour::circle([0.0; 2], outer, false),
                Contour::circle([0.0; 2], inner, true),
            ],
        };
        // The bodies outside the core.
        let mut bodies: Vec<Route> = Vec::with_capacity(tubes.len());
        for (circuit, chain) in chains(project) {
            for pair in chain.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let (Some(from), Some(to)) = (centre(a.row, a.position), centre(b.row, b.position))
                else {
                    continue;
                };
                if a.reverse == b.reverse {
                    skipped_bends += 1;
                    continue;
                }
                // A pass toward x = 0 leaves the core at its start.
                let (frame, out) = if a.reverse {
                    (tube_start, scale(tube_start.t, -1.0))
                } else {
                    let tube_end = rows[a.row as usize].1;
                    (tube_end, tube_end.t)
                };
                let (p, q) = (frame.at(from), frame.at(to));
                let middle = scale(add(p, q), 0.5);
                let span = sub(q, p);
                let u = unit(sub(p, middle));
                bodies.push(Route::new(
                    format!(
                        "{prefix}Return bend {}, row {} position {} to row {} position {}",
                        bodies.len() + 1,
                        a.row + 1,
                        a.position + 1,
                        b.row + 1,
                        b.position + 1
                    ),
                    Body::Bend,
                    circuit,
                    outer,
                    Frame {
                        origin: p,
                        t: out,
                        u,
                        v: cross(out, u),
                    },
                    &[Piece::Arc {
                        center: middle,
                        axis: unit(cross(out, span)),
                        angle: PI,
                    }],
                ));
            }
        }
        let ends = HeaderEnds {
            frame: tube_start,
            out: scale(tube_start.t, -1.0),
            outer,
        };
        for (index, circuit) in project
            .circuit_layout
            .iter()
            .flat_map(|l| l.branches.iter().enumerate())
        {
            let at_tube = |pass: Option<&crate::circuit::TubePass>| {
                pass.and_then(|p| centre(p.row, p.position))
                    .map(|c| ends.frame.at(c))
            };
            let Some(second) = &circuit.second_inlet else {
                continue;
            };
            let at = second.joins_at_pass;
            let (Some(a), Some(b)) = (
                at_tube(at.checked_sub(1).and_then(|i| circuit.passes.get(i))),
                at_tube(second.passes.last()),
            ) else {
                continue;
            };
            // The largest return bend of the circuit at the header end: an
            // outlet joint is drawn beyond it.
            let header_bend = |passes: &[crate::circuit::TubePass]| {
                passes
                    .windows(2)
                    .filter(|w| w[0].reverse_axial && !w[1].reverse_axial)
                    .filter_map(|w| {
                        Some(0.5 * norm(sub(at_tube(Some(&w[0]))?, at_tube(Some(&w[1]))?)))
                    })
                    .fold(0.0, f64::max)
            };
            let joint = Joint {
                name: format!("{prefix}Y-joint, circuit {}", index + 1),
                circuit: index + 1,
                paths: [a, b],
                joined: at_tube(circuit.passes.get(at)),
                bend: header_bend(&circuit.passes).max(header_bend(&second.passes)),
                stub: extension,
            };
            let drawn = y_joint(&ends, &joint, &bodies)?;
            bodies.extend(drawn);
        }
        for body in &bodies {
            solids.push(body.solid(&annulus)?);
        }
        routes.append(&mut bodies);
    }
    Ok(Drawn {
        solids,
        routes,
        skipped_bends,
    })
}

/// Where tubes leave the core at the header end: the start frame of the
/// tubes, the outward direction and the tube outside radius.
struct HeaderEnds {
    frame: Frame,
    out: Vec3,
    outer: f64,
}

/// A frame at a tube end at the header end, pointing outward.
fn outward(ends: &HeaderEnds, point: Vec3) -> Frame {
    Frame {
        origin: point,
        t: ends.out,
        u: ends.frame.u,
        v: cross(ends.out, ends.frame.u),
    }
}

/// A Y-joint to draw at the header end.
struct Joint {
    name: String,
    /// Counted from 1.
    circuit: usize,
    /// Where the last tubes of the two paths end.
    paths: [Vec3; 2],
    /// Where the first joined tube starts, for a joint after a middle row.
    joined: Option<Vec3>,
    /// Radius of the circuit's largest return bend at the header end.
    bend: f64,
    /// Least length of an outlet joint's stem.
    stub: f64,
}

/// The heights above the tube ends to try for a body that must pass over
/// others: `least`, and `over` above each of the `tops` that is higher.
fn heights(least: f64, over: f64, tops: &[f64]) -> Vec<f64> {
    let mut heights: Vec<f64> = tops
        .iter()
        .map(|top| top + over)
        .filter(|height| *height > least + 1e-6)
        .collect();
    heights.push(least);
    heights.sort_by(f64::total_cmp);
    heights.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    heights
}

/// The bodies of a Y-joint at the header end, each a tube of the coil's
/// section, clear of the `others` there where they can be.
///
/// The Y fitting sits on the two paths' tubes: from each, a branch runs out
/// by a lead and turns twice through equal and opposite arcs to the point
/// halfway between them, arriving along the tube axis, where both meet the
/// fitting's straight stem. The branches overlap each other before they
/// meet, as the bores of a fitting merge, and end on the stem's start
/// section.
///
/// After a middle row the lead is half an outside radius and the stem 1.5
/// outside radii long. A connecting tube runs on from its end: outward, over
/// an elbow of 1.5 outside radii (less for close tubes) to across, straight
/// across, over a second elbow to the tube sheet and straight down into the
/// joined tube. It starts on the stem's end section.
///
/// At the outlet the lead clears the circuit's return bends, whose outside
/// reaches `bend` plus an outside radius from the tube ends, by one more
/// outside radius, and the stem runs on outward by `stub` toward the outlet
/// header.
///
/// Where the fitting would come within a quarter of an outside radius of
/// another body, its lead grows until it passes over that body, and so does
/// the height of the connecting tube.
fn y_joint(ends: &HeaderEnds, joint: &Joint, others: &[Route]) -> Result<Vec<Route>> {
    let (out, ro, name) = (ends.out, ends.outer, &joint.name);
    let [a, b] = joint.paths;
    let route = |body: Body, what: &str, start: Frame, pieces: &[Piece]| {
        Route::new(
            format!("{name}, {what}"),
            body,
            Some(joint.circuit),
            ro,
            start,
            pieces,
        )
    };
    // Equal and opposite arcs of radius r through angle θ move a path
    // sideways by 2r(1 − cos θ) and outward by 2r sin θ.
    let half = 0.5 * norm(sub(b, a));
    if half < ro {
        return Err(Error::Input(format!(
            "{name}: the two paths' tubes are too close for a Y-joint to be drawn"
        )));
    }
    let r = (0.5 * half).max(1.5 * ro);
    let theta = (1.0 - half / (2.0 * r)).clamp(-1.0, 1.0).acos();
    let rise = 2.0 * r * theta.sin();
    let middle = scale(add(a, b), 0.5);
    let (stem, stem_name) = match joint.joined {
        Some(_) => (1.5 * ro, "stem"),
        None => (joint.stub.max(2.0 * ro), "outlet stem"),
    };
    let fitting = |lead: f64| -> Result<Vec<Route>> {
        let meet = add(middle, scale(out, lead + rise));
        let mut bodies = Vec::with_capacity(4);
        for (k, (from, to)) in [(a, b), (b, a)].into_iter().enumerate() {
            let side = unit(sub(to, from));
            let start = outward(ends, from);
            let led = add(from, scale(out, lead));
            let first = Piece::Arc {
                center: add(led, scale(side, r)),
                axis: unit(cross(out, side)),
                angle: theta,
            };
            let bent = start.advance(Piece::Line(lead), 1.0).advance(first, 1.0);
            // Back toward the tube axis. Between tubes three diameters apart
            // or more the first arc is a quarter turn, square to `side`.
            let back = unit(off_axis(out, bent.t));
            let second = Piece::Arc {
                center: add(bent.origin, scale(back, r)),
                axis: unit(cross(bent.t, back)),
                angle: theta,
            };
            let branch = route(
                Body::Branch(joint.circuit),
                &format!("branch {}", k + 1),
                start,
                &[Piece::Line(lead), first, second],
            );
            if norm(sub(branch.end(), meet)) > 1e-9 * (1.0 + half) {
                return Err(Error::Numerical(format!(
                    "{name}: branch {} of the Y-joint does not reach the stem",
                    k + 1
                )));
            }
            bodies.push(branch);
        }
        bodies.push(route(
            Body::Stem(joint.circuit),
            stem_name,
            outward(ends, meet),
            &[Piece::Line(stem)],
        ));
        Ok(bodies)
    };
    let clearance = 0.25 * ro;
    let tops: Vec<f64> = others.iter().map(|other| other.top(middle, out)).collect();
    let mut near: Vec<&Route> = others.iter().collect();
    let least = match joint.joined {
        Some(_) => 0.5 * ro,
        None => joint.bend + 2.0 * ro,
    };
    let (lead, mut bodies) = lowest_clear(&heights(least, ro, &tops), &near, clearance, fitting)?;
    let Some(j) = joint.joined else {
        return Ok(bodies);
    };
    // The connecting tube from the stem's end to the joined tube, in the
    // plane of the tube axis and the line across to the joined tube.
    let span = sub(j, middle);
    let distance = norm(span);
    let radius = (1.5 * ro).min(0.5 * distance);
    if radius < 1.05 * ro {
        return Err(Error::Input(format!(
            "{name}: the joined tube is too close to the Y fitting for the connecting tube to be drawn"
        )));
    }
    let axis = unit(cross(out, unit(span)));
    let height = lead + rise + stem;
    let from = outward(ends, add(middle, scale(out, height)));
    let connecting = |top: f64| -> Result<Vec<Route>> {
        let across = distance - 2.0 * radius;
        let mut path = Vec::with_capacity(5);
        let mut frame = from;
        let mut push = |piece: Piece, frame: &mut Frame| {
            *frame = frame.advance(piece, 1.0);
            path.push(piece);
        };
        let turn = |frame: &Frame| Piece::Arc {
            center: add(frame.origin, scale(cross(axis, frame.t), radius)),
            axis,
            angle: 0.5 * PI,
        };
        if top - radius - height > 1e-9 {
            push(Piece::Line(top - radius - height), &mut frame);
        }
        push(turn(&frame), &mut frame);
        if across > 1e-9 {
            push(Piece::Line(across), &mut frame);
        }
        push(turn(&frame), &mut frame);
        push(Piece::Line(top - radius), &mut frame);
        if norm(sub(frame.origin, j)) > 1e-9 * (1.0 + distance + top) {
            return Err(Error::Numerical(format!(
                "{name}: the connecting tube does not reach the joined tube"
            )));
        }
        Ok(vec![route(
            Body::Connecting(joint.circuit),
            "connecting tube",
            from,
            &path,
        )])
    };
    near.extend(&bodies[..2]);
    let tops = heights(height + radius, 2.0 * ro, &tops);
    let (_, tube) = lowest_clear(&tops, &near, clearance, connecting)?;
    bodies.extend(tube);
    Ok(bodies)
}

fn flat_tube_solids(project: &Project, prefix: &str) -> Result<Drawn> {
    let core = project.active_microchannel()?;
    let derived = core.derive()?;
    let tube = &core.tube;
    let (length, depth) = (tube.length_m.0, tube.width_m.0);
    let (thickness, pitch) = (tube.height_m.0, core.transverse_pitch_m.0);
    let face = derived.face_height_m;
    let (start, pieces, _) = core_path(project, [length, depth], length)?;
    let centre = |k: u32| {
        if derived.louver.is_some() {
            (0.5 * thickness) + f64::from(k) * pitch
        } else {
            (f64::from(k) + 0.5) * pitch
        }
    };
    let bar = |low: f64, high: f64| Profile {
        contours: vec![Contour::rectangle([low, 0.0], [high, depth], false)],
    };
    let mut solids = Vec::new();
    // The gaps between flat tubes hold fins even when the airside is entered
    // as data without fin geometry.
    let mut below = 0.0;
    for k in 0..core.tube_count {
        let (bottom, top) = (centre(k) - 0.5 * thickness, centre(k) + 0.5 * thickness);
        if bottom - below > 1e-6 {
            solids.push(sweep(
                format!("{prefix}Fin layer {}", k + 1),
                Part::FinPack,
                &bar(below, bottom),
                start,
                &pieces,
            )?);
        }
        solids.push(sweep(
            format!("{prefix}Flat tube {}", k + 1),
            Part::Tube,
            &bar(bottom, top),
            start,
            &pieces,
        )?);
        below = top;
    }
    if face - below > 1e-6 {
        solids.push(sweep(
            format!("{prefix}Fin layer {}", core.tube_count + 1),
            Part::FinPack,
            &bar(below, face),
            start,
            &pieces,
        )?);
    }
    Ok(Drawn {
        solids,
        routes: Vec::new(),
        skipped_bends: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        segments::{SecondSegment, SegmentPlacement},
        shape::ShapePreset,
        units::LengthM,
    };

    fn checked(solids: &CoilSolids) {
        for solid in &solids.solids {
            let genus = solid
                .check()
                .unwrap_or_else(|e| panic!("{}: {e}", solid.name));
            let expected = match solid.part {
                Part::Tube | Part::ReturnBend | Part::YJoint if genus == 0 => 0,
                Part::Tube | Part::ReturnBend | Part::YJoint => 1,
                Part::FinPack => genus,
            };
            assert_eq!(genus, expected, "{}", solid.name);
        }
    }

    #[test]
    fn analytical_flat_coil_is_one_fin_pack_with_whole_tubes_and_bends() {
        let project = Project::illustrative();
        let g = &project.geometry;
        let solids = coil_solids(&project, CoilSolidsOptions::default()).unwrap();
        checked(&solids);
        let tubes = (g.rows * g.tubes_per_row) as usize;
        assert_eq!(solids.count(Part::FinPack), 1);
        assert_eq!(solids.count(Part::Tube), tubes);
        // A serial coil joins every tube to the next.
        assert_eq!(solids.count(Part::ReturnBend), tubes - 1);
        assert_eq!(solids.skipped_bends, 0);
        let pack = &solids.solids[0];
        // One bore per tube: genus equals the tube count.
        assert_eq!(pack.check().unwrap(), tubes);
        // Planar ends, four planar sides and two half cylinders per bore.
        assert_eq!(pack.faces.len(), 2 + 4 + 2 * tubes);
        let none = coil_solids(
            &project,
            CoilSolidsOptions {
                return_bends: false,
                tube_extension_m: Some(0.0),
            },
        )
        .unwrap();
        assert_eq!(none.count(Part::ReturnBend), 0);
        // Without extension a tube ends in the fin pack's end planes.
        let tube = &none.solids[1];
        let xs: Vec<f64> = tube.vertices.iter().map(|v| v[0]).collect();
        let (min, max) = xs
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(*x), b.max(*x)));
        assert!(min.abs() < 1e-12 && (max - g.finned_length_m.0).abs() < 1e-12);
    }

    #[test]
    fn analytical_y_joints_are_drawn_after_a_middle_row_and_at_the_outlet() {
        use crate::circuit::{CircuitLayout, YJoin};
        let mut project = Project::illustrative();
        let mut layout = CircuitLayout::parallel(&project.geometry, 4).unwrap();
        layout.reverse_flow();
        for (at, bends) in [(YJoin::AfterRow(1), 18), (YJoin::Outlet, 20)] {
            let mut joined = layout.clone();
            joined.join_pairs(&project.geometry, at).unwrap();
            if at != YJoin::Outlet {
                // Generated joints join neighbouring tubes of one row.
                for circuit in &joined.branches {
                    let tee = circuit.tee().unwrap();
                    let (a, b) = (
                        circuit.passes[tee - 1],
                        *circuit
                            .second_inlet
                            .as_ref()
                            .unwrap()
                            .passes
                            .last()
                            .unwrap(),
                    );
                    assert_eq!(a.row, b.row, "{circuit:?}");
                    assert_eq!(a.position.abs_diff(b.position), 1, "{circuit:?}");
                }
            }
            project.circuit_layout = Some(joined);
            let solids = coil_solids(&project, CoilSolidsOptions::default()).unwrap();
            checked(&solids);
            // Each joint is two branches and a stem, and after a middle row
            // a connecting tube; the paths keep their own bends and the joint
            // replaces the bends into the joined tube.
            let bodies = if at == YJoin::Outlet { 6 } else { 8 };
            assert_eq!(solids.count(Part::YJoint), bodies, "{at:?}");
            assert_eq!(solids.count(Part::ReturnBend), bends, "{at:?}");
            let ends = |name: &str| -> Vec<Vec3> {
                solids
                    .solids
                    .iter()
                    .find(|s| s.name == name)
                    .unwrap_or_else(|| panic!("{name}"))
                    .vertices
                    .clone()
            };
            let outer = 0.5 * project.geometry.outside_diameter_m.0;
            let stem = if at == YJoin::Outlet {
                "outlet stem"
            } else {
                "stem"
            };
            let stem = ends(&format!("Y-joint, circuit 1, {stem}"));
            // The stem runs along x; each of its end sections is a plane of
            // its vertices around the section's centre.
            let mut planes: Vec<f64> = Vec::new();
            for v in &stem {
                if !planes.iter().any(|x| (x - v[0]).abs() < 1e-9) {
                    planes.push(v[0]);
                }
            }
            assert_eq!(planes.len(), 2, "{at:?}");
            // Both branches meet the stem where it starts, and after a
            // middle row the connecting tube starts where the stem ends:
            // their end vertices lie on its outside circle, with no gap.
            let mut meeting = vec!["branch 1", "branch 2"];
            if at != YJoin::Outlet {
                meeting.push("connecting tube");
            }
            for branch in meeting {
                let branch = ends(&format!("Y-joint, circuit 1, {branch}"));
                let on_stem = planes.iter().any(|x| {
                    let section: Vec<Vec3> = stem
                        .iter()
                        .filter(|v| (v[0] - x).abs() < 1e-9)
                        .copied()
                        .collect();
                    let centre = scale(
                        section.iter().fold([0.0; 3], |s, v| add(s, *v)),
                        1.0 / section.len() as f64,
                    );
                    branch
                        .iter()
                        .filter(|v| (norm(sub(**v, centre)) - outer).abs() < 1e-9)
                        .count()
                        >= 2
                });
                assert!(
                    on_stem,
                    "{at:?}: branch {branch:?} does not end on the stem"
                );
            }
        }
        // Without return bends no joints are drawn either.
        let none = coil_solids(
            &project,
            CoilSolidsOptions {
                return_bends: false,
                tube_extension_m: None,
            },
        )
        .unwrap();
        assert_eq!(none.count(Part::YJoint), 0);
    }

    /// The illustrative coil with other tubes: outside and inside diameter,
    /// transverse and longitudinal pitch (mm).
    fn coil(size: [f64; 4], rows: u32, tubes_per_row: u32) -> Project {
        let mut project = Project::illustrative();
        let g = &mut project.geometry;
        g.outside_diameter_m = LengthM(size[0] / 1e3);
        g.inside_diameter_m = LengthM(size[1] / 1e3);
        g.transverse_pitch_m = LengthM(size[2] / 1e3);
        g.longitudinal_pitch_m = LengthM(size[3] / 1e3);
        (g.rows, g.tubes_per_row) = (rows, tubes_per_row);
        project
    }

    const TUBES: [[f64; 4]; 2] = [[9.52, 8.52, 25.4, 22.0], [7.0, 6.4, 21.0, 12.7]];

    #[test]
    fn analytical_generated_y_joints_run_through_no_other_part() {
        use crate::circuit::{CircuitLayout, CoilEnd, Subcooling, SubcoolingRow, YJoin};
        for size in TUBES {
            for (rows, tubes) in [(1, 8), (2, 12), (3, 8), (4, 12)] {
                for count in [2, 3, tubes as usize / 2] {
                    for (against, subcooling) in [(false, 0), (true, 0), (true, 2)] {
                        for after in 0..rows {
                            let mut project = coil(size, rows, tubes);
                            let g = &project.geometry;
                            let mut layout = CircuitLayout::parallel(g, count).unwrap();
                            if subcooling > 0 {
                                // Subcooling circuits need a second row.
                                if rows == 1 {
                                    continue;
                                }
                                let spec = Subcooling {
                                    circuits: subcooling,
                                    row: SubcoolingRow::AirInlet,
                                    end: CoilEnd::Bottom,
                                };
                                layout.reserve_subcooling(g, spec).unwrap();
                            }
                            if against {
                                layout.reverse_flow();
                            }
                            // A joint after the last row is one at the outlet.
                            let at = if after + 1 == rows {
                                YJoin::Outlet
                            } else {
                                YJoin::AfterRow(after)
                            };
                            layout.join_pairs_or_at_outlet(g, at).unwrap();
                            let tag = format!("{size:?} {rows}x{tubes}, {count}, {at:?}");
                            project.circuit_layout = Some(layout);
                            let solids =
                                coil_solids(&project, CoilSolidsOptions::default()).unwrap();
                            checked(&solids);
                            assert!(solids.count(Part::YJoint) > 0, "{tag}");
                            assert_eq!(solids.clashes, [], "{tag}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn analytical_y_joints_of_distant_tubes_are_drawn() {
        // Circuit 1 joined at the outlet to the next one, the one after it
        // and so on, also beside subcooling circuits, which leave some of the
        // circuits in fewer rows than others. Between tubes three diameters or
        // more apart a branch turns a full quarter circle.
        use crate::circuit::{CircuitLayout, CoilEnd, Subcooling, SubcoolingRow, YJoin};
        for size in TUBES {
            for (rows, tubes, count) in [(2, 8, 2), (2, 8, 4), (3, 16, 8)] {
                for subcooling in 0..3 {
                    for end in [CoilEnd::Bottom, CoilEnd::Top] {
                        for against in [false, true] {
                            for other in 1..count {
                                let mut project = coil(size, rows, tubes);
                                let g = &project.geometry;
                                let mut layout = CircuitLayout::parallel(g, count).unwrap();
                                if subcooling > 0 {
                                    let spec = Subcooling {
                                        circuits: subcooling,
                                        row: SubcoolingRow::AirOutlet,
                                        end,
                                    };
                                    layout.reserve_subcooling(g, spec).unwrap();
                                }
                                if against {
                                    layout.reverse_flow();
                                }
                                layout.join_y(g, 0, other, YJoin::Outlet).unwrap();
                                project.circuit_layout = Some(layout);
                                let tag = format!(
                                    "{size:?} {rows}x{tubes}, {count} and {subcooling} at the \
                                     {end:?}, {against}, circuit {}",
                                    other + 1
                                );
                                let solids = coil_solids(&project, CoilSolidsOptions::default())
                                    .unwrap_or_else(|e| panic!("{tag}: {e}"));
                                checked(&solids);
                                assert_eq!(solids.count(Part::YJoint), 3, "{tag}");
                                assert_eq!(solids.clashes, [], "{tag}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn analytical_parts_that_run_through_each_other_are_listed() {
        // Path 2 enters each hairpin through its other leg: on two hairpins
        // of a row its U-joint spans over the tube that feeds the Y fitting.
        use crate::circuit::{CircuitLayout, YJoin};
        let mut project = coil(TUBES[0], 3, 8);
        let mut layout = CircuitLayout::parallel(&project.geometry, 2).unwrap();
        layout
            .join_y(&project.geometry, 0, 1, YJoin::Outlet)
            .unwrap();
        for hairpin in 0..6 {
            layout.branches[0].swap_hairpin_legs(true, 2 * hairpin);
        }
        layout.validate(&project.geometry).unwrap();
        project.circuit_layout = Some(layout.clone());
        let solids = coil_solids(&project, CoilSolidsOptions::default()).unwrap();
        checked(&solids);
        let clash = solids
            .clashes
            .iter()
            .find(|clash| clash.parts[1] == "Y-joint, circuit 1, branch 2")
            .unwrap_or_else(|| panic!("{:?}", solids.clashes));
        assert!(
            clash.parts[0].ends_with("row 3 position 5 to row 3 position 8"),
            "{clash:?}"
        );
        assert_eq!(clash.circuits, Some((1, 1)));
        assert!(clash.depth_m > 0.004, "{clash:?}");
        // Tidying turns the runs instead, and nothing meets.
        layout.tidy_circuit(&project.geometry, 0).unwrap();
        project.circuit_layout = Some(layout);
        let solids = coil_solids(&project, CoilSolidsOptions::default()).unwrap();
        assert_eq!(solids.clashes, []);
    }

    #[test]
    fn analytical_bent_coil_follows_its_bends_with_tori() {
        let mut project = Project::illustrative();
        project.geometry.finned_length_m = LengthM(1.2);
        let (length, depth) = project.face_extent().unwrap();
        project.coil_shape = Some(CoilShape::preset(
            ShapePreset::U,
            length,
            depth,
            0.05,
            AirInletSide::Outside,
        ));
        let solids = coil_solids(&project, CoilSolidsOptions::default()).unwrap();
        checked(&solids);
        let tori = solids.solids[1]
            .faces
            .iter()
            .filter(|f| matches!(f.surface, Surface::Torus { .. }))
            .count();
        // Two bends, each two half tori outside and two inside.
        assert_eq!(tori, 8);
        // The far end of a U faces back along -x.
        let end = solids.solids[0].faces.last().unwrap();
        let Surface::Plane { normal, .. } = end.surface else {
            panic!("end face")
        };
        assert!((normal[0] + 1.0).abs() < 1e-12, "{normal:?}");
        project.coil_shape.as_mut().unwrap().air_inlet = AirInletSide::Inside;
        checked(&coil_solids(&project, CoilSolidsOptions::default()).unwrap());
    }

    #[test]
    fn analytical_rows_of_different_length_have_their_own_fins_and_bends() {
        // Rows of the illustrative coil, 22 mm apart: a flat coil, one whose
        // last row ends within the second bend, and rows of one length around
        // two bends.
        let shaped = |lengths: [f64; 3], bent: bool| {
            let mut project = Project::illustrative();
            project.geometry.finned_length_m = LengthM(1.2);
            let (length, depth) = project.face_extent().unwrap();
            project.coil_shape = bent.then(|| {
                let side = AirInletSide::Outside;
                CoilShape::preset(ShapePreset::U, length, depth, 0.05, side)
            });
            project.geometry.row_lengths_m = Some(lengths.map(LengthM).to_vec());
            project.resolve_row_lengths().unwrap();
            project
        };
        let second = {
            let shape = shaped([1.2; 3], true).coil_shape.unwrap();
            let bend = &shape.bends[1];
            bend.start_m.0 + 0.3 * CoilShape::arc_m(bend, 0.066)
        };
        let flat = ["Fin pack rows 1 to 2", "Fin pack row 3"];
        let apart = ["Fin pack row 1", "Fin pack row 2", "Fin pack row 3"];
        for (lengths, bent, packs) in [
            ([1.2, 1.2, 0.7], false, &flat[..]),
            ([1.2, 1.2, second], true, &apart[..]),
            ([1.2, 1.2, 1.2], true, &apart[..]),
        ] {
            let project = shaped(lengths, bent);
            let (g, plan) = (&project.geometry, project.row_plan().unwrap());
            let depth = project.face_extent().unwrap().1;
            let options = CoilSolidsOptions {
                tube_extension_m: Some(0.0),
                ..CoilSolidsOptions::default()
            };
            let solids = coil_solids(&project, options).unwrap();
            checked(&solids);
            let named = solids.solids.iter().filter(|s| s.part == Part::FinPack);
            assert_eq!(named.map(|s| &s.name[..]).collect::<Vec<_>>(), packs);
            assert_eq!(solids.count(Part::ReturnBend), 23);
            // Each tube ends across the coil at the end of its row.
            for row in 0..3 {
                let name = format!("Tube row {} position 1", row + 1);
                let tube = solids.solids.iter().find(|s| s.name == name).unwrap();
                let Surface::Plane { origin, normal, .. } = tube.faces.last().unwrap().surface
                else {
                    panic!("end face")
                };
                let end = plan.end_m(row);
                let ([x, z], heading) = match &project.coil_shape {
                    Some(shape) => shape.plan_position(depth, end),
                    None => ([end, 0.5 * depth], 0.0),
                };
                let along = [heading.cos(), 0.0, heading.sin()];
                assert!(norm(sub(normal, along)) < 1e-9, "{normal:?} {along:?}");
                let off = dot(sub(origin, [x, 0.0, z]), along);
                assert!(off.abs() < 1e-9, "row {row}: {off}");
                // So do its hairpins. Every second bend of the path is one,
                // and eight tubes have four.
                let bends = solids.solids.iter().filter(|s| s.part == Part::ReturnBend);
                for bend in bends.step_by(2).skip(4 * row as usize).take(4) {
                    let out = bend
                        .vertices
                        .iter()
                        .map(|v| dot(sub(*v, [x, 0.0, z]), along));
                    let near = out.fold(f64::INFINITY, f64::min);
                    assert!(near.abs() < 1e-9, "{}: {near}", bend.name);
                }
            }
            if bent {
                // The second bend holds the end of the last row in one case.
                let bend = &project.coil_shape.as_ref().unwrap().bends[1];
                let turned = (plan.end_m(2) - bend.start_m.0) / CoilShape::arc_m(bend, depth);
                assert_eq!((0.5..0.9).contains(&turned), lengths[2] == second);
                continue;
            }
            assert_eq!(solids.clashes, []);
            // Two rows of fins 1.2 m long, then one row 0.7 m long.
            for (pack, corner) in solids.solids.iter().zip([
                [1.2, g.envelope_dimensions().0, 0.044],
                [0.7, g.envelope_dimensions().0, 0.066],
            ]) {
                let far = pack.vertices.iter().fold([0.0; 3], |far: Vec3, v| {
                    [far[0].max(v[0]), far[1].max(v[1]), far[2].max(v[2])]
                });
                assert!(norm(sub(far, corner)) < 1e-12, "{far:?}");
            }
        }
        // Seven tubes per row take the path from row to row at the far end.
        let mut project = shaped([1.2, 1.2, 0.7], false);
        project.geometry.tubes_per_row = 7;
        coil_solids(&project, CoilSolidsOptions::default()).unwrap();
        project.geometry.row_lengths_m = Some([1.2, 0.7, 0.7].map(LengthM).to_vec());
        let error = coil_solids(&project, CoilSolidsOptions::default()).unwrap_err();
        assert!(error.to_string().contains("from row 1 to row 2"), "{error}");
    }

    #[test]
    fn analytical_two_segments_and_flat_tubes_are_drawn() {
        let mut project = Project::illustrative();
        project.second_segment = Some(SecondSegment::copy_for(&project));
        for placement in [
            SegmentPlacement::SideBySide {
                gap_m: LengthM(0.05),
            },
            SegmentPlacement::Stacked {
                gap_m: LengthM(0.0),
            },
            SegmentPlacement::usual_v(),
        ] {
            project.second_segment.as_mut().unwrap().placement = placement;
            let solids = coil_solids(&project, CoilSolidsOptions::default()).unwrap();
            checked(&solids);
            assert_eq!(solids.count(Part::FinPack), 2);
            assert!(
                solids
                    .solids
                    .iter()
                    .any(|s| s.name.starts_with("Segment 2 Fin pack"))
            );
            // Side by side, 50 mm leaves too little room for the bends of
            // both segments. Slabs above each other or in a V stand clear.
            let beside = matches!(placement, SegmentPlacement::SideBySide { .. });
            assert_eq!(solids.clashes.is_empty(), !beside, "{placement:?}");
            for clash in &solids.clashes {
                assert_eq!(clash.circuits, None);
                assert!(clash.parts[0].starts_with("Segment 1 "), "{clash:?}");
                assert!(clash.parts[1].starts_with("Segment 2 "), "{clash:?}");
            }
        }
        project.second_segment.as_mut().unwrap().placement = SegmentPlacement::SideBySide {
            gap_m: LengthM(0.12),
        };
        let solids = coil_solids(&project, CoilSolidsOptions::default()).unwrap();
        assert_eq!(solids.clashes, []);
        let flat = Project::illustrative_microchannel();
        let solids = coil_solids(&flat, CoilSolidsOptions::default()).unwrap();
        checked(&solids);
        let core = flat.microchannel.as_ref().unwrap();
        assert_eq!(solids.count(Part::Tube), core.tube_count as usize);
        assert!(solids.count(Part::FinPack) >= core.tube_count as usize - 1);
    }
}
