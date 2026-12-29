use serde::{Deserialize, Serialize};

use crate::{
    Error, Result,
    geometry::RoundTube,
    model::{HumidityInput, Setup, validate_humidity},
    nonnegative, positive,
    units::{LengthM, TemperatureK},
};

pub const MAX_CIRCUITS: usize = 64;
pub const MAX_FACE_DIVISIONS: u32 = 32;
/// Limits of the circuit length ratio of `CircuitLayout::tapered`.
pub const MIN_LENGTH_RATIO: f64 = 0.1;
pub const MAX_LENGTH_RATIO: f64 = 10.0;
const MAX_TUBE_PASSES: u64 = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TubePass {
    pub row: u32,
    pub position: u32,
    pub reverse_axial: bool,
}

/// The hairpin partner of a tube position: hairpins join tubes 1–2, 3–4, …
/// of a row, counting from 1.
pub fn hairpin_partner(position: u32) -> u32 {
    position ^ 1
}

/// The fitting ahead of a pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connector {
    /// The supply header, at the header end.
    Inlet,
    /// A hairpin's own return bend, at the far end.
    Hairpin,
    /// A U-joint between hairpin ends, at the header end.
    UJoint,
    /// The Y-joint where two circuits join, at the header end.
    YJoint,
}

/// Where two circuits join at a Y-joint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YJoin {
    /// After the circuits' hairpins in this air row, counted from 0 at the
    /// air inlet. It must be a middle row: neither the row where the
    /// refrigerant enters nor the row where it leaves.
    AfterRow(u32),
    /// At the outlet, where the joined flow leaves to the outlet header.
    Outlet,
}

/// The outer row that holds the subcooling circuits. A middle row is not
/// offered: the other circuits cross the rows through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubcoolingRow {
    /// Row 1, where the air enters.
    AirInlet,
    /// The last row, where the air leaves.
    AirOutlet,
}

impl SubcoolingRow {
    /// The row's index, counting from 0 at the air inlet.
    pub fn index(self, rows: u32) -> u32 {
        match self {
            Self::AirInlet => 0,
            Self::AirOutlet => rows.saturating_sub(1),
        }
    }
}

/// The end of the coil height, tube position 1 being the bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoilEnd {
    Bottom,
    Top,
}

/// Subcooling circuits of one hairpin each, side by side at one end of an
/// outer row. They are fed from the liquid header, where every other
/// circuit leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subcooling {
    pub circuits: usize,
    pub row: SubcoolingRow,
    pub end: CoilEnd,
}

/// The second of two circuits joined at a Y-joint, from the supply header to
/// the joint. Its flow joins the first circuit's path at the header end, and
/// the joined flow continues through the remaining passes, or leaves to the
/// outlet header when the joint is at the outlet. In project files it keeps
/// the name `second_inlet`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecondInlet {
    #[serde(default)]
    pub inlet_loss_k: f64,
    pub passes: Vec<TubePass>,
    /// Index in the circuit's `passes`, counting from 0, of the first pass
    /// after the Y-joint. It equals the number of passes for a joint at the
    /// outlet.
    pub joins_at_pass: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Circuit {
    #[serde(default)]
    pub inlet_loss_k: f64,
    /// The first path, then, with a Y-joint, the shared passes after the
    /// joint.
    pub passes: Vec<TubePass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_inlet: Option<SecondInlet>,
    /// A subcooling circuit: fed from the liquid header where every other
    /// circuit leaves, in a single outer row (the air inlet or outlet row).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub subcooling: bool,
}

impl Circuit {
    pub fn single(inlet_loss_k: f64, passes: Vec<TubePass>) -> Self {
        Self {
            inlet_loss_k,
            passes,
            second_inlet: None,
            subcooling: false,
        }
    }

    /// The same tubes with the refrigerant flowing the other way: the outlet
    /// becomes the inlet. A circuit joined at a Y-joint cannot simply run
    /// backwards, as its joint would split the flow; see
    /// `CircuitLayout::reverse_circuit`.
    pub fn reversed(&self) -> Option<Circuit> {
        if self.second_inlet.is_some() {
            return None;
        }
        let mut circuit = self.clone();
        circuit.passes.reverse();
        for pass in &mut circuit.passes {
            pass.reverse_axial = !pass.reverse_axial;
        }
        Some(circuit)
    }

    /// Tube legs of both inlet paths and the shared passes.
    pub fn tube_count(&self) -> usize {
        self.passes.len() + self.second_inlet.as_ref().map_or(0, |s| s.passes.len())
    }

    /// Index in `passes` of the first pass after the Y-joint, with two
    /// inlets; the number of passes when the joint is at the outlet.
    pub fn tee(&self) -> Option<usize> {
        self.second_inlet.as_ref().map(|s| s.joins_at_pass)
    }

    /// Whether the two paths join at the outlet, with no shared passes.
    pub fn joins_at_outlet(&self) -> bool {
        self.tee() == Some(self.passes.len())
    }

    /// Every pass: the first path, then the second path's own passes.
    pub fn all_passes(&self) -> impl Iterator<Item = &TubePass> {
        self.passes
            .iter()
            .chain(self.second_inlet.iter().flat_map(|s| &s.passes))
    }

    /// The second path's own passes followed by the shared passes after the
    /// Y-joint.
    pub fn second_path(&self) -> Option<Vec<TubePass>> {
        let second = self.second_inlet.as_ref()?;
        let shared = self.passes.get(second.joins_at_pass..).unwrap_or_default();
        Some(second.passes.iter().chain(shared).copied().collect())
    }

    /// Whether a path of the circuit crosses the rows against the air.
    pub fn flows_against_air(&self) -> bool {
        self.crossings().contains(&Some(true))
    }

    /// Which way path 1 and path 2 cross the air rows: against the air
    /// (`true`), with it (`false`), or not at all (`None`), in one row. Each
    /// is judged from its own first tube to its own last one. Two paths that
    /// join at the outlet share no tube and may lie in different rows.
    fn crossings(&self) -> [Option<bool>; 2] {
        let way = |first: Option<&TubePass>, last: Option<&TubePass>| {
            let (first, last) = (first?.row, last?.row);
            (first != last).then_some(first > last)
        };
        let last = self.passes.last();
        let second = self.second_inlet.as_ref().and_then(|second| {
            let end = if self.joins_at_outlet() {
                second.passes.last()
            } else {
                last
            };
            way(second.passes.first(), end)
        });
        [way(self.passes.first(), last), second]
    }

    /// The fitting ahead of pass `sequence` of the first path (`second`
    /// false) or of the second path's own passes.
    pub fn connector(&self, second: bool, sequence: usize) -> Connector {
        let passes = match (&self.second_inlet, second) {
            (Some(inlet), true) => &inlet.passes,
            _ => &self.passes,
        };
        if sequence == 0 {
            Connector::Inlet
        } else if !second && self.tee() == Some(sequence) {
            Connector::YJoint
        } else if passes
            .get(sequence - 1)
            .is_some_and(|prior| !prior.reverse_axial)
        {
            Connector::Hairpin
        } else {
            Connector::UJoint
        }
    }

    /// Joins two single-path circuits at a Y-joint at the header end. Each
    /// keeps its own hairpins from the inlet header up to the joint. After a
    /// middle row, the hairpins both had beyond it carry the joined flow in
    /// air-row order, the first circuit's before the second's in a row. At
    /// the outlet, the joined flow leaves to the outlet header.
    pub fn join_y(first: Circuit, second: Circuit, at: YJoin) -> Result<Circuit> {
        if first.second_inlet.is_some() || second.second_inlet.is_some() {
            return Err(Error::Input(
                "a circuit already joined at a Y-joint cannot join a third circuit".into(),
            ));
        }
        if first.subcooling || second.subcooling {
            return Err(Error::Input(
                "subcooling circuits leave the liquid header on their own and cannot join at a Y-joint".into(),
            ));
        }
        // A circuit that stays in one row goes either way.
        let ways = [&first, &second].map(|circuit| circuit.crossings()[0]);
        if opposite(ways) {
            return Err(Error::Input(
                "circuits joined at a Y-joint must cross the air rows in the same direction".into(),
            ));
        }
        let against = ways.contains(&Some(true));
        let (a, b) = match at {
            YJoin::Outlet => (first.passes.len(), second.passes.len()),
            YJoin::AfterRow(row) => {
                let ahead = |pass: &TubePass| {
                    if against {
                        pass.row >= row
                    } else {
                        pass.row <= row
                    }
                };
                let split = |circuit: &Circuit| -> Option<usize> {
                    let passes = &circuit.passes;
                    let count = passes.iter().take_while(|p| ahead(p)).count();
                    let enters_earlier = passes.first().is_some_and(|p| p.row != row);
                    let leaves_header_end = count
                        .checked_sub(1)
                        .is_some_and(|last| passes[last].reverse_axial);
                    (enters_earlier
                        && leaves_header_end
                        && count < passes.len()
                        && passes[..count].iter().any(|p| p.row == row))
                    .then_some(count)
                };
                match (split(&first), split(&second)) {
                    (Some(a), Some(b)) => (a, b),
                    _ => {
                        return Err(Error::Input(format!(
                            "a Y-joint after row {} needs both circuits to enter in an earlier row, leave row {} at the header end and continue into a later row. These two can join at the outlet instead",
                            row + 1,
                            row + 1
                        )));
                    }
                }
            }
        };
        let (mut path, mut other) = (first.passes, second.passes);
        let (tail, other_tail) = (path.split_off(a), other.split_off(b));
        // Merge the remaining hairpins in air-row order, first circuit first.
        let order = |pass: &TubePass| {
            if against {
                -i64::from(pass.row)
            } else {
                i64::from(pass.row)
            }
        };
        let (mut x, mut y) = (tail.chunks(2).peekable(), other_tail.chunks(2).peekable());
        let mut shared = Vec::with_capacity(tail.len() + other_tail.len());
        loop {
            let take_first = match (x.peek(), y.peek()) {
                (Some(p), Some(q)) => order(&p[0]) <= order(&q[0]),
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => break,
            };
            let hairpin = if take_first { x.next() } else { y.next() };
            shared.extend_from_slice(hairpin.unwrap_or_default());
        }
        path.extend(shared);
        Ok(Circuit {
            inlet_loss_k: first.inlet_loss_k,
            passes: path,
            second_inlet: Some(SecondInlet {
                inlet_loss_k: second.inlet_loss_k,
                passes: other,
                joins_at_pass: a,
            }),
            subcooling: false,
        })
    }

