use super::*;

#[derive(Deserialize)]
#[serde(untagged)]
enum DestinationId {
    Number(i32),
    Name(String),
}

pub fn result_destination_id(field: &str, name: &str) -> Option<i32> {
    match (field, name) {
        ("timer", "result_panel_graph_on") => Some(SKIN_TIMER_RESULT_PANEL_GRAPH_ON),
        ("timer", "result_panel_graph_off") => Some(SKIN_TIMER_RESULT_PANEL_GRAPH_OFF),
        ("timer", "result_panel_ranking_on") => Some(SKIN_TIMER_RESULT_PANEL_RANKING_ON),
        ("timer", "result_panel_ranking_off") => Some(SKIN_TIMER_RESULT_PANEL_RANKING_OFF),
        ("timer", "result_panel_change") => Some(SKIN_TIMER_RESULT_PANEL_CHANGE),
        ("act", "scoring_rule") => Some(SKIN_EVENT_SCORING_RULE),
        ("act", "result_panel_graph") => Some(SKIN_EVENT_RESULT_PANEL_GRAPH),
        ("act", "result_panel_ranking") => Some(SKIN_EVENT_RESULT_PANEL_IR),
        ("act", "result_panel_toggle") => Some(SKIN_EVENT_RESULT_PANEL_TOGGLE),
        ("act", "result_ir_global") => Some(SKIN_EVENT_IR_SCOPE_GLOBAL),
        ("act", "result_ir_rival") => Some(SKIN_EVENT_IR_SCOPE_RIVAL),
        ("act", "result_ir_toggle") => Some(SKIN_EVENT_IR_SCOPE_TOGGLE),
        _ => None,
    }
}

fn deserialize_destination_id<'de, D: serde::Deserializer<'de>>(
    field: &str,
    deserializer: D,
) -> Result<Option<i32>, D::Error> {
    Option::<DestinationId>::deserialize(deserializer)?
        .map(|value| match value {
            DestinationId::Number(id) => Ok(id),
            DestinationId::Name(name) => result_destination_id(field, &name).ok_or_else(|| {
                serde::de::Error::custom(format!("unknown destination {field} {name}"))
            }),
        })
        .transpose()
}

fn deserialize_result_timer<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<i32>, D::Error> {
    deserialize_destination_id("timer", deserializer)
}

