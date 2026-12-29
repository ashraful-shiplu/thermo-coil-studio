use serde::{Deserialize, Serialize};

macro_rules! quantity {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub f64);
    };
}

quantity!(LengthM);
quantity!(TemperatureK);
quantity!(PressurePa);
quantity!(MassFlowKgS);
quantity!(EnthalpyJKg);
quantity!(PowerW);

impl LengthM {
    pub fn from_mm(value: f64) -> Self {
        Self(value / 1000.0)
    }
    pub fn mm(self) -> f64 {
        self.0 * 1000.0
    }
    pub fn from_inches(value: f64) -> Self {
        Self(value * 0.0254)
    }
    pub fn inches(self) -> f64 {
        self.0 / 0.0254
    }
}

impl TemperatureK {
    pub fn from_celsius(value: f64) -> Self {
        Self(value + 273.15)
    }
    pub fn celsius(self) -> f64 {
        self.0 - 273.15
    }
    pub fn from_fahrenheit(value: f64) -> Self {
        Self::from_celsius((value - 32.0) * (5.0 / 9.0))
    }
    pub fn fahrenheit(self) -> f64 {
        self.celsius() * (9.0 / 5.0) + 32.0
    }
}

impl PressurePa {
    pub fn from_kpa_absolute(value: f64) -> Self {
        Self(value * 1000.0)
    }
    pub fn kpa_absolute(self) -> f64 {
        self.0 / 1000.0
    }
    pub fn from_kpa_gauge(value: f64, atmosphere: Self) -> Self {
        Self(atmosphere.0 + 1000.0 * value)
    }
    pub fn kpa_gauge(self, atmosphere: Self) -> f64 {
        (self.0 - atmosphere.0) / 1000.0
    }
}

impl PowerW {
    pub fn kw(self) -> f64 {
        self.0 / 1000.0
    }
    pub fn btu_per_hour(self) -> f64 {
        self.0 * (3600.0 / 1055.05585262)
    }
    pub fn refrigeration_tons(self) -> f64 {
        self.btu_per_hour() / 12_000.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_imperial_and_gauge_conversions() {
        assert!((LengthM::from_inches(1.0).mm() - 25.4).abs() < 1e-12);
        assert!((TemperatureK::from_fahrenheit(212.0).celsius() - 100.0).abs() < 1e-12);
        let atmosphere = PressurePa(101_325.0);
        assert_eq!(PressurePa::from_kpa_gauge(200.0, atmosphere).0, 301_325.0);
        assert_eq!(PressurePa(301_325.0).kpa_gauge(atmosphere), 200.0);
        assert!((PowerW(3516.852842).refrigeration_tons() - 1.0).abs() < 1e-9);
    }
}