    /// Separates the two paths of a Y-joint into two circuits. The first
    /// keeps the passes after the joint, and the second ends where the joint
    /// was.
    pub fn separate(mut self) -> (Circuit, Option<Circuit>) {
        let second = self
            .second_inlet
            .take()
            .map(|inlet| Circuit::single(inlet.inlet_loss_k, inlet.passes));
        (self, second)
    }

    fn path_mut(&mut self, second: bool) -> &mut Vec<TubePass> {
        match (&mut self.second_inlet, second) {
            (Some(inlet), true) => &mut inlet.passes,
            _ => &mut self.passes,
        }
    }

    /// The pass range of the hairpin holding pass `index`, and the range of
    /// its path segment (an inlet path, or the shared passes after a Y-joint) that
    /// the hairpin may move within.
    fn hairpin_span(&self, second: bool, index: usize) -> (usize, std::ops::Range<usize>) {
        let start = index & !1;
        let length = match (&self.second_inlet, second) {
            (Some(inlet), true) => inlet.passes.len(),
            _ => self.passes.len(),
        };
        let segment = match self.tee() {
            Some(tee) if !second && start < tee => 0..tee,
            Some(tee) if !second => tee..length,
            _ => 0..length,
        };
        (start, segment)
    }

    /// Enters the hairpin holding pass `index` through its other leg.
    pub fn swap_hairpin_legs(&mut self, second: bool, index: usize) {
        let start = index & !1;
        let path = self.path_mut(second);
        if start + 1 < path.len() {
            let (a, b) = (path[start].position, path[start + 1].position);
            path[start].position = b;
            path[start + 1].position = a;
        }
    }

    /// Swaps the hairpin holding pass `index` with the one before it, or
    /// after it with `later`, within its inlet path or the shared passes.
    /// Returns the rows of both, its own first, or `None` with no hairpin on
    /// that side. The new order may cross back into an earlier row; see
    /// `CircuitLayout::shift_hairpin`.
    fn swap_hairpins(&mut self, second: bool, index: usize, later: bool) -> Option<(u32, u32)> {
        let (start, segment) = self.hairpin_span(second, index);
        let other = if later {
            start + 2
        } else {
            start.wrapping_sub(2)
        };
        let whole = |first: usize| segment.contains(&first) && first + 1 < segment.end;
        if !whole(start) || !whole(other) {
            return None;
        }
        let path = self.path_mut(second);
        path.swap(start, other);
        path.swap(start + 1, other + 1);
        Some((path[other].row, path[start].row))
    }

    /// Removes the hairpin holding pass `index`, unless it is the last
    /// hairpin of an inlet or of the shared passes.
    pub fn take_hairpin(&mut self, second: bool, index: usize) -> Option<[TubePass; 2]> {
        let (start, segment) = self.hairpin_span(second, index);
        if segment.len() <= 2 || start + 1 >= segment.end {
            return None;
        }
        let path = self.path_mut(second);
        let taken = [path.remove(start), path.remove(start)];
        if let (false, Some(inlet)) = (second, &mut self.second_inlet)
            && start < inlet.joins_at_pass
        {
            inlet.joins_at_pass -= 2;
        }
        Some(taken)
    }

    /// Removes the hairpin holding pass `index` even when it is the last of
    /// its inlet path or of the joined passes. A Y-joint that loses a path
    /// becomes a plain circuit: path 2 alone folds away, and when path 1 goes,
    /// path 2 takes its place ahead of the joined passes. Without joined
    /// passes left the joint moves to the outlet. A plain circuit's last
    /// hairpin leaves it empty.
    pub fn take_any_hairpin(&mut self, second: bool, index: usize) -> Option<[TubePass; 2]> {
        if let Some(taken) = self.take_hairpin(second, index) {
            return Some(taken);
        }
        let start = index & !1;
        if second {
            let inlet = self.second_inlet.as_ref()?;
            if start + 1 >= inlet.passes.len() {
                return None;
            }
            let inlet = self.second_inlet.take()?;
            return Some([inlet.passes[start], inlet.passes[start + 1]]);
        }
        if start + 1 >= self.passes.len() {
            return None;
        }
        let taken = [self.passes[start], self.passes[start + 1]];
        match self.tee() {
            // The only hairpin of path 1: path 2 leads into the joined passes.
            Some(tee) if start < tee => {
                let inlet = self.second_inlet.take()?;
                self.passes.drain(start..start + 2);
                let mut passes = inlet.passes;
                passes.append(&mut self.passes);
                self.passes = passes;
                self.inlet_loss_k = inlet.inlet_loss_k;
            }
            // The only joined hairpin: the paths now join at the outlet.
            Some(_) => {
                self.passes.drain(start..start + 2);
            }
            None => {
                self.passes.drain(start..start + 2);
            }
        }
        Some(taken)
    }

    /// Orders the hairpins of each row along the tube positions, as a
    /// serpentine, so that header-end U-joints join neighbouring tubes. The
    /// rows keep their order, and each run of a row turns the way that makes
    /// the joints between rows shortest, as `transverse` and `longitudinal`
    /// pitches measure them. Where both ways are as short, the path keeps
    /// entering at the same end. Each inlet path and the joined passes of a
    /// Y-joint are ordered on their own.
    pub fn tidy(&mut self, transverse: f64, longitudinal: f64) {
        let tee = self.tee().filter(|_| self.second_inlet.is_some());
        match tee {
            Some(tee) => {
                tidy_path(&mut self.passes[..tee], transverse, longitudinal);
                tidy_path(&mut self.passes[tee..], transverse, longitudinal);
                if let Some(inlet) = self.second_inlet.as_mut() {
                    tidy_path(&mut inlet.passes, transverse, longitudinal);
                }
            }
            None => tidy_path(&mut self.passes, transverse, longitudinal),
        }
    }

    /// Inserts a hairpin among the passes that carry the circuit's whole
    /// flow, in air-row order. With a Y-joint at the outlet it joins the
    /// first path ahead of the joint.
    pub fn insert_hairpin(&mut self, hairpin: [TubePass; 2]) {
        let against = self.flows_against_air();
        let row = hairpin[0].row;
        let outlet = self.joins_at_outlet();
        let from = if outlet { 0 } else { self.tee().unwrap_or(0) };
        let offset = self.passes[from..]
            .chunks(2)
            .take_while(|pair| {
                if against {
                    pair[0].row >= row
                } else {
                    pair[0].row <= row
                }
            })
            .count();
        let at = from + 2 * offset;
        self.passes.splice(at..at, hairpin);
        if let (true, Some(inlet)) = (outlet, &mut self.second_inlet) {
            inlet.joins_at_pass += 2;
        }
    }

    /// Loss coefficient of the fitting ahead of a pass. A Y-joint's
    /// coefficient applies to the joined flow.
    pub fn connector_k(&self, setup: &Setup, second: bool, sequence: usize) -> f64 {
        match self.connector(second, sequence) {
            Connector::Inlet if second => {
                self.second_inlet.as_ref().map_or(0.0, |s| s.inlet_loss_k)
            }
            Connector::Inlet => self.inlet_loss_k,
            Connector::Hairpin => setup.bend_loss_k,
            Connector::UJoint => setup.u_joint_k(),
            Connector::YJoint => setup.y_joint_k(),
        }
    }
}

/// Orders a path of whole hairpins as `Circuit::tidy` describes.
fn tidy_path(passes: &mut [TubePass], transverse: f64, longitudinal: f64) {
    let Some(runs) = Runs::new(passes, transverse, longitudinal) else {
        return;
    };
    let (rising_length, rising) = runs.shortest(true, None);
    let (falling_length, falling) = runs.shortest(false, None);
    let ways = if (rising_length - falling_length).abs() <= 1e-9 * (1.0 + rising_length) {
        // Keep the path's inlet end.
        if runs.present_ways(passes).0 {
            rising
        } else {
            falling
        }
    } else if rising_length < falling_length {
        rising
    } else {
        falling
    };
    runs.write(&ways, passes);
}

/// A place among the tube ends: tube position and row.
type TubeEnd = [f64; 2];

/// A path of whole hairpins as runs, one per stretch of passes in a row. A
/// run goes through its hairpins along the tube positions, rising (`true`)
/// or falling.
struct Runs {
    /// Row and hairpin numbers (position / 2), lowest first.
    blocks: Vec<(u32, Vec<u32>)>,
    transverse: f64,
    longitudinal: f64,
}

