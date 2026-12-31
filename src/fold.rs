//! Fold: YAML/TOML → interned ROM **once**.
//!
//! Score *kinds*, extra bits, and play *kinds* are Rust ([`Catalog`]). The
//! document may change sticky/period, `enabled_by`, which exact chords exist,
//! and numeric knobs. Unknown names fail at Fold, not at `step`, and
//! so do unknown fields: a misspelled `enabled_by` or `observe_only` is an
//! error, never an ungated score or a live sleeve. A YAML `scores` or `knobs`
//! map that repeats a key is refused with [`FoldError::DuplicateMapKey`]
//! instead of keeping only the last value. In both formats, scores and
//! sleeves are mappings of named fields, not positional arrays. YAML uses
//! `serde_yaml` 0.9 (MSRV 1.80); TOML is `toml` 0.8.
//!
//! rustbrain: [[docs/adr/0018-fold-yaml-once-never-interpret-topology]]
//! rustbrain: [[docs/adr/0012-yaml-is-knobs-not-topology]]
//! symbol:Catalog symbol:Policy symbol:Sleeve

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use serde::Deserialize;

use crate::{
    specs_valid, step_entity, EntityState, Folded, KernelStep, Key, Pulse, ScoreId, ScoreSpec,
    Table, SCORE_WIDTH,
};

/// Maximum interned numeric knobs on a sleeve. Fold-time names; ids on the hot path.
pub const KNOB_SLOTS: usize = 8;

/// Interned knob slot. Assigned from [`Catalog::knob`] order.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct KnobId(u8);

impl KnobId {
    /// Slot index `0..KNOB_SLOTS`.
    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// Copy numeric knobs. No strings.
///
/// Every knob compiled by Fold from YAML or TOML is finite. Finite values,
/// including zero, negative values and the smallest and largest `f64` values,
/// are stored unchanged. A knob the document does not set remains absent.
///
/// ```
/// use newtonian_core::{Catalog, FoldError};
///
/// let catalog = Catalog::<()>::new().play("Scan", ()).knob("power");
/// let yaml = "sleeves: [{when_exactly: [], play: Scan, knobs: {power: -0.5}}]";
/// let policy = catalog.fold_yaml(yaml).unwrap();
/// let power = catalog.knob_id("power").unwrap();
/// let key = newtonian_core::Key::EMPTY;
/// assert_eq!(policy.table().lookup(key).unwrap().knobs.get(power), Some(-0.5));
///
/// let yaml = "sleeves: [{when_exactly: [], play: Scan, knobs: {power: .nan}}]";
/// assert!(matches!(catalog.fold_yaml(yaml), Err(FoldError::Parse(_))));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Knobs {
    values: [Option<f64>; KNOB_SLOTS],
}

impl Knobs {
    /// All empty.
    pub const fn empty() -> Self {
        Self {
            values: [None; KNOB_SLOTS],
        }
    }

    /// Value interned as `id`, if the document set it.
    #[inline]
    pub const fn get(self, id: KnobId) -> Option<f64> {
        self.values[id.0 as usize]
    }
}

/// Interned row payload: play kind + knobs. Not I/O.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sleeve<P> {
    /// Behavior kind from the catalog (Rust).
    pub play: P,
    /// Numeric parameters from the document.
    pub knobs: Knobs,
    /// Authored row that emits no firepower. Absence of a row is still miss.
    pub observe_only: bool,
}

/// Why Fold refused a document. Never returned from [`crate::step_entity`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FoldError {
    /// YAML/TOML did not deserialize, has a field Fold does not know, or sets
    /// a knob to a non-finite value (NaN or positive or negative infinity).
    /// For a non-finite knob, the message names the sleeve (by its zero-based
    /// position in the document), the knob, and the invalid value.
    Parse(String),
    /// Document named a score/extra/play/knob not in the catalog (new *kind* = rustc).
    UnknownName(String),
    /// Same name registered twice in the catalog, or as both score and extra.
    /// Also two names registered on one key bit; the text then has both names
    /// and the bit.
    DuplicateName(String),
    /// Two sleeves interned to the same exact key.
    DuplicateKey,
    /// `enabled_by` parent is not a catalog *score* (extras cannot enable).
    EnablementNotScore(String),
    /// Specs after Fold violate the DAG (parent id must be lower).
    EnablementOrder,
    /// Extra bit must be `SCORE_WIDTH..128`.
    ExtraBitRange {
        /// Catalog name.
        name: String,
        /// Illegal bit.
        bit: u32,
    },
    /// Score id must be `< SCORE_WIDTH`.
    ScoreIdRange(String),
    /// More knobs than [`KNOB_SLOTS`].
    TooManyKnobs,
    /// A YAML map repeats a key. Parsing stops at the repeated key, before
    /// reading its value; even identical values are refused.
    ///
    /// ```
    /// use newtonian_core::fold::{Catalog, FoldError, PolicyMap};
    ///
    /// let catalog = Catalog::<()>::new().play("Scan", ()).knob("power");
    /// let yaml = "sleeves:\n  - when_exactly: []\n    play: Scan\n    knobs: {power: 1, power: 2}\n";
    /// assert_eq!(
    ///     catalog.fold_yaml(yaml).unwrap_err(),
    ///     FoldError::DuplicateMapKey {
    ///         map: PolicyMap::Knobs { sleeve: 0 },
    ///         key: "power".into(),
    ///     }
    /// );
    /// ```
    DuplicateMapKey {
        /// The map that contains the repeated key.
        map: PolicyMap,
        /// The repeated key, after YAML quoting and escapes are decoded.
        key: String,
    },
}

