use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum RuleMode {
    #[default]
    Beatoraja,
    Lr2Oraja,
    Dx,
    Lr2,
}

impl RuleMode {
    pub const ALL: [Self; 4] = [Self::Beatoraja, Self::Lr2Oraja, Self::Dx, Self::Lr2];

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Beatoraja => "beatoraja",
            Self::Lr2Oraja => "LR2oraja",
            Self::Dx => "DX",
            Self::Lr2 => "LR2",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Beatoraja => "Beatoraja",
            Self::Lr2Oraja => "Lr2Oraja",
            Self::Dx => "Dx",
            Self::Lr2 => "Lr2",
        }
    }

    pub fn from_str_opt(value: &str) -> Option<Self> {
        match value {
            "Beatoraja" => Some(Self::Beatoraja),
            "Lr2Oraja" => Some(Self::Lr2Oraja),
            "Dx" => Some(Self::Dx),
            "Lr2" => Some(Self::Lr2),
            _ => None,
        }
    }
}
