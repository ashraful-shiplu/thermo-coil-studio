//! Clearances between a coil's round tubes, return bends and Y-joints: which
//! of these bodies run through each other.
//!
//! Each body is a tube of one outside radius about a centreline of straight
//! lengths and circular arcs. Two of them run through each other where a
//! point of one centreline is nearer to the other body than its own radius,
//! seen from both. The distance from a point to a straight or bent length,
//! its flat ends included, is exact. The points are an eighth of a radius
//! apart, which finds the least gap between two bodies within about a
//! thousandth of a radius where their centrelines pass each other.

use super::{
    Clash, Frame, Part, Piece, Profile, Solid, Vec3, add, dot, norm, off_axis, on_axis, scale, sub,
    sweep,
};
use crate::Result;
use std::f64::consts::TAU;

/// Overlaps up to this depth (m) are rounding in the geometry, not a clash.
const TOUCHING_M: f64 = 1e-5;

/// What a tube-like body is. A body of a Y-joint names its circuit, which
/// has one joint at most.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Body {
    Tube,
    Bend,
    Branch(usize),
    Stem(usize),
    /// The tube from a Y fitting's stem to the joined tube.
    Connecting(usize),
}

impl Body {
    fn part(self) -> Part {
        match self {
            Self::Tube => Part::Tube,
            Self::Bend => Part::ReturnBend,
            Self::Branch(_) | Self::Stem(_) | Self::Connecting(_) => Part::YJoint,
        }
    }

    /// Whether two bodies meet on purpose: the branches and the stem of one Y
    /// fitting merge, and its connecting tube starts on the stem.
    fn meets(self, other: Self) -> bool {
        match (self, other) {
            (Self::Branch(a) | Self::Stem(a), Self::Branch(b) | Self::Stem(b))
            | (Self::Stem(a), Self::Connecting(b))
            | (Self::Connecting(a), Self::Stem(b)) => a == b,
            _ => false,
        }
    }
}

/// A straight or bent length of a centreline.
#[derive(Debug, Clone, Copy)]
struct Length {
    start: Frame,
    end: Frame,
    piece: Piece,
    /// A box around it.
    low: Vec3,
    high: Vec3,
}

impl Length {
    /// Parts of a length whose ends stand for it in its box and its height.
    const PARTS: u32 = 8;

    fn new(start: Frame, piece: Piece) -> Self {
        // The bend's centre in the plane of this centreline.
        let piece = match piece {
            Piece::Line(length) => Piece::Line(length),
            Piece::Arc {
                center,
                axis,
                angle,
            } => Piece::Arc {
                center: on_axis(start.origin, center, axis),
                axis,
                angle,
            },
        };
        let bulge = match piece {
            Piece::Line(_) => 0.0,
            Piece::Arc { center, angle, .. } => {
                let part = 0.5 * angle / f64::from(Self::PARTS);
                norm(sub(start.origin, center)) * (1.0 - part.cos())
            }
        };
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for k in 0..=Self::PARTS {
            let point = start
                .advance(piece, f64::from(k) / f64::from(Self::PARTS))
                .origin;
            for i in 0..3 {
                low[i] = low[i].min(point[i] - bulge);
                high[i] = high[i].max(point[i] + bulge);
            }
        }
        Self {
            start,
            end: start.advance(piece, 1.0),
            piece,
            low,
            high,
        }
    }

    fn size(&self) -> f64 {
        match self.piece {
            Piece::Line(length) => length,
            Piece::Arc { center, angle, .. } => angle * norm(sub(self.start.origin, center)),
        }
    }

    /// The least distance between the boxes of two centrelines.
    fn apart(&self, other: &Self) -> f64 {
        let along = |i: usize| {
            (self.low[i] - other.high[i])
                .max(other.low[i] - self.high[i])
                .max(0.0)
        };
        norm([along(0), along(1), along(2)])
    }

