//! Geographic coordinates and the provenance of catalog location edits.
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gps {
    pub lat: f64,
    pub lon: f64,
    pub altitude: Option<f64>,
    pub direction: Option<f64>,
}

impl Gps {
    pub fn new(lat: f64, lon: f64) -> Option<Self> {
        ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some(Self {
            lat,
            lon,
            altitude: None,
            direction: None,
        })
    }

    pub fn with_details(mut self, altitude: Option<f64>, direction: Option<f64>) -> Self {
        self.altitude = altitude.filter(|v| v.is_finite());
        self.direction = direction
            .filter(|v| v.is_finite())
            .map(|v| v.rem_euclid(360.0));
        self
    }

    pub fn distance(self, other: Self) -> f64 {
        let (lat, other_lat) = (self.lat.to_radians(), other.lat.to_radians());
        let h = ((other_lat - lat) * 0.5).sin().powi(2)
            + lat.cos()
                * other_lat.cos()
                * ((other.lon - self.lon).to_radians() * 0.5).sin().powi(2);
        12_742.0 * h.clamp(0.0, 1.0).sqrt().asin()
    }

    pub fn to_json(self) -> Value {
        json!([self.lat, self.lon, self.altitude, self.direction])
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        Some(
            Self::new(value.get(0)?.as_f64()?, value.get(1)?.as_f64()?)?.with_details(
                value.get(2).and_then(Value::as_f64),
                value.get(3).and_then(Value::as_f64),
            ),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provenance {
    File,
    User,
    Gpx,
    Copied,
}

impl Provenance {
    pub fn id(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::User => "user",
            Self::Gpx => "gpx",
            Self::Copied => "copied",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "file" => Some(Self::File),
            "user" => Some(Self::User),
            "gpx" => Some(Self::Gpx),
            "copied" => Some(Self::Copied),
            _ => None,
        }
    }
}

/// An explicit catalog choice. A change with no GPS suppresses the original's location.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Location {
    pub gps: Option<Gps>,
    pub source: Provenance,
}

impl Location {
    pub fn to_json(self) -> Value {
        json!({"gps": self.gps.map(Gps::to_json), "source": self.source.id()})
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            gps: Gps::from_json(&value["gps"]),
            source: Provenance::parse(value["source"].as_str()?)?,
        })
    }
}
