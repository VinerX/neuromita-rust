/// Keep canonical timestamps in UTC; only the UI projection applies host time zone rules.
pub(super) fn format_timestamp(
    unix_ms: u64,
    zone: Option<chrono_tz::Tz>,
) -> Option<(String, String)> {
    let time = chrono::DateTime::from_timestamp_millis(i64::try_from(unix_ms).ok()?)?;
    if let Some(zone) = zone {
        let local = time.with_timezone(&zone);
        Some((
            local.format("%H:%M").to_string(),
            format!("{} · {zone}", local.format("%Y-%m-%d %H:%M:%S %:z")),
        ))
    } else {
        Some((
            time.format("%H:%M").to_string(),
            format!("{} UTC", time.format("%Y-%m-%d %H:%M:%S")),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_use_historical_offsets_and_explicit_utc_fallback() {
        let winter = chrono::DateTime::parse_from_rfc3339("2026-01-01T10:00:00Z")
            .unwrap()
            .timestamp_millis() as u64;
        let summer = chrono::DateTime::parse_from_rfc3339("2026-07-01T10:00:00Z")
            .unwrap()
            .timestamp_millis() as u64;
        let zone = Some(chrono_tz::Europe::Amsterdam);
        assert_eq!(format_timestamp(winter, zone).unwrap().0, "11:00");
        assert_eq!(format_timestamp(summer, zone).unwrap().0, "12:00");
        assert!(format_timestamp(summer, zone).unwrap().1.contains("+02:00"));
        assert!(format_timestamp(summer, None).unwrap().1.ends_with("UTC"));
        assert!(format_timestamp(u64::MAX, None).is_none());
    }
}
