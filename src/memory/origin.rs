use chrono::{DateTime, FixedOffset, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

/// Immutable source metadata. Python stores wall time without a zone, so the
/// importer must supply the offset that applied at the date of the source row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryOrigin {
    pub created: Option<DateTime<Utc>>,
    pub row_id: u64,
    pub access_count: u64,
}

impl MemoryOrigin {
    pub fn from_python(
        date_created: Option<&str>,
        offset: FixedOffset,
        row_id: u64,
        access_count: u64,
    ) -> Result<Self, &'static str> {
        if row_id == 0 {
            return Err("invalid source memory row");
        }
        let created = match date_created.map(str::trim) {
            None | Some("") => None,
            Some(raw) => Some(
                ["%d.%m.%Y %H:%M:%S", "%d.%m.%Y_%H.%M", "%d.%m.%Y %H:%M"]
                    .into_iter()
                    .find_map(|fmt| NaiveDateTime::parse_from_str(raw, fmt).ok())
                    .and_then(|date| date.and_local_timezone(offset).single())
                    .ok_or("invalid Python memory creation date")?
                    .to_utc(),
            ),
        };
        Ok(Self {
            created,
            row_id,
            access_count,
        })
    }
}

/// Undated source rows sort first as in Python. Native facts proposed in an
/// uncommitted batch have no event clock yet and follow the committed facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CreationOrder {
    millis: i64,
    row: u64,
    revision: u64,
}

impl CreationOrder {
    pub(super) fn new(
        origin: Option<MemoryOrigin>,
        occurred_at: Option<u64>,
        revision: u64,
    ) -> Self {
        match origin {
            Some(source) => Self {
                millis: source
                    .created
                    .map_or(i64::MIN, |date| date.timestamp_millis()),
                row: source.row_id,
                revision,
            },
            None => Self {
                millis: occurred_at
                    .and_then(|value| i64::try_from(value).ok())
                    .unwrap_or(i64::MAX),
                row: revision,
                revision,
            },
        }
    }
}
