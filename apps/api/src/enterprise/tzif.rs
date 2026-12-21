//! Zero-dependency RFC 8536 `TZif` (v1/v2/v3) reader and strict zoned RFC 3339 validator.
//!
//! Validates that a caller-supplied RFC 3339 timestamp carries an explicit UTC offset and that its
//! wall-clock date/time + offset actually exists in the named IANA timezone (catching DST
//! spring-forward gaps and wrong offsets while preserving ambiguous fall-back selections).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use parking_lot::RwLock;
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset, Weekday};

use super::timezone::validate_iana_timezone;

/// Result of validating a zoned RFC 3339 timestamp to millisecond precision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZonedInstant {
    /// Instant in milliseconds since the Unix epoch.
    pub utc_ms: i64,
    /// Canonical UTC representation with millisecond precision (`YYYY-MM-DDTHH:MM:SS.sssZ`).
    pub utc_rfc3339_ms: String,
    /// IANA timezone database version detected on the host (or `"system"`).
    pub tzdb_version: String,
}

/// Why a zoned RFC 3339 timestamp was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZonedTimeError {
    /// Timestamp is missing an explicit UTC offset (`Z`, `+HH:MM`, or `-HH:MM`).
    OffsetRequired,
    /// Timestamp syntax, date/time component, or millisecond precision is invalid.
    Malformed,
    /// Named IANA timezone is unsupported or its `TZif` definition cannot be loaded.
    ZoneInvalid,
    /// Local wall-clock time does not exist in `zone` (DST gap) or does not match the offset.
    LocalTimeInvalid,
}

#[derive(Clone, Debug)]
struct LocalType {
    utoff: i32,
    isdst: bool,
}

#[derive(Clone, Debug)]
struct TzifZone {
    transitions: Vec<i64>,
    type_indices: Vec<u8>,
    types: Vec<LocalType>,
    posix_footer: Option<PosixTz>,
}

#[derive(Clone, Debug)]
struct PosixTz {
    std_offset_secs: i32,
    dst: Option<PosixDst>,
}

#[derive(Clone, Debug)]
struct PosixDst {
    dst_offset_secs: i32,
    start: PosixRule,
    end: PosixRule,
}

#[derive(Clone, Debug)]
struct PosixRule {
    kind: PosixRuleKind,
    time_secs: i32,
}

#[derive(Clone, Debug)]
enum PosixRuleKind {
    /// `Mm.w.d` (month 1..=12, week 1..=5 where 5 means last, weekday 0=Sun..=6=Sat).
    MonthWeekDay { month: u8, week: u8, weekday: u8 },
    /// `Jn` (1..=365, ignoring Feb 29).
    Julian1(u16),
    /// `n` (0..=365, counting Feb 29).
    Julian0(u16),
}

fn zone_cache() -> &'static RwLock<HashMap<String, Arc<TzifZone>>> {
    static CACHE: OnceLock<RwLock<HashMap<String, Arc<TzifZone>>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn zoneinfo_root() -> PathBuf {
    if let Ok(dir) = std::env::var("TZDIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir);
    }
    PathBuf::from("/usr/share/zoneinfo")
}

/// Returns the host TZDB version string if discoverable (e.g. `2025b`), else `"system"`.
#[must_use]
pub fn tzdb_version() -> String {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION
        .get_or_init(|| {
            let root = zoneinfo_root();
            for candidate in ["+VERSION", "tzdata.zi"] {
                let path = root.join(candidate);
                if let Ok(text) = std::fs::read_to_string(&path)
                    && let Some(first) = text.lines().next()
                {
                    let trimmed = first.trim().trim_start_matches("# version").trim();
                    if !trimmed.is_empty() && trimmed.len() <= 32 {
                        return trimmed.to_string();
                    }
                }
            }
            "system".to_string()
        })
        .clone()
}

