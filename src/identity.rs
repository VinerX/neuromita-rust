use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum CharacterId {
    Crazy,
    Kind,
    Cappie,
    ShortHair,
    Mila,
    Sleepy,
    Ghost,
    Creepy,
    GameMaster,
    TwoD,
}

impl CharacterId {
    pub const ALL: [Self; 10] = [
        Self::Crazy,
        Self::Kind,
        Self::Cappie,
        Self::ShortHair,
        Self::Mila,
        Self::Sleepy,
        Self::Ghost,
        Self::Creepy,
        Self::GameMaster,
        Self::TwoD,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Crazy => "Crazy",
            Self::Kind => "Kind",
            Self::Cappie => "Cappie",
            Self::ShortHair => "ShortHair",
            Self::Mila => "Mila",
            Self::Sleepy => "Sleepy",
            Self::Ghost => "Ghost",
            Self::Creepy => "Creepy",
            Self::GameMaster => "GameMaster",
            Self::TwoD => "TwoD",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|id| *id == self)
            .expect("the built-in catalog is exhaustive")
    }

    pub fn from_index(index: i32) -> Option<Self> {
        usize::try_from(index)
            .ok()
            .and_then(|index| Self::ALL.get(index).copied())
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.as_str() == value)
    }
}

impl fmt::Display for CharacterId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RequestId(pub Uuid);

impl RequestId {
    pub(crate) fn new() -> Self {
        Self(Uuid::new_v4())
    }
}
impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EventId(pub Uuid);

impl EventId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}
impl Default for EventId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GameId {
    SeaBattle,
    Chess,
}

impl GameId {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SeaBattle => "seabattle",
            Self::Chess => "chess",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "seabattle" => Some(Self::SeaBattle),
            "chess" => Some(Self::Chess),
            _ => None,
        }
    }
}

impl fmt::Display for GameId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Stable identifier of one character instance inside a session.
///
/// The same template can back several actors, so mutable state belongs to the
/// actor while CharacterId keeps naming the template.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ActorId(pub Uuid);

impl ActorId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for ActorId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for ActorId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SessionId(pub Uuid);

impl SessionId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for SessionId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BranchId(pub Uuid);

impl BranchId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for BranchId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HardcoreTurnScope {
    pub(crate) session_id: SessionId,
    pub(crate) branch_id: BranchId,
    pub(crate) actor_instance_id: String,
    pub(crate) character_id: CharacterId,
    pub(crate) epoch: u64,
}