/// The map in a policy document where a key was repeated.
///
/// See [`FoldError::DuplicateMapKey`].
///
/// ```
/// use newtonian_core::fold::{Catalog, FoldError, PolicyMap};
///
/// let err = Catalog::<()>::new()
///     .fold_yaml("scores: {Ready: {}, Ready: {sticky: 1}}")
///     .unwrap_err();
/// assert!(matches!(
///     err,
///     FoldError::DuplicateMapKey { map: PolicyMap::Scores, .. }
/// ));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PolicyMap {
    /// The top-level `scores` map.
    Scores,
    /// The `knobs` map of one sleeve.
    Knobs {
        /// Zero-based position of the sleeve in the document's `sleeves` list.
        sleeve: usize,
    },
}

impl fmt::Display for FoldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FoldError::Parse(s) => write!(f, "fold parse: {s}"),
            FoldError::UnknownName(n) => {
                write!(f, "fold: {n:?} is not in the catalog (new kind = rustc)")
            }
            FoldError::DuplicateName(n) => write!(f, "fold: duplicate catalog name {n:?}"),
            FoldError::DuplicateKey => {
                write!(f, "fold: two sleeves interned to the same exact key")
            }
            FoldError::EnablementNotScore(n) => {
                write!(f, "fold: enabled_by {n:?} is not a score")
            }
            FoldError::EnablementOrder => {
                write!(
                    f,
                    "fold: enabled_by parent must have a lower ScoreId than the child"
                )
            }
            FoldError::ExtraBitRange { name, bit } => {
                write!(
                    f,
                    "fold: extra {name:?} bit {bit} must be {SCORE_WIDTH}..128"
                )
            }
            FoldError::ScoreIdRange(n) => write!(f, "fold: score {n:?} id must be < {SCORE_WIDTH}"),
            FoldError::TooManyKnobs => write!(f, "fold: more than {KNOB_SLOTS} knobs"),
            FoldError::DuplicateMapKey { map, key } => {
                write!(f, "fold: ")?;
                match map {
                    PolicyMap::Scores => write!(f, "scores")?,
                    PolicyMap::Knobs { sleeve } => write!(f, "sleeves[{sleeve}].knobs")?,
                }
                write!(f, " repeats key {key:?}")
            }
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for FoldError {}