fn load_zone(iana: &str) -> Result<Arc<TzifZone>, ZonedTimeError> {
    let canonical = validate_iana_timezone(iana).map_err(|_| ZonedTimeError::ZoneInvalid)?;
    if let Some(hit) = zone_cache().read().get(&canonical) {
        return Ok(Arc::clone(hit));
    }
    let parsed = if canonical == "UTC" || canonical == "Etc/UTC" || canonical == "Etc/GMT" {
        TzifZone::fixed_utc()
    } else {
        let path = safe_zone_path(&zoneinfo_root(), &canonical).ok_or(ZonedTimeError::ZoneInvalid)?;
        let bytes = std::fs::read(&path).map_err(|_| ZonedTimeError::ZoneInvalid)?;
        parse_tzif(&bytes).ok_or(ZonedTimeError::ZoneInvalid)?
    };
    let arc = Arc::new(parsed);
    zone_cache().write().insert(canonical, Arc::clone(&arc));
    Ok(arc)
}

fn safe_zone_path(root: &Path, canonical: &str) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    for segment in canonical.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." || segment.contains('\\') {
            return None;
        }
        path.push(segment);
    }
    Some(path)
}

impl TzifZone {
    fn fixed_utc() -> Self {
        Self {
            transitions: Vec::new(),
            type_indices: Vec::new(),
            types: vec![LocalType { utoff: 0, isdst: false }],
            posix_footer: Some(PosixTz {
                std_offset_secs: 0,
                dst: None,
            }),
        }
    }

    /// Returns the UTC offset (in seconds east of UTC) active at `unix_secs` in this zone.
    fn offset_at_utc(&self, unix_secs: i64) -> Option<i32> {
        if let Some(&last_tr) = self.transitions.last() {
            if unix_secs >= last_tr
                && let Some(posix) = &self.posix_footer
            {
                return Some(posix.offset_at_utc(unix_secs));
            }
            let idx = self.transitions.partition_point(|&t| t <= unix_secs);
            if idx == 0 {
                let first = self.types.iter().find(|t| !t.isdst).or_else(|| self.types.first())?;
                return Some(first.utoff);
            }
            let type_idx = usize::from(*self.type_indices.get(idx - 1)?);
            return self.types.get(type_idx).map(|t| t.utoff);
        }
        if let Some(posix) = &self.posix_footer {
            return Some(posix.offset_at_utc(unix_secs));
        }
        self.types.first().map(|t| t.utoff)
    }
}

fn read_be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    let arr: [u8; 4] = slice.try_into().ok()?;
    Some(u32::from_be_bytes(arr))
}

fn read_be_i32(bytes: &[u8], offset: usize) -> Option<i32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    let arr: [u8; 4] = slice.try_into().ok()?;
    Some(i32::from_be_bytes(arr))
}

fn read_be_i64(bytes: &[u8], offset: usize) -> Option<i64> {
    let slice = bytes.get(offset..offset.checked_add(8)?)?;
    let arr: [u8; 8] = slice.try_into().ok()?;
    Some(i64::from_be_bytes(arr))
}

fn parse_tzif_block(bytes: &[u8], start: usize, time_size: usize) -> Option<(TzifZone, usize)> {
    let magic = bytes.get(start..start.checked_add(4)?)?;
    if magic != b"TZif" {
        return None;
    }
    let isutcnt = usize::try_from(read_be_u32(bytes, start + 20)?).ok()?;
    let isstdcnt = usize::try_from(read_be_u32(bytes, start + 24)?).ok()?;
    let leapcnt = usize::try_from(read_be_u32(bytes, start + 28)?).ok()?;
    let timecnt = usize::try_from(read_be_u32(bytes, start + 32)?).ok()?;
    let typecnt = usize::try_from(read_be_u32(bytes, start + 36)?).ok()?;
    let charcnt = usize::try_from(read_be_u32(bytes, start + 40)?).ok()?;
    if typecnt == 0 {
        return None;
    }

    let mut pos = start.checked_add(44)?;
    let mut transitions = Vec::with_capacity(timecnt);
    for _ in 0..timecnt {
        let ts = if time_size == 8 {
            read_be_i64(bytes, pos)?
        } else {
            i64::from(read_be_i32(bytes, pos)?)
        };
        transitions.push(ts);
        pos = pos.checked_add(time_size)?;
    }

    let type_indices = bytes.get(pos..pos.checked_add(timecnt)?)?.to_vec();
    pos = pos.checked_add(timecnt)?;

    let mut types = Vec::with_capacity(typecnt);
    for _ in 0..typecnt {
        let utoff = read_be_i32(bytes, pos)?;
        let isdst = *bytes.get(pos.checked_add(4)?)? != 0;
        types.push(LocalType { utoff, isdst });
        pos = pos.checked_add(6)?;
    }

    // Skip abbreviations, leap seconds, std/wall and ut/local indicators.
    let leap_entry_size = time_size.checked_add(4)?;
    let skip = charcnt
        .checked_add(leapcnt.checked_mul(leap_entry_size)?)?
        .checked_add(isstdcnt)?
        .checked_add(isutcnt)?;
    pos = pos.checked_add(skip)?;

    Some((
        TzifZone {
            transitions,
            type_indices,
            types,
            posix_footer: None,
        },
        pos,
    ))
}

