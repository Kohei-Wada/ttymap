//! The names of places and waters in the tiles a frame was drawn from,
//! for a plugin to ask where a point is without asking a server. A
//! frame carries each tile's names to the parent once (`SentPlaces`,
//! `KeptPlaces`).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::num::NonZeroUsize;
use std::sync::Arc;

use lru::LruCache;
use serde::{Deserialize, Serialize};

use crate::geo::{self, LonLat};
use crate::map::tile::decode::{DecodedTile, Feature, TilePoint};
use crate::map::tile::key::TileKey;
use crate::map::tile::property::{PropertyValue, extract_label};

/// Cells across a tile in its water mask.
const CELLS: usize = 64;
/// Tiles' names the engine remembers having sent; the parent keeps
/// twice as many.
const SENT: usize = 128;
/// A name given within this many seconds is kept until another is
/// clearly nearer.
const RECENT_S: f64 = 3.0;
/// Seconds a new answer must hold before it is given.
const DWELL: f64 = 0.6;
/// How much nearer, as a share of its reach, another name must be to
/// replace one just given.
const KEEP: f64 = 0.75;
/// Borders of this admin level and lower (towns, in most countries)
/// keep a name from reaching across.
const MAX_BORDER_LEVEL: f64 = 8.0;
/// Tiles coarser than this leave out rivers and borders: drawn too
/// coarse to tell which side a point is on, they would cost the most.
const FINE_ZOOM: u32 = 10;
/// Segments in each piece of a border, each with its box.
const BORDER_SEGMENTS: usize = 16;
/// Candidates, nearest first, checked for borders in between.
const CROSS_CHECKS: usize = 4;
const M_PER_DEG: f64 = geo::EARTH_CIRCUMFERENCE_M / 360.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Kind {
    Neighbourhood,
    Quarter,
    Hamlet,
    Dwelling,
    Airport,
    Suburb,
    Village,
    Town,
    City,
    Ocean,
    Sea,
    Bay,
    Strait,
    Lake,
    River,
}

#[derive(Clone, Copy, PartialEq)]
enum Level {
    Local,
    Suburb,
    Town,
    Water,
}

impl Kind {
    fn of(layer: &str, class: &str) -> Option<Kind> {
        Some(match (layer, class) {
            ("place", "neighbourhood") => Kind::Neighbourhood,
            ("place", "quarter") => Kind::Quarter,
            ("place", "hamlet") => Kind::Hamlet,
            ("place", "isolated_dwelling") => Kind::Dwelling,
            ("place", "suburb") => Kind::Suburb,
            ("place", "village") => Kind::Village,
            ("place", "town") => Kind::Town,
            ("place", "city") => Kind::City,
            ("aerodrome_label", _) => Kind::Airport,
            ("water_name", "ocean") => Kind::Ocean,
            ("water_name", "sea") => Kind::Sea,
            ("water_name", "bay") => Kind::Bay,
            ("water_name", "strait") => Kind::Strait,
            ("water_name", "lake") => Kind::Lake,
            ("waterway", "river" | "canal") => Kind::River,
            _ => return None,
        })
    }

    /// Metres from its point or line within which a name is given.
    fn reach(self) -> f64 {
        match self {
            Kind::Neighbourhood | Kind::Dwelling => 1_000.0,
            Kind::Quarter | Kind::Hamlet | Kind::Airport => 2_000.0,
            Kind::Suburb => 4_000.0,
            Kind::Village => 5_000.0,
            Kind::Town => 8_000.0,
            Kind::City => 20_000.0,
            Kind::Ocean => 2_000_000.0,
            Kind::Sea => 600_000.0,
            Kind::Bay | Kind::Strait => 40_000.0,
            Kind::Lake => 5_000.0,
            Kind::River => 500.0,
        }
    }

