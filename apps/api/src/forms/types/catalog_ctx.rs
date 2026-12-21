//! Tenant-scoped dependency resolution context for the 12 v2 field types (`C04`).
//!
//! Static [`super::super::rules::plan`] caches only type structure and never caches workspace
//! entities, authorization decisions, or live quotes. Every write/validate pass constructs a
//! scoped [`FieldDependencyResolver`] snapshot (from PostgreSQL in production or from fixture JSON
//! in contract tests) and resolves unit sets, coded dictionaries, trees, quotes, resources, and
//! external references strictly within the caller's tenant and project permissions.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::Value;

/// Versioned unit set with exact rational conversion factors `(numerator, denominator)` to
/// `base_unit`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitSetDef {
    pub id: String,
    pub dimension: String,
    pub base_unit: String,
    /// `unit -> (num, den)` such that `base = value * num / den`.
    pub factors: BTreeMap<String, (i128, i128)>,
}

/// Resolution outcome for a `coded_value` triple `(system, version, code)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeLookup {
    Active { display: String },
    Inactive { display: String },
    VersionInvalid,
    NotFound,
}

/// Frozen exchange-rate quote resolved from immutable quote history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuoteSnapshot {
    pub id: String,
    pub source: String,
    pub from_currency: String,
    pub to_currency: String,
    /// Canonical rate string (12 decimal places, e.g. `"2.700000000000"`).
    pub rate: String,
    /// Direction label (e.g. `"USD/GEL"`).
    pub direction: String,
    /// RFC 3339 effective timestamp of the quote.
    pub effective_at: String,
}

/// One node in a versioned tree dataset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeNodeDef {
    pub id: String,
    pub parent: Option<String>,
    pub label: String,
}

/// Versioned tree dataset with verified ancestor paths and leaf set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeVersionDef {
    pub tree: String,
    pub version: String,
    pub nodes: HashMap<String, TreeNodeDef>,
}

impl TreeVersionDef {
    /// Returns the full ancestor path `[root, ..., id]` for `id`, rejecting cycles and orphans.
    #[must_use]
    pub fn path_of(&self, id: &str) -> Option<Vec<String>> {
        let mut chain = Vec::new();
        let mut seen = BTreeSet::new();
        let mut current = id;
        loop {
            if !seen.insert(current.to_string()) {
                return None; // cycle detected
            }
            let node = self.nodes.get(current)?;
            chain.push(node.id.clone());
            match node.parent.as_deref() {
                Some(parent) => current = parent,
                None => break,
            }
        }
        chain.reverse();
        Some(chain)
    }

    /// Whether `id` has no child referencing it as `parent`.
    #[must_use]
    pub fn is_leaf(&self, id: &str) -> bool {
        self.nodes.contains_key(id) && !self.nodes.values().any(|n| n.parent.as_deref() == Some(id))
    }
}

/// Resolution outcome for a `resource` reference `(pool, resource_id)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResourceLookup {
    Active {
        kind: String,
        label: String,
        revision: String,
    },
    Inactive {
        kind: String,
        label: String,
        revision: String,
    },
    Unavailable,
}

/// Resolution outcome for an `external_reference` `(connection, kind, external_id)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExternalLookup {
    Verified { label: String, revision: Option<String> },
    Unavailable,
}

/// Pure, tenant-scoped dependency resolver passed into v2 value normalization.
pub trait FieldDependencyResolver: Send + Sync {
    /// Current evaluation clock (RFC 3339 UTC string) for quote/cache expiry checks.
    fn as_of(&self) -> Option<&str> {
        None
    }

    fn resolve_unit_set(&self, unit_set: &str) -> Option<UnitSetDef> {
        builtin_unit_set(unit_set)
    }

    fn resolve_code(&self, _system: &str, _version: &str, _code: &str) -> CodeLookup {
        CodeLookup::NotFound
    }

    fn resolve_quote(
        &self,
        _quote_id: Option<&str>,
        _from_currency: &str,
        _to_currency: &str,
        _posted_at: &str,
    ) -> Option<QuoteSnapshot> {
        None
    }

    fn resolve_tree(&self, _tree: &str, _version: &str) -> Option<TreeVersionDef> {
        None
    }

    fn resolve_resource(&self, _pool: &str, _resource_id: &str) -> ResourceLookup {
        ResourceLookup::Unavailable
    }

    fn resolve_external(
        &self,
        _connection: &str,
        _kind: &str,
        _external_id: &str,
        _revision: Option<&str>,
    ) -> ExternalLookup {
        ExternalLookup::Unavailable
    }
}