fn parse_tzif(bytes: &[u8]) -> Option<TzifZone> {
    let version = *bytes.get(4)?;
    let (v1_zone, v1_end) = parse_tzif_block(bytes, 0, 4)?;
    if version == b'2' || version == b'3' || version == b'4' {
        let (mut v2_zone, v2_end) = parse_tzif_block(bytes, v1_end, 8)?;
        if let Some(footer_bytes) = bytes.get(v2_end..) {
            let footer_str = std::str::from_utf8(footer_bytes).ok()?.trim();
            if !footer_str.is_empty() {
                v2_zone.posix_footer = parse_posix_tz(footer_str);
            }
        }
        Some(v2_zone)
    } else {
        Some(v1_zone)
    }
}

fn parse_tz_name(s: &str) -> Option<&str> {
    if let Some(rest) = s.strip_prefix('<') {
        let end = rest.find('>')?;
        rest.get(end + 1..)
    } else {
        let len = s.bytes().take_while(u8::is_ascii_alphabetic).count();
        if len == 0 {
            return None;
        }
        s.get(len..)
    }
}

fn strip_sign(s: &str) -> (bool, &str) {
    match s.as_bytes().first() {
        Some(b'-') => (true, s.get(1..).unwrap_or("")),
        Some(b'+') => (false, s.get(1..).unwrap_or("")),
        _ => (false, s),
    }
}

fn parse_posix_offset(s: &str) -> Option<(i32, &str)> {
    let (neg, rest) = strip_sign(s);
    let (secs, tail) = parse_hms_duration(rest)?;
    // POSIX TZ offset sign is inverted relative to ISO 8601 (`EST5` means UTC-5).
    let east_secs = if neg { secs } else { -secs };
    Some((east_secs, tail))
}

fn parse_hms_duration(s: &str) -> Option<(i32, &str)> {
    let (h, rest) = take_u32(s)?;
    let (m, rest) = if let Some(after_colon) = rest.strip_prefix(':') {
        take_u32(after_colon)?
    } else {
        (0, rest)
    };
    let (sec, rest) = if let Some(after_colon) = rest.strip_prefix(':') {
        take_u32(after_colon)?
    } else {
        (0, rest)
    };
    let total = i32::try_from(h.checked_mul(3600)?.checked_add(m.checked_mul(60)?)?.checked_add(sec)?).ok()?;
    Some((total, rest))
}

fn take_u32(s: &str) -> Option<(u32, &str)> {
    let len = s.bytes().take_while(u8::is_ascii_digit).count();
    if len == 0 {
        return None;
    }
    let val = s.get(..len)?.parse::<u32>().ok()?;
    Some((val, s.get(len..)?))
}