/// Rust name universe. Fold resolves document strings against this once.
#[derive(Clone, Debug)]
pub struct Catalog<P> {
    scores: Vec<(&'static str, ScoreId)>,
    extras: Vec<(&'static str, u32)>,
    plays: Vec<(&'static str, P)>,
    knobs: Vec<&'static str>,
}

impl<P> Default for Catalog<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P> Catalog<P> {
    /// Empty catalog.
    pub const fn new() -> Self {
        Self {
            scores: Vec::new(),
            extras: Vec::new(),
            plays: Vec::new(),
            knobs: Vec::new(),
        }
    }

    /// Register a score *kind*. Duplicate names and duplicate ids fail at Fold.
    pub fn score(mut self, name: &'static str, id: ScoreId) -> Self {
        self.scores.push((name, id));
        self
    }

    /// Register a host extra bit (Newton `project()`, a mode, …). `bit >= SCORE_WIDTH`.
    /// Each extra needs its own bit; two names on one bit fail at Fold.
    pub fn extra(mut self, name: &'static str, bit: u32) -> Self {
        self.extras.push((name, bit));
        self
    }

    /// Register a play *kind*.
    pub fn play(mut self, name: &'static str, play: P) -> Self {
        self.plays.push((name, play));
        self
    }

    /// Register a knob name. Order is [`KnobId`] order.
    pub fn knob(mut self, name: &'static str) -> Self {
        self.knobs.push(name);
        self
    }

    /// Interned id for a catalog knob name.
    ///
    /// Returns [`None`] if `name` is not registered or sits past [`KNOB_SLOTS`]
    /// (which Fold also refuses with [`FoldError::TooManyKnobs`]). Every
    /// returned [`KnobId`] is guaranteed to satisfy `id.index() < KNOB_SLOTS`,
    /// so [`Knobs::get`] cannot panic.
    pub fn knob_id(&self, name: &str) -> Option<KnobId> {
        self.knobs
            .iter()
            .position(|n| *n == name)
            .filter(|&i| i < KNOB_SLOTS)
            .map(|i| KnobId(i as u8))
    }
}

impl<P: Clone> Catalog<P> {
    /// Compile TOML once. The string is dropped; `step` never sees it.
    ///
    /// Each score in `scores` and each sleeve in `sleeves` must be a table with
    /// named fields (a standard table, an inline table, or dotted keys), as in
    /// [`Catalog::fold_yaml`]. Positional arrays are not accepted for these
    /// records. `sleeves`, `when_exactly`, `enabled_by` and `disarm_when` remain
    /// arrays.
    ///
    /// Every knob must be finite, as in [`Catalog::fold_yaml`].
    ///
    /// # Errors
    ///
    /// Returns [`FoldError::Parse`] if the document does not deserialize, has
    /// an unknown field, gives a score or sleeve as a positional array, or sets
    /// a knob to NaN or positive or negative infinity. The folded policy may
    /// also fail the catalog checks.
    ///
    /// ```
    /// use newtonian_core::{Catalog, FoldError};
    ///
    /// let catalog = Catalog::<()>::new().play("Scan", ()).knob("power");
    /// let doc = "[[sleeves]]\nwhen_exactly = []\nplay = \"Scan\"\nknobs = { power = 0.8 }\n";
    /// assert!(catalog.fold_toml(doc).is_ok());
    ///
    /// let infinite = doc.replace("0.8", "inf");
    /// assert!(matches!(catalog.fold_toml(&infinite), Err(FoldError::Parse(_))));
    ///
    /// // A sleeve must name its fields; a positional array is refused.
    /// let positional = r#"sleeves = [[[], "Scan"]]"#;
    /// assert!(matches!(catalog.fold_toml(positional), Err(FoldError::Parse(_))));
    /// ```
    pub fn fold_toml(&self, src: &str) -> Result<Policy<P>, FoldError> {
        let doc: RawDoc =
            toml::from_str(src).map_err(|e| FoldError::Parse(alloc::format!("{e}")))?;
        self.fold_raw(doc)
    }

    /// Compile YAML once. The string is dropped; `step` never sees it.
    ///
    /// # Errors
    ///
    /// Returns [`FoldError::DuplicateMapKey`] as soon as `scores`, or the
    /// `knobs` of any sleeve, repeats a key. Quoted and unquoted spellings of
    /// the same key are the same key. Other deserialization failures return
    /// [`FoldError::Parse`]; the folded policy may also fail the catalog checks.
    ///
    /// ```
    /// use newtonian_core::{Catalog, FoldError};
    ///
    /// let catalog = Catalog::<()>::new();
    /// assert!(catalog.fold_yaml("scores: {}").is_ok());
    /// assert!(matches!(
    ///     catalog.fold_yaml("scores: {Ready: {}, 'Ready': {}}"),
    ///     Err(FoldError::DuplicateMapKey { .. })
    /// ));
    /// ```
    pub fn fold_yaml(&self, src: &str) -> Result<Policy<P>, FoldError> {
        let doc = parse_yaml(src)?;
        self.fold_raw(doc)
    }

    fn fold_raw(&self, doc: RawDoc) -> Result<Policy<P>, FoldError> {
        self.check_catalog()?;
        if self.knobs.len() > KNOB_SLOTS {
            return Err(FoldError::TooManyKnobs);
        }

        let mut specs: Vec<ScoreSpec> = self
            .scores
            .iter()
            .map(|(_, id)| ScoreSpec::new(*id))
            .collect();

        for (name, raw) in &doc.scores {
            let id = self
                .score_id(name)
                .ok_or_else(|| FoldError::UnknownName(name.clone()))?;
            let spec = specs
                .iter_mut()
                .find(|s| s.id == id)
                .expect("catalog score");
            spec.period = raw.period.max(1);
            spec.sticky = raw.sticky;
            spec.max_age = raw.max_age;
            spec.enable_mask = Key::EMPTY;
            spec.disarm_mask = Key::EMPTY;
            for parent in &raw.enabled_by {
                let pid = self
                    .score_id(parent)
                    .ok_or_else(|| FoldError::EnablementNotScore(parent.clone()))?;
                spec.enable_mask = spec.enable_mask.union(Key::bit(pid));
            }
            for peer in &raw.disarm_when {
                let pid = self
                    .score_id(peer)
                    .ok_or_else(|| FoldError::EnablementNotScore(peer.clone()))?;
                spec.disarm_mask = spec.disarm_mask.union(Key::bit(pid));
            }
        }

        specs.sort_by_key(|s| s.id);
        if !specs_valid(&specs) {
            return Err(FoldError::EnablementOrder);
        }

        let mut rows = Vec::with_capacity(doc.sleeves.len());
        for (sleeve_index, sleeve) in doc.sleeves.iter().enumerate() {
            let mut key = Key::EMPTY;
            for n in &sleeve.when_exactly {
                key = key.union(self.resolve_bit(n)?);
            }
            let play = self
                .play_of(&sleeve.play)
                .ok_or_else(|| FoldError::UnknownName(sleeve.play.clone()))?;
            let mut knobs = Knobs::empty();
            for (kname, val) in &sleeve.knobs {
                let id = self
                    .knob_id(kname)
                    .ok_or_else(|| FoldError::UnknownName(kname.clone()))?;
                if !val.is_finite() {
                    return Err(FoldError::Parse(alloc::format!(
                        "sleeves[{sleeve_index}].knobs: knob {kname:?} must be finite, got {val}"
                    )));
                }
                knobs.values[id.index()] = Some(*val);
            }
            rows.push((
                key,
                Sleeve {
                    play,
                    knobs,
                    observe_only: sleeve.observe_only,
                },
            ));
        }

        rows.sort_by_key(|r| r.0);
        if rows.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err(FoldError::DuplicateKey);
        }

        Ok(Policy { specs, rows })
    }

    fn check_catalog(&self) -> Result<(), FoldError> {
        let mut seen = BTreeMap::new();
        // Scores and extras have separate ranges, so one map covers both.
        let mut bits = BTreeMap::new();
        let mut claim = |name: &'static str, bit: u32| match bits.insert(bit, name) {
            Some(first) => Err(FoldError::DuplicateName(alloc::format!(
                "{first} and {name} share bit {bit}"
            ))),
            None => Ok(()),
        };
        for (n, id) in &self.scores {
            if id.bit() >= SCORE_WIDTH {
                return Err(FoldError::ScoreIdRange((*n).into()));
            }
            if seen.insert(*n, "score").is_some() {
                return Err(FoldError::DuplicateName((*n).into()));
            }
            claim(n, id.bit())?;
        }
        for (n, bit) in &self.extras {
            if *bit < SCORE_WIDTH || *bit >= 128 {
                return Err(FoldError::ExtraBitRange {
                    name: (*n).into(),
                    bit: *bit,
                });
            }
            if seen.insert(*n, "extra").is_some() {
                return Err(FoldError::DuplicateName((*n).into()));
            }
            claim(n, *bit)?;
        }
        let mut plays = BTreeMap::new();
        for (n, _) in &self.plays {
            if plays.insert(*n, ()).is_some() {
                return Err(FoldError::DuplicateName((*n).into()));
            }
        }
        let mut knobs = BTreeMap::new();
        for n in &self.knobs {
            if knobs.insert(*n, ()).is_some() {
                return Err(FoldError::DuplicateName((*n).into()));
            }
        }
        Ok(())
    }

    fn score_id(&self, name: &str) -> Option<ScoreId> {
        self.scores
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, id)| *id)
    }

    fn play_of(&self, name: &str) -> Option<P> {
        self.plays
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, p)| p.clone())
    }

    fn resolve_bit(&self, name: &str) -> Result<Key, FoldError> {
        if let Some(id) = self.score_id(name) {
            return Ok(Key::bit(id));
        }
        if let Some((_, bit)) = self.extras.iter().find(|(n, _)| *n == name) {
            return Ok(Key::from_bit(*bit));
        }
        Err(FoldError::UnknownName(name.into()))
    }
}