/// Built-in immutable standard unit sets (`mass@1`, `length@1`, `volume@1`, `area@1`, `scalar@1`).
#[must_use]
pub fn builtin_unit_set(id: &str) -> Option<UnitSetDef> {
    let mut factors = BTreeMap::new();
    match id {
        "mass@1" => {
            factors.insert("mg".to_string(), (1, 1_000_000));
            factors.insert("g".to_string(), (1, 1_000));
            factors.insert("kg".to_string(), (1, 1));
            factors.insert("t".to_string(), (1_000, 1));
            Some(UnitSetDef {
                id: id.to_string(),
                dimension: "mass".to_string(),
                base_unit: "kg".to_string(),
                factors,
            })
        }
        "volume@1" => {
            factors.insert("mL".to_string(), (1, 1_000));
            factors.insert("L".to_string(), (1, 1));
            factors.insert("m3".to_string(), (1_000, 1));
            Some(UnitSetDef {
                id: id.to_string(),
                dimension: "volume".to_string(),
                base_unit: "L".to_string(),
                factors,
            })
        }
        "length@1" => {
            factors.insert("mm".to_string(), (1, 1_000));
            factors.insert("cm".to_string(), (1, 100));
            factors.insert("m".to_string(), (1, 1));
            factors.insert("km".to_string(), (1_000, 1));
            Some(UnitSetDef {
                id: id.to_string(),
                dimension: "length".to_string(),
                base_unit: "m".to_string(),
                factors,
            })
        }
        "area@1" => {
            factors.insert("m2".to_string(), (1, 1));
            factors.insert("ha".to_string(), (10_000, 1));
            factors.insert("km2".to_string(), (1_000_000, 1));
            Some(UnitSetDef {
                id: id.to_string(),
                dimension: "area".to_string(),
                base_unit: "m2".to_string(),
                factors,
            })
        }
        "count@1" => {
            factors.insert("pcs".to_string(), (1, 1));
            Some(UnitSetDef {
                id: id.to_string(),
                dimension: "count".to_string(),
                base_unit: "pcs".to_string(),
                factors,
            })
        }
        "concentration@1" => {
            factors.insert("ug/L".to_string(), (1, 1_000));
            factors.insert("mg/L".to_string(), (1, 1));
            factors.insert("g/L".to_string(), (1_000, 1));
            Some(UnitSetDef {
                id: id.to_string(),
                dimension: "concentration".to_string(),
                base_unit: "mg/L".to_string(),
                factors,
            })
        }
        "scalar@1" => {
            factors.insert("1".to_string(), (1, 1));
            Some(UnitSetDef {
                id: id.to_string(),
                dimension: "scalar".to_string(),
                base_unit: "1".to_string(),
                factors,
            })
        }
        _ => None,
    }
}

/// Default offline resolver (built-in standard unit sets only; dynamic catalogs fail closed).
#[derive(Clone, Copy, Debug, Default)]
pub struct BuiltinOnlyResolver;

impl FieldDependencyResolver for BuiltinOnlyResolver {}

/// `(label, revision, verified, expires_at)` entry for an external reference fixture.
pub type ExternalFixtureEntry = (String, Option<String>, bool, Option<String>);

/// In-memory scoped resolver populated from DB rows or fixture JSON (`contracts/field-vectors.json`).
#[derive(Clone, Debug, Default)]
pub struct ScopedCatalogResolver {
    pub as_of: Option<String>,
    pub unit_sets: HashMap<String, UnitSetDef>,
    /// `(system, version) -> code -> (display, active)`
    pub codes: HashMap<(String, String), HashMap<String, (String, bool)>>,
    pub quotes: Vec<QuoteSnapshot>,
    pub trees: HashMap<(String, String), TreeVersionDef>,
    /// `(pool, resource_id) -> (kind, label, revision, active)`
    pub resources: HashMap<(String, String), (String, String, String, bool)>,
    /// `(connection, kind, external_id) -> (label, revision, verified, expires_at)`
    pub externals: HashMap<(String, String, String), ExternalFixtureEntry>,
}

fn parse_unit_set_fixture(set: &Value) -> Option<UnitSetDef> {
    let id = set.get("id").and_then(Value::as_str)?;
    let dimension = set.get("dimension").and_then(Value::as_str)?;
    let base_unit = set.get("base_unit").and_then(Value::as_str)?;
    let factors_obj = set.get("factors").and_then(Value::as_object)?;
    let mut factors = BTreeMap::new();
    for (unit, pair) in factors_obj {
        let Some(arr) = pair.as_array() else { continue };
        let Some(num) = arr.first().and_then(Value::as_i64) else {
            continue;
        };
        let Some(den) = arr.get(1).and_then(Value::as_i64) else {
            continue;
        };
        if den > 0 {
            factors.insert(unit.clone(), (i128::from(num), i128::from(den)));
        }
    }
    Some(UnitSetDef {
        id: id.to_string(),
        dimension: dimension.to_string(),
        base_unit: base_unit.to_string(),
        factors,
    })
}

