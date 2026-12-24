//! Offline place names derived from GeoNames and Natural Earth.
use std::collections::{HashMap, HashSet};
use std::sync::{OnceLock, RwLock};

use serde_json::{Value, json};

use crate::geo::Gps;

#[derive(Clone, Debug, PartialEq)]
pub struct SavedPlace {
    pub name: String,
    pub at: Gps,
    pub radius: f64,
    pub private: bool,
}

impl SavedPlace {
    pub fn contains(&self, at: Gps) -> bool {
        self.at.distance(at) <= self.radius
    }

    pub fn to_json(&self) -> Value {
        json!({"name": self.name, "at": self.at.to_json(), "radius_km": self.radius, "private": self.private})
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let name = value["name"].as_str()?.trim();
        let radius = value["radius_km"].as_f64()?;
        if name.is_empty() || radius <= 0.0 || !radius.is_finite() {
            return None;
        }
        Some(Self {
            name: name.into(),
            at: Gps::from_json(&value["at"])?,
            radius,
            private: value["private"].as_bool().unwrap_or(false),
        })
    }
}

pub fn save_list(places: &[SavedPlace]) -> Value {
    Value::Array(places.iter().map(SavedPlace::to_json).collect())
}

pub fn load_list(value: &Value) -> Vec<SavedPlace> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(SavedPlace::from_json)
        .collect()
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub struct Names {
    pub country: &'static str,
    pub region: &'static str,
    pub city: &'static str,
}

#[derive(Clone, Copy)]
pub struct City {
    pub name: &'static str,
    ascii: &'static str,
    pub country: &'static str,
    region: &'static str,
    pub at: Gps,
    pub population: u32,
}

struct Polygon {
    name: &'static str,
    country: &'static str,
    rings: Vec<Vec<(i32, i32)>>,
    bounds: (i32, i32, i32, i32),
}

impl Polygon {
    fn contains(&self, (x, y): (i32, i32)) -> bool {
        let (west, south, east, north) = self.bounds;
        if x < west || x > east || y < south || y > north {
            return false;
        }
        let inside = |ring: &Vec<(i32, i32)>| {
            let mut odd = false;
            for edge in ring.windows(2) {
                let ((a, b), (c, d)) = (edge[0], edge[1]);
                if (b > y) != (d > y)
                    && f64::from(x)
                        < f64::from(a) + f64::from(y - b) * f64::from(c - a) / f64::from(d - b)
                {
                    odd = !odd;
                }
            }
            odd
        };
        self.rings.first().is_some_and(inside) && !self.rings.iter().skip(1).any(inside)
    }
}

struct OutlineIndex {
    polygons: Vec<Polygon>,
    cells: HashMap<(i32, i32), Vec<usize>>,
}

impl OutlineIndex {
    fn new(values: &Value) -> Self {
        let mut polygons = Vec::new();
        let mut cells = HashMap::<_, Vec<_>>::new();
        for row in values.as_array().into_iter().flatten() {
            let Some(name) = row[1].as_str() else {
                continue;
            };
            let rings: Vec<Vec<_>> = row[2]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|ring| {
                    Some(
                        ring.as_array()?
                            .iter()
                            .filter_map(|v| Some((v[0].as_i64()? as i32, v[1].as_i64()? as i32)))
                            .collect(),
                    )
                })
                .collect();
            let Some(outer) = rings.first() else { continue };
            let Some(west) = outer.iter().map(|at| at.0).min() else {
                continue;
            };
            let east = outer.iter().map(|at| at.0).max().unwrap();
            let south = outer.iter().map(|at| at.1).min().unwrap();
            let north = outer.iter().map(|at| at.1).max().unwrap();
            for x in west.div_euclid(5_000)..=east.div_euclid(5_000) {
                for y in south.div_euclid(5_000)..=north.div_euclid(5_000) {
                    cells.entry((x, y)).or_default().push(polygons.len());
                }
            }
            polygons.push(Polygon {
                name: intern(name),
                country: intern(row[0].as_str().unwrap_or_default()),
                rings,
                bounds: (west, south, east, north),
            });
        }
        Self { polygons, cells }
    }

    fn at(&self, (x, y): (i32, i32)) -> Option<&Polygon> {
        self.cells
            .get(&(x.div_euclid(5_000), y.div_euclid(5_000)))?
            .iter()
            .map(|&ix| &self.polygons[ix])
            .find(|poly| poly.contains((x, y)))
    }
}