fn parse_posix_rule(s: &str) -> Option<PosixRule> {
    let (date_part, time_part) = match s.split_once('/') {
        Some((d, t)) => (d, Some(t)),
        None => (s, None),
    };
    let kind = if let Some(rest) = date_part.strip_prefix('M') {
        let mut parts = rest.split('.');
        let month = parts.next()?.parse::<u8>().ok()?;
        let week = parts.next()?.parse::<u8>().ok()?;
        let weekday = parts.next()?.parse::<u8>().ok()?;
        if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=5).contains(&week) || weekday > 6 {
            return None;
        }
        PosixRuleKind::MonthWeekDay { month, week, weekday }
    } else if let Some(rest) = date_part.strip_prefix('J') {
        let day = rest.parse::<u16>().ok()?;
        if !(1..=365).contains(&day) {
            return None;
        }
        PosixRuleKind::Julian1(day)
    } else {
        let day = date_part.parse::<u16>().ok()?;
        if day > 365 {
            return None;
        }
        PosixRuleKind::Julian0(day)
    };
    let time_secs = if let Some(t) = time_part {
        let (neg, r) = strip_sign(t);
        let (mag, tail) = parse_hms_duration(r)?;
        if !tail.is_empty() {
            return None;
        }
        if neg { -mag } else { mag }
    } else {
        2 * 3600
    };
    Some(PosixRule { kind, time_secs })
}

fn parse_posix_tz(s: &str) -> Option<PosixTz> {
    let rest = parse_tz_name(s)?;
    let (std_offset_secs, rest) = parse_posix_offset(rest)?;
    if rest.is_empty() {
        return Some(PosixTz {
            std_offset_secs,
            dst: None,
        });
    }
    let rest = parse_tz_name(rest)?;
    let (dst_offset_secs, rest) = if rest.starts_with(',') || rest.is_empty() {
        (std_offset_secs + 3600, rest)
    } else {
        parse_posix_offset(rest)?
    };
    let rules = rest.strip_prefix(',')?;
    let (start_str, end_str) = rules.split_once(',')?;
    let start = parse_posix_rule(start_str)?;
    let end = parse_posix_rule(end_str)?;
    Some(PosixTz {
        std_offset_secs,
        dst: Some(PosixDst {
            dst_offset_secs,
            start,
            end,
        }),
    })
}

impl PosixTz {
    fn offset_at_utc(&self, unix_secs: i64) -> i32 {
        let Some(dst) = &self.dst else {
            return self.std_offset_secs;
        };
        let Ok(dt) = OffsetDateTime::from_unix_timestamp(unix_secs) else {
            return self.std_offset_secs;
        };
        let year = dt.year();
        let Some(start_utc) = dst.start.utc_timestamp(year, self.std_offset_secs) else {
            return self.std_offset_secs;
        };
        let Some(end_utc) = dst.end.utc_timestamp(year, dst.dst_offset_secs) else {
            return self.std_offset_secs;
        };
        let in_dst = if start_utc < end_utc {
            unix_secs >= start_utc && unix_secs < end_utc
        } else {
            // Southern hemisphere: DST wraps across New Year.
            unix_secs >= start_utc || unix_secs < end_utc
        };
        if in_dst {
            dst.dst_offset_secs
        } else {
            self.std_offset_secs
        }
    }
}

impl PosixRule {
    fn utc_timestamp(&self, year: i32, active_offset_secs: i32) -> Option<i64> {
        let date = match self.kind {
            PosixRuleKind::MonthWeekDay { month, week, weekday } => {
                let m = Month::try_from(month).ok()?;
                let first = Date::from_calendar_date(year, m, 1).ok()?;
                let first_wd = weekday_sun0(first.weekday());
                let delta = (weekday + 7 - first_wd) % 7;
                let mut day = 1u8 + delta + (week - 1) * 7;
                let max_day = days_in_month(year, m);
                if week == 5 {
                    while day > max_day {
                        day -= 7;
                    }
                }
                Date::from_calendar_date(year, m, day).ok()?
            }
            PosixRuleKind::Julian1(n) => {
                let leap = is_leap_year(year);
                let ordinal = if leap && n >= 60 { n + 1 } else { n };
                Date::from_ordinal_date(year, ordinal).ok()?
            }
            PosixRuleKind::Julian0(n) => Date::from_ordinal_date(year, n + 1).ok()?,
        };
        let midnight = PrimitiveDateTime::new(date, Time::MIDNIGHT)
            .assume_utc()
            .unix_timestamp();
        midnight
            .checked_add(i64::from(self.time_secs))?
            .checked_sub(i64::from(active_offset_secs))
    }
}