/// Owned interned policy. Flyweight: all entities share one. No document.
#[derive(Clone, Debug, PartialEq)]
pub struct Policy<P> {
    specs: Vec<ScoreSpec>,
    rows: Vec<(Key, Sleeve<P>)>,
}

impl<P> Policy<P> {
    /// Score specs (DAG, clocks, sticky).
    pub fn specs(&self) -> &[ScoreSpec] {
        &self.specs
    }

    /// Exact ROM.
    pub fn table(&self) -> Table<'_, Sleeve<P>> {
        Table::from_sorted(&self.rows)
    }

    /// Borrow as the kernel [`Folded`] view.
    pub fn folded(&self) -> Folded<'_, Sleeve<P>> {
        Folded::new(&self.specs, self.table())
    }

    /// One entity pulse. Does not parse YAML. Does not call `apply`.
    pub fn step(
        &self,
        state: &mut EntityState,
        raw: Key,
        extra: Key,
        pulse: Pulse,
    ) -> KernelStep<'_, Sleeve<P>> {
        step_entity(&self.specs, state, raw, extra, pulse, &self.table())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDoc {
    #[serde(default, deserialize_with = "deserialize_scores")]
    scores: BTreeMap<String, RawScore>,
    #[serde(default, deserialize_with = "deserialize_sleeves")]
    sleeves: Vec<RawSleeve>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawScore {
    #[serde(default = "default_period")]
    period: u64,
    #[serde(default)]
    sticky: u16,
    #[serde(default)]
    max_age: u16,
    #[serde(default)]
    enabled_by: Vec<String>,
    #[serde(default)]
    disarm_when: Vec<String>,
}

fn default_period() -> u64 {
    1
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSleeve {
    when_exactly: Vec<String>,
    play: String,
    #[serde(default, deserialize_with = "deserialize_knobs")]
    knobs: BTreeMap<String, f64>,
    #[serde(default)]
    observe_only: bool,
}

// TOML passes arrays to serde's derived struct visitors, which read them as
// positional fields. Scores and sleeves must instead be tables of named fields,
// as they already are in YAML. Forward original maps to preserve all field checks.
trait NamedRecord {
    const EXPECTED: &'static str;
}

impl NamedRecord for RawScore {
    const EXPECTED: &'static str = "a score table with named fields";
}

impl NamedRecord for RawSleeve {
    const EXPECTED: &'static str = "a sleeve table with named fields";
}

struct NamedTable<T>(T);

impl<'de, T> Deserialize<'de> for NamedTable<T>
where
    T: Deserialize<'de> + NamedRecord,
{
    fn deserialize<D>(d: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct TableVisitor<T>(core::marker::PhantomData<T>);

        impl<'de, T> serde::de::Visitor<'de> for TableVisitor<T>
        where
            T: Deserialize<'de> + NamedRecord,
        {
            type Value = T;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(T::EXPECTED)
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
            }
        }

        if YAML_MAP_CHECK.with(|state| state.borrow().is_some()) {
            // Keep YAML's existing deserialization and error messages.
            return T::deserialize(d).map(NamedTable);
        }
        d.deserialize_map(TableVisitor(core::marker::PhantomData))
            .map(NamedTable)
    }
}

// Lets the shared map deserializer read scores through NamedTable without
// collecting into another map or changing how knobs are read.
trait MapValue<'de>: Sized {
    fn read<A: serde::de::MapAccess<'de>>(access: &mut A) -> Result<Self, A::Error>;
}

impl<'de> MapValue<'de> for f64 {
    fn read<A: serde::de::MapAccess<'de>>(access: &mut A) -> Result<Self, A::Error> {
        access.next_value()
    }
}

impl<'de> MapValue<'de> for RawScore {
    fn read<A: serde::de::MapAccess<'de>>(access: &mut A) -> Result<Self, A::Error> {
        access.next_value::<NamedTable<Self>>().map(|table| table.0)
    }
}

// Serde errors carry only text. Keep the structured duplicate error beside the
// parser for the duration of one YAML fold, without parsing a message back.
std::thread_local! {
    static YAML_MAP_CHECK: core::cell::RefCell<Option<YamlMapCheck>> =
        const { core::cell::RefCell::new(None) };
}

#[derive(Default)]
struct YamlMapCheck {
    duplicate: Option<FoldError>,
}

struct YamlCheckGuard {
    previous: Option<YamlMapCheck>,
}