fn parse_tree_fixture(t: &Value) -> Option<TreeVersionDef> {
    let tree = t.get("tree").and_then(Value::as_str)?;
    let version = t.get("version").and_then(Value::as_str)?;
    let nodes_arr = t.get("nodes").and_then(Value::as_array)?;
    let mut nodes = HashMap::new();
    for n in nodes_arr {
        let Some(id) = n.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(label) = n.get("label").and_then(Value::as_str) else {
            continue;
        };
        let parent = n.get("parent").and_then(Value::as_str).map(str::to_string);
        nodes.insert(
            id.to_string(),
            TreeNodeDef {
                id: id.to_string(),
                parent,
                label: label.to_string(),
            },
        );
    }
    Some(TreeVersionDef {
        tree: tree.to_string(),
        version: version.to_string(),
        nodes,
    })
}

impl ScopedCatalogResolver {
    /// Loads a `ScopedCatalogResolver` from the `fixtures` object of `contracts/field-vectors.json`.
    #[must_use]
    pub fn from_fixtures_json(fixtures: &Value) -> Self {
        let mut resolver = Self {
            as_of: fixtures.get("as_of").and_then(Value::as_str).map(str::to_string),
            ..Self::default()
        };
        if let Some(sets) = fixtures.get("unit_sets").and_then(Value::as_array) {
            for set in sets {
                if let Some(unit_set) = parse_unit_set_fixture(set) {
                    resolver.unit_sets.insert(unit_set.id.clone(), unit_set);
                }
            }
        }
        if let Some(codes) = fixtures.get("codes").and_then(Value::as_array) {
            for item in codes {
                if let (Some(system), Some(version), Some(code), Some(display), Some(active)) = (
                    item.get("system").and_then(Value::as_str),
                    item.get("version").and_then(Value::as_str),
                    item.get("code").and_then(Value::as_str),
                    item.get("display").and_then(Value::as_str),
                    item.get("active").and_then(Value::as_bool),
                ) {
                    resolver
                        .codes
                        .entry((system.to_string(), version.to_string()))
                        .or_default()
                        .insert(code.to_string(), (display.to_string(), active));
                }
            }
        }
        if let Some(quotes) = fixtures.get("quotes").and_then(Value::as_array) {
            for q in quotes {
                if let (Some(id), Some(source), Some(from_c), Some(to_c), Some(rate), Some(effective_at)) = (
                    q.get("id").and_then(Value::as_str),
                    q.get("source").and_then(Value::as_str),
                    q.get("from_currency").and_then(Value::as_str),
                    q.get("to_currency").and_then(Value::as_str),
                    q.get("rate").and_then(Value::as_str),
                    q.get("effective_at").and_then(Value::as_str),
                ) {
                    resolver.quotes.push(QuoteSnapshot {
                        id: id.to_string(),
                        source: source.to_string(),
                        from_currency: from_c.to_string(),
                        to_currency: to_c.to_string(),
                        rate: rate.to_string(),
                        direction: format!("{from_c}/{to_c}"),
                        effective_at: effective_at.to_string(),
                    });
                }
            }
        }
        if let Some(trees) = fixtures.get("trees").and_then(Value::as_array) {
            for t in trees {
                if let Some(tree_def) = parse_tree_fixture(t) {
                    resolver
                        .trees
                        .insert((tree_def.tree.clone(), tree_def.version.clone()), tree_def);
                }
            }
        }
        if let Some(resources) = fixtures.get("resources").and_then(Value::as_array) {
            for r in resources {
                if let (Some(pool), Some(rid), Some(kind), Some(label), Some(revision), Some(active)) = (
                    r.get("pool").and_then(Value::as_str),
                    r.get("resource_id").and_then(Value::as_str),
                    r.get("kind").and_then(Value::as_str),
                    r.get("label").and_then(Value::as_str),
                    r.get("revision").and_then(Value::as_str),
                    r.get("active").and_then(Value::as_bool),
                ) {
                    resolver.resources.insert(
                        (pool.to_string(), rid.to_string()),
                        (kind.to_string(), label.to_string(), revision.to_string(), active),
                    );
                }
            }
        }
        if let Some(externals) = fixtures.get("external").and_then(Value::as_array) {
            for e in externals {
                if let (Some(conn), Some(kind), Some(eid), Some(label), Some(verified)) = (
                    e.get("connection").and_then(Value::as_str),
                    e.get("kind").and_then(Value::as_str),
                    e.get("external_id").and_then(Value::as_str),
                    e.get("label").and_then(Value::as_str),
                    e.get("verified").and_then(Value::as_bool),
                ) {
                    let revision = e.get("revision").and_then(Value::as_str).map(str::to_string);
                    let expires_at = e.get("expires_at").and_then(Value::as_str).map(str::to_string);
                    resolver.externals.insert(
                        (conn.to_string(), kind.to_string(), eid.to_string()),
                        (label.to_string(), revision, verified, expires_at),
                    );
                }
            }
        }
        resolver
    }
}