    fn level(self) -> Level {
        match self {
            Kind::Neighbourhood | Kind::Quarter | Kind::Hamlet | Kind::Dwelling | Kind::Airport => {
                Level::Local
            }
            Kind::Suburb => Level::Suburb,
            Kind::Village | Kind::Town | Kind::City => Level::Town,
            _ => Level::Water,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Name {
    text: String,
    kind: Kind,
    /// Its point, or its line's points, as lon, lat.
    at: Vec<[f64; 2]>,
    /// The box of `at` grown by its reach, lon, lat, lon, lat.
    reach: [f64; 4],
}

impl Name {
    fn new(text: String, kind: Kind, at: Vec<[f64; 2]>) -> Name {
        let mut n = Name {
            text,
            kind,
            at,
            reach: [0.0; 4],
        };
        n.reach = n.grown();
        n
    }

    fn grown(&self) -> [f64; 4] {
        let r = self.kind.reach() / M_PER_DEG;
        let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for &[lon, lat] in &self.at {
            let rl = r / lat.to_radians().cos().max(0.01);
            b = [
                b[0].min(lon - rl),
                b[1].min(lat - r),
                b[2].max(lon + rl),
                b[3].max(lat + r),
            ];
        }
        b
    }

    fn reaches(&self, ll: LonLat) -> bool {
        within(self.reach, ll)
    }
}

fn within([x0, y0, x1, y1]: [f64; 4], ll: LonLat) -> bool {
    (y0..=y1).contains(&ll.lat)
        && [-360.0, 0.0, 360.0]
            .into_iter()
            .any(|d| (x0..=x1).contains(&(ll.lon + d)))
}

/// One tile's names and where its water is.
#[derive(Debug, Serialize, Deserialize)]
pub struct Places {
    /// z, x, y.
    key: (u32, i32, i32),
    names: Vec<Name>,
    /// `CELLS` rows of `CELLS` bits, set over water.
    water: Vec<u64>,
    /// The names' box, lon, lat, lon, lat, grown by their reach in degrees.
    reach: [f64; 4],
    /// The borders of towns and anything larger.
    borders: Vec<Border>,
    #[serde(skip)]
    id: u64,
}

/// A border line as lon, lat, and its box.
#[derive(Debug, Serialize, Deserialize)]
struct Border {
    at: Vec<[f64; 2]>,
    bbox: [f64; 4],
}

impl Border {
    /// How often the line from `a` to `b` crosses it.
    fn crossings(&self, a: [f64; 2], b: [f64; 2]) -> usize {
        let [x0, y0, x1, y1] = self.bbox;
        if a[0].max(b[0]) < x0 || a[0].min(b[0]) > x1 || a[1].max(b[1]) < y0 || a[1].min(b[1]) > y1
        {
            return 0;
        }
        let side = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| {
            (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
        };
        self.at
            .windows(2)
            .filter(|w| {
                let (c, d) = (w[0], w[1]);
                side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0
            })
            .count()
    }
}

impl Places {
    /// The names in `tile` in `language` and where its water is.
    pub fn new(key: &TileKey, tile: &DecodedTile, language: &str) -> Places {
        let mut names = Vec::new();
        for layer in ["place", "aerodrome_label", "water_name", "waterway"] {
            if layer == "waterway" && key.z < FINE_ZOOM {
                continue;
            }
            let Some(l) = tile.layers.get(layer) else {
                continue;
            };
            for f in l.tree.iter() {
                let class = match f.properties.get("class") {
                    Some(PropertyValue::String(c)) => c,
                    _ => "",
                };
                let Some(kind) = Kind::of(layer, class) else {
                    continue;
                };
                let Some(text) = extract_label(&f.properties, language) else {
                    continue;
                };
                let ll = |p: &TilePoint| {
                    let e = f64::from(l.extent);
                    let at = geo::tile2ll(
                        f64::from(key.x) + f64::from(p.x) / e,
                        f64::from(key.y) + f64::from(p.y) / e,
                        key.z,
                    );
                    [at.lon, at.lat]
                };
                if is_point(f) {
                    // Tiles repeat their neighbours' small places far past the edge.
                    let margin = l.extent as i32 / 8;
                    let inside = |v: i32| {
                        kind.level() != Level::Local
                            || (-margin..l.extent as i32 + margin).contains(&v)
                    };
                    for ring in f.points.iter() {
                        if let Some(p) = ring
                            .first()
                            .filter(|p| inside(p.x.into()) && inside(p.y.into()))
                        {
                            names.push(Name::new(text.clone(), kind, vec![ll(p)]));
                        }
                    }
                } else {
                    for ring in f.points.iter().filter(|r| !r.is_empty()) {
                        names.push(Name::new(text.clone(), kind, ring.iter().map(ll).collect()));
                    }
                }
            }
        }
        let mut borders = Vec::new();
        if let Some(l) = tile.layers.get("boundary").filter(|_| key.z >= FINE_ZOOM) {
            for f in l.tree.iter() {
                let level = f
                    .properties
                    .get("admin_level")
                    .and_then(PropertyValue::as_f64);
                if !level.is_some_and(|v| v <= MAX_BORDER_LEVEL) || is_point(f) {
                    continue;
                }
                let e = f64::from(l.extent);
                for ring in f.points.iter().filter(|r| r.len() > 1) {
                    let at: Vec<[f64; 2]> = ring
                        .iter()
                        .map(|p| {
                            let ll = geo::tile2ll(
                                f64::from(key.x) + f64::from(p.x) / e,
                                f64::from(key.y) + f64::from(p.y) / e,
                                key.z,
                            );
                            [ll.lon, ll.lat]
                        })
                        .collect();
                    for i in (0..at.len() - 1).step_by(BORDER_SEGMENTS) {
                        let at = at[i..(i + BORDER_SEGMENTS + 1).min(at.len())].to_vec();
                        let bbox =
                            at.iter()
                                .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
                                    [
                                        b[0].min(p[0]),
                                        b[1].min(p[1]),
                                        b[2].max(p[0]),
                                        b[3].max(p[1]),
                                    ]
                                });
                        borders.push(Border { at, bbox });
                    }
                }
            }
        }
        let water = tile
            .layers
            .get("water")
            .map_or_else(|| vec![0; CELLS], |l| mask(l.tree.iter(), l.extent));
        let reach = names
            .iter()
            .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, n| {
                [
                    b[0].min(n.reach[0]),
                    b[1].min(n.reach[1]),
                    b[2].max(n.reach[2]),
                    b[3].max(n.reach[3]),
                ]
            });
        let mut h = DefaultHasher::new();
        (key.z, key.x, key.y, language, &water, borders.len()).hash(&mut h);
        for n in &names {
            n.text.hash(&mut h);
            (n.kind as u8, n.at.len()).hash(&mut h);
            for p in &n.at {
                (p[0].to_bits(), p[1].to_bits()).hash(&mut h);
            }
        }
        Places {
            key: (key.z, key.x, key.y),
            names,
            water,
            reach,
            borders,
            id: h.finish(),
        }
    }

    /// Whether `ll` is water, its cell and those `reach` cells about it
    /// (1 for wide water, so a stream or a pond passed over does not
    /// name itself); `None` off the tile.
    fn water_at(&self, ll: LonLat, reach: usize) -> Option<bool> {
        let (z, x, y) = self.key;
        let t = geo::ll2tile(ll.lon, ll.lat, z);
        let size = geo::tile_grid_size(z);
        let (fx, fy) = (t.x.floor(), t.y.floor());
        if (fx as i32).rem_euclid(size) != x || fy as i32 != y {
            return None;
        }
        let cell = |v: f64| ((v * CELLS as f64) as usize).min(CELLS - 1);
        let (cx, cy) = (cell(t.x - fx), cell(t.y - fy));
        let around = |c: usize| c.saturating_sub(reach)..=(c + reach).min(CELLS - 1);
        Some(around(cy).all(|y| around(cx).all(|x| self.water[y] >> x & 1 == 1)))
    }

    fn near(&self, ll: LonLat) -> bool {
        within(self.reach, ll)
    }
}

fn is_point(f: &Feature) -> bool {
    matches!(f.properties.get("$type"), Some(PropertyValue::String(t)) if &**t == "Point")
}

/// Rows of bits set where the cells' middles lie inside the polygons,
/// rings taken even-odd within a feature.
fn mask<'a>(features: impl Iterator<Item = &'a Feature>, extent: u32) -> Vec<u64> {
    let mut rows = vec![0u64; CELLS];
    let step = f64::from(extent) / CELLS as f64;
    let mut xs = Vec::new();
    for f in features {
        if !matches!(f.properties.get("$type"), Some(PropertyValue::String(t)) if &**t == "Polygon")
        {
            continue;
        }
        for (r, row) in rows.iter_mut().enumerate() {
            let y = (r as f64 + 0.5) * step;
            if y < f.min_y || y > f.max_y {
                continue;
            }
            xs.clear();
            for ring in f.points.iter() {
                for (i, a) in ring.iter().enumerate() {
                    let b = &ring[(i + 1) % ring.len()];
                    let (ay, by) = (f64::from(a.y), f64::from(b.y));
                    if (ay <= y) != (by <= y) {
                        let t = (y - ay) / (by - ay);
                        xs.push(f64::from(a.x) + t * (f64::from(b.x) - f64::from(a.x)));
                    }
                }
            }
            xs.sort_by(f64::total_cmp);
            for &[from, to] in xs.as_chunks::<2>().0 {
                for c in 0..CELLS {
                    let x = (c as f64 + 0.5) * step;
                    if from <= x && x < to {
                        *row |= 1 << c;
                    }
                }
            }
        }
    }
    rows
}

