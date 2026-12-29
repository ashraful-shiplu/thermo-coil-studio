use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

use crate::{
    Error, Result, circuit::CircuitHeaders, correlation::grooved::GroovedBore, nonnegative,
    positive, units::LengthM,
};

/// More tube rows than any coil has. Row plans and drawings list every row.
pub const MAX_ROWS: u32 = 10_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Material {
    pub id: String,
    pub name: String,
    pub density_kg_m3: f64,
    pub conductivity_w_mk: f64,
    pub source: String,
}

impl Material {
    pub fn copper() -> Self {
        Self {
            id: "c12200".into(),
            name: "C12200 copper".into(),
            density_kg_m3: 8940.0,
            conductivity_w_mk: 330.0,
            source: "KME Cu-DHP technical datasheet, annealed at 20 °C".into(),
        }
    }

    pub fn aluminum() -> Self {
        Self {
            id: "aa3003-o".into(),
            name: "3003-O aluminum".into(),
            density_kg_m3: 2730.0,
            conductivity_w_mk: 193.0,
            source: "Kaiser Aluminum Alloy 3003, O temper at 20 °C".into(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.id.trim().is_empty() || self.name.trim().is_empty() || self.source.trim().is_empty()
        {
            return Err(Error::Input(
                "material ID, name and source are required".into(),
            ));
        }
        positive("material density", self.density_kg_m3)?;
        positive("material conductivity", self.conductivity_w_mk)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Arrangement {
    Inline,
    Staggered,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlateFin {
    pub pitch_m: LengthM,
    pub thickness_m: LengthM,
    pub material: Material,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub herringbone: Option<Herringbone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enhanced: Option<EnhancedPlateFin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub louver: Option<FinCut>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slit: Option<FinSlits>,
}

impl PlateFin {
    /// A louvered or slit plate described by its dimensions. The cuts turn or
    /// raise strips of the sheet without removing metal, so the wetted area
    /// and mass stay those of the uncut sheet. The cut edges are omitted.
    pub fn is_interrupted(&self) -> bool {
        self.louver.is_some() || self.slit.is_some()
    }

    fn validate_profile(&self, longitudinal_pitch_m: f64) -> Result<()> {
        let profiles = [
            self.herringbone.is_some(),
            self.enhanced.is_some(),
            self.louver.is_some(),
            self.slit.is_some(),
        ];
        if profiles.into_iter().filter(|set| *set).count() > 1 {
            return Err(Error::Input("Select one plate fin profile.".into()));
        }
        if let Some(wave) = self.herringbone {
            wave.validate()?;
        }
        if let Some(louver) = self.louver {
            positive("louver height", louver.height_m.0)?;
            positive("louver pitch", louver.pitch_m.0)?;
            if louver.pitch_m.0 >= longitudinal_pitch_m {
                return Err(Error::Input(
                    "louver pitch must be below the longitudinal tube pitch".into(),
                ));
            }
        }
        if let Some(slits) = self.slit {
            positive("slit height", slits.height_m.0)?;
            if slits.height_m.0 >= self.pitch_m.0 - self.thickness_m.0 {
                return Err(Error::Input(
                    "slit height must be below the clear spacing between fins".into(),
                ));
            }
            if slits.count_per_row == 0 {
                return Err(Error::Input(
                    "enter the number of slits per tube row".into(),
                ));
            }
            if let Some(width) = slits.width_m {
                positive("slit width", width.0)?;
                if f64::from(slits.count_per_row) * width.0 >= longitudinal_pitch_m {
                    return Err(Error::Input(
                        "the slits of one tube row must be narrower together than the longitudinal tube pitch".into(),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// The raised slits, or bridges, of a round-tube plate fin.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinSlits {
    /// Height of the raised strip above the fin sheet. With strips on both
    /// sides, the height on one side.
    pub height_m: LengthM,
    /// Slits that the air crosses over one longitudinal tube pitch. Strips
    /// side by side across the airflow count once.
    pub count_per_row: u32,
    /// Width of one strip along the airflow. `None` when it is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_m: Option<LengthM>,
    /// Strips are raised on both sides of the sheet, in turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub both_sides: bool,
}

impl FinSlits {
    /// From the lowest strip to the highest: the effective slit height of
    /// Wang, Lee and Sheu (2001), Fig. 1.
    pub fn overall_height_m(self) -> f64 {
        if self.both_sides {
            2.0 * self.height_m.0
        } else {
            self.height_m.0
        }
    }
}

/// The louvers of a round-tube plate fin, as in Wang et al. (1999).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinCut {
    /// Height above the fin sheet.
    pub height_m: LengthM,
    /// Distance between adjacent louvers in the airflow direction, the major
    /// louver pitch.
    pub pitch_m: LengthM,
}

/// A fin pack described by supplier or test data instead of its geometry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnhancedPlateFin {
    pub profile: EnhancedFinProfile,
    /// Active developed area of both faces of one plate, excluding tube collars.
    pub area_m2_per_fin: f64,
    /// Mass of one plate, excluding tube collars.
    pub mass_kg_per_fin: f64,
    pub efficiency: f64,
    /// Effective wet mass coefficient based on total developed external area.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wet_mass_film_kg_m2s: Option<f64>,
    pub source: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnhancedFinProfile {
    Louvered,
    Bridge,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Herringbone {
    pub half_wavelength_m: LengthM,
    pub peak_to_valley_m: LengthM,
}

impl Herringbone {
    pub fn illustrative() -> Self {
        Self {
            half_wavelength_m: LengthM(0.0047625),
            peak_to_valley_m: LengthM(0.00137),
        }
    }

    pub fn slope(self) -> f64 {
        self.peak_to_valley_m.0 / self.half_wavelength_m.0
    }

    pub fn developed_area_ratio(self) -> f64 {
        self.slope().hypot(1.0)
    }

    fn validate(self) -> Result<()> {
        positive("corrugation half-wavelength", self.half_wavelength_m.0)?;
        positive("corrugation peak-to-valley depth", self.peak_to_valley_m.0)?;
        positive("corrugation slope", self.slope())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoundEnvelope {
    pub height_m: LengthM,
    pub depth_m: LengthM,
}

/// Helical grooves inside an inner-grooved (micro-fin) tube. The fins between
/// them are triangles in the section normal to the fin.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InnerGrooves {
    /// Fin height, from the groove root to the fin tip.
    pub height_m: LengthM,
    /// Grooves around the circumference.
    pub count: u32,
    /// Angle between the grooves and the tube axis.
    pub helix_deg: f64,
    /// Angle between the two sides of one fin.
    pub apex_deg: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoundTube {
    pub finned_length_m: LengthM,
    /// The finned length of each tube row along its own centre line, from the
    /// air inlet. When present it governs, and `finned_length_m` is the
    /// farthest row end that [`crate::rows`] derives from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_lengths_m: Option<Vec<LengthM>>,
    pub rows: u32,
    pub tubes_per_row: u32,
    pub transverse_pitch_m: LengthM,
    pub longitudinal_pitch_m: LengthM,
    pub outside_diameter_m: LengthM,
    /// Inside diameter. With `grooves` it is the diameter at the groove roots,
    /// the outside diameter less twice the bottom wall.
    pub inside_diameter_m: LengthM,
    /// Inner grooves. `None` is a plain bore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grooves: Option<InnerGrooves>,
    pub roughness_m: LengthM,
    pub arrangement: Arrangement,
    /// Optional measured fin-pack envelope, centered on the tube bank.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub envelope: Option<RoundEnvelope>,
    pub tube_material: Material,
    pub fin: Option<PlateFin>,
    /// Sized inlet and outlet headers of the circuits. `None` joins the
    /// circuits at ideal junctions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<CircuitHeaders>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RoundDerived {
    pub tube_legs: u64,
    pub fin_count: u64,
    pub fins_per_inch: Option<f64>,
    pub clear_fin_spacing_m: Option<f64>,
    pub height_m: f64,
    pub depth_m: f64,
    pub frontal_area_m2: f64,
    pub tube_plane_free_area_m2: f64,
    pub airside_tube_diameter_m: f64,
    /// Wetted inside area, groove fins included.
    pub internal_area_m2: f64,
    pub primary_area_m2: f64,
    pub secondary_area_m2: f64,
    pub flow_area_m2: f64,
    /// Wetted inside area over that of a plain bore. One for a plain tube.
    pub internal_area_ratio: f64,
    pub tube_volume_m3: f64,
    pub tube_mass_kg: f64,
    pub fin_mass_kg: f64,
}

/// What one tube row of the bank holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowPart {
    /// Finned length of each tube.
    pub length_m: f64,
    /// Fin plates along the row.
    pub fin_count: u64,
    /// Finned length of all tubes of the row.
    pub tube_length_m: f64,
    pub internal_area_m2: f64,
    pub primary_area_m2: f64,
    /// The row's share of its fin plates.
    pub secondary_area_m2: f64,
    pub tube_volume_m3: f64,
    pub tube_mass_kg: f64,
    pub fin_mass_kg: f64,
}

/// What a tube row holds per tube length and per fin plate.
struct RowTerms {
    tubes: f64,
    airside_diameter: f64,
    inside_perimeter: f64,
    flow_area: f64,
    wall_area: f64,
    tube_density: f64,
    fin: Option<FinTerms>,
}

struct FinTerms {
    pitch: f64,
    thickness: f64,
    /// One row's share of a plate, both faces, and its mass.
    area: f64,
    mass: f64,
    /// Collar metal around one tube, per metre between the plates.
    collar_mass_per_m: f64,
}

/// Fin plates of `thickness` at `pitch` on a finned length.
fn plate_count(length: f64, thickness: f64, pitch: f64) -> f64 {
    let spaces = (length - thickness) / pitch;
    // The subtraction and division can round an exactly fitting nominal pitch
    // just below its integer boundary.
    1.0 + spaces.next_up().floor()
}

impl RowTerms {
    fn part(&self, length: f64) -> Result<RowPart> {
        let (count, area, plates_mass, collar_mass_per_m, occupied) = match &self.fin {
            Some(fin) => {
                if fin.thickness >= length {
                    return Err(Error::Input(
                        "fin thickness must be below the finned length of every tube row".into(),
                    ));
                }
                let count = plate_count(length, fin.thickness, fin.pitch);
                (
                    count,
                    count * fin.area,
                    count * fin.mass,
                    fin.collar_mass_per_m,
                    count * fin.thickness,
                )
            }
            None => (0.0, 0.0, 0.0, 0.0, 0.0),
        };
        let tube_length = self.tubes * length;
        let bare = self.tubes * (length - occupied);
        Ok(RowPart {
            length_m: length,
            fin_count: count as u64,
            tube_length_m: tube_length,
            internal_area_m2: tube_length * self.inside_perimeter,
            primary_area_m2: PI * self.airside_diameter * bare,
            secondary_area_m2: area,
            tube_volume_m3: tube_length * self.flow_area,
            tube_mass_kg: tube_length * self.wall_area * self.tube_density,
            fin_mass_kg: plates_mass + collar_mass_per_m * bare,
        })
    }
}

impl RoundTube {
    pub fn illustrative() -> Self {
        Self {
            finned_length_m: LengthM(0.6),
            row_lengths_m: None,
            rows: 3,
            tubes_per_row: 8,
            transverse_pitch_m: LengthM(0.0254),
            longitudinal_pitch_m: LengthM(0.022),
            outside_diameter_m: LengthM(0.00952),
            inside_diameter_m: LengthM(0.008),
            grooves: None,
            roughness_m: LengthM(0.000_001_5),
            arrangement: Arrangement::Inline,
            envelope: None,
            tube_material: Material::copper(),
            fin: Some(PlateFin {
                pitch_m: LengthM(0.00254),
                thickness_m: LengthM(0.00012),
                material: Material::aluminum(),
                herringbone: None,
                enhanced: None,
                louver: None,
                slit: None,
            }),
            headers: None,
        }
    }

    /// Height of a header's connection above the bottom of the core. A branch
    /// meets its header at the height of its tube's centre, `tube_center_yz`.
    pub fn header_end_height_m(&self, end: crate::circuit::HeaderEnd) -> f64 {
        match end {
            crate::circuit::HeaderEnd::Bottom => 0.0,
            crate::circuit::HeaderEnd::Top => self.envelope_dimensions().0,
        }
    }

    pub fn tube_center_yz(&self, row: u32, position: u32) -> [f64; 2] {
        let shift = match (self.arrangement, row % 2) {
            (Arrangement::Staggered, 0) => -0.25,
            (Arrangement::Staggered, _) => 0.25,
            (Arrangement::Inline, _) => 0.0,
        };
        let [y, z] = self.bank_offsets();
        [
            y + (f64::from(position) + 0.5 + shift) * self.transverse_pitch_m.0,
            z + (f64::from(row) + 0.5) * self.longitudinal_pitch_m.0,
        ]
    }

    /// Both faces, across the depth from the air inlet, of the fins on tube
    /// rows `first` to `last`: halfway to the rows beside them, or the faces of
    /// the core.
    pub fn fin_depth_m(&self, first: u32, last: u32) -> [f64; 2] {
        let center = |row: u32| self.tube_center_yz(row, 0)[1];
        let from = match first {
            0 => 0.0,
            _ => center(first - 1).midpoint(center(first)),
        };
        let to = if last + 1 == self.rows {
            self.envelope_dimensions().1
        } else {
            center(last).midpoint(center(last + 1))
        };
        [from, to]
    }

    fn nominal_dimensions(&self) -> (f64, f64) {
        (
            f64::from(self.tubes_per_row) * self.transverse_pitch_m.0,
            f64::from(self.rows) * self.longitudinal_pitch_m.0,
        )
    }

    pub fn envelope_dimensions(&self) -> (f64, f64) {
        self.envelope.map_or_else(
            || self.nominal_dimensions(),
            |e| (e.height_m.0, e.depth_m.0),
        )
    }

    pub fn gross_fin_area_per_tube_m2(&self) -> f64 {
        self.envelope.map_or(
            self.transverse_pitch_m.0 * self.longitudinal_pitch_m.0,
            |e| e.height_m.0 * e.depth_m.0 / (f64::from(self.tubes_per_row) * f64::from(self.rows)),
        )
    }

    fn bank_offsets(&self) -> [f64; 2] {
        let (nominal_height, nominal_depth) = self.nominal_dimensions();
        let (height, depth) = self.envelope_dimensions();
        // A single staggered row has no partner offset to balance its center.
        let single_row = if self.rows == 1 && self.arrangement == Arrangement::Staggered {
            self.transverse_pitch_m.0 * 0.25
        } else {
            0.0
        };
        [
            0.5 * (height - nominal_height) + single_row,
            0.5 * (depth - nominal_depth),
        ]
    }

    pub fn derive(&self) -> Result<RoundDerived> {
        self.derive_airside(false)
    }

    pub(crate) fn check_row_count(&self) -> Result<()> {
        if self.rows > MAX_ROWS {
            return Err(Error::Input(format!(
                "a coil can have at most {MAX_ROWS} tube rows"
            )));
        }
        Ok(())
    }

    /// The entered finned length of each tube row, if any.
    pub fn checked_row_lengths(&self) -> Result<Option<&[LengthM]>> {
        let Some(lengths) = self.row_lengths_m.as_deref() else {
            return Ok(None);
        };
        if lengths.len() != self.rows as usize {
            return Err(Error::Input(format!(
                "enter one finned length for each of the {} tube rows ({} given)",
                self.rows,
                lengths.len()
            )));
        }
        for (row, length) in lengths.iter().enumerate() {
            positive(&format!("finned length of tube row {}", row + 1), length.0)?;
        }
        Ok(Some(lengths))
    }

    pub(crate) fn derive_airside(&self, full_fin_collars: bool) -> Result<RoundDerived> {
        Ok(self.derive_bank(full_fin_collars)?.0)
    }

    /// What each tube row holds, from the air inlet. Without row lengths, each
    /// row is one of equal shares of the bank.
    pub(crate) fn row_parts_airside(&self, full_fin_collars: bool) -> Result<Vec<RowPart>> {
        let (_, terms) = self.derive_bank(full_fin_collars)?;
        match self.checked_row_lengths()? {
            Some(lengths) => lengths.iter().map(|length| terms.part(length.0)).collect(),
            None => Ok(vec![
                terms.part(self.finned_length_m.0)?;
                self.rows as usize
            ]),
        }
    }

    fn derive_bank(&self, full_fin_collars: bool) -> Result<(RoundDerived, RowTerms)> {
        let l = self.finned_length_m.0;
        let pt = self.transverse_pitch_m.0;
        let pl = self.longitudinal_pitch_m.0;
        let od = self.outside_diameter_m.0;
        let id = self.inside_diameter_m.0;
        for (name, value) in [
            ("finned length", l),
            ("transverse pitch", pt),
            ("longitudinal pitch", pl),
            ("outside diameter", od),
            ("inside diameter", id),
        ] {
            positive(name, value)?;
        }
        nonnegative("tube roughness", self.roughness_m.0)?;
        self.tube_material.validate()?;
        if self.rows == 0 || self.tubes_per_row == 0 || id >= od {
            return Err(Error::Input("rows and tube positions must be nonzero, with inside diameter smaller than outside diameter".into()));
        }
        self.check_row_count()?;
        let airside_od = match (&self.fin, full_fin_collars) {
            (Some(fin), true) => od + 2.0 * fin.thickness_m.0,
            _ => od,
        };
        let (height, depth) = self.envelope_dimensions();
        positive("core height", height)?;
        positive("core depth", depth)?;
        let row_spacing = match self.arrangement {
            Arrangement::Inline => pl,
            Arrangement::Staggered => pl.hypot(0.5 * pt),
        };
        let front_edge = self.tube_center_yz(0, 0);
        let last_z = self.tube_center_yz(self.rows - 1, 0)[1];
        let high_y_row = u32::from(self.arrangement == Arrangement::Staggered && self.rows > 1);
        let last_y = self.tube_center_yz(high_y_row, self.tubes_per_row - 1)[0];
        let radius = 0.5 * airside_od;
        if (front_edge[0].min(front_edge[1]) <= radius)
            || (height - last_y <= radius || depth - last_z <= radius)
            || airside_od >= pt
            || airside_od >= pl
            || (self.rows > 1 && airside_od >= row_spacing)
        {
            return Err(Error::Input(
                "tube envelope overlaps another tube or extends outside the core".into(),
            ));
        }
        let tube_legs = u64::from(self.rows) * u64::from(self.tubes_per_row);
        let airside_hole_area = PI * airside_od * airside_od / 4.0;
        let (flow_area, tube_wall_area, inside_perimeter) = match GroovedBore::of(self)? {
            Some(bore) => (
                bore.flow_area_m2,
                0.25 * PI * od * od - bore.flow_area_m2,
                bore.wetted_perimeter_m,
            ),
            None => (
                PI * id * id / 4.0,
                (PI / 4.0) * (od - id) * (od + id),
                PI * id,
            ),
        };
        let n = tube_legs as f64;
        let rows = f64::from(self.rows);
        let mut fin_terms = None;
        let (fin_count, fins_per_inch, spacing, occupied, secondary, fin_mass) = match &self.fin {
            Some(fin) => {
                let t = fin.thickness_m.0;
                let pitch = fin.pitch_m.0;
                fin.material.validate()?;
                positive("fin thickness", t)?;
                positive("fin pitch", pitch)?;
                if t >= pitch || t >= l {
                    return Err(Error::Input(
                        "fin thickness must be below both pitch and finned length".into(),
                    ));
                }
                let count = plate_count(l, t, pitch);
                if count >= u64::MAX as f64 {
                    return Err(Error::Input("fin count exceeds representable range".into()));
                }
                fin.validate_profile(pl)?;
                let developed_area_ratio = fin
                    .herringbone
                    .map_or(1.0, |wave| wave.developed_area_ratio());
                // Apply the wave stretch to the net sheet area. Tube collars
                // remain cylindrical and the frontal projection stays unchanged.
                let face = (height * depth - n * airside_hole_area) * developed_area_ratio;
                let collar_ring_area = if full_fin_collars {
                    (PI / 4.0) * (2.0 * t) * (airside_od + od)
                } else {
                    0.0
                };
                let collar_volume = n * collar_ring_area * (l - count * t);
                let (area, mass) = if let Some(profile) = &fin.enhanced {
                    positive("developed wetted area per fin", profile.area_m2_per_fin)?;
                    positive("metal mass per fin", profile.mass_kg_per_fin)?;
                    (
                        count * profile.area_m2_per_fin,
                        count * profile.mass_kg_per_fin
                            + collar_volume * fin.material.density_kg_m3,
                    )
                } else {
                    (
                        2.0 * count * face,
                        (count * face * t + collar_volume) * fin.material.density_kg_m3,
                    )
                };
                let (plate_area, plate_mass) = match &fin.enhanced {
                    Some(profile) => (profile.area_m2_per_fin, profile.mass_kg_per_fin),
                    None => (2.0 * face, face * t * fin.material.density_kg_m3),
                };
                fin_terms = Some(FinTerms {
                    pitch,
                    thickness: t,
                    area: plate_area / rows,
                    mass: plate_mass / rows,
                    collar_mass_per_m: collar_ring_area * fin.material.density_kg_m3,
                });
                (
                    count as u64,
                    Some(0.0254 / pitch),
                    Some(pitch - t),
                    count * t,
                    area,
                    mass,
                )
            }
            None => (0, None, None, 0.0, 0.0, 0.0),
        };
        let mut primary = n * PI * airside_od * (l - occupied);
        let free = (l - occupied) * (height - f64::from(self.tubes_per_row) * airside_od);
        let mut volume = n * l * flow_area;
        let mut internal = n * l * inside_perimeter;
        let mut tube_mass = n * l * tube_wall_area * self.tube_material.density_kg_m3;
        let (mut secondary, mut fin_mass) = (secondary, fin_mass);
        let terms = RowTerms {
            tubes: f64::from(self.tubes_per_row),
            airside_diameter: airside_od,
            inside_perimeter,
            flow_area,
            wall_area: tube_wall_area,
            tube_density: self.tube_material.density_kg_m3,
            fin: fin_terms,
        };
        // Rows of their own length add up. The face, its fins and its free area
        // are those along the farthest row end.
        if let Some(lengths) = self.checked_row_lengths()?
            && lengths.iter().any(|length| length.0 != l)
        {
            let parts = lengths
                .iter()
                .map(|length| terms.part(length.0))
                .collect::<Result<Vec<_>>>()?;
            let sum = |value: fn(&RowPart) -> f64| parts.iter().map(value).sum::<f64>();
            primary = sum(|part| part.primary_area_m2);
            secondary = sum(|part| part.secondary_area_m2);
            internal = sum(|part| part.internal_area_m2);
            volume = sum(|part| part.tube_volume_m3);
            tube_mass = sum(|part| part.tube_mass_kg);
            fin_mass = sum(|part| part.fin_mass_kg);
        }
        for (name, value) in [
            ("frontal area", l * height),
            ("core volume", l * height * depth),
            ("tube flow area", flow_area),
            ("tube-plane free area", free),
            ("internal tube volume", volume),
            ("tube mass", tube_mass),
            ("internal area", internal),
            ("primary area", primary),
        ] {
            positive(name, value)?;
        }
        nonnegative("fin area", secondary)?;
        nonnegative("fin mass", fin_mass)?;
        let derived = RoundDerived {
            tube_legs,
            fin_count,
            fins_per_inch,
            clear_fin_spacing_m: spacing,
            height_m: height,
            depth_m: depth,
            frontal_area_m2: l * height,
            tube_plane_free_area_m2: free,
            airside_tube_diameter_m: airside_od,
            internal_area_m2: internal,
            primary_area_m2: primary,
            secondary_area_m2: secondary,
            flow_area_m2: flow_area,
            internal_area_ratio: inside_perimeter / (PI * id),
            tube_volume_m3: volume,
            tube_mass_kg: tube_mass,
            fin_mass_kg: fin_mass,
        };
        Ok((derived, terms))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RectangularMultiport {
    pub length_m: LengthM,
    pub width_m: LengthM,
    pub height_m: LengthM,
    pub wall_m: LengthM,
    pub web_m: LengthM,
    pub ports: u32,
    pub port_width_m: LengthM,
    pub port_height_m: LengthM,
    pub material: Material,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MultiportDerived {
    pub flow_area_m2: f64,
    pub port_wetted_perimeter_m: f64,
    pub hydraulic_diameter_m: f64,
    pub internal_area_m2: f64,
    pub external_area_m2: f64,
    pub fluid_volume_m3: f64,
    pub metal_area_m2: f64,
    pub tube_mass_kg: f64,
}

impl RectangularMultiport {
    pub fn derive(&self) -> Result<MultiportDerived> {
        let w = self.width_m.0;
        let h = self.height_m.0;
        let pw = self.port_width_m.0;
        let ph = self.port_height_m.0;
        let wall = self.wall_m.0;
        let web = self.web_m.0;
        let l = self.length_m.0;
        self.material.validate()?;
        for (name, value) in [
            ("length", l),
            ("width", w),
            ("height", h),
            ("wall", wall),
            ("port width", pw),
            ("port height", ph),
        ] {
            positive(name, value)?;
        }
        if self.ports > 1 {
            positive("web", web)?;
        } else {
            nonnegative("web", web)?;
        }
        let n = f64::from(self.ports);
        let width_required = n * pw + (n - 1.0) * web + 2.0 * wall;
        let height_required = ph + 2.0 * wall;
        let fits = |required: f64, available: f64| {
            required.is_finite() && required - available <= 8.0 * f64::EPSILON * available
        };
        if self.ports == 0 || !fits(width_required, w) || !fits(height_required, h) {
            return Err(Error::Input(
                "rectangular ports, walls and webs exceed the tube envelope".into(),
            ));
        }
        let area = n * pw * ph;
        let perimeter = 2.0 * (pw + ph);
        // Sum the solid strips directly so a thin wall is not lost by
        // subtracting nearly equal outer and open areas.
        let side_solid = 2.0 * wall + (n - 1.0) * web + (w - width_required).max(0.0);
        let broad_solid = 2.0 * wall + (h - height_required).max(0.0);
        let metal = side_solid * ph + w * broad_solid;
        let narrow = pw.min(ph);
        let wide = pw.max(ph);
        let derived = MultiportDerived {
            flow_area_m2: area,
            port_wetted_perimeter_m: perimeter,
            hydraulic_diameter_m: narrow / (0.5 + 0.5 * narrow / wide),
            internal_area_m2: n * perimeter * l,
            external_area_m2: 2.0 * (w + h) * l,
            fluid_volume_m3: area * l,
            metal_area_m2: metal,
            tube_mass_kg: metal * l * self.material.density_kg_m3,
        };
        for (name, value) in [
            ("port flow area", area),
            ("port wetted perimeter", perimeter),
            ("port hydraulic diameter", derived.hydraulic_diameter_m),
            ("internal area", derived.internal_area_m2),
            ("external area", derived.external_area_m2),
            ("fluid volume", derived.fluid_volume_m3),
            ("metal area", metal),
            ("tube mass", derived.tube_mass_kg),
        ] {
            positive(name, value)?;
        }
        Ok(derived)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_fin_count_handles_exact_pitch_boundary() {
        let mut input = RoundTube::illustrative();
        input.finned_length_m = LengthM(0.00612);
        input.fin.as_mut().unwrap().pitch_m = LengthM(0.002);
        assert_eq!(input.derive().unwrap().fin_count, 4);
        input.finned_length_m.0 -= 1e-10;
        assert_eq!(input.derive().unwrap().fin_count, 3);
    }

    #[test]
    fn analytical_rows_of_their_own_length_add_up() {
        let mut g = RoundTube::illustrative();
        let even = g.derive_airside(true).unwrap();
        // Rows as long as the coil change nothing, to the last digit.
        g.row_lengths_m = Some(vec![LengthM(0.6); 3]);
        let same = g.derive_airside(true).unwrap();
        assert_eq!(format!("{same:?}"), format!("{even:?}"));
        let parts = g.row_parts_airside(true).unwrap();
        let near = |a: f64, b: f64| assert!((a / b - 1.0).abs() < 1e-14, "{a} {b}");
        near(3.0 * parts[0].secondary_area_m2, even.secondary_area_m2);
        near(3.0 * parts[0].primary_area_m2, even.primary_area_m2);
        near(3.0 * parts[0].fin_mass_kg, even.fin_mass_kg);
        // One row of half the length. By hand: 8 tubes of 0.3 m, and fins at
        // 2.54 mm pitch, 0.12 mm thick: 1 + floor(0.29988 / 0.00254) = 119.
        g.row_lengths_m = Some(vec![LengthM(0.6), LengthM(0.6), LengthM(0.3)]);
        let short = g.derive_airside(true).unwrap();
        let parts = g.row_parts_airside(true).unwrap();
        assert_eq!((parts[0].fin_count, parts[2].fin_count), (237, 119));
        assert_eq!((short.fin_count, short.tube_legs), (237, 24));
        near(parts[2].tube_length_m, 2.4);
        near(short.tube_volume_m3, 2.5 / 3.0 * even.tube_volume_m3);
        near(short.internal_area_m2, 2.5 / 3.0 * even.internal_area_m2);
        near(short.tube_mass_kg, 2.5 / 3.0 * even.tube_mass_kg);
        let collar = 0.00952 + 2.0 * 0.00012;
        let bare = 8.0 * PI * collar * (0.3 - 119.0 * 0.00012);
        near(parts[2].primary_area_m2, bare);
        let share = 8.0 * 0.0254 * 0.022 - 8.0 * PI / 4.0 * collar * collar;
        near(parts[2].secondary_area_m2, 2.0 * 119.0 * share);
        near(
            short.secondary_area_m2,
            2.0 * (237.0 + 237.0 + 119.0) * share,
        );
        // The face and its free area stay those of the longest row.
        assert_eq!(short.frontal_area_m2, even.frontal_area_m2);
        assert_eq!(short.tube_plane_free_area_m2, even.tube_plane_free_area_m2);
        // One length per row, all positive.
        for lengths in [
            vec![0.6, 0.6],
            vec![0.6, 0.0, 0.6],
            vec![0.6, f64::NAN, 0.6],
        ] {
            g.row_lengths_m = Some(lengths.into_iter().map(LengthM).collect());
            assert!(g.derive_airside(true).is_err());
        }
    }

    #[test]
    fn analytical_single_staggered_row_is_centered() {
        let mut g = RoundTube::illustrative();
        g.rows = 1;
        g.arrangement = Arrangement::Staggered;
        for envelope in [
            None,
            Some(RoundEnvelope {
                height_m: LengthM(0.21),
                depth_m: LengthM(0.025),
            }),
        ] {
            g.envelope = envelope;
            let d = g.derive().unwrap();
            let left = g.tube_center_yz(0, 0)[0];
            let right = g.tube_center_yz(0, g.tubes_per_row - 1)[0];
            assert!((left + right - d.height_m).abs() < 1e-14);
        }
    }

    #[test]
    fn analytical_herringbone_develops_only_the_fin_sheet() {
        let mut g = RoundTube::illustrative();
        let flat = g.derive_airside(true).unwrap();
        g.fin.as_mut().unwrap().herringbone = Some(Herringbone {
            half_wavelength_m: LengthM(0.004),
            peak_to_valley_m: LengthM(0.003),
        });
        let wavy = g.derive_airside(true).unwrap();
        assert_eq!(flat.primary_area_m2, wavy.primary_area_m2);
        assert_eq!(flat.tube_plane_free_area_m2, wavy.tube_plane_free_area_m2);
        assert!((wavy.secondary_area_m2 / flat.secondary_area_m2 - 1.25).abs() < 1e-14);
        let fin = g.fin.as_mut().unwrap();
        let added_mass =
            0.125 * flat.secondary_area_m2 * fin.thickness_m.0 * fin.material.density_kg_m3;
        assert!((wavy.fin_mass_kg - flat.fin_mass_kg - added_mass).abs() < 1e-14);
        fin.herringbone.as_mut().unwrap().half_wavelength_m = LengthM(0.0);
        assert!(g.derive_airside(true).is_err());
    }

    #[test]
    fn analytical_louvers_and_slits_keep_the_sheet_area_and_mass() {
        let mut g = RoundTube::illustrative();
        let flat = g.derive_airside(true).unwrap();
        let cut = FinCut {
            height_m: LengthM(0.0011),
            pitch_m: LengthM(0.002),
        };
        let slits = FinSlits {
            height_m: LengthM(0.0007),
            count_per_row: 5,
            width_m: Some(LengthM(0.001)),
            both_sides: false,
        };
        for (louver, slit) in [(Some(cut), None), (None, Some(slits))] {
            let fin = g.fin.as_mut().unwrap();
            (fin.louver, fin.slit) = (louver, slit);
            assert!(fin.is_interrupted());
            let derived = g.derive_airside(true).unwrap();
            assert_eq!(derived.secondary_area_m2, flat.secondary_area_m2);
            assert_eq!(derived.fin_mass_kg, flat.fin_mass_kg);
        }
        // Slits taller than the gap or uncounted, louvers wider than the row,
        // missing dimensions and two profiles fail.
        let rejected = |louver, slit| {
            let mut g = g.clone();
            let fin = g.fin.as_mut().unwrap();
            (fin.louver, fin.slit) = (louver, slit);
            g.derive_airside(true).is_err()
        };
        assert!(rejected(
            None,
            Some(FinSlits {
                height_m: LengthM(0.01),
                ..slits
            })
        ));
        assert!(rejected(
            None,
            Some(FinSlits {
                count_per_row: 0,
                ..slits
            })
        ));
        // A strip needs a width when one is given, and all must fit in the row.
        for width in [0.0, 0.0051] {
            assert!(rejected(
                None,
                Some(FinSlits {
                    width_m: Some(LengthM(width)),
                    ..slits
                })
            ));
        }
        assert!(rejected(
            Some(FinCut {
                pitch_m: LengthM(0.03),
                ..cut
            }),
            None
        ));
        assert!(rejected(
            Some(FinCut {
                height_m: LengthM(0.0),
                ..cut
            }),
            None
        ));
        assert!(rejected(Some(cut), Some(slits)));
    }

    #[test]
    fn analytical_slits_saved_before_the_width_was_added_open_and_save_unchanged() {
        let old = r#"{"height_m":0.0007,"count_per_row":5}"#;
        let slits: FinSlits = serde_json::from_str(old).unwrap();
        assert_eq!((slits.width_m, slits.both_sides), (None, false));
        assert_eq!(slits.overall_height_m(), 0.0007);
        assert_eq!(serde_json::to_string(&slits).unwrap(), old);
        let both = FinSlits {
            width_m: Some(LengthM(0.001)),
            both_sides: true,
            ..slits
        };
        assert_eq!(both.overall_height_m(), 0.0014);
        let text = serde_json::to_string(&both).unwrap();
        assert_eq!(serde_json::from_str::<FinSlits>(&text).unwrap(), both);
    }

    #[test]
    fn analytical_measured_envelope_centers_tubes_and_preserves_actual_area() {
        let mut input = RoundTube::illustrative();
        input.arrangement = Arrangement::Staggered;
        input.envelope = Some(RoundEnvelope {
            height_m: LengthM(0.21),
            depth_m: LengthM(0.075),
        });
        let geometry = input.derive_airside(true).unwrap();
        assert!((geometry.frontal_area_m2 - 0.126).abs() < 1e-14);
        let lo = input.tube_center_yz(0, 0);
        let hi = input.tube_center_yz(1, input.tubes_per_row - 1);
        assert!((lo[0] + hi[0] - geometry.height_m).abs() < 1e-14);
        let z = input.tube_center_yz(input.rows - 1, 0)[1];
        assert!((lo[1] + z - geometry.depth_m).abs() < 1e-14);
        let occupied = geometry.fin_count as f64 * input.fin.as_ref().unwrap().thickness_m.0;
        let expected = (input.finned_length_m.0 - occupied)
            * (geometry.height_m
                - f64::from(input.tubes_per_row) * geometry.airside_tube_diameter_m);
        assert!((geometry.tube_plane_free_area_m2 - expected).abs() < 1e-14);
        input.envelope.as_mut().unwrap().height_m = LengthM(0.17);
        assert!(input.derive_airside(true).is_err());
    }

    #[test]
    fn analytical_thin_walls_retain_their_metal_area() {
        let section = RectangularMultiport {
            length_m: LengthM(1.0),
            width_m: LengthM(0.001),
            height_m: LengthM(0.001),
            wall_m: LengthM(1e-22),
            web_m: LengthM(0.0),
            ports: 1,
            port_width_m: LengthM(0.001),
            port_height_m: LengthM(0.001),
            material: Material::aluminum(),
        };
        let area = section.derive().unwrap().metal_area_m2;
        assert!((area / 4e-25 - 1.0).abs() < 1e-14);
    }

    #[test]
    fn analytical_round_geometry_keeps_fin_and_primary_areas_disjoint() {
        let g = RoundTube::illustrative();
        let d = g.derive().unwrap();
        assert_eq!((d.tube_legs, d.fin_count), (24, 237));
        assert!((d.fins_per_inch.unwrap() - 10.0).abs() < 1e-12);
        assert!((d.frontal_area_m2 - 0.12192).abs() < 1e-12);
        assert!((d.primary_area_m2 - 0.41026067511015946).abs() < 1e-10);
        assert!(d.secondary_area_m2 > 5.5);
        assert!(d.tube_plane_free_area_m2 < d.frontal_area_m2);
    }

    #[test]
    fn analytical_nearly_coincident_round_wall_retains_ring_area() {
        let mut g = RoundTube::illustrative();
        let outer = 0.010_f64;
        let inner = outer.next_down();
        g.outside_diameter_m = LengthM(outer);
        g.inside_diameter_m = LengthM(inner);
        let result = g.derive().unwrap();
        let radial_wall = 0.5 * (outer - inner);
        let expected_mass = 2.0
            * PI
            * (inner / 2.0 + radial_wall / 2.0)
            * radial_wall
            * g.finned_length_m.0
            * result.tube_legs as f64
            * g.tube_material.density_kg_m3;
        assert!((result.tube_mass_kg / expected_mass - 1.0).abs() < 1e-14);
    }

    #[test]
    fn analytical_multiport_checks_webs_and_uses_port_perimeter() {
        let mut g = RectangularMultiport {
            length_m: LengthM(0.5),
            width_m: LengthM(0.007),
            height_m: LengthM(0.002),
            wall_m: LengthM(0.0005),
            web_m: LengthM(0.001),
            ports: 3,
            port_width_m: LengthM(0.001),
            port_height_m: LengthM(0.001),
            material: Material::aluminum(),
        };
        let d = g.derive().unwrap();
        assert!((d.flow_area_m2 - 3e-6).abs() < 1e-15);
        assert!((d.hydraulic_diameter_m - 1e-3).abs() < 1e-12);
        assert!((d.internal_area_m2 - 0.006).abs() < 1e-12);
        g.ports = 4;
        assert!(g.derive().is_err());
    }
}
