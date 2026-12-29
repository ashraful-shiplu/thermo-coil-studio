use serde::{Deserialize, Serialize};

use crate::{
    Error, Result,
    circuit::Connector,
    model::{Project, RatedGeometry},
    nonnegative, positive,
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Manufacturing {
    pub max_length_m: Option<f64>,
    pub max_height_m: Option<f64>,
    pub max_depth_m: Option<f64>,
    pub min_wall_m: Option<f64>,
    pub min_fin_gap_m: Option<f64>,
    pub min_port_web_m: Option<f64>,
    pub min_return_radius_m: Option<f64>,
    pub available_axial_clearance_m: Option<f64>,
    pub round_stock: Option<RoundStock>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoundStock {
    pub source: String,
    pub tolerance_m: f64,
    pub sizes: Vec<RoundSize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoundSize {
    pub outside_m: f64,
    pub inside_m: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fabrication {
    pub length_m: f64,
    pub height_m: f64,
    pub depth_m: f64,
    pub tube_count: u64,
    pub fin_count: u64,
    /// Hairpin bends and U-joints.
    pub round_return_count: u64,
    #[serde(default)]
    pub hairpin_count: u64,
    #[serde(default)]
    pub u_joint_count: u64,
    #[serde(default)]
    pub tee_count: u64,
    pub minimum_wall_m: f64,
    pub minimum_return_radius_m: Option<f64>,
    pub return_axial_clearance_m: Option<f64>,
    pub tube_mass_kg: f64,
    pub fin_mass_kg: f64,
}

/// One core as it is built: the whole coil, or one of its two segments as a
/// coil of its own.
#[derive(Clone, Debug)]
pub struct BuiltCore {
    pub project: Project,
    pub geometry: RatedGeometry,
    pub fabrication: Fabrication,
}

impl BuiltCore {
    /// The cores of a project: the coil itself, or each of its two segments.
    pub fn of(project: &Project) -> Result<Vec<Self>> {
        let core = |project: Project| -> Result<Self> {
            let geometry = project.validate_run()?;
            let fabrication = Fabrication::from_geometry(&project, geometry);
            Ok(Self {
                project,
                geometry,
                fabrication,
            })
        };
        if project.second_segment.is_none() {
            return Ok(vec![core(project.clone())?]);
        }
        project.validate_run()?;
        (0..2)
            .map(|index| core(project.segment_project(index)?))
            .collect()
    }
}

impl Fabrication {
    /// The whole coil of one or two cores: counts and masses summed, the
    /// largest of each outer dimension, the thinnest wall, the tightest return
    /// and the largest return clearance.
    pub fn total(cores: &[BuiltCore]) -> Self {
        let mut parts = cores.iter().map(|core| core.fabrication);
        let mut total = parts.next().expect("a coil has at least one core");
        let least = |a: Option<f64>, b: Option<f64>, larger: bool| match (a, b) {
            (Some(a), Some(b)) => Some(if larger { a.max(b) } else { a.min(b) }),
            (a, b) => a.or(b),
        };
        for f in parts {
            total.length_m = total.length_m.max(f.length_m);
            total.height_m = total.height_m.max(f.height_m);
            total.depth_m = total.depth_m.max(f.depth_m);
            total.tube_count += f.tube_count;
            total.fin_count += f.fin_count;
            total.round_return_count += f.round_return_count;
            total.hairpin_count += f.hairpin_count;
            total.u_joint_count += f.u_joint_count;
            total.tee_count += f.tee_count;
            total.minimum_wall_m = total.minimum_wall_m.min(f.minimum_wall_m);
            total.minimum_return_radius_m = least(
                total.minimum_return_radius_m,
                f.minimum_return_radius_m,
                false,
            );
            total.return_axial_clearance_m = least(
                total.return_axial_clearance_m,
                f.return_axial_clearance_m,
                true,
            );
            total.tube_mass_kg += f.tube_mass_kg;
            total.fin_mass_kg += f.fin_mass_kg;
        }
        total
    }

    /// Volume of the core envelope (m³).
    pub fn core_volume_m3(self) -> f64 {
        self.length_m * self.height_m * self.depth_m
    }

    /// Uses only validated straight geometry and, for round tubes, exact path adjacency.
    pub fn from_geometry(project: &Project, geometry: RatedGeometry) -> Self {
        match geometry {
            RatedGeometry::Round(d) => {
                let g = &project.geometry;
                let mut span: Option<(f64, f64)> = None;
                let mut add =
                    |d: f64| span = Some(span.map_or((d, d), |(lo, hi)| (lo.min(d), hi.max(d))));
                let (mut hairpins, mut u_joints, mut tees) = (0, 0, 0);
                if let Some(layout) = &project.circuit_layout {
                    for branch in &layout.branches {
                        let second = branch.second_inlet.iter().map(|s| (true, &s.passes));
                        for (on_second, passes) in
                            [(false, &branch.passes)].into_iter().chain(second)
                        {
                            for (index, pair) in passes.windows(2).enumerate() {
                                match branch.connector(on_second, index + 1) {
                                    Connector::Hairpin => hairpins += 1,
                                    Connector::UJoint => u_joints += 1,
                                    Connector::YJoint | Connector::Inlet => continue,
                                }
                                let a = g.tube_center_yz(pair[0].row, pair[0].position);
                                let b = g.tube_center_yz(pair[1].row, pair[1].position);
                                add((a[0] - b[0]).hypot(a[1] - b[1]));
                            }
                        }
                        tees += u64::from(branch.second_inlet.is_some());
                    }
                } else {
                    // The serial path returns alternately at the far end and
                    // at the header end.
                    let returns = d.tube_legs - 1;
                    hairpins = returns.div_ceil(2);
                    u_joints = returns / 2;
                    if g.tubes_per_row > 1 {
                        add(g.transverse_pitch_m.0);
                    }
                    if g.rows > 1 {
                        let offset = if g.arrangement == crate::geometry::Arrangement::Inline {
                            0.0
                        } else {
                            0.5 * g.transverse_pitch_m.0
                        };
                        add(g.longitudinal_pitch_m.0.hypot(offset));
                    }
                }
                Self {
                    length_m: g.finned_length_m.0,
                    height_m: d.height_m,
                    depth_m: d.depth_m,
                    tube_count: d.tube_legs,
                    fin_count: d.fin_count,
                    round_return_count: hairpins + u_joints,
                    hairpin_count: hairpins,
                    u_joint_count: u_joints,
                    tee_count: tees,
                    minimum_wall_m: (g.outside_diameter_m.0 - g.inside_diameter_m.0) * 0.5,
                    minimum_return_radius_m: span.map(|(lo, _)| lo * 0.5),
                    return_axial_clearance_m: span
                        .map(|(_, hi)| 0.5 * (hi + g.outside_diameter_m.0)),
                    tube_mass_kg: d.tube_mass_kg,
                    fin_mass_kg: d.fin_mass_kg,
                }
            }
            RatedGeometry::Microchannel(d) => {
                let t = &project
                    .microchannel
                    .as_ref()
                    .expect("validated flat project")
                    .tube;
                let span =
                    f64::from(t.ports) * t.port_width_m.0 + f64::from(t.ports - 1) * t.web_m.0;
                let side = (t.width_m.0 - span) * 0.5;
                let broad = (t.height_m.0 - t.port_height_m.0) * 0.5;
                Self {
                    length_m: t.length_m.0,
                    height_m: d.face_height_m,
                    depth_m: t.width_m.0,
                    tube_count: u64::from(d.tube_count),
                    fin_count: 0,
                    round_return_count: 0,
                    hairpin_count: 0,
                    u_joint_count: 0,
                    tee_count: 0,
                    minimum_wall_m: side.min(broad).max(t.wall_m.0),
                    minimum_return_radius_m: None,
                    return_axial_clearance_m: None,
                    tube_mass_kg: d.tube.tube_mass_kg * f64::from(d.tube_count),
                    fin_mass_kg: d.louver.map_or(0.0, |fin| fin.fin_metal_mass_kg),
                }
            }
        }
    }

    pub fn metal_mass_kg(self) -> f64 {
        self.tube_mass_kg + self.fin_mass_kg
    }
}

impl Manufacturing {
    pub fn validate(&self) -> Result<()> {
        for (label, value) in [
            ("maximum length", self.max_length_m),
            ("maximum height", self.max_height_m),
            ("maximum depth", self.max_depth_m),
            ("minimum wall", self.min_wall_m),
            ("minimum fin gap", self.min_fin_gap_m),
            ("minimum port web", self.min_port_web_m),
            ("minimum return radius", self.min_return_radius_m),
            (
                "available return clearance",
                self.available_axial_clearance_m,
            ),
        ] {
            if let Some(value) = value {
                positive(label, value)?;
            }
        }
        if let Some(stock) = &self.round_stock {
            if stock.source.trim().is_empty() || stock.sizes.is_empty() {
                return Err(Error::Input(
                    "round stock requires a source and at least one size".into(),
                ));
            }
            nonnegative(
                "round stock absolute dimension tolerance",
                stock.tolerance_m,
            )?;
            for size in &stock.sizes {
                positive("stock tube inside diameter", size.inside_m)?;
                positive("stock tube outside diameter", size.outside_m)?;
                if size.inside_m >= size.outside_m {
                    return Err(Error::Input("stock tube ID must be less than OD".into()));
                }
            }
        }
        Ok(())
    }

    /// The violations of every core. Those of a segment are named by it.
    pub fn coil_violations(&self, cores: &[BuiltCore]) -> Vec<String> {
        let named = cores.len() > 1;
        cores
            .iter()
            .enumerate()
            .flat_map(|(index, core)| {
                self.violations(&core.project, core.geometry, core.fabrication)
                    .into_iter()
                    .map(move |text| {
                        if named {
                            format!("segment {}: {text}", index + 1)
                        } else {
                            text
                        }
                    })
            })
            .collect()
    }

    pub fn violations(
        &self,
        project: &Project,
        geometry: RatedGeometry,
        f: Fabrication,
    ) -> Vec<String> {
        let mut violations = Vec::new();
        let mut check = |label: &str, value: Option<f64>, limit: Option<f64>, maximum: bool| {
            if let (Some(value), Some(limit)) = (value, limit) {
                let envelope = 16.0 * f64::EPSILON * value.abs().max(limit.abs());
                if (value - limit) * if maximum { 1.0 } else { -1.0 } > envelope {
                    violations.push(format!(
                        "{label} {value:.8} m violates {} {limit:.8} m",
                        if maximum { "maximum" } else { "minimum" }
                    ));
                }
            }
        };
        check("core length", Some(f.length_m), self.max_length_m, true);
        check("core height", Some(f.height_m), self.max_height_m, true);
        check("core depth", Some(f.depth_m), self.max_depth_m, true);
        check("tube wall", Some(f.minimum_wall_m), self.min_wall_m, false);
        check(
            "round return centerline radius",
            f.minimum_return_radius_m,
            self.min_return_radius_m,
            false,
        );
        check(
            "round return axial clearance",
            f.return_axial_clearance_m,
            self.available_axial_clearance_m,
            true,
        );
        match geometry {
            RatedGeometry::Round(d) => {
                check(
                    "clear fin gap",
                    d.clear_fin_spacing_m,
                    self.min_fin_gap_m,
                    false,
                );
                if let Some(stock) = &self.round_stock
                    && !stock.sizes.iter().any(|s| {
                        (s.outside_m - project.geometry.outside_diameter_m.0).abs()
                            <= stock.tolerance_m
                            && (s.inside_m - project.geometry.inside_diameter_m.0).abs()
                                <= stock.tolerance_m
                    })
                {
                    violations
                        .push("round tube dimensions are outside the supplied stock list".into());
                }
            }
            RatedGeometry::Microchannel(_) => {
                let t = &project
                    .microchannel
                    .as_ref()
                    .expect("validated flat project")
                    .tube;
                check(
                    "port web",
                    (t.ports > 1).then_some(t.web_m.0),
                    self.min_port_web_m,
                    false,
                );
            }
        }
        violations
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CostModel {
    pub currency: String,
    /// Fraction of the input stock mass lost as scrap.
    #[serde(default)]
    pub scrap_fraction: f64,
    pub materials: Vec<MaterialPrice>,
    #[serde(default)]
    pub charges: Vec<ProcessCharge>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialPrice {
    pub material_id: String,
    pub price_per_kg: f64,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessCharge {
    pub name: String,
    pub basis: ChargeBasis,
    pub rate: f64,
    pub source: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChargeBasis {
    Coil,
    StraightTube,
    StraightTubeMeter,
    Fin,
    RoundReturn,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CostEstimate {
    pub currency: String,
    pub material_subtotal: f64,
    pub process_subtotal: f64,
    pub total: f64,
    pub lines: Vec<CostLine>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CostLine {
    pub name: String,
    pub source: String,
    pub unit: String,
    pub quantity: f64,
    pub rate: f64,
    pub amount: f64,
}

impl CostModel {
    pub fn validate(&self) -> Result<()> {
        if self.currency.len() != 3 || !self.currency.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(Error::Input(
                "cost currency requires three uppercase letters".into(),
            ));
        }
        if !(0.0..1.0).contains(&self.scrap_fraction) {
            return Err(Error::Input(
                "stock scrap fraction must be in [0, 1)".into(),
            ));
        }
        let mut ids = std::collections::HashSet::new();
        for price in &self.materials {
            if price.material_id.trim().is_empty()
                || price.source.trim().is_empty()
                || !ids.insert(&price.material_id)
            {
                return Err(Error::Input(
                    "material prices need distinct IDs and explicit sources".into(),
                ));
            }
            nonnegative("material price per kg", price.price_per_kg)?;
        }
        for charge in &self.charges {
            if charge.name.trim().is_empty() || charge.source.trim().is_empty() {
                return Err(Error::Input(
                    "process charges need names and sources".into(),
                ));
            }
            nonnegative("process charge rate", charge.rate)?;
        }
        Ok(())
    }

    /// The estimate of the whole coil: each core priced as it is built, so a
    /// charge per coil counts each segment, and the lines of one item added.
    pub fn estimate_coil(&self, cores: &[BuiltCore]) -> Result<CostEstimate> {
        let mut total: Option<CostEstimate> = None;
        for core in cores {
            let part = self.estimate(&core.project, core.geometry, core.fabrication)?;
            let Some(sum) = total.as_mut() else {
                total = Some(part);
                continue;
            };
            for line in part.lines {
                match sum.lines.iter_mut().find(|l| {
                    l.name == line.name
                        && l.unit == line.unit
                        && l.rate == line.rate
                        && l.source == line.source
                }) {
                    Some(same) => {
                        same.quantity += line.quantity;
                        same.amount += line.amount;
                    }
                    None => sum.lines.push(line),
                }
            }
            sum.material_subtotal += part.material_subtotal;
            sum.process_subtotal += part.process_subtotal;
            sum.total += part.total;
        }
        total.ok_or_else(|| Error::Input("a coil has at least one core".into()))
    }

    pub fn estimate(&self, p: &Project, g: RatedGeometry, f: Fabrication) -> Result<CostEstimate> {
        let mut lines = Vec::new();
        let mut material = |label: &str, id: &str, mass: f64| -> Result<()> {
            let price = self
                .materials
                .iter()
                .find(|r| r.material_id == id)
                .ok_or_else(|| {
                    Error::Input(format!(
                        "missing explicitly sourced price for material {id}"
                    ))
                })?;
            let quantity = mass / (1.0 - self.scrap_fraction);
            lines.push(CostLine {
                name: format!("{label} ({id})"),
                source: price.source.clone(),
                unit: "kg of purchased stock".into(),
                quantity,
                rate: price.price_per_kg,
                amount: quantity * price.price_per_kg,
            });
            Ok(())
        };
        match g {
            RatedGeometry::Round(_) => {
                material(
                    "Straight tube stock",
                    &p.geometry.tube_material.id,
                    f.tube_mass_kg,
                )?;
                if let Some(fin) = &p.geometry.fin {
                    material("Fin and collar stock", &fin.material.id, f.fin_mass_kg)?;
                }
            }
            RatedGeometry::Microchannel(_) => {
                let core = p.active_microchannel()?;
                material("Flat tube stock", &core.tube.material.id, f.tube_mass_kg)?;
                if let Some(fin) = &core.louver_fin {
                    material("Louver fin stock", &fin.material.id, f.fin_mass_kg)?;
                }
            }
        }
        let material_subtotal: f64 = lines.iter().map(|l| l.amount).sum();
        let mut process_subtotal = 0.0;
        for c in &self.charges {
            let (quantity, unit) = match c.basis {
                ChargeBasis::Coil => (1.0, "coil"),
                ChargeBasis::StraightTube => (f.tube_count as f64, "straight tube"),
                ChargeBasis::StraightTubeMeter => {
                    let length = match p.own_row_lengths() {
                        Some(_) => p.row_parts()?.iter().map(|row| row.tube_length_m).sum(),
                        None => f.tube_count as f64 * f.length_m,
                    };
                    (length, "m of straight tube")
                }
                ChargeBasis::Fin => (f.fin_count as f64, "fin plate"),
                ChargeBasis::RoundReturn => (f.round_return_count as f64, "round return"),
            };
            let amount = quantity * c.rate;
            lines.push(CostLine {
                name: c.name.clone(),
                source: c.source.clone(),
                unit: unit.into(),
                quantity,
                rate: c.rate,
                amount,
            });
            process_subtotal += amount;
        }
        let total = material_subtotal + process_subtotal;
        if !total.is_finite()
            || lines
                .iter()
                .any(|l| !l.amount.is_finite() || !l.quantity.is_finite())
        {
            return Err(Error::Input("cost calculation exceeds finite range".into()));
        }
        Ok(CostEstimate {
            currency: self.currency.clone(),
            material_subtotal,
            process_subtotal,
            total,
            lines,
        })
    }
}
