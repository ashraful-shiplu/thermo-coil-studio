use serde::{Deserialize, Serialize};

use crate::{
    Error, Result,
    geometry::{Material, MultiportDerived, RectangularMultiport},
    nonnegative, positive,
    units::LengthM,
};

pub const MAX_PASSES: usize = 8;
pub const MAX_TUBES_PER_PASS: usize = 16;
pub const MAX_TUBES: usize = MAX_PASSES * MAX_TUBES_PER_PASS;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MicrochannelBranch {
    pub position: u32,
    /// Local entry loss referenced to the velocity through the open ports.
    #[serde(default)]
    pub entry_loss_k: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MicrochannelPass {
    pub tubes: Vec<MicrochannelBranch>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MicrochannelCore {
    pub tube: RectangularMultiport,
    pub tube_count: u32,
    pub transverse_pitch_m: LengthM,
    pub passes: Vec<MicrochannelPass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub louver_fin: Option<LouverFin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_fin: Option<WebFin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wet_airside: Option<WetMicrochannelAirside>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distributed_headers: Option<DistributedHeaders>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WetMicrochannelAirside {
    /// Effective mass transfer coefficient per developed external area.
    pub mass_film_kg_m2s: f64,
    pub source: String,
}

/// Horizontal circular headers with the supply inlet at tube position zero.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistributedHeaders {
    pub supply: HeaderPipe,
    pub collector: HeaderPipe,
    #[serde(default, skip_serializing_if = "HeaderLayout::is_opposite_end")]
    pub layout: HeaderLayout,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeaderLayout {
    /// The collector discharges at the highest tube position.
    #[default]
    OppositeEnd,
    /// The collector discharges at tube position zero.
    SameEnd,
}

impl HeaderLayout {
    pub fn is_opposite_end(&self) -> bool {
        *self == Self::OppositeEnd
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeaderPipe {
    pub inside_diameter_m: LengthM,
    pub roughness_m: LengthM,
    /// Added junction run loss, referenced to the larger of the two rail velocities.
    pub run_loss_k: f64,
}

impl DistributedHeaders {
    pub fn illustrative() -> Self {
        Self {
            supply: HeaderPipe {
                inside_diameter_m: LengthM(0.006),
                roughness_m: LengthM(0.0),
                run_loss_k: 0.0,
            },
            collector: HeaderPipe {
                inside_diameter_m: LengthM(0.008),
                roughness_m: LengthM(0.0),
                run_loss_k: 0.0,
            },
            layout: HeaderLayout::OppositeEnd,
        }
    }

    fn validate_layout(self, tubes: usize, passes: usize) -> Result<()> {
        if passes != 1 || tubes < 2 {
            return Err(Error::Input(
                "distributed microchannel headers require one pass with 2–16 tubes".into(),
            ));
        }
        for (side, pipe) in [("supply", self.supply), ("collector", self.collector)] {
            let diameter = pipe.inside_diameter_m.0;
            positive(&format!("{side} header inside diameter"), diameter)?;
            nonnegative(&format!("{side} header roughness"), pipe.roughness_m.0)?;
            nonnegative(&format!("{side} header run K"), pipe.run_loss_k)?;
            if pipe.roughness_m.0 / diameter > 0.05 {
                return Err(Error::Input(format!(
                    "{side} header relative roughness must be at most 0.05"
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LouverFin {
    pub fin_pitch_m: LengthM,
    pub thickness_m: LengthM,
    pub louver_pitch_m: LengthM,
    pub louver_length_m: LengthM,
    pub angle_deg: f64,
    pub contraction_loss_k: f64,
    pub expansion_loss_k: f64,
    pub material: Material,
}

impl LouverFin {
    pub fn illustrative() -> Self {
        Self {
            fin_pitch_m: LengthM(0.0012),
            thickness_m: LengthM(0.0001),
            louver_pitch_m: LengthM(0.0017),
            louver_length_m: LengthM(0.0064),
            angle_deg: 23.0,
            contraction_loss_k: 0.0,
            expansion_loss_k: 0.0,
            material: Material::aluminum(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct LouverGeometry {
    pub gap_height_m: f64,
    pub exposed_tube_area_m2: f64,
    pub wetted_fin_area_m2: f64,
    pub fin_metal_mass_kg: f64,
}

/// Brazed continuous webs between adjacent flat tubes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebFin {
    pub profile: WebFinProfile,
    /// Projected repeat spacing along the finned tube.
    pub pitch_m: LengthM,
    pub thickness_m: LengthM,
    pub material: Material,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebFinProfile {
    Plain,
    Corrugated,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct WebFinGeometry {
    pub web_length_m: f64,
    pub exposed_tube_area_m2: f64,
    pub wetted_fin_area_m2: f64,
    pub fin_metal_mass_kg: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MicrochannelDerived {
    pub tube: MultiportDerived,
    pub tube_count: u32,
    pub pass_count: usize,
    pub face_height_m: f64,
    pub frontal_area_m2: f64,
    pub free_area_m2: f64,
    pub active_external_area_m2: f64,
    pub internal_area_m2: f64,
    pub fluid_volume_m3: f64,
    pub metal_mass_kg: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub louver: Option<LouverGeometry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web_fin: Option<WebFinGeometry>,
}

impl MicrochannelCore {
    pub fn blank() -> Self {
        Self {
            tube: RectangularMultiport {
                length_m: LengthM(0.0),
                width_m: LengthM(0.0),
                height_m: LengthM(0.0),
                wall_m: LengthM(0.0),
                web_m: LengthM(0.0),
                ports: 1,
                port_width_m: LengthM(0.0),
                port_height_m: LengthM(0.0),
                material: Material::aluminum(),
            },
            tube_count: 1,
            transverse_pitch_m: LengthM(0.0),
            passes: vec![MicrochannelPass {
                tubes: vec![MicrochannelBranch {
                    position: 0,
                    entry_loss_k: 0.0,
                }],
            }],
            louver_fin: None,
            web_fin: None,
            wet_airside: None,
            distributed_headers: None,
        }
    }

    pub fn generate_passes(&mut self, tube_count: u32, pass_count: usize) -> Result<()> {
        let n = tube_count as usize;
        if !(1..=MAX_PASSES).contains(&pass_count)
            || n < pass_count
            || n > pass_count * MAX_TUBES_PER_PASS
        {
            return Err(Error::Input(format!(
                "use 1–{MAX_PASSES} passes with 1–{MAX_TUBES_PER_PASS} tubes per pass"
            )));
        }
        if let Some(headers) = self.distributed_headers {
            headers.validate_layout(n, pass_count)?;
        }
        let mut entry_losses = [0.0; MAX_TUBES];
        for branch in self.passes.iter().flat_map(|pass| &pass.tubes) {
            if let Some(loss) = entry_losses.get_mut(branch.position as usize) {
                *loss = branch.entry_loss_k;
            }
        }
        self.passes = (0..pass_count)
            .map(|pass| {
                let start = pass * n / pass_count;
                let end = (pass + 1) * n / pass_count;
                MicrochannelPass {
                    tubes: (start..end)
                        .map(|p| MicrochannelBranch {
                            position: p as u32,
                            entry_loss_k: entry_losses[p],
                        })
                        .collect(),
                }
            })
            .collect();
        self.tube_count = tube_count;
        Ok(())
    }

    pub fn illustrative() -> Self {
        let tube = RectangularMultiport {
            length_m: LengthM(1.0),
            width_m: LengthM(0.0142),
            height_m: LengthM(0.0014),
            wall_m: LengthM(0.0003),
            web_m: LengthM(0.0003),
            ports: 10,
            port_width_m: LengthM(0.00109),
            port_height_m: LengthM(0.0008),
            material: Material::aluminum(),
        };
        Self {
            tube,
            tube_count: 12,
            transverse_pitch_m: LengthM(0.009),
            louver_fin: None,
            web_fin: None,
            wet_airside: None,
            distributed_headers: None,
            passes: [0..7, 7..12]
                .into_iter()
                .map(|positions| MicrochannelPass {
                    tubes: positions
                        .map(|position| MicrochannelBranch {
                            position,
                            entry_loss_k: if position == 1 || position == 8 {
                                45.0
                            } else {
                                2.0
                            },
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    pub fn derive(&self) -> Result<MicrochannelDerived> {
        let t = self.tube.derive()?;
        let count = self.tube_count as usize;
        if !(1..=MAX_TUBES).contains(&count) || !(1..=MAX_PASSES).contains(&self.passes.len()) {
            return Err(Error::Input(format!(
                "microchannel layout requires 1–{MAX_TUBES} tubes in 1–{MAX_PASSES} passes"
            )));
        }
        let pitch = self.transverse_pitch_m.0;
        positive("flat tube transverse pitch", pitch)?;
        if pitch <= self.tube.height_m.0 {
            return Err(Error::Input(
                "flat tube pitch must exceed the tube thickness".into(),
            ));
        }
        let mut seen = [false; MAX_TUBES];
        for (i, pass) in self.passes.iter().enumerate() {
            if !(1..=MAX_TUBES_PER_PASS).contains(&pass.tubes.len()) {
                return Err(Error::Input(format!(
                    "pass {} requires 1–{MAX_TUBES_PER_PASS} tubes",
                    i + 1
                )));
            }
            for branch in &pass.tubes {
                let p = branch.position as usize;
                if p >= count || std::mem::replace(&mut seen[p], true) {
                    return Err(Error::Input(format!(
                        "pass {} contains an out-of-range or duplicate tube position",
                        i + 1
                    )));
                }
                nonnegative("microchannel tube entry K", branch.entry_loss_k)?;
            }
        }
        if seen[..count].contains(&false) {
            return Err(Error::Input(
                "microchannel passes must assign every tube exactly once".into(),
            ));
        }
        if let Some(headers) = self.distributed_headers {
            headers.validate_layout(count, self.passes.len())?;
        }
        let l = self.tube.length_m.0;
        let n = f64::from(self.tube_count);
        let height = n * pitch;
        let mut derived = MicrochannelDerived {
            tube: t,
            tube_count: self.tube_count,
            pass_count: self.passes.len(),
            face_height_m: height,
            frontal_area_m2: height * l,
            free_area_m2: n * (pitch - self.tube.height_m.0) * l,
            active_external_area_m2: 2.0 * n * self.tube.width_m.0 * l,
            internal_area_m2: n * t.internal_area_m2,
            fluid_volume_m3: n * t.fluid_volume_m3,
            metal_mass_kg: n * t.tube_mass_kg,
            louver: None,
            web_fin: None,
        };
        match (&self.louver_fin, &self.web_fin) {
            (Some(_), Some(_)) => {
                return Err(Error::Input("Select one microchannel fin profile.".into()));
            }
            (Some(fin), None) => self.derive_louver(fin, &mut derived)?,
            (None, Some(fin)) => self.derive_web_fin(fin, &mut derived)?,
            (None, None) => {}
        }
        for (label, value) in [
            ("microchannel face area", derived.frontal_area_m2),
            ("microchannel free area", derived.free_area_m2),
            (
                "microchannel active airside area",
                derived.active_external_area_m2,
            ),
            ("microchannel internal area", derived.internal_area_m2),
            ("microchannel internal volume", derived.fluid_volume_m3),
            ("microchannel metal mass", derived.metal_mass_kg),
        ] {
            positive(label, value)?;
        }
        Ok(derived)
    }

    fn derive_web_fin(&self, fin: &WebFin, derived: &mut MicrochannelDerived) -> Result<()> {
        if self.tube_count < 2 {
            return Err(Error::Input(
                "Intertube fins require at least two tubes.".into(),
            ));
        }
        let pitch = fin.pitch_m.0;
        let thickness = fin.thickness_m.0;
        positive("fin pitch", pitch)?;
        positive("fin thickness", thickness)?;
        fin.material.validate()?;
        let gap = self.transverse_pitch_m.0 - self.tube.height_m.0;
        let depth = self.tube.width_m.0;
        let length = self.tube.length_m.0;
        let web = match fin.profile {
            WebFinProfile::Plain => gap,
            WebFinProfile::Corrugated => gap.hypot(pitch),
        };
        let gaps = f64::from(self.tube_count - 1);
        let span = gaps * length;
        let webs = span / pitch;
        let remaining = span - webs * thickness * web / gap;
        positive("open intertube fin width", remaining)?;
        let exposed = 2.0 * depth * remaining;
        let fin_area = 2.0 * webs * web * depth;
        let fin_mass = webs * web * depth * thickness * fin.material.density_kg_m3;
        positive("intertube wetted fin area", fin_area)?;
        positive("intertube fin mass", fin_mass)?;
        derived.face_height_m -= gap;
        derived.frontal_area_m2 = derived.face_height_m * length;
        derived.free_area_m2 = gap * remaining;
        derived.active_external_area_m2 = exposed + fin_area;
        derived.metal_mass_kg += fin_mass;
        derived.web_fin = Some(WebFinGeometry {
            web_length_m: web,
            exposed_tube_area_m2: exposed,
            wetted_fin_area_m2: fin_area,
            fin_metal_mass_kg: fin_mass,
        });
        Ok(())
    }

    fn derive_louver(&self, fin: &LouverFin, derived: &mut MicrochannelDerived) -> Result<()> {
        let tube = &self.tube;
        let gap = self.transverse_pitch_m.0 - tube.height_m.0;
        let depth = tube.width_m.0;
        let length = tube.length_m.0;
        let (pitch, thickness) = (fin.fin_pitch_m.0, fin.thickness_m.0);
        let (louver_pitch, cut) = (fin.louver_pitch_m.0, fin.louver_length_m.0);
        for (label, value) in [
            ("fin pitch", pitch),
            ("fin thickness", thickness),
            ("louver pitch", louver_pitch),
            ("louver cut length", cut),
        ] {
            positive(label, value)?;
        }
        fin.material.validate()?;
        nonnegative("air entrance loss coefficient", fin.contraction_loss_k)?;
        nonnegative("air exit loss coefficient", fin.expansion_loss_k)?;
        let fold = gap.hypot(pitch);
        if self.tube_count < 2
            || pitch <= thickness
            || cut >= fold
            || !(0.0..90.0).contains(&fin.angle_deg)
            || fin.angle_deg == 0.0
            || depth <= louver_pitch
        {
            return Err(Error::Input("louver fins require at least two tubes, positive louver angle below 90°, fin pitch above thickness, and cuts that fit the developed fold and airflow depth".into()));
        }
        let gaps = f64::from(self.tube_count - 1);
        let folds = (length / pitch) * gaps;
        let louver_height = louver_pitch * fin.angle_deg.to_radians().sin();
        let blockage = (fold - cut) * thickness + cut * louver_height;
        // Adapt the compact-heat-exchanger corrugated-fin geometry to flat
        // rectangular tubes. Only the broad faces bounding real gaps are active.
        let exposed = 2.0 * depth * (length * gaps - thickness * folds);
        let fin_area = 2.0
            * folds
            * (fold * (depth + thickness) + cut * thickness * (depth / louver_pitch - 1.0));
        let fin_mass = folds * fold * depth * thickness * fin.material.density_kg_m3;
        positive("exposed louver-bank tube area", exposed)?;
        positive("louver fin wetted area", fin_area)?;
        positive("louver fin metal mass", fin_mass)?;
        derived.face_height_m -= gap;
        derived.frontal_area_m2 = derived.face_height_m * length;
        derived.free_area_m2 = length * gap * gaps - blockage * folds;
        derived.active_external_area_m2 = exposed + fin_area;
        derived.metal_mass_kg += fin_mass;
        derived.louver = Some(LouverGeometry {
            gap_height_m: gap,
            exposed_tube_area_m2: exposed,
            wetted_fin_area_m2: fin_area,
            fin_metal_mass_kg: fin_mass,
        });
        Ok(())
    }
}