impl FieldDependencyResolver for ScopedCatalogResolver {
    fn as_of(&self) -> Option<&str> {
        self.as_of.as_deref()
    }

    fn resolve_unit_set(&self, unit_set: &str) -> Option<UnitSetDef> {
        self.unit_sets
            .get(unit_set)
            .cloned()
            .or_else(|| builtin_unit_set(unit_set))
    }

    fn resolve_code(&self, system: &str, version: &str, code: &str) -> CodeLookup {
        let Some(entries) = self.codes.get(&(system.to_string(), version.to_string())) else {
            return CodeLookup::VersionInvalid;
        };
        match entries.get(code) {
            Some((display, true)) => CodeLookup::Active {
                display: display.clone(),
            },
            Some((display, false)) => CodeLookup::Inactive {
                display: display.clone(),
            },
            None => CodeLookup::NotFound,
        }
    }

    fn resolve_quote(
        &self,
        quote_id: Option<&str>,
        from_currency: &str,
        to_currency: &str,
        posted_at: &str,
    ) -> Option<QuoteSnapshot> {
        let posted_ts = time::OffsetDateTime::parse(posted_at, &time::format_description::well_known::Rfc3339)
            .ok()?
            .unix_timestamp();
        let matches_pair = |q: &&QuoteSnapshot| {
            q.from_currency == from_currency
                && q.to_currency == to_currency
                && time::OffsetDateTime::parse(&q.effective_at, &time::format_description::well_known::Rfc3339)
                    .is_ok_and(|eff| eff.unix_timestamp() <= posted_ts)
        };
        if let Some(qid) = quote_id {
            return self.quotes.iter().find(|q| q.id == qid && matches_pair(q)).cloned();
        }
        self.quotes
            .iter()
            .filter(matches_pair)
            .max_by(|a, b| a.effective_at.cmp(&b.effective_at))
            .cloned()
    }

    fn resolve_tree(&self, tree: &str, version: &str) -> Option<TreeVersionDef> {
        self.trees.get(&(tree.to_string(), version.to_string())).cloned()
    }

    fn resolve_resource(&self, pool: &str, resource_id: &str) -> ResourceLookup {
        match self.resources.get(&(pool.to_string(), resource_id.to_string())) {
            Some((kind, label, revision, true)) => ResourceLookup::Active {
                kind: kind.clone(),
                label: label.clone(),
                revision: revision.clone(),
            },
            Some((kind, label, revision, false)) => ResourceLookup::Inactive {
                kind: kind.clone(),
                label: label.clone(),
                revision: revision.clone(),
            },
            None => ResourceLookup::Unavailable,
        }
    }

    fn resolve_external(
        &self,
        connection: &str,
        kind: &str,
        external_id: &str,
        revision: Option<&str>,
    ) -> ExternalLookup {
        let Some((label, stored_rev, verified, expires_at)) =
            self.externals
                .get(&(connection.to_string(), kind.to_string(), external_id.to_string()))
        else {
            return ExternalLookup::Unavailable;
        };
        if !verified {
            return ExternalLookup::Unavailable;
        }
        if let (Some(req_rev), Some(cur_rev)) = (revision, stored_rev.as_deref())
            && req_rev != cur_rev
        {
            return ExternalLookup::Unavailable;
        }
        if let (Some(as_of), Some(exp)) = (self.as_of.as_deref(), expires_at.as_deref()) {
            let as_of_ts = time::OffsetDateTime::parse(as_of, &time::format_description::well_known::Rfc3339).ok();
            let exp_ts = time::OffsetDateTime::parse(exp, &time::format_description::well_known::Rfc3339).ok();
            if let (Some(a), Some(e)) = (as_of_ts, exp_ts)
                && a > e
            {
                return ExternalLookup::Unavailable;
            }
        }
        ExternalLookup::Verified {
            label: label.clone(),
            revision: stored_rev.clone(),
        }
    }
}