fn intern(s: &str) -> &'static str {
    static STRINGS: OnceLock<RwLock<HashSet<&'static str>>> = OnceLock::new();
    let mut strings = STRINGS
        .get_or_init(|| RwLock::new(HashSet::new()))
        .write()
        .unwrap();
    if let Some(&s) = strings.get(s) {
        return s;
    }
    let s = Box::leak(s.to_owned().into_boxed_str());
    strings.insert(s);
    s
}

struct Gazetteer {
    cities: Vec<City>,
    cells: HashMap<(i32, i32), Vec<usize>>,
    countries: OutlineIndex,
    regions: OutlineIndex,
}

fn cell(at: Gps) -> (i32, i32) {
    (at.lon.floor() as i32, at.lat.floor() as i32)
}

fn gazetteer() -> &'static Gazetteer {
    static DATA: OnceLock<Gazetteer> = OnceLock::new();
    DATA.get_or_init(|| {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let (outlines, city_text) = (
            include_str!("../assets/places/outlines.json"),
            include_str!("../assets/places/cities.tsv"),
        );
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let (outlines, city_text) = ("[[],[]]", "");
        let outlines: Value = serde_json::from_str(outlines).expect("bundled outlines");
        let cities: Vec<_> = city_text
            .lines()
            .filter_map(|line| {
                let mut f = line.split('\t');
                let (name, ascii, country, region) = (f.next()?, f.next()?, f.next()?, f.next()?);
                let at = Gps::new(f.next()?.parse().ok()?, f.next()?.parse().ok()?)?;
                Some(City {
                    name,
                    ascii,
                    country,
                    region,
                    at,
                    population: f.next()?.parse().ok()?,
                })
            })
            .collect();
        let mut cells = HashMap::<_, Vec<_>>::new();
        for (ix, city) in cities.iter().enumerate() {
            cells.entry(cell(city.at)).or_default().push(ix);
        }
        Gazetteer {
            cities,
            cells,
            countries: OutlineIndex::new(&outlines[0]),
            regions: OutlineIndex::new(&outlines[1]),
        }
    })
}

pub fn cities() -> &'static [City] {
    &gazetteer().cities
}

pub fn reverse(at: Gps) -> Names {
    type Cache = RwLock<HashMap<(i32, i32), Names>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(Cache::default);
    let key = (
        (at.lon * 100_000.0).round() as i32,
        (at.lat * 100_000.0).round() as i32,
    );
    if let Some(&names) = cache.read().unwrap().get(&key) {
        return names;
    }
    let data = gazetteer();
    let pt = (
        (at.lon * 1_000.0).round() as i32,
        (at.lat * 1_000.0).round() as i32,
    );
    let boundary = data.countries.at(pt);
    let region = data
        .regions
        .at(pt)
        .filter(|region| boundary.is_none_or(|country| region.country == country.country));
    let (x, y) = cell(at);
    let city = (-1..=1)
        .flat_map(|dx| (-1..=1).map(move |dy| (((x + dx + 180).rem_euclid(360) - 180), y + dy)))
        .filter_map(|cell| data.cells.get(&cell))
        .flatten()
        .map(|&ix| data.cities[ix])
        .filter_map(|city| {
            let km = city.at.distance(at);
            (km <= 30.0 && boundary.is_none_or(|country| city.country == country.name || km < 3.0))
                .then_some((city, km))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(city, _)| city);
    let names = Names {
        country: boundary
            .map(|p| p.name)
            .or(city.map(|p| p.country))
            .unwrap_or_default(),
        region: region
            .map(|p| p.name)
            .or(city.map(|p| p.region))
            .unwrap_or_default(),
        city: city.map(|p| p.name).unwrap_or_default(),
    };
    let mut cache = cache.write().unwrap();
    if cache.len() >= 100_000 {
        cache.clear();
    }
    cache.insert(key, names);
    names
}

#[derive(Clone)]
pub struct Match {
    pub title: String,
    pub detail: String,
    pub at: Gps,
    pub zoom: u8,
}

pub fn coordinates(input: &str) -> Option<Gps> {
    let text = input.trim().trim_matches(['(', ')', '[', ']']);
    // Signed decimal degrees, with a comma or spaces between the coordinates.
    let parts: Vec<_> = text
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    if let [lat, lon] = parts.as_slice() {
        if let Some(at) = Gps::new(
            lat.parse().unwrap_or(f64::NAN),
            lon.parse().unwrap_or(f64::NAN),
        ) {
            return Some(at);
        }
    }
    // Hemisphere forms also allow degrees, minutes and seconds (or decimal minutes).
    let s = text.to_ascii_uppercase();
    let split = if s.starts_with(['N', 'S']) {
        s.find(['E', 'W'])?
    } else {
        s.find(['N', 'S'])? + 1
    };
    let parse = |value: &str, positive, negative| {
        let side = value.chars().find(|c| *c == positive || *c == negative)?;
        let mut parts = value
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse::<f64>().ok());
        let degrees = parts.next()?;
        let minutes = parts.next().unwrap_or(0.0);
        let seconds = parts.next().unwrap_or(0.0);
        if minutes >= 60.0 || seconds >= 60.0 || parts.next().is_some() {
            return None;
        }
        let angle = degrees + minutes / 60.0 + seconds / 3600.0;
        Some(if side == negative { -angle } else { angle })
    };
    if split < 2 {
        return None;
    }
    Gps::new(parse(&s[..split], 'N', 'S')?, parse(&s[split..], 'E', 'W')?)
}