impl Drop for YamlCheckGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        YAML_MAP_CHECK.with(|state| *state.borrow_mut() = previous);
    }
}

fn parse_yaml(src: &str) -> Result<RawDoc, FoldError> {
    let previous = YAML_MAP_CHECK.with(|state| state.replace(Some(YamlMapCheck::default())));
    let _guard = YamlCheckGuard { previous };
    let result = serde_yaml::from_str::<RawDoc>(src);
    let duplicate = YAML_MAP_CHECK.with(|state| {
        state
            .borrow_mut()
            .as_mut()
            .and_then(|check| check.duplicate.take())
    });
    match duplicate {
        Some(error) => Err(error),
        None => result.map_err(|e| FoldError::Parse(alloc::format!("{e}"))),
    }
}

fn deserialize_scores<'de, D>(d: D) -> Result<BTreeMap<String, RawScore>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_map(d, PolicyMap::Scores)
}

fn deserialize_knobs<'de, D>(d: D) -> Result<BTreeMap<String, f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    // The enclosing sleeve list fills in the index.
    deserialize_map(d, PolicyMap::Knobs { sleeve: 0 })
}

fn deserialize_map<'de, D, V>(d: D, location: PolicyMap) -> Result<BTreeMap<String, V>, D::Error>
where
    D: serde::Deserializer<'de>,
    V: MapValue<'de>,
{
    struct MapVisitor<V> {
        location: PolicyMap,
        value: core::marker::PhantomData<V>,
    }

    impl<'de, V: MapValue<'de>> serde::de::Visitor<'de> for MapVisitor<V> {
        type Value = BTreeMap<String, V>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a map")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut access: A,
        ) -> Result<Self::Value, A::Error> {
            let strict = YAML_MAP_CHECK.with(|state| state.borrow().is_some());
            let mut values = BTreeMap::new();
            while let Some(key) = access.next_key::<String>()? {
                match values.entry(key) {
                    alloc::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(V::read(&mut access)?);
                    }
                    alloc::collections::btree_map::Entry::Occupied(mut entry) => {
                        if strict {
                            let key = entry.key().clone();
                            let message = alloc::format!("duplicate key {key:?}");
                            YAML_MAP_CHECK.with(|state| {
                                if let Some(check) = state.borrow_mut().as_mut() {
                                    check.duplicate = Some(FoldError::DuplicateMapKey {
                                        map: self.location,
                                        key,
                                    });
                                }
                            });
                            return Err(serde::de::Error::custom(message));
                        }
                        entry.insert(V::read(&mut access)?);
                    }
                }
            }
            Ok(values)
        }
    }

    d.deserialize_map(MapVisitor {
        location,
        value: core::marker::PhantomData,
    })
}