impl Runs {
    /// `None` for an empty path or half a hairpin.
    fn new(passes: &[TubePass], transverse: f64, longitudinal: f64) -> Option<Self> {
        if passes.len() < 2 || !passes.len().is_multiple_of(2) {
            return None;
        }
        let mut blocks: Vec<(u32, Vec<u32>)> = Vec::new();
        for pair in passes.chunks(2) {
            let (row, hairpin) = (pair[0].row, pair[0].position / 2);
            match blocks.last_mut() {
                Some((last, hairpins)) if *last == row => hairpins.push(hairpin),
                _ => blocks.push((row, vec![hairpin])),
            }
        }
        for (_, hairpins) in &mut blocks {
            hairpins.sort_unstable();
        }
        Some(Self {
            blocks,
            transverse,
            longitudinal,
        })
    }

    /// The lowest and the highest tube of a run.
    fn tubes(&self, block: usize) -> (u32, u32) {
        let hairpins = &self.blocks[block].1;
        (2 * hairpins[0], 2 * hairpins[hairpins.len() - 1] + 1)
    }

    fn entry(&self, block: usize, rising: bool) -> TubeEnd {
        let (low, high) = self.tubes(block);
        let position = if rising { low } else { high };
        [f64::from(position), f64::from(self.blocks[block].0)]
    }

    fn exit(&self, block: usize, rising: bool) -> TubeEnd {
        self.entry(block, !rising)
    }

    /// Where the path ends when its last run goes `last` way.
    fn end(&self, last: bool) -> TubeEnd {
        self.exit(self.blocks.len() - 1, last)
    }

    fn apart(&self, a: TubeEnd, b: TubeEnd) -> f64 {
        ((a[0] - b[0]) * self.transverse).hypot((a[1] - b[1]) * self.longitudinal)
    }

    /// The way the first and the last run go now.
    fn present_ways(&self, passes: &[TubePass]) -> (bool, bool) {
        let first = passes.first().map(|p| p.position);
        let last = passes.last().map(|p| p.position);
        (
            first != Some(self.tubes(0).1),
            last != Some(self.tubes(self.blocks.len() - 1).0),
        )
    }

    /// The shortest joints between the runs when the first one goes `first`
    /// way and, if given, the last one `last` way: their total length, which
    /// is infinite when a single run would have to go both ways, and the way
    /// each run goes.
    fn shortest(&self, first: bool, last: Option<bool>) -> (f64, Vec<bool>) {
        let mut length = [f64::INFINITY; 2];
        length[usize::from(first)] = 0.0;
        let mut from: Vec<[bool; 2]> = Vec::with_capacity(self.blocks.len());
        for b in 1..self.blocks.len() {
            let mut next = [f64::INFINITY; 2];
            let mut parent = [false; 2];
            for rising in [false, true] {
                for previous in [false, true] {
                    let joint = self.apart(self.exit(b - 1, previous), self.entry(b, rising));
                    let total = length[usize::from(previous)] + joint;
                    if total < next[usize::from(rising)] - 1e-12 {
                        next[usize::from(rising)] = total;
                        parent[usize::from(rising)] = previous;
                    }
                }
            }
            length = next;
            from.push(parent);
        }
        let mut way = last.unwrap_or(length[1] < length[0] - 1e-12);
        let total = length[usize::from(way)];
        let mut ways = vec![way; self.blocks.len()];
        for b in (1..self.blocks.len()).rev() {
            way = from[b - 1][usize::from(way)];
            ways[b - 1] = way;
        }
        (total, ways)
    }

    /// Writes the path with its runs going the given ways.
    fn write(&self, ways: &[bool], passes: &mut [TubePass]) {
        let mut at = 0;
        for ((row, hairpins), &rising) in self.blocks.iter().zip(ways) {
            for k in 0..hairpins.len() {
                let hairpin = if rising {
                    hairpins[k]
                } else {
                    hairpins[hairpins.len() - 1 - k]
                };
                let (entry, exit) = if rising {
                    (2 * hairpin, 2 * hairpin + 1)
                } else {
                    (2 * hairpin + 1, 2 * hairpin)
                };
                passes[at] = TubePass {
                    row: *row,
                    position: entry,
                    reverse_axial: false,
                };
                passes[at + 1] = TubePass {
                    row: *row,
                    position: exit,
                    reverse_axial: true,
                };
                at += 2;
            }
        }
    }
}

/// The end of a header where its pipe connects: the supply line of an inlet
/// header, the discharge line of an outlet header.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeaderEnd {
    /// Below tube position 0.
    #[default]
    Bottom,
    /// Above the highest tube position.
    Top,
}

impl HeaderEnd {
    pub fn is_bottom(&self) -> bool {
        *self == Self::Bottom
    }
}

/// A straight round header along the header end of a round-tube coil, parallel
/// to the tube positions. Every circuit inlet (or outlet) branches from it at
/// the height of its first (or last) tube.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CircuitHeader {
    pub inside_diameter_m: LengthM,
    pub roughness_m: LengthM,
    /// Loss coefficient of the run through each branch junction, referenced
    /// to the larger of the two header velocities at the junction.
    #[serde(default)]
    pub run_loss_k: f64,
    #[serde(default, skip_serializing_if = "HeaderEnd::is_bottom")]
    pub connection: HeaderEnd,
}

impl CircuitHeader {
    pub fn illustrative(inside_diameter_m: f64) -> Self {
        Self {
            inside_diameter_m: LengthM(inside_diameter_m),
            roughness_m: LengthM(0.000_001_5),
            run_loss_k: 0.0,
            connection: HeaderEnd::Bottom,
        }
    }

    fn validate(&self, name: &str) -> Result<()> {
        let diameter = self.inside_diameter_m.0;
        positive(&format!("{name} header inside diameter"), diameter)?;
        nonnegative(&format!("{name} header roughness"), self.roughness_m.0)?;
        nonnegative(
            &format!("{name} header run loss coefficient"),
            self.run_loss_k,
        )?;
        if self.roughness_m.0 / diameter > 0.05 {
            return Err(Error::Input(format!(
                "{name} header relative roughness must be at most 0.05"
            )));
        }
        Ok(())
    }
}

/// The inlet header that feeds every circuit and the outlet header that
/// collects them. Without headers the circuits share ideal junctions.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CircuitHeaders {
    pub inlet: CircuitHeader,
    pub outlet: CircuitHeader,
}

impl CircuitHeaders {
    /// Inlet and outlet headers of the given inside diameters, both connected
    /// at the bottom.
    pub fn illustrative(inlet_m: f64, outlet_m: f64) -> Self {
        Self {
            inlet: CircuitHeader::illustrative(inlet_m),
            outlet: CircuitHeader::illustrative(outlet_m),
        }
    }

    pub fn validate(&self) -> Result<()> {
        self.inlet.validate("inlet")?;
        self.outlet.validate("outlet")
    }
}

/// Ordered parallel paths between a common inlet and outlet junction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CircuitLayout {
    pub branches: Vec<Circuit>,
}

impl CircuitLayout {
    /// The circuit of a tube, whether it lies on a second path's own
    /// passes, and its index in that path.
    pub fn locate(&self, row: u32, position: u32) -> Option<(usize, bool, usize)> {
        let at = |passes: &[TubePass]| {
            passes
                .iter()
                .position(|p| p.row == row && p.position == position)
        };
        self.branches
            .iter()
            .enumerate()
            .find_map(|(circuit, branch)| {
                at(&branch.passes)
                    .map(|index| (circuit, false, index))
                    .or_else(|| {
                        let second = branch.second_inlet.as_ref()?;
                        at(&second.passes).map(|index| (circuit, true, index))
                    })
            })
    }

    /// Joins circuits `first` and `second` at a Y-joint, in the place of the
    /// earlier of the two. The layout is unchanged if they cannot join.
    pub fn join_y(
        &mut self,
        geometry: &RoundTube,
        first: usize,
        second: usize,
        at: YJoin,
    ) -> Result<()> {
        if first == second || first.max(second) >= self.branches.len() {
            return Err(Error::Input("choose two different circuits to join".into()));
        }
        let mut joined = self.clone();
        let (low, high) = (first.min(second), first.max(second));
        let b = joined.branches.remove(high);
        let a = joined.branches.remove(low);
        let (a, b) = if first < second { (a, b) } else { (b, a) };
        joined.branches.insert(low, Circuit::join_y(a, b, at)?);
        joined.validate(geometry)?;
        *self = joined;
        Ok(())
    }

    /// Joins neighbouring circuits in pairs, 1 with 2, 3 with 4 and so on, at
    /// Y-joints. An odd last circuit stays on its own, and subcooling circuits,
    /// which follow the others, are left alone.
    pub fn join_pairs(&mut self, geometry: &RoundTube, at: YJoin) -> Result<()> {
        let mut joined = self.clone();
        let mut index = 0;
        while index + 1 < joined.branches.len() && !joined.branches[index + 1].subcooling {
            joined.join_y(geometry, index, index + 1, at)?;
            joined.arrange_joint(geometry, index);
            index += 1;
        }
        joined.validate(geometry)?;
        *self = joined;
        Ok(())
    }

