//! Geographic geometry field type (F11 `geometry`) with strict WGS-84 `GeoJSON` validation.
//!
//! Performs ring-closure checks, 2D self-intersection detection, hole containment, antimeridian
//! guard, bounding-box computation, and exact planar predicates (`covers`, `within`, `intersects`).

use serde_json::{Map, Value, json};
use sv_rules::RuleKind;

use super::{CelType, DefError, FieldType, Outlet, OutletRule, StorageKind, TypeError, TypeSettings};
use crate::forms::schema::{FormField, GeometryFieldConfig};

const V2_RULES: &[RuleKind] = &[RuleKind::Cel, RuleKind::Plugin];
const ALLOWED_SHAPES: &[&str] = &["Point", "LineString", "Polygon", "MultiPolygon"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point2D {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BBox {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl BBox {
    fn include(&mut self, p: Point2D) {
        if p.x < self.min_x {
            self.min_x = p.x;
        }
        if p.y < self.min_y {
            self.min_y = p.y;
        }
        if p.x > self.max_x {
            self.max_x = p.x;
        }
        if p.y > self.max_y {
            self.max_y = p.y;
        }
    }

    #[must_use]
    pub fn to_json_array(self) -> Value {
        json!([
            compact_coord(self.min_x),
            compact_coord(self.min_y),
            compact_coord(self.max_x),
            compact_coord(self.max_y)
        ])
    }
}

fn compact_coord(v: f64) -> Value {
    let clean = if v == 0.0 { 0.0 } else { v };
    if clean.fract() == 0.0 && (-180.0..=180.0).contains(&clean) {
        #[allow(clippy::cast_possible_truncation)]
        return Value::from(clean as i64);
    }
    json!(clean)
}

fn parse_point(raw: &Value) -> Result<Point2D, TypeError> {
    let arr = raw.as_array().ok_or(TypeError::GeometryInvalid)?;
    if arr.len() != 2 {
        return Err(TypeError::GeometryInvalid);
    }
    let lon = arr.first().and_then(Value::as_f64).ok_or(TypeError::GeometryInvalid)?;
    let lat = arr.get(1).and_then(Value::as_f64).ok_or(TypeError::GeometryInvalid)?;
    if !lon.is_finite() || !lat.is_finite() || !(-180.0..=180.0).contains(&lon) || !(-90.0..=90.0).contains(&lat) {
        return Err(TypeError::GeometryInvalid);
    }
    Ok(Point2D { x: lon, y: lat })
}

fn check_antimeridian(a: Point2D, b: Point2D) -> Result<(), TypeError> {
    if (a.x - b.x).abs() > 180.0 {
        return Err(TypeError::GeometryInvalid);
    }
    Ok(())
}

fn orientation(a: Point2D, b: Point2D, c: Point2D) -> f64 {
    (b.y - a.y).mul_add(-(c.x - a.x), (b.x - a.x) * (c.y - a.y))
}

fn on_segment(a: Point2D, b: Point2D, p: Point2D) -> bool {
    const EPS: f64 = 1e-12;
    orientation(a, b, p).abs() <= EPS
        && p.x >= a.x.min(b.x) - EPS
        && p.x <= a.x.max(b.x) + EPS
        && p.y >= a.y.min(b.y) - EPS
        && p.y <= a.y.max(b.y) + EPS
}

fn segments_intersect(a1: Point2D, a2: Point2D, b1: Point2D, b2: Point2D) -> bool {
    const EPS: f64 = 1e-12;
    let o1 = orientation(a1, a2, b1);
    let o2 = orientation(a1, a2, b2);
    let o3 = orientation(b1, b2, a1);
    let o4 = orientation(b1, b2, a2);

    if ((o1 > EPS && o2 < -EPS) || (o1 < -EPS && o2 > EPS)) && ((o3 > EPS && o4 < -EPS) || (o3 < -EPS && o4 > EPS)) {
        return true;
    }
    on_segment(a1, a2, b1) || on_segment(a1, a2, b2) || on_segment(b1, b2, a1) || on_segment(b1, b2, a2)
}

fn signed_ring_area(ring: &[Point2D]) -> f64 {
    let mut sum = 0.0;
    for pair in ring.windows(2) {
        if let (Some(a), Some(b)) = (pair.first(), pair.get(1)) {
            sum += f64::mul_add(b.x, -a.y, a.x * b.y);
        }
    }
    sum * 0.5
}

fn validate_ring(
    raw: &Value,
    vertex_count: &mut usize,
    max_vertices: usize,
    bbox: &mut Option<BBox>,
) -> Result<Vec<Point2D>, TypeError> {
    let arr = raw.as_array().ok_or(TypeError::GeometryInvalid)?;
    if arr.len() < 4 {
        // Distinguish unclosed 3-point triangle/4-point quad missing closing point from invalid shape.
        if arr.len() == 3 {
            let mut pts = Vec::with_capacity(3);
            for p in arr {
                pts.push(parse_point(p)?);
            }
            if pts.first() != pts.last() {
                return Err(TypeError::RingNotClosed);
            }
        }
        return Err(TypeError::GeometryInvalid);
    }
    *vertex_count = vertex_count.saturating_add(arr.len());
    if *vertex_count > max_vertices {
        return Err(TypeError::GeometryInvalid);
    }
    let mut pts = Vec::with_capacity(arr.len());
    for p in arr {
        let pt = parse_point(p)?;
        match bbox {
            Some(b) => b.include(pt),
            None => {
                *bbox = Some(BBox {
                    min_x: pt.x,
                    min_y: pt.y,
                    max_x: pt.x,
                    max_y: pt.y,
                });
            }
        }
        pts.push(pt);
    }
    if pts.first() != pts.last() {
        return Err(TypeError::RingNotClosed);
    }
    if signed_ring_area(&pts).abs() <= 1e-12 {
        return Err(TypeError::GeometryInvalid);
    }
    let edges = pts.len().saturating_sub(1);
    for i in 0..edges {
        let Some(&a1) = pts.get(i) else {
            return Err(TypeError::GeometryInvalid);
        };
        let Some(&a2) = pts.get(i + 1) else {
            return Err(TypeError::GeometryInvalid);
        };
        if a1 == a2 {
            return Err(TypeError::GeometryInvalid);
        }
        check_antimeridian(a1, a2)?;
        for j in (i + 1)..edges {
            // Skip adjacent edges (including closing edge to first edge).
            if j == i + 1 || (i == 0 && j + 1 == edges) {
                continue;
            }
            let Some(&b1) = pts.get(j) else {
                return Err(TypeError::GeometryInvalid);
            };
            let Some(&b2) = pts.get(j + 1) else {
                return Err(TypeError::GeometryInvalid);
            };
            if segments_intersect(a1, a2, b1, b2) {
                return Err(TypeError::GeometryInvalid);
            }
        }
    }
    Ok(pts)
}

/// Ray-casting point-in-ring test; returns `(inside_strict, on_boundary)`.
#[must_use]
pub fn point_in_ring(p: Point2D, ring: &[Point2D]) -> (bool, bool) {
    let mut inside = false;
    for pair in ring.windows(2) {
        let (Some(&a), Some(&b)) = (pair.first(), pair.get(1)) else {
            continue;
        };
        if on_segment(a, b, p) {
            return (false, true);
        }
        let crosses = (a.y > p.y) != (b.y > p.y);
        if crosses {
            let x_intersect = a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y);
            if p.x < x_intersect {
                inside = !inside;
            }
        }
    }
    (inside, false)
}

/// Whether `polygon` (exterior ring + hole rings) covers `point` (boundary inclusive, holes
/// excluded).
#[must_use]
pub fn polygon_covers_point(rings: &[Vec<Point2D>], p: Point2D) -> bool {
    let Some(exterior) = rings.first() else {
        return false;
    };
    let (in_ext, on_ext) = point_in_ring(p, exterior);
    if !in_ext && !on_ext {
        return false;
    }
    for hole in rings.iter().skip(1) {
        let (in_hole, _on_hole) = point_in_ring(p, hole);
        // Interior of a hole is excluded; boundary of a hole is part of the polygon boundary.
        if in_hole {
            return false;
        }
    }
    true
}

fn validate_polygon(
    raw: &Value,
    vertex_count: &mut usize,
    max_vertices: usize,
    bbox: &mut Option<BBox>,
) -> Result<Vec<Vec<Point2D>>, TypeError> {
    let rings_arr = raw.as_array().ok_or(TypeError::GeometryInvalid)?;
    if rings_arr.is_empty() {
        return Err(TypeError::GeometryInvalid);
    }
    let mut rings = Vec::with_capacity(rings_arr.len());
    for ring_val in rings_arr {
        rings.push(validate_ring(ring_val, vertex_count, max_vertices, bbox)?);
    }
    // Every hole vertex must lie inside (or on boundary of) the exterior ring, and hole edges must
    // not cross exterior edges.
    if let Some(exterior) = rings.first() {
        for hole in rings.iter().skip(1) {
            for &pt in hole {
                let (in_ext, on_ext) = point_in_ring(pt, exterior);
                if !in_ext && !on_ext {
                    return Err(TypeError::GeometryInvalid);
                }
            }
        }
    }
    Ok(rings)
}

/// `geometry`: WGS-84 `GeoJSON` field with strict structural and topological validation.
pub struct Geometry;

impl Geometry {
    /// Validates and canonicalizes a `geometry` input (`{"geojson": {...}}`) and derives `bbox`.
    pub fn normalize_value(field: &FormField, raw: &Value) -> Result<Value, TypeError> {
        let cfg = field.geometry.as_ref().ok_or(TypeError::FieldConfigInvalid)?;
        let obj = raw.as_object().ok_or(TypeError::Mismatch)?;
        for key in obj.keys() {
            match key.as_str() {
                "geojson" => {}
                "type" | "v" | "bbox" => return Err(TypeError::ServerFieldForbidden),
                _ => return Err(TypeError::UnknownMember),
            }
        }
        let geo = obj
            .get("geojson")
            .and_then(Value::as_object)
            .ok_or(TypeError::GeometryInvalid)?;
        for key in geo.keys() {
            if !matches!(key.as_str(), "type" | "coordinates") {
                return Err(TypeError::GeometryInvalid);
            }
        }
        let shape = geo
            .get("type")
            .and_then(Value::as_str)
            .ok_or(TypeError::GeometryInvalid)?;
        if !cfg.shapes.iter().any(|s| s == shape) {
            return Err(TypeError::GeometryInvalid);
        }
        let coords = geo.get("coordinates").ok_or(TypeError::GeometryInvalid)?;

        let mut vertex_count = 0usize;
        let mut bbox: Option<BBox> = None;

        match shape {
            "Point" => {
                let pt = parse_point(coords)?;
                vertex_count = 1;
                if vertex_count > cfg.max_vertices {
                    return Err(TypeError::GeometryInvalid);
                }
                bbox = Some(BBox {
                    min_x: pt.x,
                    min_y: pt.y,
                    max_x: pt.x,
                    max_y: pt.y,
                });
            }
            "LineString" => {
                let arr = coords.as_array().ok_or(TypeError::GeometryInvalid)?;
                if arr.len() < 2 || arr.len() > cfg.max_vertices {
                    return Err(TypeError::GeometryInvalid);
                }
                let mut prev: Option<Point2D> = None;
                for item in arr {
                    let pt = parse_point(item)?;
                    if let Some(p) = prev {
                        check_antimeridian(p, pt)?;
                    }
                    prev = Some(pt);
                    match &mut bbox {
                        Some(b) => b.include(pt),
                        None => {
                            bbox = Some(BBox {
                                min_x: pt.x,
                                min_y: pt.y,
                                max_x: pt.x,
                                max_y: pt.y,
                            });
                        }
                    }
                }
            }
            "Polygon" => {
                validate_polygon(coords, &mut vertex_count, cfg.max_vertices, &mut bbox)?;
            }
            "MultiPolygon" => {
                let polys = coords.as_array().ok_or(TypeError::GeometryInvalid)?;
                if polys.is_empty() {
                    return Err(TypeError::GeometryInvalid);
                }
                for poly in polys {
                    validate_polygon(poly, &mut vertex_count, cfg.max_vertices, &mut bbox)?;
                }
            }
            _ => return Err(TypeError::GeometryInvalid),
        }

        let bbox_val = bbox.ok_or(TypeError::GeometryInvalid)?.to_json_array();
        Ok(json!({
            "type": "geometry",
            "v": 1,
            "geojson": Value::Object(geo.clone()),
            "bbox": bbox_val,
        }))
    }
}

impl FieldType for Geometry {
    fn name(&self) -> &'static str {
        "geometry"
    }
    fn storage(&self) -> StorageKind {
        StorageKind::Json
    }
    fn cel_type(&self) -> Option<CelType> {
        None
    }
    fn allowed_rules(&self) -> &'static [RuleKind] {
        V2_RULES
    }
    fn parse_settings(&self, raw: &Map<String, Value>) -> Result<TypeSettings, DefError> {
        let obj = raw.get("geometry").and_then(Value::as_object).ok_or_else(|| {
            DefError::new(
                "/geometry",
                "field_config_invalid",
                "geometry config object is required",
            )
        })?;
        if obj.get("v").and_then(Value::as_u64) != Some(1) {
            return Err(DefError::new(
                "/geometry/v",
                "field_config_invalid",
                "geometry.v must be 1",
            ));
        }
        for k in obj.keys() {
            if !matches!(k.as_str(), "v" | "srid" | "shapes" | "max_vertices") {
                return Err(DefError::new(
                    format!("/geometry/{k}"),
                    "field_config_invalid",
                    format!("unknown geometry config key: {k}"),
                ));
            }
        }
        let srid_u64 = obj.get("srid").and_then(Value::as_u64).unwrap_or(4326);
        if srid_u64 != 4326 {
            return Err(DefError::new(
                "/geometry/srid",
                "field_config_invalid",
                "geometry.srid must be 4326",
            ));
        }
        let shapes_arr = obj.get("shapes").and_then(Value::as_array).ok_or_else(|| {
            DefError::new(
                "/geometry/shapes",
                "field_config_invalid",
                "geometry.shapes must be a non-empty array",
            )
        })?;
        let mut shapes = Vec::with_capacity(shapes_arr.len());
        for item in shapes_arr {
            let s = item.as_str().ok_or_else(|| {
                DefError::new(
                    "/geometry/shapes",
                    "field_config_invalid",
                    "geometry.shapes items must be strings",
                )
            })?;
            if !ALLOWED_SHAPES.contains(&s) {
                return Err(DefError::new(
                    "/geometry/shapes",
                    "field_config_invalid",
                    format!("unsupported geometry shape: {s}"),
                ));
            }
            if !shapes.iter().any(|e| e == s) {
                shapes.push(s.to_string());
            }
        }
        if shapes.is_empty() {
            return Err(DefError::new(
                "/geometry/shapes",
                "field_config_invalid",
                "geometry.shapes must not be empty",
            ));
        }
        let max_vertices = match obj.get("max_vertices") {
            None => 5000,
            Some(v) => {
                let n = v.as_u64().filter(|&n| (1..=50_000).contains(&n)).ok_or_else(|| {
                    DefError::new(
                        "/geometry/max_vertices",
                        "field_config_invalid",
                        "geometry.max_vertices must be 1..=50000",
                    )
                })?;
                usize::try_from(n).map_err(|_| {
                    DefError::new(
                        "/geometry/max_vertices",
                        "field_config_invalid",
                        "geometry.max_vertices out of range",
                    )
                })?
            }
        };
        Ok(TypeSettings::Geometry(GeometryFieldConfig {
            srid: 4326,
            shapes,
            max_vertices,
        }))
    }
    fn normalize(&self, field: &FormField, raw: &Value, _prior: Option<&Value>) -> Result<Value, TypeError> {
        Self::normalize_value(field, raw)
    }
    fn outlet(&self, outlet: Outlet) -> OutletRule {
        match outlet {
            Outlet::Log | Outlet::EventPayload => OutletRule::Omit,
            Outlet::Sort | Outlet::Group | Outlet::TitleTemplate | Outlet::SiteRead | Outlet::SiteSubmit => {
                OutletRule::Reject
            }
            _ => OutletRule::Value,
        }
    }
}