pub(super) fn deserialize_result_act<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<i32>, D::Error> {
    deserialize_destination_id("act", deserializer)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
pub struct SkinScratchAngleDef {
    #[serde(flatten)]
    pub common: ScratchRotation,
    #[serde(default)]
    pub player1: ScratchRotation,
    #[serde(default)]
    pub player2: ScratchRotation,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScratchRotation {
    pub idle: Option<f32>,
    pub scratch: Option<f32>,
    pub idle_direction: Option<IdleDirection>,
    pub scratch_direction: Option<ScratchInputDirection>,
    pub analog: Option<bool>,
    pub analog_scale: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IdleDirection {
    Clockwise,
    Counterclockwise,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScratchInputDirection {
    Normal,
    Reverse,
    Clockwise,
    Counterclockwise,
}

impl SkinScratchAngleDef {
    pub fn for_player(self, second: bool) -> ScratchRotation {
        let side = if second { self.player2 } else { self.player1 };
        ScratchRotation {
            idle: side.idle.or(self.common.idle),
            scratch: side.scratch.or(self.common.scratch),
            idle_direction: side.idle_direction.or(self.common.idle_direction),
            scratch_direction: side.scratch_direction.or(self.common.scratch_direction),
            analog: side.analog.or(self.common.analog),
            analog_scale: side.analog_scale.or(self.common.analog_scale),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SkinNoteSetDef {
    /// One-based note array positions, back to front.
    #[serde(default, rename = "drawOrder")]
    pub draw_order: Vec<i32>,
    #[serde(default, rename = "lnstartActive", deserialize_with = "deserialize_skin_id_vec")]
    pub lnstart_active: Vec<String>,
    #[serde(default, rename = "lnendActive", deserialize_with = "deserialize_skin_id_vec")]
    pub lnend_active: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub cnstart: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub cnend: Vec<String>,
    #[serde(default, rename = "cnstartActive", deserialize_with = "deserialize_skin_id_vec")]
    pub cnstart_active: Vec<String>,
    #[serde(default, rename = "cnendActive", deserialize_with = "deserialize_skin_id_vec")]
    pub cnend_active: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub cnbody: Vec<String>,
    #[serde(default, rename = "cnbodyActive", deserialize_with = "deserialize_skin_id_vec")]
    pub cnbody_active: Vec<String>,
    #[serde(default, rename = "hcnstartActive", deserialize_with = "deserialize_skin_id_vec")]
    pub hcnstart_active: Vec<String>,
    #[serde(default, rename = "hcnendActive", deserialize_with = "deserialize_skin_id_vec")]
    pub hcnend_active: Vec<String>,
    /// Qwilight uses signed, independent cap geometry and body overlap per lane.
    #[serde(default, rename = "qwilightGeometry")]
    pub qwilight_geometry: Vec<QwilightNoteGeometry>,
    #[serde(default, rename = "lr2Horizontal")]
    pub lr2_horizontal: bool,
    /// Explicit LR2 playfield top in canvas pixels, measured down from the screen top.
    #[serde(default, rename = "lr2LaneTop")]
    pub lr2_lane_top: Option<u32>,
    /// BMZ extension: sprites for lanes played automatically for the player
    /// (AUTO SCRATCH / BATTLE AS). Same per-lane image arrays as this note set;
    /// missing parts fall back to the normal note set. LR2 `SRC_AUTO_*` is
    /// converted here. `lr2Auto` is the earlier internal name.
    #[serde(default, alias = "lr2Auto")]
    pub auto: Option<Box<SkinNoteSetDef>>,
    /// Full LR2 DST_NOTE animation per lane. `dst` remains the initial lane geometry.
    #[serde(default, rename = "lr2Dst")]
    pub lr2_dst: Vec<Option<SkinDestinationDef>>,
    #[serde(default, deserialize_with = "deserialize_skin_id")]
    pub id: String,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub note: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub lnstart: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub lnend: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub lnbody: Vec<String>,
    /// 新形式: 押下中の LN 胴体。定義時は lnbody=非押下 / lnbodyActive=押下中。
    #[serde(default, rename = "lnbodyActive", deserialize_with = "deserialize_skin_id_vec")]
    pub lnbody_active: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub lnactive: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub hcnstart: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub hcnend: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub hcnbody: Vec<String>,
    /// 新形式: processing(正しく押下)中の HCN 胴体。
    #[serde(default, rename = "hcnbodyActive", deserialize_with = "deserialize_skin_id_vec")]
    pub hcnbody_active: Vec<String>,
    /// 新形式: passing 中で inclease(回復中)の HCN 胴体。
    #[serde(default, rename = "hcnbodyReactive", deserialize_with = "deserialize_skin_id_vec")]
    pub hcnbody_reactive: Vec<String>,
    /// 新形式: passing 中で離している(減衰中)の HCN 胴体。
    #[serde(default, rename = "hcnbodyMiss", deserialize_with = "deserialize_skin_id_vec")]
    pub hcnbody_miss: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub hcnactive: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub hcndamage: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub hcnreactive: Vec<String>,
    /// BMZ HLN extension. Undefined parts fall back to the matching HCN/LN part.
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub hlnstart: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub hlnend: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub hlnbody: Vec<String>,
    #[serde(default, rename = "hlnbodyActive", deserialize_with = "deserialize_skin_id_vec")]
    pub hlnbody_active: Vec<String>,
    #[serde(default, rename = "hlnbodyReactive", deserialize_with = "deserialize_skin_id_vec")]
    pub hlnbody_reactive: Vec<String>,
    #[serde(default, rename = "hlnbodyMiss", deserialize_with = "deserialize_skin_id_vec")]
    pub hlnbody_miss: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub mine: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub potion: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub hidden: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub processed: Vec<String>,
    #[serde(default)]
    pub size: Vec<i32>,
    #[serde(default = "default_note_dst2")]
    pub dst2: i32,
    #[serde(default = "default_note_expansion_rate")]
    pub expansionrate: Vec<i32>,
    #[serde(default)]
    pub dst: Vec<SkinDstEntry>,
    #[serde(default)]
    pub group: Vec<SkinDestinationDef>,
    #[serde(default)]
    pub bpm: Vec<SkinDestinationDef>,
    #[serde(default)]
    pub stop: Vec<SkinDestinationDef>,
    #[serde(default)]
    pub time: Vec<SkinDestinationDef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QwilightNoteGeometry {
    pub front_height: f32,
    pub front_offset: f32,
    pub tail_height: f32,
    pub tail_offset: f32,
    pub front_body_extension: f32,
    pub tail_body_extension: f32,
    pub maintain_front: bool,
}

fn default_note_dst2() -> i32 {
    i32::MIN
}

fn default_note_expansion_rate() -> Vec<i32> {
    vec![100, 100]
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SkinGaugeDef {
    /// 0 = primary, 1 = local opponent, matching LR2 SRC_GROOVEGAUGE.
    #[serde(default)]
    pub player: i32,
    #[serde(default, deserialize_with = "deserialize_skin_id")]
    pub id: String,
    #[serde(default, deserialize_with = "deserialize_skin_id_vec")]
    pub nodes: Vec<String>,
    #[serde(default = "default_gauge_parts")]
    pub parts: i32,
    /// beatoraja `SkinGauge` のアニメ種別 (`ANIMATION_*`)。JSON で省略時は 0 (RANDOM)。
    #[serde(default = "default_skin_gauge_animation_type", rename = "type")]
    pub gauge_type: i32,
    #[serde(default = "default_gauge_range")]
    pub range: i32,
    #[serde(default = "default_gauge_cycle")]
    pub cycle: i32,
    #[serde(default)]
    pub starttime: i32,
    #[serde(default = "default_gauge_endtime")]
    pub endtime: i32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SkinJudgeDef {
    #[serde(default, deserialize_with = "deserialize_skin_id")]
    pub id: String,
    #[serde(default)]
    pub index: i32,
    #[serde(default)]
    pub images: Vec<SkinDestinationDef>,
    #[serde(default)]
    pub numbers: Vec<SkinDestinationDef>,
    #[serde(default)]
    pub shift: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SkinBgaDef {
    #[serde(default, deserialize_with = "deserialize_skin_id")]
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SkinPmCharaDef {
    #[serde(default, deserialize_with = "deserialize_skin_id")]
    pub id: String,
    #[serde(default, deserialize_with = "deserialize_skin_id")]
    pub src: String,
    #[serde(default = "default_pm_chara_color")]
    pub color: i32,
    #[serde(default, rename = "type")]
    pub chara_type: i32,
    #[serde(default = "default_pm_chara_side")]
    pub side: i32,
    /// BMZ が選択済み `.chp` を展開した描画用データ。
    #[serde(skip)]
    pub runtime: Option<SkinPmCharaRuntimeDef>,
}

fn default_pm_chara_color() -> i32 {
    1
}

fn default_pm_chara_side() -> i32 {
    1
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkinPmCharaRuntimeDef {
    pub canvas_width: i32,
    pub canvas_height: i32,
    pub motions: Vec<SkinPmCharaMotionLayerDef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinPmCharaMotionLayerDef {
    pub motion: i32,
    pub source_id: String,
    pub frame_ms: i32,
    /// Number of one-shot frames before the looping suffix begins.
    pub loop_start: usize,
    pub frames: Vec<SkinPmCharaFrameDef>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SkinPmCharaFrameDef {
    pub source_x: i32,
    pub source_y: i32,
    pub source_w: i32,
    pub source_h: i32,
    pub destination_x: i32,
    pub destination_y: i32,
    pub destination_w: i32,
    pub destination_h: i32,
    pub alpha: i32,
    pub angle: i32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkinAmbientMode {
    #[default]
    Full,
    Spread,
}

fn default_ambient_spread() -> f32 {
    20.0
}
fn default_ambient_blur() -> f32 {
    50.0
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(remote = "Self")]
pub struct SkinDestinationDef {
    #[serde(default, rename = "fixedGap")]
    pub fixed_gap: bool,
    #[serde(default, deserialize_with = "deserialize_skin_id")]
    pub id: String,
    #[serde(default)]
    pub blend: i32,
    #[serde(default)]
    pub filter: i32,
    /// BMZ extension: composite an image/BGA destination into a blurred ambient background.
    #[serde(default, alias = "bmzAmbient")]
    pub ambient: bool,
    #[serde(default, rename = "ambientMode")]
    pub ambient_mode: SkinAmbientMode,
    #[serde(default = "default_ambient_spread", rename = "ambientSpread")]
    pub ambient_spread: f32,
    #[serde(default = "default_ambient_blur", rename = "ambientBlur")]
    pub ambient_blur: f32,
    #[serde(default, deserialize_with = "deserialize_result_timer")]
    pub timer: Option<i32>,
    /// Lua destination timer callback、またはPeacefulPlay key loggerのruntime式。
    #[serde(default)]
    pub timer_expr: String,
    /// `loop` フィールド。未指定(None)は0時刻へループバックする。
    /// `Some(n>=0)`＝終端到達後 n 時刻へループバック。`Some(n<0)`＝終端後に非表示。
    #[serde(default, rename = "loop")]
    pub loop_time: Option<i32>,
    /// LR2 CSV decoder marker: retain LR2 start/end and loop boundary semantics.
    #[serde(default, rename = "lr2Timing")]
    pub lr2_timing: bool,
    /// Owner of a lane-relative object in local play. 0 uses a legacy
    /// layout's lane positions, 1 and 2 explicitly select a player.
    #[serde(default, rename = "bmzBattleSide")]
    pub bmz_battle_side: u8,
    /// LR2 ref 210 labels use the GREAT placement for threshold-eligible PGREAT.
    #[serde(default, rename = "lr2FastSlow")]
    pub lr2_fast_slow: bool,
    #[serde(default)]
    pub center: i32,
    /// Resize anchor (1..=9, bottom-left to top-right), independent of rotation.
    #[serde(default, rename = "offsetcenter")]
    pub offset_center: i32,
    #[serde(default)]
    pub offset: i32,
    #[serde(default)]
    pub offsets: Vec<i32>,
    /// BMZ E2 carousel: one-column displacement in skin pixels, applied to
    /// drawing and hit testing with the remaining select scroll interpolation.
    #[serde(default, rename = "bmzDetailScroll")]
    pub bmz_detail_scroll: [i32; 2],
    /// BMZ E2 carousel: `[column, dy]` raises a destination by `dy` skin pixels
    /// while its drawing column (centre 3) is at the centre, scaled down linearly
    /// to 0 one column away as the scroll interpolation moves it. `dy = 0` is off.
    #[serde(default, rename = "bmzDetailRaise")]
    pub bmz_detail_raise: [i32; 2],
    #[serde(default, rename = "bmzLegacyAssist")]
    pub bmz_legacy_assist: bool,
    #[serde(default, rename = "bmzDetailMenuOnly")]
    pub bmz_detail_menu_only: bool,
    #[serde(skip)]
    pub detail_menu_predicate: Option<DetailMenuPredicate>,
    #[serde(skip)]
    pub detail_menu_center: Option<usize>,
    #[serde(skip)]
    pub detail_menu_origin: [i32; 2],
    #[serde(default = "default_stretch")]
    pub stretch: i32,
    #[serde(default, deserialize_with = "deserialize_op_codes")]
    pub op: Vec<i32>,
    /// LR2 SRC replacement: hide this fallback when any later SRC condition matches.
    #[serde(default, rename = "lr2Not")]
    pub lr2_not: Vec<SkinLr2ConditionDef>,
    /// String properties and expressions are ANDed individually with numeric `op`.
    #[serde(default)]
    pub op_expr: Box<[String]>,
    #[serde(default)]
    pub draw: String,
    /// BMZ extension: make any destination, including text and panel, an event target.
    #[serde(default, deserialize_with = "deserialize_result_act")]
    pub act: Option<i32>,
    #[serde(default)]
    pub click: i32,
    /// Explicitly disable or enable the destination click target.
    /// When omitted, destination `act` or the legacy image/imageset attributes apply.
    #[serde(default)]
    pub clickable: Option<bool>,
    #[serde(default)]
    pub dst: Vec<SkinDstEntry>,
    #[serde(rename = "mouseRect")]
    pub mouse_rect: Option<SkinRectDef>,
    /// LR2 CSV decoder marker on a songlist destination: draw only this song bar
    /// part at the position of its first DST, as LR2 orders draws by DST line.
    #[serde(default, rename = "lr2BarPart")]
    pub lr2_bar_part: Option<SkinLr2BarPartDef>,
}

/// One LR2 song bar part: a songlist entry list (`listoff`, `liston`, `text`,
/// `level`, `lamp`, `playerlamp`, `rivallamp`, `lr2rival` or `flash`) and the
/// entry indices declared by the same LR2 DST.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct SkinLr2BarPartDef {
    pub part: String,
    #[serde(default)]
    pub indices: Vec<usize>,
    /// Identifies a particular conditional destination and its root marker.
    #[serde(default)]
    pub order: Option<usize>,
}

/// Converter-only LR2 condition tree. Each node ANDs its options and excludes
/// every matching child; this preserves compound ELSE and SRC replacements.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, serde::Serialize)]
pub struct SkinLr2ConditionDef {
    #[serde(default)]
    pub op: Vec<i32>,
    #[serde(default, rename = "lr2Not")]
    pub not: Vec<SkinLr2ConditionDef>,
}

impl SkinDestinationDef {
    /// Region and positive condition's timing sign for a standard EARLY/LATE label.
    pub fn judge_detail_direction(&self, op: i32) -> Option<(usize, i8)> {
        let direction = match (op.unsigned_abs(), self.timer) {
            (1242, Some(46)) => (0, 1),
            (1243, Some(46)) => (0, -1),
            (1262, Some(47)) => (1, 1),
            (1263, Some(47)) => (1, -1),
            (1362, Some(247)) => (2, 1),
            (1363, Some(247)) => (2, -1),
            _ => return None,
        };
        const OFFSET_JUDGE_DETAIL: i32 = 33;
        (self.offset == OFFSET_JUDGE_DETAIL || self.offsets.contains(&OFFSET_JUDGE_DETAIL))
            .then_some(direction)
    }
}

impl<'de> Deserialize<'de> for SkinDestinationDef {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let mut value = JsonValue::deserialize(deserializer)?;
        let direct_draw_op = value.get("draw").and_then(|draw| match draw {
            JsonValue::Number(n) => i32::try_from(n.as_i64()?).ok(),
            JsonValue::String(name) => {
                let property = resolve_boolean_property_name(name.trim())?;
                Some(if property.negated { -property.id } else { property.id })
            }
            _ => None,
        });
        if let Some(object) = value.as_object_mut() {
            if let Some(op) = object.remove("op") {
                let values = match op {
                    JsonValue::Array(values) => values,
                    value => vec![value],
                };
                let mut expressions = Vec::new();
                let mut numbers = Vec::new();
                for value in values {
                    if let Some(name) = value.as_str() {
                        if let Some(property) = resolve_boolean_property_name(name)
                            && (!property.negated || property.id != 0)
                        {
                            numbers.push(JsonValue::from(if property.negated {
                                -property.id
                            } else {
                                property.id
                            }));
                        } else {
                            expressions.push(value);
                        }
                    } else {
                        numbers.push(value);
                    }
                }
                object.insert("op".to_string(), JsonValue::Array(numbers));
                if !expressions.is_empty() {
                    let existing =
                        object.entry("op_expr").or_insert_with(|| JsonValue::Array(Vec::new()));
                    let Some(existing) = existing.as_array_mut() else {
                        return Err(D::Error::custom("op_expr must be an array"));
                    };
                    existing.extend(expressions);
                }
            }
            if let Some(JsonValue::Number(id)) = object.get("draw") {
                object.insert("draw".to_string(), JsonValue::String(format!("option({id})")));
            }
        }
        let mut destination = Self::deserialize(value).map_err(D::Error::custom)?;
        // Only a directly specified property is interchangeable with op. A compiled
        // Lua callback can also read option(id), with the generic beatoraja semantics.
        if let Some(op) = direct_draw_op
            && destination.judge_detail_direction(op).is_some()
        {
            destination.op.push(op);
            destination.draw.clear();
        }
        Ok(destination)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct SkinRectDef {
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    #[serde(default)]
    pub w: i32,
    #[serde(default)]
    pub h: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct SkinAnimationDef {
    /// LR2 keeps draw attributes on each keyframe, rather than the destination.
    #[serde(default, rename = "lr2Style")]
    pub lr2_style: Option<SkinLr2FrameStyle>,
    pub time: Option<i32>,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub w: Option<i32>,
    pub h: Option<i32>,
    pub clip_x: Option<i32>,
    pub clip_y: Option<i32>,
    pub clip_w: Option<i32>,
    pub clip_h: Option<i32>,
    #[serde(default, deserialize_with = "deserialize_skin_frame_expr_opt")]
    pub h_expr: Option<SkinFrameExpr>,
    pub acc: Option<i32>,
    pub a: Option<i32>,
    pub r: Option<i32>,
    pub g: Option<i32>,
    pub b: Option<i32>,
    pub angle: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
pub struct SkinLr2FrameStyle {
    pub blend: i32,
    pub filter: i32,
    pub center: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkinFrameExpr {
    FastSlowBreakdownHeight(i32),
}

/// A single entry in a destination `dst` array — either a plain animation frame or a
/// conditional frame that is only included when all listed option IDs are enabled.
#[derive(Debug, Clone, PartialEq)]
pub enum SkinDstEntry {
    Frame(SkinAnimationDef),
    /// `{"if": [...], "value": {...}}` or `{"if": [...], "values": [...]}`
    Conditional {
        if_ops: Vec<i32>,
        frames: Vec<SkinAnimationDef>,
    },
}

impl<'de> Deserialize<'de> for SkinDstEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = JsonValue::deserialize(deserializer)?;
        if value.get("if").is_some() {
            let if_ops = parse_skin_dst_if_ops(value.get("if").unwrap());
            let frames = if let Some(values_field) = value.get("values") {
                serde_json::from_value::<Vec<SkinAnimationDef>>(values_field.clone())
                    .unwrap_or_default()
            } else if let Some(value_field) = value.get("value") {
                serde_json::from_value::<SkinAnimationDef>(value_field.clone())
                    .ok()
                    .into_iter()
                    .collect()
            } else {
                vec![]
            };
            Ok(SkinDstEntry::Conditional { if_ops, frames })
        } else {
            serde_json::from_value(value).map(SkinDstEntry::Frame).map_err(serde::de::Error::custom)
        }
    }
}

/// `destination` 配列の1エントリ。通常の `SkinDestinationDef` か、
/// `{"if": [...], "values": [...]}` 形式の条件付きグループ。
#[derive(Debug, Clone, PartialEq)]
pub enum DestinationListEntry {
    Single(Box<SkinDestinationDef>),
    /// `{"if": [...], "values": [...]}` 形式。条件が満たされた場合のみ内部エントリを展開する。
    Conditional {
        if_ops: Vec<i32>,
        destinations: Vec<SkinDestinationDef>,
    },
}

impl<'de> Deserialize<'de> for DestinationListEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = JsonValue::deserialize(deserializer)?;
        if value.get("if").is_some() {
            let if_ops = parse_skin_dst_if_ops(value.get("if").unwrap());
            let destinations = if let Some(values_field) = value.get("values") {
                serde_json::from_value::<Vec<SkinDestinationDef>>(values_field.clone())
                    .unwrap_or_default()
            } else {
                vec![]
            };
            Ok(DestinationListEntry::Conditional { if_ops, destinations })
        } else {
            serde_json::from_value(value)
                .map(DestinationListEntry::Single)
                .map_err(serde::de::Error::custom)
        }
    }
}