/// Metres from `ll` to a name's point or line, flat about `ll`.
fn distance(ll: LonLat, at: &[[f64; 2]]) -> f64 {
    let k = ll.lat.to_radians().cos();
    let local = |p: &[f64; 2]| {
        let dl = (p[0] - ll.lon + 540.0).rem_euclid(360.0) - 180.0;
        [dl * k * M_PER_DEG, (p[1] - ll.lat) * M_PER_DEG]
    };
    if at.len() == 1 {
        let [x, y] = local(&at[0]);
        return x.hypot(y);
    }
    at.windows(2)
        .map(|w| {
            let (a, b) = (local(&w[0]), local(&w[1]));
            let d = [b[0] - a[0], b[1] - a[1]];
            let len = d[0] * d[0] + d[1] * d[1];
            let t = if len > 0.0 {
                (-(a[0] * d[0] + a[1] * d[1]) / len).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (a[0] + t * d[0]).hypot(a[1] + t * d[1])
        })
        .fold(f64::MAX, f64::min)
}

/// A tile's names as a frame carries them: left out when the parent
/// has them already.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SharedPlaces {
    id: u64,
    places: Option<Arc<Places>>,
}

impl SharedPlaces {
    pub fn new(places: Arc<Places>) -> Self {
        SharedPlaces {
            id: places.id,
            places: Some(places),
        }
    }
}

