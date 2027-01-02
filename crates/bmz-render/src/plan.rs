use std::borrow::Cow;
use std::sync::Arc;

use bmz_chart::model::LongNoteMode;
#[cfg(test)]
use bmz_core::lane::KeyMode;
use bmz_core::lane::{LANE_COUNT, Lane};
use bmz_core::time::TimeUs;

use crate::scene::{AppSceneSnapshot, SelectRowKind, SelectRowSnapshot, SelectSnapshot};
use crate::skin::{
    Animation, BlendMode, NumberSlot, SkinContext, SkinDefinition, SkinDocument,
    SkinDocumentRenderExt, SkinImageManifest, SkinImageSize, SkinManifest, SkinObject,
    SkinObjectId, SkinPhase, SkinPlacement, SkinRenderContext, SkinRenderItem, SkinSource,
    SkinTextState, SkinTextureId, TextSlot, append_skin_render_item, append_skin_render_items,
    judge_image_index,
};
use crate::skin_offset::{SKIN_OFFSET_BAR_LINE, SkinOffsetValues};
use crate::snapshot::{
    DisplayBgaFrame, DisplayJudgeCounts, FastSlowJudgeCounts, NoteVisualKind, OverlaySnapshot,
    RenderSnapshot, ResultGraphSnapshot, ResultTimingPoint,
};
use crate::text::{BitmapTextStyle, TextRenderer};

const JUDGE_LINE_Y_RATIO: f32 = 0.86;
const NOTE_HEIGHT: f32 = 0.018;
/// デフォルトスキンのロングノート胴体色（半透明）。
const LONG_NOTE_BODY_COLOR: Color = Color::rgba(0.5, 0.78, 0.88, 0.5);
const CN_BODY_COLOR: Color = Color::rgba(0.45, 0.88, 0.62, 0.5);
const HCN_BODY_COLOR: Color = Color::rgba(0.95, 0.68, 0.35, 0.5);
pub const DEFAULT_NOTE_TEXTURE: TextureId = TextureId(1);
pub const DEFAULT_KEY_EVEN_NOTE_TEXTURE: TextureId = TextureId(2);
pub const DEFAULT_SCRATCH_NOTE_TEXTURE: TextureId = TextureId(3);
pub const DEFAULT_RECEPTOR_TEXTURE: TextureId = TextureId(4);
pub const DEFAULT_KEY_EVEN_RECEPTOR_TEXTURE: TextureId = TextureId(5);
pub const DEFAULT_SCRATCH_RECEPTOR_TEXTURE: TextureId = TextureId(6);
pub const DEFAULT_JUDGE_LINE_TEXTURE: TextureId = TextureId(7);
pub const DEFAULT_GAUGE_FRAME_TEXTURE: TextureId = TextureId(8);
pub const DEFAULT_GAUGE_FILL_TEXTURE: TextureId = TextureId(9);
pub const DEFAULT_COMBO_PANEL_TEXTURE: TextureId = TextureId(10);
pub const DEFAULT_COMBO_PANEL_INACTIVE_TEXTURE: TextureId = TextureId(11);
pub const DEFAULT_MINE_NOTE_TEXTURE: TextureId = TextureId(12);
/// 選曲画面の `#STAGEFILE` 背景。
pub const SELECT_STAGE_TEXTURE: TextureId = TextureId(20);
/// プレイ画面の `#BACKBMP` 背景 (BGA 下)。
pub const PLAY_BACKBMP_TEXTURE: TextureId = TextureId(21);
/// 選曲画面の `#BANNER` 画像。
pub const SELECT_BANNER_TEXTURE: TextureId = TextureId(22);
/// Play中のアニメーション `#STAGEFILE` のフレーム。runtime image IDは100のまま。
pub const PLAY_PRESENTATION_TEXTURE: TextureId = TextureId(23);
/// 譜面 BGA (静止画/動画) 用テクスチャ ID の起点。
/// beatoraja スキンは scene ごとに 10000 刻み (play=10000, select=20000, …) を使うため、
/// 20000 帯に置くと select スキン PNG をプレイ中に上書きし、リザルト復帰後も背景が壊れたままになる。
pub const CHART_BGA_TEXTURE_BASE: u32 = 50_000;