const fn weekday_sun0(w: Weekday) -> u8 {
    match w {
        Weekday::Sunday => 0,
        Weekday::Monday => 1,
        Weekday::Tuesday => 2,
        Weekday::Wednesday => 3,
        Weekday::Thursday => 4,
        Weekday::Friday => 5,
        Weekday::Saturday => 6,
    }
}

const fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

const fn days_in_month(year: i32, month: Month) -> u8 {
    match month {
        Month::January | Month::March | Month::May | Month::July | Month::August | Month::October | Month::December => {
            31
        }
        Month::April | Month::June | Month::September | Month::November => 30,
        Month::February => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
    }
}

/// Parses an RFC 3339 timestamp requiring an explicit UTC offset (`Z` or `±HH:MM`) and checks that
/// its wall-clock time and offset are valid in the named IANA timezone `zone`.
pub fn validate_zoned_rfc3339(raw: &str, zone: &str) -> Result<ZonedInstant, ZonedTimeError> {
    let text = raw.trim();
    let (date_part, rest) = text
        .split_once('T')
        .or_else(|| text.split_once('t'))
        .ok_or(ZonedTimeError::Malformed)?;
    let date = parse_strict_date(date_part).ok_or(ZonedTimeError::Malformed)?;

    // Split explicit offset (`Z`/`z` or `+HH:MM`/`-HH:MM`) from time portion.
    let (time_part, offset_secs) = split_time_and_offset(rest)?;
    let (time, millis) = parse_strict_time_ms(time_part)?;

    let offset = UtcOffset::from_whole_seconds(offset_secs).map_err(|_| ZonedTimeError::Malformed)?;
    let odt = PrimitiveDateTime::new(date, time).assume_offset(offset);
    let unix_secs = odt.unix_timestamp();

    let tz = load_zone(zone)?;
    let expected_offset = tz.offset_at_utc(unix_secs).ok_or(ZonedTimeError::LocalTimeInvalid)?;
    if expected_offset != offset_secs {
        return Err(ZonedTimeError::LocalTimeInvalid);
    }

    let utc_ms = unix_secs
        .checked_mul(1_000)
        .and_then(|ms| ms.checked_add(i64::from(millis)))
        .ok_or(ZonedTimeError::Malformed)?;

    let utc = odt.to_offset(UtcOffset::UTC);
    let utc_rfc3339_ms = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        utc.year(),
        u8::from(utc.month()),
        utc.day(),
        utc.hour(),
        utc.minute(),
        utc.second(),
        millis
    );

    Ok(ZonedInstant {
        utc_ms,
        utc_rfc3339_ms,
        tzdb_version: tzdb_version(),
    })
}

fn parse_strict_date(s: &str) -> Option<Date> {
    if s.len() != 10 {
        return None;
    }
    let bytes = s.as_bytes();
    if *bytes.get(4)? != b'-' || *bytes.get(7)? != b'-' {
        return None;
    }
    let year: i32 = s.get(0..4)?.parse().ok()?;
    let month_u8: u8 = s.get(5..7)?.parse().ok()?;
    let day: u8 = s.get(8..10)?.parse().ok()?;
    let month = Month::try_from(month_u8).ok()?;
    Date::from_calendar_date(year, month, day).ok()
}

fn split_time_and_offset(rest: &str) -> Result<(&str, i32), ZonedTimeError> {
    if let Some(time_part) = rest.strip_suffix('Z').or_else(|| rest.strip_suffix('z')) {
        return Ok((time_part, 0));
    }
    let sign_pos = rest.rfind(['+', '-']).ok_or(ZonedTimeError::OffsetRequired)?;
    let time_part = rest.get(..sign_pos).ok_or(ZonedTimeError::Malformed)?;
    let off_str = rest.get(sign_pos..).ok_or(ZonedTimeError::Malformed)?;
    if off_str.len() != 6 || off_str.as_bytes().get(3) != Some(&b':') {
        return Err(ZonedTimeError::Malformed);
    }
    let sign = if off_str.starts_with('-') { -1 } else { 1 };
    let hours: i32 = off_str
        .get(1..3)
        .and_then(|v| v.parse().ok())
        .ok_or(ZonedTimeError::Malformed)?;
    let mins: i32 = off_str
        .get(4..6)
        .and_then(|v| v.parse().ok())
        .ok_or(ZonedTimeError::Malformed)?;
    if hours > 23 || mins > 59 {
        return Err(ZonedTimeError::Malformed);
    }
    Ok((time_part, sign * (hours * 3600 + mins * 60)))
}