    /// Arranges the Y-joint of circuit `index` as coils are built. Each path
    /// and the joined passes go along their rows the way that makes the tubing
    /// at the header end shortest: the U-joints, the distance between the two
    /// tubes the Y fitting joins, and the way from its middle to the first
    /// joined tube. Two paths side by side therefore end at neighbouring
    /// tubes, and no U-joint spans over a tube the fitting needs. Where ways
    /// are as short, the paths keep theirs and the joined passes rise. The
    /// tubes of each path, and the order of its rows, are unchanged.
    fn arrange_joint(&mut self, geometry: &RoundTube, index: usize) {
        let (pt, pl) = (
            geometry.transverse_pitch_m.0,
            geometry.longitudinal_pitch_m.0,
        );
        let Some(circuit) = self.branches.get_mut(index) else {
            return;
        };
        let Some(tee) = circuit.tee().filter(|&t| t > 0) else {
            return;
        };
        let Some(inlet) = circuit.second_inlet.as_mut() else {
            return;
        };
        let (path, joined) = circuit.passes.split_at_mut(tee);
        let (Some(one), Some(two)) = (Runs::new(path, pt, pl), Runs::new(&inlet.passes, pt, pl))
        else {
            return;
        };
        let shorter = |a: f64, b: f64| a < b - 1e-9 * (1.0 + a);
        // A path that ends as it does now, and one that ends the other way:
        // the length of its U-joints, the ways of its runs and its last tube.
        let ends = |runs: &Runs, passes: &[TubePass]| {
            let (first, last) = runs.present_ways(passes);
            [last, !last].map(|last| {
                let kept = runs.shortest(first, Some(last));
                let turned = runs.shortest(!first, Some(last));
                let (length, ways) = if shorter(turned.0, kept.0) {
                    turned
                } else {
                    kept
                };
                (length, ways, runs.end(last))
            })
        };
        let after = Runs::new(joined, pt, pl);
        let starts = after.as_ref().map(|runs| {
            [true, false].map(|first| {
                let (length, ways) = runs.shortest(first, None);
                (length, ways, runs.entry(0, first))
            })
        });
        let (first_ends, second_ends) = (ends(&one, path), ends(&two, &inlet.passes));
        let mut best: Option<(f64, [&[bool]; 3])> = None;
        for a in &first_ends {
            for b in &second_ends {
                let fitting = a.0 + b.0 + one.apart(a.2, b.2);
                let middle = [0.5 * (a.2[0] + b.2[0]), 0.5 * (a.2[1] + b.2[1])];
                let options: Vec<(f64, &[bool])> = match &starts {
                    Some(starts) => starts
                        .iter()
                        .map(|j| (fitting + j.0 + one.apart(middle, j.2), j.1.as_slice()))
                        .collect(),
                    None => vec![(fitting, &[])],
                };
                for (length, joined_ways) in options {
                    if best.is_none_or(|(least, _)| shorter(length, least)) {
                        best = Some((length, [&a.1, &b.1, joined_ways]));
                    }
                }
            }
        }
        let Some((_, [path_ways, inlet_ways, joined_ways])) = best else {
            return;
        };
        one.write(path_ways, path);
        two.write(inlet_ways, &mut inlet.passes);
        if let Some(after) = &after {
            after.write(joined_ways, joined);
        }
    }

    /// Like `join_pairs`, but a pair that cannot join at `at`, such as one
    /// that lost its last-row hairpins to subcooling circuits, joins at the
    /// outlet instead. Returns how many pairs joined at the outlet instead.
    pub fn join_pairs_or_at_outlet(&mut self, geometry: &RoundTube, at: YJoin) -> Result<usize> {
        let mut joined = self.clone();
        let (mut index, mut moved) = (0, 0);
        while index + 1 < joined.branches.len() && !joined.branches[index + 1].subcooling {
            if let Err(error) = joined.join_y(geometry, index, index + 1, at) {
                if at == YJoin::Outlet {
                    return Err(error);
                }
                joined.join_y(geometry, index, index + 1, YJoin::Outlet)?;
                moved += 1;
            }
            joined.arrange_joint(geometry, index);
            index += 1;
        }
        joined.validate(geometry)?;
        *self = joined;
        Ok(moved)
    }

    /// Turns the refrigerant around in circuit `index`, so that it enters
    /// where it left. A single-path circuit runs backwards through the same
    /// tubes. A circuit joined at a Y-joint cannot, as its joint would split
    /// the flow: its passes are mirrored across the rows instead, row 1
    /// becoming the last row, which keeps the joint and needs the circuit to
    /// hold the same positions in the mirrored rows. The layout is unchanged
    /// if the result is not a valid layout.
    pub fn reverse_circuit(&mut self, geometry: &RoundTube, index: usize) -> Result<()> {
        let Some(circuit) = self.branches.get(index) else {
            return Ok(());
        };
        let joined = circuit.second_inlet.is_some();
        let turned = match circuit.reversed() {
            Some(turned) => turned,
            None => {
                let mut turned = circuit.clone();
                let last = geometry.rows.saturating_sub(1);
                let mirror = |pass: &mut TubePass| pass.row = last.saturating_sub(pass.row);
                turned.passes.iter_mut().for_each(mirror);
                if let Some(second) = turned.second_inlet.as_mut() {
                    second.passes.iter_mut().for_each(mirror);
                }
                turned
            }
        };
        let mut next = self.clone();
        next.branches[index] = turned;
        next.validate(geometry).map_err(|error| {
            if joined {
                Error::Input(format!(
                    "circuit {} is joined at a Y-joint, so it is turned around by swapping row 1 with row {}, but it does not hold the same tube positions in the swapped rows ({error}). Separate it, reverse each circuit and join them again",
                    index + 1,
                    geometry.rows
                ))
            } else {
                error
            }
        })?;
        *self = next;
        Ok(())
    }

    /// The row of the subcooling circuits, if there are any.
    pub fn subcooling_row(&self) -> Option<u32> {
        self.branches
            .iter()
            .find(|circuit| circuit.subcooling)
            .and_then(|circuit| circuit.passes.first())
            .map(|pass| pass.row)
    }

    /// Makes `spec.circuits` hairpins at one end of an outer row into
    /// subcooling circuits of one hairpin each, taking them from the circuits
    /// that held them. The subcooling circuits follow the others. Reserve
    /// them before joining circuits at Y-joints.
    pub fn reserve_subcooling(&mut self, geometry: &RoundTube, spec: Subcooling) -> Result<()> {
        if geometry.rows < 2 {
            return Err(Error::Input(
                "subcooling circuits need a coil of two or more rows".into(),
            ));
        }
        if self.branches.iter().any(|circuit| circuit.subcooling) {
            return Err(Error::Input(
                "the layout already has subcooling circuits".into(),
            ));
        }
        let hairpins = geometry.tubes_per_row / 2;
        if spec.circuits == 0 || spec.circuits >= hairpins as usize {
            return Err(Error::Input(format!(
                "choose 1–{} subcooling circuits: the rest of the row stays with the other circuits",
                hairpins.saturating_sub(1)
            )));
        }
        let row = spec.row.index(geometry.rows);
        let mut next = self.clone();
        let mut added = Vec::with_capacity(spec.circuits);
        for k in 0..spec.circuits as u32 {
            let hairpin = match spec.end {
                CoilEnd::Bottom => k,
                CoilEnd::Top => hairpins - 1 - k,
            };
            let (a, b) = (2 * hairpin, 2 * hairpin + 1);
            for position in [a, b] {
                let Some((circuit, second, index)) = next.locate(row, position) else {
                    return Err(Error::Input(format!(
                        "row {}, tube {} is in no circuit",
                        row + 1,
                        position + 1
                    )));
                };
                if second || next.branches[circuit].second_inlet.is_some() {
                    return Err(Error::Input(
                        "reserve subcooling hairpins before joining circuits at Y-joints".into(),
                    ));
                }
                next.branches[circuit].passes.remove(index);
            }
            added.push(Circuit {
                inlet_loss_k: 0.0,
                passes: vec![
                    TubePass {
                        row,
                        position: a,
                        reverse_axial: false,
                    },
                    TubePass {
                        row,
                        position: b,
                        reverse_axial: true,
                    },
                ],
                second_inlet: None,
                subcooling: true,
            });
        }
        next.branches.retain(|circuit| !circuit.passes.is_empty());
        next.branches.extend(added);
        next.validate(geometry)?;
        *self = next;
        Ok(())
    }

    /// The arrangement of the subcooling circuits when they are single
    /// hairpins at one end of an outer row, as `reserve_subcooling` makes
    /// them. `None` without subcooling circuits or for any other arrangement.
    pub fn subcooling(&self, geometry: &RoundTube) -> Option<Subcooling> {
        let circuits: Vec<&Circuit> = self.branches.iter().filter(|c| c.subcooling).collect();
        let row = circuits.first()?.passes.first()?.row;
        let mut hairpins = Vec::with_capacity(circuits.len());
        for circuit in &circuits {
            let [a, b] = circuit.passes.as_slice() else {
                return None;
            };
            if a.row != row || b.row != row || a.position / 2 != b.position / 2 {
                return None;
            }
            hairpins.push(a.position / 2);
        }
        hairpins.sort_unstable();
        let total = geometry.tubes_per_row / 2;
        let n = hairpins.len() as u32;
        let end = if hairpins.iter().copied().eq(0..n) {
            CoilEnd::Bottom
        } else if hairpins.iter().copied().eq(total.checked_sub(n)?..total) {
            CoilEnd::Top
        } else {
            return None;
        };
        let row = if row == 0 {
            SubcoolingRow::AirInlet
        } else if row + 1 == geometry.rows {
            SubcoolingRow::AirOutlet
        } else {
            return None;
        };
        Some(Subcooling {
            circuits: circuits.len(),
            row,
            end,
        })
    }