fn string_array_refs(values: &[String; 10]) -> [&str; 10] {
    std::array::from_fn(|index| values[index].as_str())
}

#[derive(Debug, Clone, PartialEq)]
pub struct DrawPlan {
    pub clear: Color,
    pub commands: Vec<DrawCommand>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageSampling {
    Nearest,
    Linear,
    BeatorajaBilinear,
}

impl From<bool> for ImageSampling {
    fn from(linear: bool) -> Self {
        if linear { Self::Linear } else { Self::Nearest }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DrawCommand {
    /// Intersect the current clip with a normalized, top-origin canvas rectangle.
    PushClip {
        rect: Rect,
    },
    PopClip,
    /// A bounded image/rectangle group composited and blurred on the GPU.
    Ambient {
        rect: Rect,
        blur: f32,
        fade_edges: bool,
        layers: Vec<DrawCommand>,
    },
    Rect {
        rect: Rect,
        color: Color,
    },
    /// A rectangle in the trailing output overlay, with a radius relative to output height.
    OverlayRect {
        rect: Rect,
        color: Color,
        radius: f32,
    },
    RectBatch {
        rects: Arc<[RectCommand]>,
        cache: Option<RectBatchCache>,
    },
    Image {
        rect: Rect,
        uv: UvRect,
        source_size: Option<SkinImageSize>,
        texture: TextureId,
        tint: Color,
        blend: BlendMode,
        sampling: ImageSampling,
    },
    RotatedImage {
        rect: Rect,
        uv: UvRect,
        source_size: Option<SkinImageSize>,
        texture: TextureId,
        tint: Color,
        blend: BlendMode,
        sampling: ImageSampling,
        angle_rad: f32,
        center: Point,
        post_scale: Point,
    },
    Text {
        blend: BlendMode,
        origin: Point,
        text: String,
        style: TextStyle,
        caret: Option<TextCaret>,
        post_scale: Point,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectBatchCache {
    pub key: RectBatchCacheKey,
    pub bounds: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RectBatchCacheKey(pub u64);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectCommand {
    pub rect: Rect,
    pub color: Color,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UvRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextureId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextCaret {
    pub byte_index: usize,
    pub color: Color,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextStyle {
    pub font_id: Option<String>,
    pub size: f32,
    pub bitmap_size: Option<f32>,
    pub color: Color,
    pub layer: TextLayer,
    pub align: TextAlign,
    pub max_width: f32,
    pub overflow: TextOverflow,
    pub wrapping: bool,
    pub outline: Option<TextOutline>,
    pub shadow: Option<TextShadow>,
    /// 文字本体のグラデーション。`color` から `gradient.color` へ変える。
    pub gradient: Option<TextGradient>,
}

/// 文字本体の線形グラデーション（BMZ 拡張）。縁取り・影・カラーグリフには掛けない。
#[derive(Debug, Clone, PartialEq)]
pub struct TextGradient {
    /// 終点側の色。始点側は `TextStyle::color`。
    pub color: Color,
    /// 向きの角度（度）。0 で上から下、正の値で反時計回りに回す（90 で左から右）。
    pub angle_deg: f32,
    /// Ordered vertical stops. An empty list keeps the original two-color path.
    pub stops: Vec<(f32, Color)>,
}

impl TextGradient {
    pub(crate) fn multiply_alpha(&mut self, alpha: f32) {
        self.color.a *= alpha;
        for (_, color) in &mut self.stops {
            color.a *= alpha;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextOutline {
    pub color: Color,
    pub width: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextShadow {
    pub color: Color,
    pub offset: Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextLayer {
    Ui,
    Skin,
    /// Text appended at the end of the plan and drawn in output coordinates.
    Overlay,
    /// Output text with a background fitted to its laid-out glyphs.
    OverlayPanel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextOverflow {
    Overflow,
    /// Preserve text height and compress only its width, matching beatoraja.
    Shrink,
    /// Shrink both axes uniformly and vertically center the result.
    ShrinkUniform,
    Truncate,
    /// Place a whole label at a segment's trailing edge. Hide it if the ink exceeds the set width.
    FitSegment(TextSegmentEnd),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextSegmentEnd {
    Left,
    Right,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl DrawPlan {
    pub fn from_scene(scene: &AppSceneSnapshot) -> Self {
        Self::from_scene_with_skin(
            scene,
            &SkinContext::default(),
            &mut crate::skin::DynamicTimerRuntime::default(),
        )
    }

    pub fn from_scene_with_skin(
        scene: &AppSceneSnapshot,
        skin: &SkinContext,
        dynamic_timers: &mut crate::skin::DynamicTimerRuntime,
    ) -> Self {
        skin.begin_frame();
        let (mut plan, overlay) = match scene {
            AppSceneSnapshot::Select(snapshot) => {
                (plan_select(snapshot, skin, dynamic_timers), &snapshot.overlay)
            }
            AppSceneSnapshot::Decide(snapshot) => {
                (plan_decide(snapshot, skin, dynamic_timers), &snapshot.overlay)
            }
            AppSceneSnapshot::Play(snapshot) => {
                (plan_play(snapshot, skin, dynamic_timers), &snapshot.overlay)
            }
            AppSceneSnapshot::Result(snapshot) => {
                (plan_result(snapshot, skin, dynamic_timers), &snapshot.overlay)
            }
        };
        let document = skin.document().filter(|document| match scene {
            AppSceneSnapshot::Select(_) => document.skin_type == 5,
            AppSceneSnapshot::Decide(_) => document.skin_type == 6,
            AppSceneSnapshot::Play(_) => false,
            AppSceneSnapshot::Result(_) => matches!(document.skin_type, 7 | 15),
        });
        let battle = document.and_then(|document| document.bmz_local_battle);
        if battle.is_none_or(|def| def.builtin) {
            local_battle::push_panel(
                &mut plan.commands,
                scene,
                matches!(scene, AppSceneSnapshot::Result(snapshot)
                    if full_local_battle_result(snapshot, document)),
            );
        }
        let mut message_top = 0.015;
        if let AppSceneSnapshot::Select(snapshot) = scene
            && document.and_then(|document| document.bmz_exit_hold).is_none_or(|def| def.builtin)
            && snapshot.exit_hold.progress() > 0.0
        {
            push_exit_hold_indicator(&mut plan.commands, snapshot.exit_hold.progress());
            message_top = 0.088;
        }
        let message = match scene {
            AppSceneSnapshot::Play(snapshot) => {
                // A Lua callback that read #TEXT this frame counts as handling it.
                let chart_text = if snapshot.chart_text_overlay
                    && !snapshot.chart_text.is_empty()
                    && !skin.shows_chart_text()
                {
                    snapshot.chart_text.as_ref()
                } else {
                    ""
                };
                let notice = snapshot.overlay.play_notice.as_str();
                match (chart_text.is_empty(), notice.is_empty()) {
                    (true, _) => Cow::Borrowed(notice),
                    (false, true) => Cow::Borrowed(chart_text),
                    (false, false) => Cow::Owned(format!("{chart_text}\n{notice}")),
                }
            }
            _ if document
                .filter(|document| !document.lr2)
                .and_then(|document| document.bmz_system_message)
                .is_none_or(|def| def.builtin) =>
            {
                Cow::Borrowed(overlay.system_message.as_str())
            }
            _ => Cow::Borrowed(""),
        };
        // The room lines are drawn whatever the skin does with the system message, and the
        // messages move below them.
        for line in &overlay.arena_lines {
            push_output_text(
                &mut plan.commands,
                line.as_str(),
                Point { x: 0.015, y: message_top },
                ARENA_LINE_TEXT,
            );
            message_top += ARENA_LINE_HEIGHT;
        }
        push_scene_overlays(&mut plan.commands, overlay, message_top, message);
        plan
    }
}

impl Color {
    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn to_wgpu(self) -> wgpu::Color {
        wgpu::Color { r: self.r as f64, g: self.g as f64, b: self.b as f64, a: self.a as f64 }
    }
}

const SYSTEM_MESSAGE_TEXT: TextStyle = TextStyle {
    font_id: None,
    size: 22.0 / 1080.0,
    bitmap_size: None,
    color: Color::rgb(1.0, 1.0, 1.0),
    layer: TextLayer::OverlayPanel,
    align: TextAlign::Left,
    max_width: 0.8,
    overflow: TextOverflow::Overflow,
    wrapping: true,
    outline: Some(TextOutline { color: Color::rgb(0.0, 0.0, 0.0), width: 1.5 / 1080.0 }),
    shadow: None,
    gradient: None,
};

const ARENA_LINE_HEIGHT: f32 = 30.0 / 1080.0;

/// One line each: a wrapped one would run into the next.
const ARENA_LINE_TEXT: TextStyle =
    TextStyle { max_width: 1.0, wrapping: false, ..SYSTEM_MESSAGE_TEXT };

fn push_scene_overlays(
    commands: &mut Vec<DrawCommand>,
    overlay: &OverlaySnapshot,
    message_top: f32,
    message: Cow<'_, str>,
) {
    const RIGHT_TEXT: TextStyle = TextStyle {
        size: 14.0 / 1080.0,
        color: Color::rgba(0.9, 0.9, 0.9, 0.65),
        layer: TextLayer::Overlay,
        align: TextAlign::Right,
        max_width: 1.0,
        wrapping: false,
        outline: None,
        shadow: Some(TextShadow {
            color: Color::rgba(0.0, 0.0, 0.0, 0.55),
            offset: Point { x: 1.0 / 1080.0, y: 1.0 / 1080.0 },
        }),
        ..SYSTEM_MESSAGE_TEXT
    };
    push_output_text(commands, message, Point { x: 0.015, y: message_top }, SYSTEM_MESSAGE_TEXT);
    push_output_text(
        commands,
        overlay.fps_text.as_str(),
        Point { x: -0.015, y: 0.015 },
        RIGHT_TEXT,
    );
    push_output_text(commands, overlay.text.as_str(), Point { x: -0.015, y: 0.975 }, RIGHT_TEXT);
}

fn push_output_text(
    commands: &mut Vec<DrawCommand>,
    text: impl Into<String>,
    origin: Point,
    style: TextStyle,
) {
    let text = text.into();
    if !text.is_empty() {
        commands.push(DrawCommand::Text {
            blend: BlendMode::Normal,
            origin,
            text,
            caret: None,
            post_scale: Point { x: 1.0, y: 1.0 },
            style,
        });
    }
}

fn push_exit_hold_indicator(commands: &mut Vec<DrawCommand>, progress: f32) {
    let progress = progress.clamp(0.0, 1.0);
    if progress <= 0.0 {
        return;
    }
    const PANEL: Rect = Rect { x: 0.008, y: 0.012, width: 0.18, height: 0.064 };
    const ACCENT_WIDTH: f32 = 0.003;
    const LABEL_TOP: f32 = 0.010;
    const TRACK_INSET_X: f32 = 0.012;
    const TRACK_TOP: f32 = 0.044;
    const TRACK_HEIGHT: f32 = 0.008;
    // 押し始めの一瞬だけ出て消える場合にちらつかないよう、序盤でフェードインする。
    const FADE_IN_PROGRESS: f32 = 0.08;
    const FILL_START: Color = Color::rgb(0.96, 0.66, 0.28);
    const FILL_END: Color = Color::rgb(0.96, 0.30, 0.28);

    let alpha = (progress / FADE_IN_PROGRESS).min(1.0);
    let fill = Color::rgba(
        FILL_START.r + (FILL_END.r - FILL_START.r) * progress,
        FILL_START.g + (FILL_END.g - FILL_START.g) * progress,
        FILL_START.b + (FILL_END.b - FILL_START.b) * progress,
        alpha,
    );
    commands.push(DrawCommand::OverlayRect {
        rect: PANEL,
        color: Color::rgba(0.04, 0.05, 0.07, 0.84 * alpha),
        radius: 6.0 / 1080.0,
    });
    commands.push(DrawCommand::OverlayRect {
        rect: Rect {
            x: PANEL.x + ACCENT_WIDTH,
            y: PANEL.y + 0.008,
            width: ACCENT_WIDTH,
            height: PANEL.height - 0.016,
        },
        color: fill,
        radius: 0.0,
    });
    push_output_text(
        commands,
        "HOLD ESC TO EXIT",
        Point { x: PANEL.x + ACCENT_WIDTH, y: PANEL.y + LABEL_TOP },
        TextStyle {
            color: Color::rgba(1.0, 1.0, 1.0, alpha),
            layer: TextLayer::Overlay,
            align: TextAlign::Center,
            max_width: PANEL.width - ACCENT_WIDTH,
            overflow: TextOverflow::ShrinkUniform,
            wrapping: false,
            outline: SYSTEM_MESSAGE_TEXT.outline.map(|outline| TextOutline {
                color: Color { a: alpha, ..outline.color },
                ..outline
            }),
            ..SYSTEM_MESSAGE_TEXT
        },
    );
    let track = Rect {
        x: PANEL.x + ACCENT_WIDTH + TRACK_INSET_X,
        y: PANEL.y + TRACK_TOP,
        width: PANEL.width - ACCENT_WIDTH - TRACK_INSET_X * 2.0,
        height: TRACK_HEIGHT,
    };
    commands.push(DrawCommand::OverlayRect {
        rect: track,
        color: Color::rgba(1.0, 1.0, 1.0, 0.14 * alpha),
        radius: 0.0,
    });
    commands.push(DrawCommand::OverlayRect {
        rect: Rect { width: track.width * progress, ..track },
        color: fill,
        radius: 0.0,
    });
}

fn advance_skin_dynamic_timers(
    skin: &SkinContext,
    runtime: &mut crate::skin::DynamicTimerRuntime,
    state: &mut crate::skin::SkinDrawState,
    now_ms: i32,
) {
    if let Some(document) = skin.document() {
        runtime.advance(document, state, now_ms);
    }
}

fn push_fullscreen_image(commands: &mut Vec<DrawCommand>, texture: TextureId) {
    commands.push(DrawCommand::Image {
        rect: Rect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
        uv: UvRect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
        source_size: None,
        texture,
        tint: Color::rgb(1.0, 1.0, 1.0),
        blend: BlendMode::Normal,
        sampling: ImageSampling::Linear,
    });
}

/// デフォルトスキン (skin document 無し) 向けの全画面 BGA 描画。
fn push_fallback_bga_background(commands: &mut Vec<DrawCommand>, snapshot: &RenderSnapshot) {
    if !snapshot.has_bga || !snapshot.bga_enabled || snapshot.bga_stretch == 8 {
        return;
    }
    if let Some(poor) = snapshot.bga_poor {
        push_bga_fullscreen(commands, poor, snapshot.bga_stretch, BlendMode::Normal);
    } else if let Some(base) = snapshot.bga_base {
        push_bga_fullscreen(commands, base, snapshot.bga_stretch, BlendMode::Normal);
    }
    if snapshot.bga_poor.is_none() {
        // Layer / Layer2 は黒クロマキー (beatoraja の layer.frag 相当) で
        // Base の上に重ねる。ただし動画 BGA Layer は beatoraja でも `ffmpeg.frag`
        // を使ってクロマキーを適用しないため、is_video のときは Normal を選ぶ。
        if let Some(layer) = snapshot.bga_layer {
            push_bga_fullscreen(commands, layer, snapshot.bga_stretch, bga_layer_blend(layer));
        }
        if let Some(layer2) = snapshot.bga_layer2 {
            push_bga_fullscreen(commands, layer2, snapshot.bga_stretch, bga_layer_blend(layer2));
        }
    }
}

fn bga_layer_blend(frame: DisplayBgaFrame) -> BlendMode {
    if frame.is_video { BlendMode::Normal } else { BlendMode::LayerMask }
}

fn skin_bga_frame_from_display(frame: DisplayBgaFrame) -> crate::skin::SkinBgaFrame {
    crate::skin::SkinBgaFrame {
        texture: SkinTextureId(frame.texture_id),
        source_size: crate::skin::SkinImageSize { width: frame.width, height: frame.height },
        tint_r: frame.tint_r,
        tint_g: frame.tint_g,
        tint_b: frame.tint_b,
        tint_a: frame.tint_a,
        is_video: frame.is_video,
    }
}

fn push_bga_fullscreen(
    commands: &mut Vec<DrawCommand>,
    frame: DisplayBgaFrame,
    stretch: i32,
    blend: BlendMode,
) {
    let (rect, uv) = bga_fullscreen_geometry(frame.width, frame.height, stretch);
    commands.push(DrawCommand::Image {
        rect,
        uv,
        source_size: Some(SkinImageSize { width: frame.width, height: frame.height }),
        texture: TextureId(frame.texture_id),
        tint: Color::rgba(frame.tint_r, frame.tint_g, frame.tint_b, frame.tint_a),
        blend,
        sampling: ImageSampling::Linear,
    });
}

/// beatoraja BGA stretch 0/1 の簡易版 (全画面 rect = 1x1 正規化座標)。
fn bga_fullscreen_geometry(source_w: f32, source_h: f32, stretch: i32) -> (Rect, UvRect) {
    let source_w = source_w.max(1.0);
    let source_h = source_h.max(1.0);
    let source_aspect = source_w / source_h;

    if stretch == 1 {
        // 縦横比を保って画面内に収める。
        if source_aspect >= 1.0 {
            let height = 1.0 / source_aspect;
            return (
                Rect { x: 0.0, y: (1.0 - height) * 0.5, width: 1.0, height },
                UvRect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
            );
        }
        let width = source_aspect;
        return (
            Rect { x: (1.0 - width) * 0.5, y: 0.0, width, height: 1.0 },
            UvRect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
        );
    }

    // stretch 0: 画面全体を覆う (center crop)。
    if source_aspect >= 1.0 {
        let uv_width = 1.0 / source_aspect;
        return (
            Rect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
            UvRect { x: (1.0 - uv_width) * 0.5, y: 0.0, width: uv_width, height: 1.0 },
        );
    }
    let uv_height = source_aspect;
    (
        Rect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
        UvRect { x: 0.0, y: (1.0 - uv_height) * 0.5, width: 1.0, height: uv_height },
    )
}

fn push_select_banner_image(commands: &mut Vec<DrawCommand>) {
    commands.push(DrawCommand::Image {
        rect: Rect { x: 0.72, y: 0.16, width: 0.26, height: 0.065 },
        uv: UvRect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
        source_size: None,
        texture: SELECT_BANNER_TEXTURE,
        tint: Color::rgb(1.0, 1.0, 1.0),
        blend: BlendMode::Normal,
        sampling: ImageSampling::Linear,
    });
}

mod decide;
mod local_battle;

/// A full comparison replaces the skin. Its invisible buttons must not
/// remain interactive. Other panels (e.g. IR) still belong to the skin.
pub(crate) fn full_local_battle_result(
    snapshot: &crate::scene::ResultSnapshot,
    document: Option<&SkinDocument>,
) -> bool {
    snapshot.result_panel == 0
        && snapshot.battle_opponent.as_ref().is_some_and(|opponent| opponent.local.is_some())
        && document.is_none_or(|skin| {
            skin.bmz_local_battle.is_some_and(|def| def.builtin && def.full_result)
        })
}
mod play;
#[path = "plan/play_helpers/format.rs"]
mod play_helper_format;
#[path = "plan/play_helpers/geometry.rs"]
mod play_helper_geometry;
#[path = "plan/play_helpers/overlay.rs"]
mod play_helper_overlay;
#[path = "plan/play_helpers/skin.rs"]
mod play_helper_skin;
mod result;
mod select;

use decide::*;
use play::*;
use play_helper_format::*;
use play_helper_geometry::*;
use play_helper_overlay::*;
use play_helper_skin::*;
use result::*;
use select::*;

pub use result::result_skin_draw_state;
pub use result::result_skin_draw_state_for_document;
pub use select::{skin_difficulty_code, skin_level_number};

#[cfg(test)]
#[path = "plan/tests.rs"]
mod tests;
