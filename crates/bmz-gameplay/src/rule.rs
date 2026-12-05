use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum RuleMode {
    #[default]
    Beatoraja,
    Lr2Oraja,
    Dx,
    Legacy,
}

impl RuleMode {
    pub const ALL: [Self; 3] = [Self::Beatoraja, Self::Lr2Oraja, Self::Dx];

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Beatoraja => "beatoraja",
            Self::Lr2Oraja => "LR2oraja",
            Self::Dx => "DX",
            Self::Legacy => "LEGACY",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Beatoraja => "Beatoraja",
            Self::Lr2Oraja => "Lr2Oraja",
            Self::Dx => "Dx",
            Self::Legacy => "Legacy",
        }
    }

    pub fn from_str_opt(value: &str) -> Option<Self> {
        match value {
            "Beatoraja" => Some(Self::Beatoraja),
            "Lr2Oraja" => Some(Self::Lr2Oraja),
            "Dx" => Some(Self::Dx),
            "Legacy" => Some(Self::Legacy),
            _ => None,
        }
    }
}