    /// The distance from a point to the tube of radius `radius` about this
    /// length, zero inside it.
    fn distance(&self, point: Vec3, radius: f64) -> f64 {
        // To the flat section of the tube at a frame.
        let section = |frame: &Frame| {
            let q = sub(point, frame.origin);
            let across = norm(off_axis(q, frame.t));
            dot(q, frame.t).hypot((across - radius).max(0.0))
        };
        match self.piece {
            Piece::Line(length) => {
                let q = sub(point, self.start.origin);
                let along = dot(q, self.start.t);
                let across = norm(off_axis(q, self.start.t));
                let beyond = (-along).max(along - length).max(0.0);
                beyond.hypot((across - radius).max(0.0))
            }
            Piece::Arc {
                center,
                axis,
                angle,
            } => {
                let q = sub(point, center);
                let flat = off_axis(q, axis);
                let radial = sub(self.start.origin, center);
                let major = norm(radial);
                let turned = dot(flat, self.start.t).atan2(dot(flat, radial) / major);
                if turned.rem_euclid(TAU) <= angle {
                    let across = (norm(flat) - major).hypot(dot(q, axis));
                    (across - radius).max(0.0)
                } else {
                    section(&self.start).min(section(&self.end))
                }
            }
        }
    }
}

/// A tube-like body: its centreline and outside radius.
#[derive(Debug, Clone)]
pub(super) struct Route {
    name: String,
    body: Body,
    /// The circuit it belongs to, counted from 1.
    circuit: Option<usize>,
    radius: f64,
    lengths: Vec<Length>,
}

impl Route {
    pub(super) fn new(
        name: String,
        body: Body,
        circuit: Option<usize>,
        radius: f64,
        start: Frame,
        pieces: &[Piece],
    ) -> Self {
        let mut frame = start;
        let lengths = pieces
            .iter()
            .map(|&piece| {
                let length = Length::new(frame, piece);
                frame = length.end;
                length
            })
            .collect();
        Self {
            name,
            body,
            circuit,
            radius,
            lengths,
        }
    }

    /// The body with a cross-section around its centreline.
    pub(super) fn solid(&self, section: &Profile) -> Result<Solid> {
        let pieces: Vec<Piece> = self.lengths.iter().map(|l| l.piece).collect();
        sweep(
            self.name.clone(),
            self.body.part(),
            section,
            self.lengths[0].start,
            &pieces,
        )
    }

    /// Moves the body as `Solid::transform` does.
    pub(super) fn transform(&mut self, rotation: [Vec3; 3], shift: Vec3) {
        let turn = |d: Vec3| {
            add(
                add(scale(rotation[0], d[0]), scale(rotation[1], d[1])),
                scale(rotation[2], d[2]),
            )
        };
        for length in &mut self.lengths {
            let start = Frame {
                origin: add(turn(length.start.origin), shift),
                t: turn(length.start.t),
                u: turn(length.start.u),
                v: turn(length.start.v),
            };
            let piece = match length.piece {
                Piece::Line(length) => Piece::Line(length),
                Piece::Arc {
                    center,
                    axis,
                    angle,
                } => Piece::Arc {
                    center: add(turn(center), shift),
                    axis: turn(axis),
                    angle,
                },
            };
            *length = Length::new(start, piece);
        }
    }

    /// Where the centreline ends.
    pub(super) fn end(&self) -> Vec3 {
        self.lengths[self.lengths.len() - 1].end.origin
    }

    /// How far the body reaches along `out` from the plane of `from`.
    pub(super) fn top(&self, from: Vec3, out: Vec3) -> f64 {
        let mut top = f64::NEG_INFINITY;
        for length in &self.lengths {
            for k in 0..=Length::PARTS {
                let part = f64::from(k) / f64::from(Length::PARTS);
                let point = length.start.advance(length.piece, part).origin;
                top = top.max(dot(sub(point, from), out));
            }
        }
        top + self.radius
    }

    /// The least gap between the outsides of two bodies, or `within` if it is
    /// wider. It is negative where they run through each other, by up to a
    /// radius.
    pub(super) fn gap(&self, other: &Self, within: f64) -> f64 {
        // A ball of a body's radius about a point of its centreline is part
        // of the body, except past its flat ends: there only one of the two
        // sides sees an overlap.
        let first = self.gap_from(other, within);
        if first >= within {
            return within;
        }
        first.max(other.gap_from(self, within))
    }