/// The names an engine has sent.
pub struct SentPlaces(LruCache<u64, ()>);

impl Default for SentPlaces {
    fn default() -> Self {
        SentPlaces(LruCache::new(NonZeroUsize::new(SENT).expect("nonzero")))
    }
}

impl SentPlaces {
    /// Leave out of `places` those sent before.
    pub fn strip(&mut self, places: &mut [SharedPlaces]) {
        for s in places {
            if self.0.get(&s.id).is_some() {
                s.places = None;
            } else {
                self.0.put(s.id, ());
            }
        }
    }
}

/// The names the parent was sent.
pub struct KeptPlaces(LruCache<u64, Arc<Places>>);

impl Default for KeptPlaces {
    fn default() -> Self {
        KeptPlaces(LruCache::new(NonZeroUsize::new(2 * SENT).expect("nonzero")))
    }
}

impl KeptPlaces {
    /// Keep what `places` bring, or fill them in from what was kept.
    pub fn fill(&mut self, places: &mut [SharedPlaces]) {
        for s in places {
            match &s.places {
                Some(p) => {
                    self.0.put(s.id, p.clone());
                }
                None => s.places = self.0.get(&s.id).cloned(),
            }
        }
    }
}

/// What one asker was told lately, so a name stays until another is
/// clearly nearer and has been for a moment.
#[derive(Default)]
pub struct Recent {
    /// Names found, and when.
    names: Vec<(String, f64)>,
    /// The answer given, and one found since that differs, from when.
    shown: Option<Option<String>>,
    next: Option<(Option<String>, f64)>,
    asked: f64,
}

/// Whether `ll` is water on the finest of `places` it falls on, to the
/// shore; `None` off them.
pub fn water_at(places: &[SharedPlaces], ll: LonLat) -> Option<bool> {
    places
        .iter()
        .filter_map(|s| s.places.as_deref())
        .filter_map(|p| Some((p.key.0, p.water_at(ll, 0)?)))
        .max_by_key(|(z, _)| *z)
        .map(|(_, w)| w)
}