    /// Moves the hairpin holding pass `index` of circuit `circuit` (path 2
    /// when `second`) into circuit `target`, among its passes that carry the
    /// whole flow in air-row order, or into a new circuit numbered last when
    /// `target` is `None`. A circuit's last hairpin may move too: a circuit
    /// left empty is removed and those after it renumbered, as
    /// `Circuit::take_any_hairpin` describes for a Y-joint. Returns the
    /// receiving circuit's index after the move. The layout is unchanged if
    /// the result would not be a valid layout.
    pub fn move_hairpin(
        &mut self,
        geometry: &RoundTube,
        circuit: usize,
        second: bool,
        index: usize,
        target: Option<usize>,
    ) -> Result<usize> {
        if circuit >= self.branches.len() || target.is_some_and(|t| t >= self.branches.len()) {
            return Err(Error::Input("no such circuit".into()));
        }
        if target == Some(circuit) {
            return Err(Error::Input(
                "choose another circuit to move the hairpin to".into(),
            ));
        }
        let mut next = self.clone();
        let inlet_loss_k = next.branches[circuit].inlet_loss_k;
        let hairpin = next.branches[circuit]
            .take_any_hairpin(second, index)
            .ok_or_else(|| Error::Input("no hairpin at that pass".into()))?;
        let mut receiving = match target {
            Some(target) => {
                next.branches[target].insert_hairpin(hairpin);
                target
            }
            None => {
                next.branches
                    .push(Circuit::single(inlet_loss_k, hairpin.to_vec()));
                next.branches.len() - 1
            }
        };
        if next.branches[circuit].passes.is_empty() {
            next.branches.remove(circuit);
            if receiving > circuit {
                receiving -= 1;
            }
        }
        if next.branches.len() > MAX_CIRCUITS {
            return Err(Error::Input(format!(
                "a layout has at most {MAX_CIRCUITS} circuits"
            )));
        }
        next.validate(geometry)?;
        *self = next;
        Ok(receiving)
    }

    /// Moves the hairpin holding pass `index` of circuit `circuit` (path 2
    /// when `second`) one place earlier or, with `later`, later on its path:
    /// an inlet path up to the Y-joint, or the passes after it. The error
    /// says why it has to stay where no hairpin is on that side, or where the
    /// circuit would cross back into a row it has left. The layout is then
    /// unchanged.
    pub fn shift_hairpin(
        &mut self,
        geometry: &RoundTube,
        circuit: usize,
        second: bool,
        index: usize,
        later: bool,
    ) -> Result<()> {
        let mut next = self.clone();
        let Some(branch) = next.branches.get_mut(circuit) else {
            return Err(Error::Input("no such circuit".into()));
        };
        if index >= branch.path_mut(second).len() {
            return Err(Error::Input("no hairpin at that pass".into()));
        }
        let path = match branch.tee() {
            None => "the circuit",
            Some(_) if second => "path 2",
            Some(tee) if index < tee => "path 1",
            Some(_) => "the path after the Y-joint",
        };
        let Some((own, other)) = branch.swap_hairpins(second, index, later) else {
            let place = if later { "last" } else { "first" };
            return Err(Error::Input(format!(
                "this is the {place} hairpin of {path}"
            )));
        };
        next.validate(geometry).map_err(|error| {
            if own == other {
                return error;
            }
            let neighbour = if later {
                "the next hairpin"
            } else {
                "the hairpin before it"
            };
            Error::Input(format!(
                "{neighbour} is in row {}, and a circuit crosses the rows in one direction",
                other + 1
            ))
        })?;
        *self = next;
        Ok(())
    }

    /// Orders the hairpins of circuit `index` row by row along the tube
    /// positions; see `Circuit::tidy`. A Y-joint is then arranged as generated
    /// ones are, so that it joins neighbouring tubes where it can. The layout
    /// is unchanged if the result would not be valid.
    pub fn tidy_circuit(&mut self, geometry: &RoundTube, index: usize) -> Result<()> {
        let Some(circuit) = self.branches.get(index) else {
            return Ok(());
        };
        let mut tidied = circuit.clone();
        tidied.tidy(
            geometry.transverse_pitch_m.0,
            geometry.longitudinal_pitch_m.0,
        );
        let mut next = self.clone();
        next.branches[index] = tidied;
        next.arrange_joint(geometry, index);
        next.validate(geometry)?;
        *self = next;
        Ok(())
    }

    /// Separates the Y-joint of circuit `index` into two circuits. The second
    /// follows the first.
    pub fn separate(&mut self, index: usize) -> Result<()> {
        if self.branches.len() >= MAX_CIRCUITS {
            return Err(Error::Input(format!(
                "a layout has at most {MAX_CIRCUITS} circuits"
            )));
        }
        let Some(circuit) = self.branches.get(index).cloned() else {
            return Ok(());
        };
        let (first, second) = circuit.separate();
        self.branches[index] = first;
        if let Some(second) = second {
            self.branches.insert(index + 1, second);
        }
        Ok(())
    }

    /// Hairpin circuits in bands of whole hairpins, each running through
    /// every row with the air. Circuits enter and leave at the header end.
    pub fn parallel(geometry: &RoundTube, count: usize) -> Result<Self> {
        Self::check_size(geometry)?;
        if !geometry.tubes_per_row.is_multiple_of(2) {
            return Err(Error::Input(format!(
                "hairpin circuits need an even number of tubes per row; this coil has {}",
                geometry.tubes_per_row
            )));
        }
        let hairpins = u64::from(geometry.tubes_per_row / 2);
        if count == 0 || count > MAX_CIRCUITS || count as u64 > hairpins {
            return Err(Error::Input(format!(
                "generate 1–{} circuits with at least one hairpin per row in each",
                MAX_CIRCUITS.min(hairpins as usize)
            )));
        }
        Self::bands(geometry, count, |index| {
            let from = (index * hairpins / count as u64) as u32;
            let to = ((index + 1) * hairpins / count as u64) as u32;
            (2 * from, 2 * to)
        })
    }

    /// Hairpin circuits whose length changes steadily over the coil height,
    /// tube position 0 being the bottom. `ratio` is the hairpins per circuit at
    /// the bottom over those at the top, so a ratio above 1 gives short
    /// circuits at the top. A ratio of 1 gives the bands of `parallel`.
    pub fn tapered(geometry: &RoundTube, count: usize, ratio: f64) -> Result<Self> {
        if !(MIN_LENGTH_RATIO..=MAX_LENGTH_RATIO).contains(&ratio) {
            return Err(Error::Input(format!(
                "the circuit length ratio must be {MIN_LENGTH_RATIO}–{MAX_LENGTH_RATIO}"
            )));
        }
        if ratio == 1.0 || count <= 1 {
            return Self::parallel(geometry, count);
        }
        // Checks the count and the tubes.
        Self::parallel(geometry, count)?;
        // Ideal sizes fall geometrically from the bottom to the top. Whole
        // hairpins go by largest remainder, with at least one per circuit.
        let hairpins = (geometry.tubes_per_row / 2) as usize;
        let weight = |i: usize| ratio.powf(-(i as f64) / (count - 1) as f64);
        let total: f64 = (0..count).map(weight).sum();
        let ideal: Vec<f64> = (0..count)
            .map(|i| hairpins as f64 * weight(i) / total)
            .collect();
        let mut sizes: Vec<usize> = ideal
            .iter()
            .map(|x| ((x + 1e-9).floor() as usize).max(1))
            .collect();
        let excess = |i: usize, sizes: &[usize]| ideal[i] - sizes[i] as f64;
        while sizes.iter().sum::<usize>() < hairpins {
            let i = (0..count)
                .max_by(|&a, &b| {
                    excess(a, &sizes)
                        .total_cmp(&excess(b, &sizes))
                        .then(b.cmp(&a))
                })
                .expect("circuits");
            sizes[i] += 1;
        }
        while sizes.iter().sum::<usize>() > hairpins {
            let i = (0..count)
                .filter(|&i| sizes[i] > 1)
                .min_by(|&a, &b| {
                    excess(a, &sizes)
                        .total_cmp(&excess(b, &sizes))
                        .then(b.cmp(&a))
                })
                .expect("a circuit with more than one hairpin");
            sizes[i] -= 1;
        }
        // Rounding must not reverse the trend.
        if ratio > 1.0 {
            sizes.sort_unstable_by(|a, b| b.cmp(a));
        } else {
            sizes.sort_unstable();
        }
        let mut starts = vec![0];
        for size in &sizes {
            starts.push(starts.last().expect("start") + size);
        }
        Self::bands(geometry, count, |index| {
            let i = index as usize;
            (2 * starts[i] as u32, 2 * starts[i + 1] as u32)
        })
    }

    /// Whether the refrigerant enters against the air: every circuit that
    /// crosses rows crosses them against the air, and there is one. A circuit
    /// that stays in one row, as beside subcooling circuits, has no direction
    /// of its own.
    pub fn flows_against_air(&self) -> bool {
        let main = self.branches.iter().filter(|circuit| !circuit.subcooling);
        let mut ways = main.flat_map(Circuit::crossings).flatten();
        ways.next() == Some(true) && ways.all(|against| against)
    }

    /// Reverses the flow in every circuit, so that circuits flowing with the
    /// air flow against it and the other way around.
    pub fn reverse_flow(&mut self) {
        for circuit in &mut self.branches {
            circuit.passes.reverse();
            for pass in &mut circuit.passes {
                pass.reverse_axial = !pass.reverse_axial;
            }
        }
    }

    /// One serpentine path through every tube, row by row with the air. With
    /// an even number of tubes per row it is a hairpin path.
    pub fn serpentine(geometry: &RoundTube) -> Result<Self> {
        Self::check_size(geometry)?;
        Self::bands(geometry, 1, |_| (0, geometry.tubes_per_row))
    }