    fn gap_from(&self, other: &Self, within: f64) -> f64 {
        let step = 0.125 * self.radius.min(other.radius);
        let mut least = within;
        for own in &self.lengths {
            for length in &other.lengths {
                if own.apart(length) - self.radius - other.radius >= least {
                    continue;
                }
                let parts = (own.size() / step).ceil().max(1.0) as u32;
                for k in 0..=parts {
                    let part = f64::from(k) / f64::from(parts);
                    let point = own.start.advance(own.piece, part).origin;
                    least = least.min(length.distance(point, other.radius) - self.radius);
                }
            }
        }
        least
    }

    fn clash(&self, other: &Self) -> Option<Clash> {
        let gap = self.gap(other, 0.0);
        (gap < -TOUCHING_M).then(|| Clash {
            parts: [self.name.clone(), other.name.clone()],
            circuits: None,
            depth_m: -gap,
        })
    }
}

/// The bodies of one segment that run through each other. Its tubes stand
/// clear of each other, and end where the other bodies start.
pub(super) fn clashes(routes: &[Route]) -> Vec<Clash> {
    let bodies: Vec<&Route> = routes.iter().filter(|r| r.body != Body::Tube).collect();
    let mut found = Vec::new();
    for (i, first) in bodies.iter().enumerate() {
        for second in &bodies[i + 1..] {
            if !first.body.meets(second.body) {
                found.extend(first.clash(second).map(|clash| Clash {
                    circuits: first.circuit.zip(second.circuit),
                    ..clash
                }));
            }
        }
    }
    found
}

/// The bodies of one segment that run through those of the other.
pub(super) fn clashes_between(first: &[Route], second: &[Route]) -> Vec<Clash> {
    first
        .iter()
        .flat_map(|a| second.iter().filter_map(|b| a.clash(b)))
        .collect()
}