/// The name of the place at `ll` from `places`: over water the water's,
/// else the nearest neighbourhood and the town or city it lies in, "a,
/// b"; `None` where no name reaches. A new answer is given once it has
/// held for `DWELL`; `now` in seconds, for `recent`.
pub fn place_at(
    places: &[SharedPlaces],
    ll: LonLat,
    recent: &mut Recent,
    now: f64,
) -> Option<String> {
    let fresh = now - recent.asked >= RECENT_S || recent.shown.is_none();
    recent.asked = now;
    let found = choose(places, ll, recent, now);
    let settled = match &recent.next {
        Some((n, since)) if *n == found => now - since >= DWELL,
        _ => false,
    };
    if fresh || settled || recent.shown.as_ref() == Some(&found) {
        recent.shown = Some(found.clone());
        recent.next = None;
        return found;
    }
    if recent.next.as_ref().is_none_or(|(n, _)| *n != found) {
        recent.next = Some((found, now));
    }
    recent.shown.clone().flatten()
}

fn choose(places: &[SharedPlaces], ll: LonLat, recent: &mut Recent, now: f64) -> Option<String> {
    recent.names.retain(|(_, t)| now - t < RECENT_S);
    let tiles: Vec<&Places> = places.iter().filter_map(|s| s.places.as_deref()).collect();
    let wet = tiles
        .iter()
        .filter_map(|p| Some((p.key.0, p.water_at(ll, 1)?)))
        .max_by_key(|(z, _)| *z)
        .is_some_and(|(_, w)| w);
    // Each name that reaches `ll`, and its distance as a share of its reach.
    let mut near: Vec<(&Name, f64)> = Vec::new();
    let near_tiles: Vec<&Places> = tiles.into_iter().filter(|p| p.near(ll)).collect();
    for n in near_tiles.iter().flat_map(|p| &p.names) {
        if !n.reaches(ll) {
            continue;
        }
        let share = distance(ll, &n.at) / n.kind.reach();
        if share < 1.0 {
            near.push((n, share));
        }
    }
    // The finest tiles' borders: coarser ones repeat them, less exactly.
    let top = near_tiles.iter().map(|p| p.key.0).max();
    let finest: Vec<&Places> = near_tiles
        .iter()
        .copied()
        .filter(|p| Some(p.key.0) == top)
        .collect();
    let borders: Vec<&Border> = finest.iter().flat_map(|p| &p.borders).collect();
    // The nearest name of `level`, those just given counted nearer; of
    // the nearest few, the one fewest borders lie between, a name past
    // the finest tiles taken to lie past one.
    let best = |level: Level| -> Option<&Name> {
        let mut ranked: Vec<(&Name, f64)> = near
            .iter()
            .filter(|(n, _)| n.kind.level() == level)
            .map(|&(n, share)| {
                let kept = recent.names.iter().any(|(t, _)| {
                    *t == n.text
                        || (n.kind == Kind::Neighbourhood && n.text.starts_with(t.as_str()))
                });
                (n, if kept { share * KEEP } else { share })
            })
            .collect();
        ranked.sort_by(|a, b| a.1.total_cmp(&b.1));
        // A tile's neighbours and parents carry the same names.
        let mut top: Vec<(&Name, f64)> = Vec::with_capacity(CROSS_CHECKS);
        for (n, share) in ranked {
            if top.len() == CROSS_CHECKS {
                break;
            }
            if !top.iter().any(|(t, _)| t.text == n.text) {
                top.push((n, share));
            }
        }
        let ranked = top;
        if level == Level::Water {
            return ranked.first().map(|(n, _)| *n);
        }
        let from = [ll.lon, ll.lat];
        ranked
            .iter()
            .take(CROSS_CHECKS)
            .min_by_key(|(n, _)| {
                let to = n.at[0];
                let seen: usize = borders.iter().map(|b| b.crossings(from, to)).sum();
                let ll = LonLat {
                    lon: to[0],
                    lat: to[1],
                };
                if finest.iter().any(|p| p.water_at(ll, 1).is_some()) {
                    seen
                } else {
                    seen.max(1)
                }
            })
            .map(|(n, _)| *n)
    };
    let mut given: Vec<&str> = Vec::new();
    if wet && let Some(w) = best(Level::Water) {
        given.push(&w.text);
    } else {
        let mut local = best(Level::Local).map(|n| {
            // A numbered part of a quarter ("Shinjuku 2") goes by the quarter's name.
            let whole = near.iter().map(|(q, _)| q).find(|q| {
                matches!(q.kind, Kind::Quarter | Kind::Suburb)
                    && n.kind == Kind::Neighbourhood
                    && q.text.len() < n.text.len()
                    && n.text.starts_with(&q.text)
            });
            whole.map_or(n.text.as_str(), |q| q.text.as_str())
        });
        let suburb = best(Level::Suburb).map(|n| n.text.as_str());
        let mut town = best(Level::Town).map(|n| n.text.as_str());
        // A suburb names the part of town when nothing smaller does, or
        // the town when no town does.
        if local.is_none() {
            local = suburb;
        } else if town.is_none() {
            town = suburb;
        }
        given.extend(local);
        given.extend(town.filter(|t| local != Some(*t)));
    }
    if given.is_empty() {
        return None;
    }
    for g in &given {
        recent.names.retain(|(t, _)| t != g);
        recent.names.push(((*g).to_owned(), now));
    }
    Some(given.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::tile::Props;
    use crate::map::tile::decode::decode;

    fn shinjuku(language: &str) -> Vec<SharedPlaces> {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let key = TileKey::new(14, 14549, 6451);
        vec![SharedPlaces::new(Arc::new(Places::new(
            &key,
            &decode(&bytes),
            language,
        )))]
    }

    fn at(places: &[SharedPlaces], lat: f64, lon: f64) -> Option<String> {
        place_at(places, LonLat { lon, lat }, &mut Recent::default(), 0.0)
    }

    #[test]
    fn a_point_is_named_by_its_quarter_and_ward_in_the_language_asked() {
        // The Tokyo Metropolitan Government Building.
        assert_eq!(
            at(&shinjuku("en"), 35.6896, 139.6917).as_deref(),
            Some("Nishi-Shinjuku, Shinjuku")
        );
        assert_eq!(
            at(&shinjuku("ja"), 35.6896, 139.6917).as_deref(),
            Some("西新宿, 新宿区")
        );
    }

    #[test]
    fn a_numbered_part_goes_by_its_quarters_name() {
        // On the point of Hatsudai 1-chome, in Shibuya.
        assert_eq!(
            at(&shinjuku("en"), 35.67985, 139.68662).as_deref(),
            Some("Hatsudai, Shibuya")
        );
        assert_eq!(
            at(&shinjuku("ja"), 35.67985, 139.68662).as_deref(),
            Some("初台, 渋谷区")
        );
    }

    /// One feature: `(layer, type, class, name, rings)`.
    type Spec<'a> = (&'a str, &'a str, &'a str, &'a str, Vec<Vec<[i16; 2]>>);

    /// A tile of one feature per layer.
    fn tile(features: &[Spec]) -> DecodedTile {
        use crate::map::tile::decode::TileLayer;
        let mut t = DecodedTile::empty();
        for (layer, kind, class, name, rings) in features {
            let props: Props = [("$type", *kind), ("class", *class), ("name", *name)]
                .into_iter()
                .map(|(k, v)| (Arc::from(k), PropertyValue::String(Arc::from(v))))
                .collect();
            let points: Vec<Vec<TilePoint>> = rings
                .iter()
                .map(|r| r.iter().map(|&[x, y]| TilePoint { x, y }).collect())
                .collect();
            let xs = || points.iter().flatten().map(|p| f64::from(p.x));
            let ys = || points.iter().flatten().map(|p| f64::from(p.y));
            let f = Feature {
                layer_name: Arc::from(*layer),
                properties: Arc::new(props),
                points: Arc::new(points.clone()),
                min_x: xs().fold(f64::MAX, f64::min),
                max_x: xs().fold(f64::MIN, f64::max),
                min_y: ys().fold(f64::MAX, f64::min),
                max_y: ys().fold(f64::MIN, f64::max),
            };
            t.layers.insert(
                layer.to_string(),
                TileLayer {
                    extent: 4096,
                    tree: rstar::RTree::bulk_load(vec![f]),
                },
            );
        }
        t
    }

    /// Tile 14/14549/6451 as a coast: water on the west half with a bay's
    /// name on it, a town on the east.
    fn coast() -> Vec<SharedPlaces> {
        let key = TileKey::new(14, 14549, 6451);
        let square = |x0: i16, x1: i16| vec![vec![[x0, 0], [x1, 0], [x1, 4096], [x0, 4096]]];
        let t = tile(&[
            ("water", "Polygon", "ocean", "", square(0, 2048)),
            (
                "water_name",
                "Point",
                "bay",
                "Example Bay",
                vec![vec![[1000, 2000]]],
            ),
            (
                "place",
                "Point",
                "town",
                "Seaside",
                vec![vec![[3000, 2000]]],
            ),
        ]);
        vec![SharedPlaces::new(Arc::new(Places::new(&key, &t, "en")))]
    }

    /// The point at `x`, `y` in tile 14/14549/6451's units.
    fn at_tile(x: f64, y: f64) -> LonLat {
        geo::tile2ll(14549.0 + x / 4096.0, 6451.0 + y / 4096.0, 14)
    }

    #[test]
    fn over_wide_water_the_water_is_named() {
        let places = coast();
        let name = |x, y| {
            let ll = at_tile(x, y);
            at(&places, ll.lat, ll.lon)
        };
        assert_eq!(name(1000.0, 1000.0).as_deref(), Some("Example Bay"));
        assert_eq!(name(3000.0, 1000.0).as_deref(), Some("Seaside"));
        // At the shore, a cell from land.
        assert_eq!(name(2030.0, 1000.0).as_deref(), Some("Seaside"));
    }

    #[test]
    fn water_is_where_the_finest_tile_draws_it_to_the_shore() {
        let places = coast();
        let wet = |x| water_at(&places, at_tile(x, 1000.0));
        assert_eq!(wet(1000.0), Some(true));
        assert_eq!(wet(2030.0), Some(true));
        assert_eq!(wet(2070.0), Some(false));
        assert_eq!(water_at(&[], at_tile(1000.0, 1000.0)), None);
    }

    #[test]
    fn no_name_reaches_far_away_or_off_the_tiles() {
        assert_eq!(at(&shinjuku("en"), 35.0, 139.0), None);
        assert_eq!(at(&[], 35.6896, 139.6917), None);
    }

    #[test]
    fn a_name_given_stays_until_another_is_clearly_nearer() {
        let places = shinjuku("en");
        let mut recent = Recent::default();
        // East along a street from Nishi-Shinjuku towards Shinjuku and back,
        // a few metres a frame.
        let mut names = Vec::new();
        let path = (0..=400).chain((0..400).rev());
        for (i, k) in path.enumerate() {
            let ll = LonLat {
                lon: 139.6917 + f64::from(k) * 0.00005,
                lat: 35.6896,
            };
            let name = place_at(&places, ll, &mut recent, i as f64 / 60.0).unwrap();
            if names.last() != Some(&name) {
                names.push(name);
            }
        }
        // Each change happens once each way, with no flicker between.
        assert!(names.len() <= 7, "{names:?}");
        assert_eq!(names.first(), names.last(), "{names:?}");
        let flips = names.windows(3).filter(|w| w[0] == w[2]).count();
        assert!(flips <= 1, "{names:?}");
    }

    #[test]
    fn a_new_name_is_given_once_it_holds() {
        let places = coast();
        let mut recent = Recent::default();
        let (sea, land) = (at_tile(1000.0, 1000.0), at_tile(3000.0, 1000.0));
        let ask = |recent: &mut Recent, ll, t| place_at(&places, ll, recent, t).unwrap();
        assert_eq!(ask(&mut recent, sea, 0.0), "Example Bay");
        assert_eq!(ask(&mut recent, land, 0.1), "Example Bay");
        assert_eq!(ask(&mut recent, sea, 0.2), "Example Bay");
        assert_eq!(ask(&mut recent, land, 0.3), "Example Bay");
        assert_eq!(ask(&mut recent, land, 0.8), "Example Bay");
        assert_eq!(ask(&mut recent, land, 0.95), "Seaside");
        // Asked again after a while, it answers at once.
        assert_eq!(ask(&mut recent, sea, 10.0), "Example Bay");
    }

    #[test]
    fn a_tiles_names_cross_the_pipe_once() {
        let (mut sent, mut kept) = (SentPlaces::default(), KeptPlaces::default());
        let mut sizes = Vec::new();
        for _ in 0..2 {
            let mut places = shinjuku("en");
            sent.strip(&mut places);
            let wire = postcard::to_allocvec(&places).unwrap();
            sizes.push(wire.len());
            let mut places: Vec<SharedPlaces> = postcard::from_bytes(&wire).unwrap();
            kept.fill(&mut places);
            assert_eq!(
                at(&places, 35.6896, 139.6917).as_deref(),
                Some("Nishi-Shinjuku, Shinjuku")
            );
        }
        assert!(sizes[1] < 32 && sizes[0] > 5_000, "{sizes:?}");
    }
}