    fn bands(geometry: &RoundTube, count: usize, band: impl Fn(u64) -> (u32, u32)) -> Result<Self> {
        let mut branches = Vec::with_capacity(count);
        for index in 0..count as u64 {
            let (from, to) = band(index);
            let capacity = usize::try_from(u64::from(to - from) * u64::from(geometry.rows))
                .map_err(|_| Error::Input("circuit size exceeds the addressable range".into()))?;
            let mut passes = Vec::new();
            passes
                .try_reserve_exact(capacity)
                .map_err(|_| Error::Input("cannot allocate generated circuits".into()))?;
            for row in 0..geometry.rows {
                for offset in 0..to - from {
                    let position = if row.is_multiple_of(2) {
                        from + offset
                    } else {
                        to - 1 - offset
                    };
                    passes.push(TubePass {
                        row,
                        position,
                        reverse_axial: !passes.len().is_multiple_of(2),
                    });
                }
            }
            branches.push(Circuit::single(0.0, passes));
        }
        Ok(Self { branches })
    }

    pub fn validate(&self, geometry: &RoundTube) -> Result<()> {
        let required = Self::check_size(geometry)?;
        if self.branches.is_empty() || self.branches.len() > MAX_CIRCUITS {
            return Err(Error::Input(format!(
                "layout requires 1–{MAX_CIRCUITS} nonempty circuits"
            )));
        }
        let supplied: usize = self.branches.iter().map(Circuit::tube_count).sum();
        if required != supplied as u64 {
            return Err(Error::Input(
                "circuit layout must assign every tube exactly once".into(),
            ));
        }
        let positions = geometry.tubes_per_row as usize;
        let mut seen = Vec::new();
        seen.try_reserve_exact(supplied)
            .map_err(|_| Error::Input("cannot allocate circuit validation storage".into()))?;
        seen.resize(supplied, false);
        for (index, branch) in self.branches.iter().enumerate() {
            let name = format!("circuit {}", index + 1);
            nonnegative("circuit inlet loss coefficient", branch.inlet_loss_k)?;
            if branch.passes.is_empty() {
                return Err(Error::Input(format!("{name} is empty")));
            }
            for step in branch.all_passes() {
                if step.row >= geometry.rows || step.position >= geometry.tubes_per_row {
                    return Err(Error::Input(format!(
                        "{name} refers to an out-of-bounds tube"
                    )));
                }
                let key = step.row as usize * positions + step.position as usize;
                if std::mem::replace(&mut seen[key], true) {
                    return Err(Error::Input(format!(
                        "duplicate assignment at row {}, tube {}",
                        step.row + 1,
                        step.position + 1
                    )));
                }
            }
            check_path(&name, &branch.passes)?;
            if let Some(second) = &branch.second_inlet {
                nonnegative("second path inlet loss coefficient", second.inlet_loss_k)?;
                if second.passes.is_empty()
                    || second.joins_at_pass == 0
                    || second.joins_at_pass > branch.passes.len()
                {
                    return Err(Error::Input(format!(
                        "{name}: both paths of a Y-joint need their own tubes, and the joint must be within the circuit or at its outlet"
                    )));
                }
                check_tee(&name, branch)?;
                let path = branch.second_path().unwrap_or_default();
                check_path(&format!("{name} second path"), &path)?;
                if opposite(branch.crossings()) {
                    return Err(Error::Unsupported(format!(
                        "{name}: both paths of a Y-joint must cross the air rows in the same direction"
                    )));
                }
            }
        }
        self.validate_subcooling(geometry)?;
        self.validate_hairpins(geometry)
    }

    /// Subcooling circuits are single paths in one outer row, all the same,
    /// fed by at least one other circuit through the liquid header.
    fn validate_subcooling(&self, geometry: &RoundTube) -> Result<()> {
        let mut row = None;
        for (index, branch) in self.branches.iter().enumerate() {
            if !branch.subcooling {
                continue;
            }
            let name = format!("circuit {}", index + 1);
            if branch.second_inlet.is_some() {
                return Err(Error::Input(format!(
                    "{name}: a subcooling circuit cannot be joined at a Y-joint"
                )));
            }
            let own = branch.passes[0].row;
            if branch.passes.iter().any(|pass| pass.row != own) {
                return Err(Error::Input(format!(
                    "{name}: a subcooling circuit stays in one row"
                )));
            }
            if own != 0 && own + 1 != geometry.rows {
                return Err(Error::Input(format!(
                    "{name}: subcooling circuits go in row 1 or row {}, where the air enters or leaves, not in a middle row",
                    geometry.rows
                )));
            }
            match row {
                None => row = Some(own),
                Some(row) if row != own => {
                    return Err(Error::Input(
                        "subcooling circuits must all be in the same row".into(),
                    ));
                }
                Some(_) => {}
            }
        }
        if row.is_some() && self.branches.iter().all(|branch| branch.subcooling) {
            return Err(Error::Input(
                "subcooling circuits need at least one other circuit to fill the liquid header"
                    .into(),
            ));
        }
        Ok(())
    }

    /// Every tube is a leg of a hairpin that joins tubes 1–2, 3–4, … of one
    /// row at the far end. Paths start and end at the header end, where
    /// U-joints, Y-joints and headers join hairpin ends in any row.
    pub fn validate_hairpins(&self, geometry: &RoundTube) -> Result<()> {
        if !geometry.tubes_per_row.is_multiple_of(2) {
            return Err(Error::Input(format!(
                "hairpin circuits need an even number of tubes per row; this coil has {}",
                geometry.tubes_per_row
            )));
        }
        for (index, branch) in self.branches.iter().enumerate() {
            let name = format!("circuit {}", index + 1);
            check_tee(&name, branch)?;
            check_hairpins(&name, &branch.passes)?;
            if let Some(path) = branch.second_path() {
                check_hairpins(&format!("{name} second path"), &path)?;
            }
        }
        Ok(())
    }

    fn check_size(geometry: &RoundTube) -> Result<u64> {
        let count = u64::from(geometry.rows) * u64::from(geometry.tubes_per_row);
        if count == 0 || count > MAX_TUBE_PASSES {
            return Err(Error::Input(format!(
                "circuit geometry requires 1–{MAX_TUBE_PASSES} tube legs"
            )));
        }
        Ok(count)
    }
}

/// Whether both paths cross the rows, one with the air and one against it.
fn opposite(ways: [Option<bool>; 2]) -> bool {
    matches!(ways, [Some(first), Some(second)] if first != second)
}

/// Consecutive tubes meet at one axial end, and the path crosses the rows in
/// one direction.
fn check_path(name: &str, path: &[TubePass]) -> Result<()> {
    let against = path
        .first()
        .zip(path.last())
        .is_some_and(|(first, last)| first.row > last.row);
    for pair in path.windows(2) {
        let (prior, step) = (pair[0], pair[1]);
        if prior.reverse_axial == step.reverse_axial {
            return Err(Error::Input(format!(
                "{name} must connect consecutive tubes at the same axial end"
            )));
        }
        if prior.row != step.row && (prior.row > step.row) != against {
            return Err(Error::Unsupported(format!(
                "{name} must traverse air rows in one direction"
            )));
        }
    }
    Ok(())
}

/// Both paths reach the Y-joint leaving a hairpin at the header end.
fn check_tee(name: &str, branch: &Circuit) -> Result<()> {
    let Some(tee) = branch.tee() else {
        return Ok(());
    };
    let first = tee.checked_sub(1).and_then(|i| branch.passes.get(i));
    let second = branch.second_inlet.as_ref().and_then(|s| s.passes.last());
    if !first
        .zip(second)
        .is_some_and(|(a, b)| a.reverse_axial && b.reverse_axial)
    {
        return Err(Error::Input(format!(
            "{name} Y-joint must be at the header end, after whole hairpins of both paths"
        )));
    }
    Ok(())
}

