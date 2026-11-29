use super::*;

pub const DETAIL_MENU_MAX_SLOTS: usize = 32;
pub const DETAIL_MENU_MAX_CHOICES: usize = 32;
pub const DETAIL_MENU_FOOTER: usize = DETAIL_MENU_MAX_SLOTS + 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailMenuLayout {
    pub slots: usize,
    pub center: usize,
    pub order: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailMenuPredicate {
    pub slot: usize,
    pub categories: Vec<i64>,
    pub item: Option<i64>,
    pub except_items: Vec<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkinDetailMenu {
    pub id: String,
    pub slots: usize,
    pub center: usize,
    pub step: [i32; 2],
    #[serde(default)]
    pub raise: i32,
    #[serde(default)]
    pub order: Vec<i64>,
    #[serde(default)]
    pub choice_positions: Vec<[i32; 2]>,
    #[serde(default)]
    pub overscan_start: i32,
    #[serde(default)]
    pub overscan_close: bool,
    pub transition: Option<DetailMenuTransition>,
    #[serde(default)]
    pub background: Vec<DetailMenuLayer>,
    pub rows: Vec<DetailMenuLayer>,
    #[serde(default)]
    pub footer: Vec<DetailMenuLayer>,
    #[serde(default)]
    pub items: Vec<DetailMenuItem>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetailMenuTransition {
    #[serde(default)]
    pub dx: i32,
    #[serde(default)]
    pub dy: i32,
    pub time: i32,
    #[serde(default)]
    pub acc: i32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetailMenuItem {
    pub id: i64,
    pub replace: HashMap<String, DetailMenuLayer>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DetailMenuLayer {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub choices: bool,
    #[serde(default)]
    pub bind: Option<DetailMenuField>,
    #[serde(default)]
    pub when: Vec<DetailMenuField>,
    #[serde(default)]
    pub unless: Vec<DetailMenuField>,
    #[serde(default)]
    pub categories: Vec<i64>,
    #[serde(default)]
    pub action: Option<DetailMenuAction>,
    pub destination: Option<SkinDestinationDef>,
    #[serde(default)]
    pub always: bool,
    pub open: Option<SkinDestinationDef>,
    pub close: Option<SkinDestinationDef>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DetailMenuField {
    Present,
    Selected,
    Editable,
    Effective,
    OutsideChoices,
    Numeric,
    CanDecrease,
    CanIncrease,
    Label,
    ValueLabel,
    Status,
    Caption,
    Description,
    Reason,
    Auxiliary,
    CategoryLabel,
    ScopeLabel,
    Guide,
    Position,
    Title,
    ItemId,
    Category,
    Value,
    Scope,
    ChoiceCount,
    ValueIndex,
    Min,
    Max,
    Step,
    ChoicePresent,
    ChoiceSelected,
    ChoiceEditable,
    ChoiceLabel,
    ChoiceValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DetailMenuAction {
    Select,
    Choose,
    Decrease,
    Increase,
}

// Generated references are private to compiled menus and belong to their own
// range. Legacy references always keep their original seven-slot coordinates.
const BINDING_BASE: i32 = 210_000_000;
const ACTION_BASE: i32 = 211_000_000;
const FIELD_COUNT: i32 = 64;
const CHOICE_STRIDE: i32 = DETAIL_MENU_MAX_CHOICES as i32 + 1;

impl DetailMenuField {
    pub fn binding(self, slot: usize, choice: Option<usize>) -> i32 {
        BINDING_BASE
            + ((slot as i32 * CHOICE_STRIDE + choice.map_or(0, |index| index as i32 + 1))
                * FIELD_COUNT)
            + self as i32
    }

    pub fn from_binding(id: i32) -> Option<(usize, Option<usize>, Self)> {
        let offset = id.checked_sub(BINDING_BASE)?;
        if !(0..(DETAIL_MENU_FOOTER as i32 + 1) * CHOICE_STRIDE * FIELD_COUNT).contains(&offset) {
            return None;
        }
        use DetailMenuField::*;
        let fields = [
            Present,
            Selected,
            Editable,
            Effective,
            OutsideChoices,
            Numeric,
            CanDecrease,
            CanIncrease,
            Label,
            ValueLabel,
            Status,
            Caption,
            Description,
            Reason,
            Auxiliary,
            CategoryLabel,
            ScopeLabel,
            Guide,
            Position,
            Title,
            ItemId,
            Category,
            Value,
            Scope,
            ChoiceCount,
            ValueIndex,
            Min,
            Max,
            Step,
            ChoicePresent,
            ChoiceSelected,
            ChoiceEditable,
            ChoiceLabel,
            ChoiceValue,
        ];
        let field = *fields.get((offset % FIELD_COUNT) as usize)?;
        let binding = offset / FIELD_COUNT;
        let choice = (binding % CHOICE_STRIDE).checked_sub(1).filter(|&index| index >= 0);
        Some(((binding / CHOICE_STRIDE) as usize, choice.map(|index| index as usize), field))
    }
}

impl DetailMenuAction {
    pub fn event(self, slot: usize, choice: Option<usize>) -> i32 {
        ACTION_BASE
            + (slot as i32 * CHOICE_STRIDE + choice.map_or(0, |index| index as i32 + 1)) * 4
            + self as i32
    }

    pub fn from_event(id: i32) -> Option<(usize, Option<usize>, Self)> {
        let offset = id.checked_sub(ACTION_BASE)?;
        if !(0..DETAIL_MENU_FOOTER as i32 * CHOICE_STRIDE * 4).contains(&offset) {
            return None;
        }
        let action =
            [Self::Select, Self::Choose, Self::Decrease, Self::Increase][(offset % 4) as usize];
        let binding = offset / 4;
        let choice = (binding % CHOICE_STRIDE).checked_sub(1).filter(|&index| index >= 0);
        Some(((binding / CHOICE_STRIDE) as usize, choice.map(|index| index as usize), action))
    }
}