/// The lowest of `heights` at which the bodies that `draw` gives stand clear
/// of the `others` by `wanted`, with those bodies. When no height does, the
/// one that leaves the widest gap.
pub(super) fn lowest_clear(
    heights: &[f64],
    others: &[&Route],
    wanted: f64,
    draw: impl Fn(f64) -> Result<Vec<Route>>,
) -> Result<(f64, Vec<Route>)> {
    let mut best: Option<(f64, f64, Vec<Route>)> = None;
    for &height in heights {
        let bodies = draw(height)?;
        let gap = bodies
            .iter()
            .flat_map(|body| others.iter().map(|other| body.gap(other, wanted)))
            .fold(wanted, f64::min);
        if best.as_ref().is_none_or(|(widest, ..)| gap > widest + 1e-9) {
            best = Some((gap, height, bodies));
        }
        if gap >= wanted {
            break;
        }
    }
    let (_, height, bodies) = best.expect("at least one height");
    Ok((height, bodies))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solid::{cross, unit};
    use std::f64::consts::PI;

    const RADIUS: f64 = 0.005;

    fn frame(origin: Vec3, t: Vec3, u: Vec3) -> Frame {
        Frame {
            origin,
            t,
            u,
            v: cross(t, u),
        }
    }

    fn route(body: Body, start: Frame, pieces: &[Piece]) -> Route {
        Route::new("body".into(), body, None, RADIUS, start, pieces)
    }

    fn straight(from: Vec3, to: Vec3) -> Route {
        let t = unit(sub(to, from));
        let u = if t[0].abs() < 0.5 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let length = norm(sub(to, from));
        route(
            Body::Tube,
            frame(from, t, unit(off_axis(u, t))),
            &[Piece::Line(length)],
        )
    }

    /// A half bend from tube end `a` over to `b`, outward along -x.
    fn bend(a: [f64; 2], b: [f64; 2]) -> Route {
        let (p, q) = ([0.0, a[0], a[1]], [0.0, b[0], b[1]]);
        let out = [-1.0, 0.0, 0.0];
        route(
            Body::Bend,
            frame(p, out, unit(sub(p, q))),
            &[Piece::Arc {
                center: scale(add(p, q), 0.5),
                axis: unit(cross(out, sub(q, p))),
                angle: PI,
            }],
        )
    }

    fn close(gap: f64, exact: f64) {
        assert!((gap - exact).abs() < 1e-5, "{gap} m, not {exact} m");
    }

    #[test]
    fn analytical_gaps_between_straight_tubes_are_exact() {
        // Parallel, 14 mm apart.
        let a = straight([0.0; 3], [0.3, 0.0, 0.0]);
        let b = straight([0.0, 0.0, 0.014], [0.3, 0.0, 0.014]);
        close(a.gap(&b, 1.0), 0.004);
        assert_eq!(a.gap(&b, 0.001), 0.001);
        // Crossing at right angles, 9 mm apart: 1 mm deep.
        let c = straight([0.1, -0.05, 0.009], [0.1, 0.05, 0.009]);
        close(a.gap(&c, 1.0), -0.001);
        let clash = a.clash(&c).unwrap();
        close(clash.depth_m, 0.001);
        // A flat end 1 mm above another tube's side stands clear, as its end
        // is flat, and one 1 mm inside it does not.
        for (end, exact) in [(0.006, 0.001), (0.004, -0.001)] {
            let d = straight([0.15, 0.0, 0.05], [0.15, 0.0, end]);
            assert!((a.gap(&d, 1.0) > 0.0) == (exact > 0.0), "end at {end} m");
        }
        assert!(a.clash(&b).is_none());
    }

    #[test]
    fn analytical_gaps_between_bends_are_exact() {
        let pitch = 0.0254;
        // A bend over three pitches passes one pitch above the bend between
        // the two tubes under it.
        let wide = bend([0.0, 0.0], [3.0 * pitch, 0.0]);
        let under = bend([pitch, 0.0], [2.0 * pitch, 0.0]);
        close(wide.gap(&under, 1.0), pitch - 2.0 * RADIUS);
        // Over tubes 2 to 5 it crosses the same bend's own plane.
        let crossing = bend([2.0 * pitch, 0.0], [5.0 * pitch, 0.0]);
        assert!(wide.clash(&crossing).is_some());
        // A leg that leaves tube 2 runs through it at any height.
        let leg = straight([0.0, 2.0 * pitch, 0.0], [-0.1, 2.0 * pitch, 0.0]);
        close(wide.gap(&leg, 1.0), -RADIUS);
        // Bends in neighbouring rows, one row pitch apart.
        let row = bend([0.0, 0.022], [3.0 * pitch, 0.022]);
        close(wide.gap(&row, 1.0), 0.022 - 2.0 * RADIUS);
        // Heights above the tube ends.
        close(wide.top([0.0; 3], [-1.0, 0.0, 0.0]), 1.5 * pitch + RADIUS);
        // A quarter turn of the whole coil changes nothing.
        let turned = |r: &Route| {
            let mut r = r.clone();
            r.transform(
                [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]],
                [1.0, 2.0, 3.0],
            );
            r
        };
        close(
            turned(&wide).gap(&turned(&under), 1.0),
            pitch - 2.0 * RADIUS,
        );
    }

    #[test]
    fn analytical_the_lowest_clear_height_is_taken() {
        // A level tube over a bend 12.7 mm in radius, whose outside reaches
        // 17.7 mm: at 20 mm it cuts into it, at 25 mm it stands clear.
        let below = bend([0.0, 0.0], [0.0254, 0.0]);
        let level = |height: f64| {
            Ok(vec![straight(
                [-height, 0.0127, -0.05],
                [-height, 0.0127, 0.05],
            )])
        };
        let (height, _) = lowest_clear(&[0.020, 0.025, 0.030], &[&below], 0.001, level).unwrap();
        assert_eq!(height, 0.025);
        // None is clear enough: the widest gap.
        let (height, _) = lowest_clear(&[0.018, 0.020, 0.022], &[&below], 0.001, level).unwrap();
        assert_eq!(height, 0.022);
    }
}