fn check_hairpins(name: &str, path: &[TubePass]) -> Result<()> {
    if path.first().is_some_and(|first| first.reverse_axial) {
        return Err(Error::Input(format!(
            "{name} must enter its first tube from the header end (+X flow)"
        )));
    }
    if path.last().is_some_and(|last| !last.reverse_axial) {
        return Err(Error::Input(format!(
            "{name} must leave its last tube at the header end (−X flow)"
        )));
    }
    for pair in path.windows(2) {
        let (prior, step) = (pair[0], pair[1]);
        if !prior.reverse_axial
            && (step.row != prior.row || step.position != hairpin_partner(prior.position))
        {
            return Err(Error::Input(format!(
                "{name}: row {}, tube {} must continue through its hairpin to tube {} of the same row; at the far end only hairpin bends join tubes",
                prior.row + 1,
                prior.position + 1,
                hairpin_partner(prior.position) + 1
            )));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaceTile {
    pub mass_flux_weight: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dry_bulb_k: Option<TemperatureK>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub humidity: Option<HumidityInput>,
}

impl Default for FaceTile {
    fn default() -> Self {
        Self {
            mass_flux_weight: 1.0,
            dry_bulb_k: None,
            humidity: None,
        }
    }
}

/// Uniform rectangular tiles, X varying fastest, Y starting at the bottom.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AirFaceMap {
    pub x_tiles: u32,
    pub y_tiles: u32,
    pub tiles: Vec<FaceTile>,
}

impl AirFaceMap {
    pub fn validate(&self, dry_bulb: TemperatureK, humidity: HumidityInput) -> Result<()> {
        let valid = 1..=MAX_FACE_DIVISIONS;
        if !valid.contains(&self.x_tiles)
            || !valid.contains(&self.y_tiles)
            || self.tiles.len() != (self.x_tiles * self.y_tiles) as usize
        {
            return Err(Error::Input(format!(
                "air face map must have 1–{MAX_FACE_DIVISIONS} tiles per axis and a value for each tile"
            )));
        }
        for tile in &self.tiles {
            positive("air face relative mass flux", tile.mass_flux_weight)?;
            let temperature = tile.dry_bulb_k.unwrap_or(dry_bulb);
            positive("air face absolute temperature", temperature.0)?;
            validate_humidity(temperature, tile.humidity.unwrap_or(humidity))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Project;

    /// Hairpins per circuit, from the bottom.
    fn sizes(layout: &CircuitLayout) -> Vec<usize> {
        layout
            .branches
            .iter()
            .map(|c| c.passes.iter().filter(|p| p.row == 0).count() / 2)
            .collect()
    }

    #[test]
    fn analytical_tapered_circuits_shorten_toward_the_top() {
        let mut geometry = Project::illustrative().geometry;
        (geometry.rows, geometry.tubes_per_row) = (3, 54);
        for count in [2, 10, 18, 27] {
            let even = CircuitLayout::tapered(&geometry, count, 1.0).unwrap();
            assert_eq!(even, CircuitLayout::parallel(&geometry, count).unwrap());
        }
        // Twice as long at the bottom: nine circuits of two hairpins below
        // nine of one.
        let layout = CircuitLayout::tapered(&geometry, 18, 2.0).unwrap();
        layout.validate(&geometry).unwrap();
        assert_eq!(sizes(&layout), [[2; 9], [1; 9]].concat());
        for (count, ratio) in [(10, 3.0), (16, 0.4), (27, 10.0), (5, 0.1)] {
            let layout = CircuitLayout::tapered(&geometry, count, ratio).unwrap();
            layout.validate(&geometry).unwrap();
            let s = sizes(&layout);
            assert_eq!(s.iter().sum::<usize>(), 27);
            assert!(s.iter().all(|&n| n >= 1));
            let longer_at_bottom = s.windows(2).all(|w| w[0] >= w[1]);
            let longer_at_top = s.windows(2).all(|w| w[0] <= w[1]);
            assert!(if ratio > 1.0 {
                longer_at_bottom
            } else {
                longer_at_top
            });
            // 27 circuits of 27 hairpins can only have one each.
            assert_eq!(
                s.first() == s.last(),
                count == 27,
                "{count} at {ratio}: {s:?}"
            );
        }
        for ratio in [0.05, 11.0, f64::NAN] {
            assert!(CircuitLayout::tapered(&geometry, 10, ratio).is_err());
        }
        assert!(CircuitLayout::tapered(&geometry, 28, 2.0).is_err());
    }

    #[test]
    fn analytical_generated_y_joints_join_neighbouring_tubes() {
        // Circuits of two and three hairpins per row. At every joint the two
        // paths end one tube apart, their U-joints within a row join
        // neighbouring tubes, and those between rows join the same position.
        let mut geometry = Project::illustrative().geometry;
        for (rows, tubes, count) in [(1, 8, 2), (2, 12, 2), (3, 8, 2), (3, 24, 4), (4, 12, 3)] {
            (geometry.rows, geometry.tubes_per_row) = (rows, tubes);
            for against in [false, true] {
                let mut separate = CircuitLayout::parallel(&geometry, count).unwrap();
                if against {
                    separate.reverse_flow();
                }
                for at in (1..rows.max(2) - 1)
                    .map(YJoin::AfterRow)
                    .chain([YJoin::Outlet])
                {
                    let mut layout = separate.clone();
                    layout.join_pairs(&geometry, at).unwrap();
                    for (index, circuit) in layout.branches.iter().enumerate() {
                        let Some(second) = &circuit.second_inlet else {
                            continue;
                        };
                        let tag = format!("{rows}x{tubes}, {count}, {against}, {at:?}, {index}");
                        let (one, joined) = circuit.passes.split_at(second.joins_at_pass);
                        let (a, b) = (one.last().unwrap(), second.passes.last().unwrap());
                        assert_eq!(a.row, b.row, "{tag}");
                        assert_eq!(a.position.abs_diff(b.position), 1, "{tag}");
                        for path in [one, joined, &second.passes] {
                            for joint in path.windows(2).filter(|w| w[0].reverse_axial) {
                                let apart = joint[0].position.abs_diff(joint[1].position);
                                let row = joint[0].row == joint[1].row;
                                assert_eq!(apart, u32::from(row), "{tag}: {joint:?}");
                            }
                        }
                        // Each path keeps the tubes and the order of rows of
                        // the circuit it was.
                        for (path, circuit) in [(one, 2 * index), (&second.passes, 2 * index + 1)] {
                            let was = &separate.branches[circuit].passes[..path.len()];
                            let rows = |p: &[TubePass]| p.iter().map(|q| q.row).collect::<Vec<_>>();
                            assert_eq!(rows(path), rows(was), "{tag}");
                            let sorted = |p: &[TubePass]| {
                                let mut tubes: Vec<_> =
                                    p.iter().map(|q| (q.row, q.position)).collect();
                                tubes.sort_unstable();
                                tubes
                            };
                            assert_eq!(sorted(path), sorted(was), "{tag}");
                        }
                    }
                    // Tidying a generated joint changes nothing.
                    let generated = layout.clone();
                    for index in 0..layout.branches.len() {
                        layout.tidy_circuit(&geometry, index).unwrap();
                    }
                    assert_eq!(layout, generated);
                }
            }
        }
    }

    /// The coil's bands, each cut after `cut` rows into two circuits, all
    /// flowing with or against the air.
    fn cut_by_rows(geometry: &RoundTube, bands: usize, cut: u32, against: bool) -> CircuitLayout {
        let mut branches = Vec::new();
        for band in CircuitLayout::parallel(geometry, bands).unwrap().branches {
            let (near, far): (Vec<_>, Vec<_>) =
                band.passes.into_iter().partition(|pass| pass.row < cut);
            branches.extend([near, far].map(|passes| Circuit::single(0.0, passes)));
        }
        let mut layout = CircuitLayout { branches };
        if against {
            layout.reverse_flow();
        }
        layout.validate(geometry).unwrap();
        layout
    }

    fn crosses_rows(circuit: &Circuit) -> bool {
        circuit.passes[0].row != circuit.passes.last().unwrap().row
    }

    #[test]
    fn analytical_circuits_in_different_rows_join_at_the_outlet_in_either_order() {
        // The circuit selected first is path 1. Nothing else depends on the
        // order, whatever rows the two are in and whichever way they flow.
        let mut geometry = Project::illustrative().geometry;
        let mut joined = 0;
        for rows in 2..=4 {
            (geometry.rows, geometry.tubes_per_row) = (rows, 8);
            for cut in 1..rows {
                for against in [false, true] {
                    let layout = cut_by_rows(&geometry, 2, cut, against);
                    for (first, second) in (0..16)
                        .map(|k| (k / 4, k % 4))
                        .filter(|(first, second)| first != second)
                    {
                        let tag = format!("{rows} rows, {cut}, {against}, {first} and {second}");
                        let mut next = layout.clone();
                        next.join_y(&geometry, first, second, YJoin::Outlet)
                            .unwrap_or_else(|error| panic!("{tag}: {error}"));
                        assert_eq!(next.branches.len(), 3, "{tag}");
                        let circuit = &next.branches[first.min(second)];
                        assert!(circuit.joins_at_outlet(), "{tag}");
                        let own = [&layout.branches[first], &layout.branches[second]];
                        assert_eq!(circuit.passes, own[0].passes, "{tag}");
                        let inlet = circuit.second_inlet.as_ref().unwrap();
                        assert_eq!(inlet.passes, own[1].passes, "{tag}");
                        // One row has no direction of its own.
                        let crossing = own.iter().any(|circuit| crosses_rows(circuit));
                        assert_eq!(circuit.flows_against_air(), against && crossing, "{tag}");
                        joined += 1;
                    }
                }
            }
        }
        assert_eq!(joined, 144);
    }

    #[test]
    fn analytical_generated_pairs_join_beside_subcooling_circuits() {
        // Subcooling circuits take hairpins from the circuits beside them. On
        // two rows that leaves a circuit in one row beside one that crosses
        // both, and the generator joins the two.
        let mut settings = Vec::new();
        for (rows, hairpins) in [(2, 4), (2, 7), (3, 6), (4, 5)] {
            for count in 2..=hairpins {
                for circuits in 1..=3 {
                    for row in [SubcoolingRow::AirInlet, SubcoolingRow::AirOutlet] {
                        for end in [CoilEnd::Bottom, CoilEnd::Top] {
                            let spec = Subcooling { circuits, row, end };
                            settings.push((rows, hairpins as u32, count, spec));
                        }
                    }
                }
            }
        }
        let mut geometry = Project::illustrative().geometry;
        let mut unlike = 0;
        for (rows, hairpins, count, spec) in settings {
            (geometry.rows, geometry.tubes_per_row) = (rows, 2 * hairpins);
            for against in [false, true] {
                let mut layout = CircuitLayout::parallel(&geometry, count).unwrap();
                layout.reserve_subcooling(&geometry, spec).unwrap();
                if against {
                    layout.reverse_flow();
                }
                let main = layout.branches.len() - spec.circuits;
                for at in (1..rows - 1).map(YJoin::AfterRow).chain([YJoin::Outlet]) {
                    let tag = format!("{rows}, {count}, {spec:?}, {against}, {at:?}");
                    let mut joined = layout.clone();
                    joined
                        .join_pairs_or_at_outlet(&geometry, at)
                        .unwrap_or_else(|error| panic!("{tag}: {error}"));
                    let left = joined.branches.len() - spec.circuits;
                    assert_eq!(left, main.div_ceil(2), "{tag}");
                    // The circuits that stay in one row leave the direction
                    // of the coil to the others.
                    assert_eq!(layout.flows_against_air(), against, "{tag}");
                    assert_eq!(joined.flows_against_air(), against, "{tag}");
                    for circuit in joined.branches.iter().filter(|c| c.second_inlet.is_some()) {
                        let ways = circuit.crossings();
                        let both = ways.contains(&None) && ways.contains(&Some(against));
                        unlike += usize::from(against && both);
                    }
                }
            }
        }
        assert!(unlike > 0);
    }

    #[test]
    fn analytical_a_layout_flows_against_the_air_when_every_crossing_circuit_does() {
        let mut geometry = Project::illustrative().geometry;
        (geometry.rows, geometry.tubes_per_row) = (3, 8);
        for against in [false, true] {
            let mut layout = cut_by_rows(&geometry, 2, 1, against);
            assert_eq!(layout.flows_against_air(), against);
            // One of the two circuits that cross rows turns around.
            layout.reverse_circuit(&geometry, 1).unwrap();
            assert!(!layout.flows_against_air());
        }
        // In one row there is no direction.
        geometry.rows = 1;
        let mut layout = CircuitLayout::parallel(&geometry, 2).unwrap();
        assert!(!layout.flows_against_air());
        layout.reverse_flow();
        assert!(!layout.flows_against_air());
    }

    #[test]
    fn analytical_refused_joints_name_the_rule_that_forbids_them() {
        let mut geometry = Project::illustrative().geometry;
        (geometry.rows, geometry.tubes_per_row) = (3, 8);
        for against in [false, true] {
            // Circuit 1 is one row and circuit 2 the other two. Neither
            // crosses the middle row on its way to another.
            for cut in [1, 2] {
                let layout = cut_by_rows(&geometry, 1, cut, against);
                for (first, second) in [(0, 1), (1, 0)] {
                    let mut next = layout.clone();
                    let error = next
                        .join_y(&geometry, first, second, YJoin::AfterRow(1))
                        .unwrap_err()
                        .to_string();
                    assert!(error.contains("needs both circuits to enter"), "{error}");
                    assert!(error.ends_with("can join at the outlet instead"), "{error}");
                    assert_eq!(next, layout);
                    next.join_y(&geometry, first, second, YJoin::Outlet)
                        .unwrap();
                }
            }
        }
        // Two circuits that cross the rows in opposite directions.
        let mut layout = CircuitLayout::parallel(&geometry, 2).unwrap();
        layout.reverse_circuit(&geometry, 1).unwrap();
        for (first, second) in [(0, 1), (1, 0)] {
            for at in [YJoin::AfterRow(1), YJoin::Outlet] {
                let error = layout
                    .clone()
                    .join_y(&geometry, first, second, at)
                    .unwrap_err()
                    .to_string();
                assert!(error.contains("in the same direction"), "{error}");
            }
            // The same two paths in a project file.
            let (one, two) = (&layout.branches[first], &layout.branches[second]);
            let mut circuit = one.clone();
            circuit.second_inlet = Some(SecondInlet {
                inlet_loss_k: 0.0,
                passes: two.passes.clone(),
                joins_at_pass: one.passes.len(),
            });
            let file = CircuitLayout {
                branches: vec![circuit],
            };
            let error = file.validate(&geometry).unwrap_err().to_string();
            assert!(
                error.contains("both paths of a Y-joint must cross the air rows in the same"),
                "{error}"
            );
        }
        // A path that turns back into a row it has left.
        let mut layout = CircuitLayout::parallel(&geometry, 1).unwrap();
        layout.branches[0].passes.rotate_left(4);
        let error = layout.validate(&geometry).unwrap_err().to_string();
        assert!(
            error.contains("circuit 1 must traverse air rows in one direction"),
            "{error}"
        );
    }

    #[test]
    fn analytical_edits_of_a_joint_follow_the_path_that_crosses_rows() {
        // Path 1 stays in row 2 and path 2 crosses rows 1 and 2, on a band
        // each. Turning path 2 around is allowed: path 1 goes either way.
        let mut geometry = Project::illustrative().geometry;
        (geometry.rows, geometry.tubes_per_row) = (2, 4);
        let mut layout = CircuitLayout::parallel(&geometry, 2).unwrap();
        layout.move_hairpin(&geometry, 0, false, 0, None).unwrap();
        assert!(!crosses_rows(&layout.branches[0]));
        layout.join_y(&geometry, 0, 1, YJoin::Outlet).unwrap();
        let before = layout.clone();
        layout.shift_hairpin(&geometry, 0, true, 0, true).unwrap();
        assert!(layout.branches[0].flows_against_air());
        // The hairpin of row 1 now joins path 1 behind that of row 2.
        let mut moved = layout.clone();
        moved.move_hairpin(&geometry, 1, false, 0, Some(0)).unwrap();
        let rows: Vec<u32> = moved.branches[0].passes.iter().map(|p| p.row).collect();
        assert_eq!(rows, [1, 1, 0, 0]);
        // Path 1 crosses rows too then, so neither turns around alone.
        for second in [false, true] {
            let error = moved
                .shift_hairpin(&geometry, 0, second, 0, true)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("crosses the rows in one direction"),
                "{error}"
            );
        }
        layout.shift_hairpin(&geometry, 0, true, 0, true).unwrap();
        assert_eq!(layout, before);
    }

    /// Every hairpin of many circuits, one place earlier and one later. It
    /// moves where its neighbour on the path is in the same row, and where
    /// the two are the whole circuit, which then flows the other way. Moving
    /// back restores the layout. Any other move is refused and changes
    /// nothing.
    #[test]
    fn analytical_hairpins_shift_only_where_the_rows_stay_in_order() {
        let mut geometry = Project::illustrative().geometry;
        let (mut moved, mut refused) = (0, 0);
        for (rows, tubes, count) in [(1, 8, 2), (2, 8, 2), (2, 8, 4), (3, 12, 2), (4, 16, 4)] {
            (geometry.rows, geometry.tubes_per_row) = (rows, tubes);
            let plain = CircuitLayout::parallel(&geometry, count).unwrap();
            let mut against = plain.clone();
            against.reverse_flow();
            let mut layouts = vec![plain, against];
            for start in layouts.clone() {
                for at in (1..rows.max(2) - 1)
                    .map(YJoin::AfterRow)
                    .chain([YJoin::Outlet])
                {
                    let mut joined = start.clone();
                    joined.join_pairs(&geometry, at).unwrap();
                    layouts.push(joined);
                }
                let mut subcooled = start;
                let spec = Subcooling {
                    circuits: 1,
                    row: SubcoolingRow::AirOutlet,
                    end: CoilEnd::Top,
                };
                if subcooled.reserve_subcooling(&geometry, spec).is_ok() {
                    layouts.push(subcooled);
                }
            }
            for layout in &layouts {
                for (index, circuit) in layout.branches.iter().enumerate() {
                    let (one, after) = circuit.passes.split_at(circuit.tee().unwrap_or(0));
                    let two = circuit.second_inlet.as_ref().map_or(&[][..], |s| &s.passes);
                    for (second, from, path) in
                        [(false, 0, one), (false, one.len(), after), (true, 0, two)]
                    {
                        for (pass, later) in
                            (0..path.len()).flat_map(|pass| [(pass, false), (pass, true)])
                        {
                            let other = if later {
                                Some(pass + 2)
                            } else {
                                pass.checked_sub(2)
                            };
                            let beside = other.and_then(|other| path.get(other));
                            let allowed = beside.is_some_and(|beside| {
                                beside.row == path[pass].row || circuit.tube_count() == 4
                            });
                            let mut next = layout.clone();
                            let at = from + pass;
                            let result = next.shift_hairpin(&geometry, index, second, at, later);
                            let tag = format!("{rows}x{tubes}, {index}, {second}, {at}, {later}");
                            assert_eq!(result.is_ok(), allowed, "{tag}: {result:?}");
                            if let (true, Some(other)) = (allowed, other) {
                                assert_ne!(&next, layout, "{tag}");
                                next.validate(&geometry).unwrap();
                                next.shift_hairpin(&geometry, index, second, from + other, !later)
                                    .unwrap();
                                moved += 1;
                            } else {
                                refused += 1;
                            }
                            assert_eq!(&next, layout, "{tag}");
                        }
                    }
                }
            }
        }
        assert!(
            moved > 300 && refused > 300,
            "{moved} moved, {refused} refused"
        );
        // No such circuit, path or pass.
        let mut layout = CircuitLayout::parallel(&geometry, 4).unwrap();
        let before = layout.clone();
        for (circuit, index) in [(4, 0), (0, 16), (0, 17), (0, usize::MAX)] {
            for later in [false, true] {
                let result = layout.shift_hairpin(&geometry, circuit, false, index, later);
                assert!(result.is_err(), "{circuit}, {index}");
            }
        }
        assert_eq!(layout, before);
    }

    #[test]
    fn analytical_reversed_circuits_flow_against_the_air() {
        let mut geometry = Project::illustrative().geometry;
        (geometry.rows, geometry.tubes_per_row) = (3, 12);
        let original = CircuitLayout::tapered(&geometry, 4, 2.0).unwrap();
        let mut layout = original.clone();
        layout.reverse_flow();
        layout.validate(&geometry).unwrap();
        assert!(layout.branches.iter().all(Circuit::flows_against_air));
        layout.reverse_flow();
        assert_eq!(layout, original);
    }
}