fn parse_strict_time_ms(s: &str) -> Result<(Time, u16), ZonedTimeError> {
    let (hms, frac) = match s.split_once('.') {
        Some((h, f)) => (h, Some(f)),
        None => (s, None),
    };
    if hms.len() != 8 || hms.as_bytes().get(2) != Some(&b':') || hms.as_bytes().get(5) != Some(&b':') {
        return Err(ZonedTimeError::Malformed);
    }
    let hour: u8 = hms
        .get(0..2)
        .and_then(|v| v.parse().ok())
        .ok_or(ZonedTimeError::Malformed)?;
    let min: u8 = hms
        .get(3..5)
        .and_then(|v| v.parse().ok())
        .ok_or(ZonedTimeError::Malformed)?;
    let sec: u8 = hms
        .get(6..8)
        .and_then(|v| v.parse().ok())
        .ok_or(ZonedTimeError::Malformed)?;
    let millis = if let Some(f) = frac {
        if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ZonedTimeError::Malformed);
        }
        // Reject silent sub-millisecond truncation (non-zero digits past the 3rd fractional digit).
        if let Some(extra) = f.get(3..)
            && extra.bytes().any(|b| b != b'0')
        {
            return Err(ZonedTimeError::Malformed);
        }
        let mut buf = [b'0'; 3];
        for (i, b) in f.bytes().take(3).enumerate() {
            if let Some(slot) = buf.get_mut(i) {
                *slot = b;
            }
        }
        std::str::from_utf8(&buf)
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .ok_or(ZonedTimeError::Malformed)?
    } else {
        0
    };
    let time = Time::from_hms_milli(hour, min, sec, millis).map_err(|_| ZonedTimeError::Malformed)?;
    Ok((time, millis))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ny_spring_forward_dst_and_rejects_gap_and_missing_offset() {
        let start = validate_zoned_rfc3339("2026-03-08T01:30:00-05:00", "America/New_York").expect("start");
        let end = validate_zoned_rfc3339("2026-03-08T03:30:00-04:00", "America/New_York").expect("end");
        assert_eq!(start.utc_rfc3339_ms, "2026-03-08T06:30:00.000Z");
        assert_eq!(end.utc_rfc3339_ms, "2026-03-08T07:30:00.000Z");
        assert_eq!(end.utc_ms - start.utc_ms, 3_600_000);

        // 02:30 does not exist in America/New_York on 2026-03-08 (spring forward).
        assert_eq!(
            validate_zoned_rfc3339("2026-03-08T02:30:00-05:00", "America/New_York"),
            Err(ZonedTimeError::LocalTimeInvalid)
        );
        // Missing offset must fail with OffsetRequired.
        assert_eq!(
            validate_zoned_rfc3339("2026-03-08T01:30:00", "America/New_York"),
            Err(ZonedTimeError::OffsetRequired)
        );
        // Sub-millisecond non-zero precision must not silently truncate.
        assert_eq!(
            validate_zoned_rfc3339("2026-03-08T01:30:00.1234-05:00", "America/New_York"),
            Err(ZonedTimeError::Malformed)
        );
    }

    #[test]
    fn validates_fall_back_ambiguous_hour_with_both_offsets_only() {
        // 2026-11-01 01:30 occurs twice in America/New_York: -04:00 (EDT) and -05:00 (EST).
        let first = validate_zoned_rfc3339("2026-11-01T01:30:00-04:00", "America/New_York").expect("edt");
        let second = validate_zoned_rfc3339("2026-11-01T01:30:00-05:00", "America/New_York").expect("est");
        assert_eq!(second.utc_ms - first.utc_ms, 3_600_000);
        // Wrong offset (+00:00) for America/New_York must be rejected.
        assert_eq!(
            validate_zoned_rfc3339("2026-11-01T01:30:00+00:00", "America/New_York"),
            Err(ZonedTimeError::LocalTimeInvalid)
        );
    }
}