pub fn search(query: &str, local: &[SavedPlace]) -> Vec<Match> {
    let mut results = Vec::new();
    if let Some(at) = coordinates(query) {
        results.push(Match {
            title: format!("{:.5}, {:.5}", at.lat, at.lon),
            detail: "Coordinates".into(),
            at,
            zoom: 12,
        });
        return results;
    }
    let q = query.trim().to_lowercase();
    for place in local
        .iter()
        .filter(|place| place.name.to_lowercase().contains(&q))
        .take(8)
    {
        results.push(Match {
            title: place.name.clone(),
            detail: "Saved place".into(),
            at: place.at,
            zoom: 12,
        });
    }
    if q.chars().count() < 2 {
        return results;
    }
    let mut ranked = Vec::new();
    let mut countries = HashMap::<_, &City>::new();
    let mut regions = HashMap::<_, &City>::new();
    for city in cities() {
        let name = city.name.to_lowercase();
        let ascii = city.ascii.to_lowercase();
        let country = city.country.to_lowercase();
        let region = city.region.to_lowercase();
        if name.starts_with(&q) || ascii.starts_with(&q) || name.contains(&q) || ascii.contains(&q)
        {
            ranked.push((
                if name == q || ascii == q { 2 } else { 0 },
                name.starts_with(&q) || ascii.starts_with(&q),
                city.population,
                city.name,
                city.country,
                city.at,
                11,
            ));
        }
        if country.starts_with(&q) {
            let capital = countries.entry(city.country).or_insert(city);
            if city.population > capital.population {
                *capital = city;
            }
        }
        if region.starts_with(&q) {
            let hub = regions.entry((city.country, city.region)).or_insert(city);
            if city.population > hub.population {
                *hub = city;
            }
        }
    }
    ranked.extend(countries.into_iter().map(|(name, city)| {
        (
            u8::from(name.to_lowercase() == q),
            true,
            u32::MAX,
            name,
            "Country",
            city.at,
            5,
        )
    }));
    ranked.extend(regions.into_iter().map(|((country, name), city)| {
        (
            u8::from(name.to_lowercase() == q),
            true,
            u32::MAX - 1,
            name,
            country,
            city.at,
            8,
        )
    }));
    ranked.sort_unstable_by(|a, b| (b.0, b.1, b.2).cmp(&(a.0, a.1, a.2)).then(a.3.cmp(b.3)));
    results.extend(
        ranked
            .into_iter()
            .take(8_usize.saturating_sub(results.len()))
            .map(|(_, _, _, title, detail, at, zoom)| Match {
                title: title.into(),
                detail: detail.into(),
                at,
                zoom,
            }),
    );
    results
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    fn offline_lookup_and_coordinate_formats() {
        cities();
        let started = std::time::Instant::now();
        let reykjavik = search("reykj", &[]).remove(0);
        println!(
            "Offline Reykjavík lookup took {:.2} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
        assert_eq!(reykjavik.title, "Reykjavík");
        assert_eq!(reverse(reykjavik.at).country, "Iceland");
        let dms = coordinates("64°08'48\"N 21°56'24\"W").unwrap();
        let decimal = coordinates("64.1466667,-21.94").unwrap();
        assert!(dms.distance(decimal) < 0.001);
        assert!(coordinates("100,17").is_none());
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Suggestion {
    pub country: String,
    pub region: String,
    pub city: String,
    pub sublocation: String,
}

impl Suggestion {
    pub fn at(gps: Gps, places: &[SavedPlace]) -> Self {
        let names = reverse(gps);
        let near = places
            .iter()
            .filter(|place| place.contains(gps))
            .min_by(|a, b| a.radius.total_cmp(&b.radius));
        Self {
            country: names.country.into(),
            region: names.region.into(),
            city: names.city.into(),
            sublocation: near.map(|place| place.name.clone()).unwrap_or_default(),
        }
    }

    pub fn to_json(&self) -> Value {
        json!([self.country, self.region, self.city, self.sublocation])
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            country: value.get(0)?.as_str()?.into(),
            region: value.get(1)?.as_str()?.into(),
            city: value.get(2)?.as_str()?.into(),
            sublocation: value.get(3)?.as_str()?.into(),
        })
    }

    pub(crate) fn apply(&self, photo: &mut crate::catalog::Photo) {
        use crate::photo_metadata::Field;
        for (field, value) in [
            (Field::Country, &self.country),
            (Field::Region, &self.region),
            (Field::City, &self.city),
            (Field::Sublocation, &self.sublocation),
        ] {
            if !value.is_empty() && photo.details.get(field).is_none_or(str::is_empty) {
                photo.details.insert(field, value.clone());
            }
        }
    }
}

/// A saved private area protects both the displayed location and the source coordinates.
pub(crate) fn private_location(photo: &crate::catalog::Photo, places: &[SavedPlace]) -> bool {
    let original = photo.exif.location.and_then(|(lat, lon)| Gps::new(lat, lon));
    let edited = photo.gps();
    places.iter().filter(|place| place.private).any(|place| {
        edited.is_some_and(|at| place.contains(at)) || original.is_some_and(|at| place.contains(at))
    })
}

pub fn names_of(photo: &crate::catalog::Photo) -> Vec<String> {
    use crate::photo_metadata::Field;
    let inferred = photo.place_suggestion.as_deref();
    let raw = if inferred.is_none() {
        photo.gps().map(reverse).unwrap_or_default()
    } else {
        Names::default()
    };
    let fields = [
        (
            Field::Country,
            inferred.map_or(raw.country, |names| &names.country),
        ),
        (
            Field::Region,
            inferred.map_or(raw.region, |names| &names.region),
        ),
        (Field::City, inferred.map_or(raw.city, |names| &names.city)),
    ];
    fields
        .into_iter()
        .filter_map(|(field, suggested)| {
            let value = photo
                .details
                .get(field)
                .filter(|s| !s.is_empty())
                .unwrap_or(suggested);
            (!value.is_empty()).then(|| value.to_owned())
        })
        .collect()
}

pub fn path_matches(photo: &crate::catalog::Photo, path: &str) -> bool {
    let names = names_of(photo).join(" › ");
    names == path
        || names
            .strip_prefix(path)
            .is_some_and(|rest| rest.starts_with(" › "))
}

/// Radius smart rules are saved as a human-readable distance followed by a coordinate or place.
pub fn radius_rule(value: &str) -> Option<(f64, Gps)> {
    let (radius, place) = value.trim().split_once(' ')?;
    let radius: f64 = radius.parse().ok()?;
    let place = place
        .trim()
        .strip_prefix("km of ")
        .or_else(|| place.trim().strip_prefix("km,"))
        .unwrap_or(place)
        .trim();
    if !(0.0..=20_000.0).contains(&radius) || place.is_empty() {
        return None;
    }
    static RESOLVED: OnceLock<RwLock<HashMap<String, Option<Gps>>>> = OnceLock::new();
    if let Some(at) = coordinates(place) {
        return Some((radius, at));
    }
    let cache = RESOLVED.get_or_init(Default::default);
    if let Some(at) = cache.read().unwrap().get(place) {
        return at.map(|at| (radius, at));
    }
    let result = search(place, &[]).first().map(|found| found.at);
    let mut cache = cache.write().unwrap();
    if cache.len() > 128 {
        cache.clear();
    }
    cache.insert(place.to_owned(), result);
    result.map(|at| (radius, at))
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[test]
fn camera_gps_feeds_text_search_and_radius_rules() {
    use crate::filter::{LibraryFilter, TextRule};
    use crate::smart::{Field, Op, Rule, Smart};
    let mut catalog = crate::catalog::Catalog::sample();
    catalog.photo_mut(0).exif.location = Some((64.1466, -21.9426));
    let filter = LibraryFilter {
        text_on: true,
        text: "Iceland".into(),
        rule: TextRule::ContainsWords,
        ..Default::default()
    };
    assert!(filter.matcher(&catalog.label_names)(catalog.photo(0)));
    let smart = Smart {
        match_all: true,
        rules: vec![
            Rule {
                field: Field::WithinLocation,
                op: Op::Is,
                value: "20 km of Lisbon".into(),
            },
            Rule {
                field: Field::Rating,
                op: Op::AtLeast,
                value: "3".into(),
            },
        ],
    };
    catalog.photo_mut(1).exif.location = Some((38.723, -9.139));
    catalog.photo_mut(1).rating = 3;
    assert!(smart.matches(catalog.photo(1), 0, &catalog.label_names));
    assert!(!smart.matches(catalog.photo(0), 0, &catalog.label_names));
}