fn deserialize_sleeves<'de, D>(d: D) -> Result<Vec<RawSleeve>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct SleevesVisitor;

    impl<'de> serde::de::Visitor<'de> for SleevesVisitor {
        type Value = Vec<RawSleeve>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a sequence")
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut access: A,
        ) -> Result<Self::Value, A::Error> {
            let mut sleeves = Vec::with_capacity(
                access
                    .size_hint()
                    .unwrap_or(0)
                    .min(4096 / core::mem::size_of::<RawSleeve>()),
            );
            loop {
                match access.next_element::<NamedTable<RawSleeve>>() {
                    Ok(Some(NamedTable(sleeve))) => sleeves.push(sleeve),
                    Ok(None) => return Ok(sleeves),
                    Err(error) => {
                        YAML_MAP_CHECK.with(|state| {
                            if let Some(check) = state.borrow_mut().as_mut() {
                                if let Some(FoldError::DuplicateMapKey {
                                    map: PolicyMap::Knobs { sleeve },
                                    ..
                                }) = check.duplicate.as_mut()
                                {
                                    *sleeve = sleeves.len();
                                }
                            }
                        });
                        return Err(error);
                    }
                }
            }
        }
    }

    d.deserialize_seq(SleevesVisitor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Play {
        Scan,
        Fire,
    }

    fn cat() -> Catalog<Play> {
        Catalog::new()
            .score("HighConf", ScoreId::new(0))
            .score("OnTarget", ScoreId::new(1))
            .extra("Engage", SCORE_WIDTH)
            .play("Scan", Play::Scan)
            .play("Fire", Play::Fire)
            .knob("power")
    }

    const TOML: &str = r#"
[scores.HighConf]
sticky = 4

[scores.OnTarget]
sticky = 2
enabled_by = ["HighConf"]

[[sleeves]]
when_exactly = ["Engage"]
play = "Scan"

[[sleeves]]
when_exactly = ["HighConf", "OnTarget", "Engage"]
play = "Fire"
knobs = { power = 0.8 }
"#;

    const YAML: &str = r#"
scores:
  HighConf:
    sticky: 4
  OnTarget:
    sticky: 2
    enabled_by: [HighConf]
sleeves:
  - when_exactly: [Engage]
    play: Scan
  - when_exactly: [HighConf, OnTarget, Engage]
    play: Fire
    knobs:
      power: 0.8
"#;

    #[test]
    fn toml_and_yaml_intern_the_same_rom() {
        let c = cat();
        let a = c.fold_toml(TOML).expect("toml");
        let b = c.fold_yaml(YAML).expect("yaml");
        assert_eq!(a.specs(), b.specs());
        assert_eq!(a.rows.len(), 2);
        assert_eq!(a, b);
        let power = c.knob_id("power").unwrap();
        let fire = a
            .table()
            .lookup(
                Key::from_ids([ScoreId::new(0), ScoreId::new(1)]).union(Key::from_bit(SCORE_WIDTH)),
            )
            .unwrap();
        assert_eq!(fire.play, Play::Fire);
        assert_eq!(fire.knobs.get(power), Some(0.8));
        assert!(!fire.observe_only);
    }

    #[test]
    fn misspelled_fields_fail_instead_of_being_ignored() {
        // Each typo used to fold cleanly and drop a safety setting: the parent
        // gate, the observe-only flag, or the whole score table.
        for (src, typo) in [
            (
                "[scores.OnTarget]\nenable_by = [\"HighConf\"]\n",
                "enable_by",
            ),
            (
                "[[sleeves]]\nwhen_exactly = [\"Engage\"]\nplay = \"Fire\"\nobserve_olny = true\n",
                "observe_olny",
            ),
            ("[score.HighConf]\nsticky = 4\n", "score"),
        ] {
            match cat().fold_toml(src) {
                Err(FoldError::Parse(msg)) => {
                    assert!(
                        msg.contains(&alloc::format!("unknown field `{typo}`")),
                        "{msg}"
                    )
                }
                other => panic!("{typo}: expected a parse error, got {other:?}"),
            }
        }
        let yaml = "scores:\n  OnTarget:\n    enable_by: [HighConf]\n";
        assert!(matches!(cat().fold_yaml(yaml), Err(FoldError::Parse(_))));
    }

    fn check_finite_knobs(
        document: impl Fn(&str) -> String,
        fold: impl Fn(&Catalog<Play>, &str) -> Result<Policy<Play>, FoldError>,
    ) {
        let c = cat();
        let power = c.knob_id("power").unwrap();
        for (text, expected) in [
            ("0.0", 0.0f64),
            ("-0.0", -0.0),
            ("1", 1.0),
            ("-1", -1.0),
            ("0.8", 0.8),
            ("-42.5", -42.5),
            ("1.7976931348623157e308", f64::MAX),
            ("-1.7976931348623157e308", f64::MIN),
            ("5e-324", 5e-324),
        ] {
            let policy = fold(&c, &document(text))
                .unwrap_or_else(|e| panic!("{text}: expected a finite knob, got {e:?}"));
            let actual = policy
                .rows
                .iter()
                .find(|(_, sleeve)| sleeve.observe_only)
                .and_then(|(_, sleeve)| sleeve.knobs.get(power))
                .unwrap();
            assert_eq!(actual.to_bits(), expected.to_bits(), "{text}");
        }
    }

    fn check_non_finite_knobs(
        document: impl Fn(&str, &str) -> String,
        fold: impl Fn(&Catalog<Play>, &str) -> Result<Policy<Play>, FoldError>,
        values: &[(&str, &str)],
    ) {
        let c = cat().knob("speed");
        for &(text, shown) in values {
            for knob in ["power", "speed"] {
                let src = document(knob, text);
                let err = fold(&c, &src).expect_err(&src);
                let expected =
                    alloc::format!("sleeves[1].knobs: knob {knob:?} must be finite, got {shown}");
                assert_eq!(err, FoldError::Parse(expected.clone()), "{src}");
                assert_eq!(
                    alloc::format!("{err}"),
                    alloc::format!("fold parse: {expected}")
                );
            }
        }
    }

    fn yaml_knob(knob: &str, value: &str) -> String {
        alloc::format!(
            "sleeves:\n  - when_exactly: [Engage]\n    play: Scan\n    knobs: {{power: 0.5}}\n  - when_exactly: []\n    play: Fire\n    observe_only: true\n    knobs:\n      {knob}: {value}\n"
        )
    }

    fn toml_knob(knob: &str, value: &str) -> String {
        alloc::format!(
            "[[sleeves]]\nwhen_exactly = [\"Engage\"]\nplay = \"Scan\"\nknobs = {{ power = 0.5 }}\n\n[[sleeves]]\nwhen_exactly = []\nplay = \"Fire\"\nobserve_only = true\nknobs = {{ {knob} = {value} }}\n"
        )
    }

    #[test]
    fn yaml_refuses_non_finite_knobs() {
        check_non_finite_knobs(
            yaml_knob,
            Catalog::fold_yaml,
            &[
                (".nan", "NaN"),
                (".NaN", "NaN"),
                (".NAN", "NaN"),
                (".inf", "inf"),
                ("+.inf", "inf"),
                (".Inf", "inf"),
                (".INF", "inf"),
                ("-.inf", "-inf"),
                ("-.Inf", "-inf"),
                ("-.INF", "-inf"),
            ],
        );
    }

    #[test]
    fn toml_refuses_non_finite_knobs() {
        check_non_finite_knobs(
            toml_knob,
            Catalog::fold_toml,
            &[
                ("nan", "NaN"),
                ("+nan", "NaN"),
                ("-nan", "NaN"),
                ("inf", "inf"),
                ("+inf", "inf"),
                ("-inf", "-inf"),
            ],
        );
    }

    #[test]
    fn yaml_keeps_finite_knobs() {
        check_finite_knobs(|v| yaml_knob("power", v), Catalog::fold_yaml);
    }

    #[test]
    fn toml_keeps_finite_knobs() {
        check_finite_knobs(|v| toml_knob("power", v), Catalog::fold_toml);
    }

    #[test]
    fn unknown_score_kind_is_a_fold_error() {
        let err = cat()
            .fold_toml(
                r#"
[[sleeves]]
when_exactly = ["ParryWindow"]
play = "Fire"
"#,
            )
            .unwrap_err();
        assert!(matches!(err, FoldError::UnknownName(_)));
    }

    #[test]
    fn duplicate_exact_key_fails() {
        let err = cat()
            .fold_toml(
                r#"
[[sleeves]]
when_exactly = ["Engage"]
play = "Scan"
[[sleeves]]
when_exactly = ["Engage"]
play = "Fire"
"#,
            )
            .unwrap_err();
        assert_eq!(err, FoldError::DuplicateKey);
    }

    #[test]
    fn duplicate_catalog_names_fail_for_every_kind() {
        for (dup, name) in [
            (cat().score("Engage", ScoreId::new(9)), "Engage"),
            (cat().play("Fire", Play::Fire), "Fire"),
            (cat().knob("power"), "power"),
        ] {
            let err = dup.fold_toml(TOML).unwrap_err();
            assert_eq!(err, FoldError::DuplicateName(name.into()));
        }
    }

    #[test]
    fn two_catalog_names_on_one_bit_are_refused() {
        // Two extras on bit 64 used to fold: a sleeve authored for "Retreat"
        // then also matched "Engage", because both are the same key bit.
        for (dup, bit) in [
            (cat().extra("Retreat", SCORE_WIDTH), "bit 64"),
            (cat().score("Retreat", ScoreId::new(1)), "bit 1"),
        ] {
            let err = dup.fold_toml(TOML).unwrap_err();
            let FoldError::DuplicateName(msg) = &err else {
                panic!("expected DuplicateName, got {err:?}");
            };
            assert!(msg.contains("Retreat") && msg.contains(bit), "{msg}");
        }
    }

    #[test]
    fn unauthored_product_is_none_after_fold() {
        let p = cat().fold_toml(TOML).unwrap();
        let mut state = EntityState::new();
        let step = p.step(
            &mut state,
            Key::bit(ScoreId::new(0)),
            Key::from_bit(SCORE_WIDTH),
            Pulse::new(0),
        );
        assert!(step.sleeve.is_none());
    }

    #[test]
    fn max_age_and_disarm_when_fold() {
        let p = cat()
            .fold_toml(
                r#"
[scores.HighConf]
max_age = 8

[scores.OnTarget]
disarm_when = ["HighConf"]
"#,
            )
            .unwrap();
        let specs = p.specs();
        assert_eq!(specs[0].max_age, 8);
        assert_eq!(specs[1].disarm_mask, Key::bit(ScoreId::new(0)));
    }

    #[test]
    fn enabled_by_extra_is_rejected() {
        let err = cat()
            .fold_toml(
                r#"
[scores.OnTarget]
enabled_by = ["Engage"]
"#,
            )
            .unwrap_err();
        assert!(matches!(err, FoldError::EnablementNotScore(_)));
    }

    #[test]
    fn knob_id_rejects_slots_past_knob_slots() {
        let mut c: Catalog<()> = Catalog::new();
        for name in ["k0", "k1", "k2", "k3", "k4", "k5", "k6", "k7", "k8"] {
            c = c.knob(name);
        }
        let k0 = c.knob_id("k0").expect("slot 0");
        let k7 = c.knob_id("k7").expect("last slot");
        assert_eq!(k0.index(), 0);
        assert_eq!(k7.index(), KNOB_SLOTS - 1);
        assert_eq!(Knobs::empty().get(k0), None);
        assert_eq!(Knobs::empty().get(k7), None);
        assert_eq!(c.knob_id("k8"), None);
        // Past 256 knobs must not wrap u8 and alias slot 0.
        for _ in 0..250 {
            c = c.knob("filler");
        }
        c = c.knob("wrapped");
        assert_eq!(c.knob_id("wrapped"), None);
    }
    #[test]
    fn duplicate_yaml_scores_fail_instead_of_ungating() {
        // The second entry used to replace the first and drop its parent gate.
        for src in [
            "scores:\n  OnTarget:\n    enabled_by: [HighConf]\n  OnTarget:\n    sticky: 1\n",
            "scores: {OnTarget: {enabled_by: [HighConf]}, OnTarget: {enabled_by: [HighConf]}}",
            "scores: {OnTarget: {}, \"OnTarget\": {}}",
            "scores: {OnTarget: &s {sticky: 1}, OnTarget: *s}",
            // The repeated value is never read.
            "scores:\n  OnTarget: {}\n  OnTarget: [not, a, score]\n",
        ] {
            let err = cat().fold_yaml(src).unwrap_err();
            assert_eq!(
                err,
                FoldError::DuplicateMapKey {
                    map: PolicyMap::Scores,
                    key: "OnTarget".into(),
                },
                "{src}"
            );
        }
    }

    #[test]
    fn duplicate_yaml_knobs_fail_in_any_sleeve() {
        for (src, sleeve) in [
            (
                "sleeves:\n  - when_exactly: [HighConf]\n    play: Fire\n    knobs:\n      power: 0.1\n      power: 0.9\n",
                0,
            ),
            (
                "sleeves:\n  - when_exactly: [HighConf]\n    play: Fire\n  - when_exactly: [OnTarget]\n    play: Scan\n    knobs: {power: 0.1, power: 0.1}\n",
                1,
            ),
        ] {
            let err = cat().fold_yaml(src).unwrap_err();
            assert_eq!(
                err,
                FoldError::DuplicateMapKey {
                    map: PolicyMap::Knobs { sleeve },
                    key: "power".into(),
                },
                "{src}"
            );
            assert_eq!(
                alloc::format!("{err}"),
                alloc::format!("fold: sleeves[{sleeve}].knobs repeats key \"power\"")
            );
        }
    }

    #[test]
    fn yaml_duplicate_error_does_not_affect_later_folds() {
        let c = cat().knob("HighConf");
        let yaml = "scores:\n  HighConf: {}\n  OnTarget: {}\nsleeves:\n  - when_exactly: [HighConf]\n    play: Fire\n    knobs: {HighConf: 1, power: 2}\n  - when_exactly: [OnTarget]\n    play: Scan\n    knobs: {HighConf: 3, power: 4}\n";
        let expected = c.fold_yaml(yaml).unwrap();

        let err = c
            .fold_yaml("scores: {HighConf: {}, HighConf: {}}")
            .unwrap_err();
        assert_eq!(
            alloc::format!("{err}"),
            "fold: scores repeats key \"HighConf\""
        );
        assert_eq!(c.fold_yaml(yaml).unwrap(), expected);
        assert_eq!(c.fold_toml(TOML).unwrap(), c.fold_yaml(YAML).unwrap());

        for src in [
            "scores: [",
            "scores: []",
            "sleeves: {}",
            "scores: { [HighConf]: {} }",
            "sleeves:\n  - {when_exactly: [], play: Fire, knobs: null}\n",
            "scores: 3",
        ] {
            assert!(
                matches!(c.fold_yaml(src), Err(FoldError::Parse(_))),
                "{src}"
            );
        }
        assert!(matches!(
            c.fold_toml("[scores.HighConf]\n[scores.HighConf]\n"),
            Err(FoldError::Parse(_))
        ));
    }

    #[test]
    fn toml_refuses_positional_scores_and_sleeves() {
        let c = cat();
        for (src, expected) in [
            ("[scores]\nHighConf = []\n", "a score table"),
            ("[scores]\nHighConf = [2, 4, 8, [], []]\n", "a score table"),
            (
                "scores = { HighConf = [2, 4, 8, [], []] }\n",
                "a score table",
            ),
            ("scores.HighConf = []\n", "a score table"),
            (r#"sleeves = [[[], "Scan"]]"#, "a sleeve table"),
            (
                r#"sleeves = [[[], "Scan", { power = 0.8 }, true]]"#,
                "a sleeve table",
            ),
            (
                r#"sleeves = [{ when_exactly = ["Engage"], play = "Scan" }, [[], "Fire"]]"#,
                "a sleeve table",
            ),
        ] {
            match c.fold_toml(src) {
                Err(FoldError::Parse(msg)) => {
                    assert!(msg.contains(expected), "{src}: {msg}");
                    assert!(msg.contains("invalid type: sequence"), "{src}: {msg}");
                }
                other => panic!("{src}: expected a parse error, got {other:?}"),
            }
        }
    }

    #[test]
    fn yaml_refuses_positional_scores_and_sleeves() {
        let c = cat();
        for src in [
            "scores: {HighConf: []}",
            "scores: {HighConf: [2, 4, 8, [], []]}",
            "sleeves: [[[], Scan]]",
            "sleeves: [[[], Scan, {power: 0.8}, true]]",
        ] {
            assert!(
                matches!(c.fold_yaml(src), Err(FoldError::Parse(_))),
                "{src}"
            );
        }
    }

    #[test]
    fn toml_named_tables_keep_defaults_and_lists() {
        let c = cat();
        let yaml = c
            .fold_yaml(
                r#"
scores:
  HighConf: {}
  OnTarget:
    period: 2
    sticky: 4
    max_age: 8
    enabled_by: [HighConf]
    disarm_when: [HighConf]
sleeves:
  - when_exactly: [Engage, HighConf]
    play: Fire
    knobs: {power: 0.8}
    observe_only: true
  - when_exactly: []
    play: Scan
"#,
            )
            .unwrap();
        for src in [
            r#"
[scores.HighConf]

[scores.OnTarget]
period = 2
sticky = 4
max_age = 8
enabled_by = ["HighConf"]
disarm_when = ["HighConf"]

[[sleeves]]
when_exactly = ["Engage", "HighConf"]
play = "Fire"
observe_only = true

[sleeves.knobs]
power = 0.8

[[sleeves]]
when_exactly = []
play = "Scan"
"#,
            r#"
scores = { HighConf = {}, OnTarget = { period = 2, sticky = 4, max_age = 8, enabled_by = ["HighConf"], disarm_when = ["HighConf"] } }
sleeves = [
  { when_exactly = ["Engage", "HighConf"], play = "Fire", knobs = { power = 0.8 }, observe_only = true },
  { when_exactly = [], play = "Scan" },
]
"#,
            r#"
scores.HighConf = {}
scores.OnTarget.period = 2
scores.OnTarget.sticky = 4
scores.OnTarget.max_age = 8
scores.OnTarget.enabled_by = ["HighConf"]
scores.OnTarget.disarm_when = ["HighConf"]
sleeves = [
  { when_exactly = ["Engage", "HighConf"], play = "Fire", knobs = { power = 0.8 }, observe_only = true },
  { when_exactly = [], play = "Scan" },
]
"#,
        ] {
            assert_eq!(c.fold_toml(src).unwrap(), yaml, "{src}");
        }
        assert_eq!(c.fold_toml("").unwrap(), c.fold_yaml("{}").unwrap());
        for src in [
            r#"sleeves = [{ when_exactly = [], play = "Scan", play = "Fire" }]"#,
            r#"scores = { HighConf = { unknown = 1 } }"#,
            r#"sleeves = [{ when_exactly = [] }]"#,
            r#"scores = { HighConf = 3 }"#,
            r#"sleeves = ["Scan"]"#,
        ] {
            assert!(
                matches!(c.fold_toml(src), Err(FoldError::Parse(_))),
                "{src}"
            );
        }
    }
}
