use super::*;

/// ノーツ / 小節線 / ロングノートのスクロール計算に使う時刻。
/// playstart 中は beatoraja と同く 0 扱いにする。
pub(super) fn scroll_render_time(render_now: TimeUs) -> TimeUs {
    TimeUs(render_now.0.max(0))
}

/// BPM 変化と STOP に追従した tick ベースのスクロール計算ヘルパ。
///
/// beatoraja の LaneRenderer と同じく 4 拍ぶんの tick 幅を基準にし、現在カーソル
/// tick との差分でノートの y を出す。これにより BPM が上がれば見かけのスクロール
/// 速度も上がり、STOP 中はカーソル tick が停止する。
pub(super) struct ScrollContext<'a> {
    pub(super) chart: &'a PlayableChart,
    pub(super) timing_map: &'a TimingMap,
    pub(super) render_time: TimeUs,
    pub(super) hispeed: f32,
    pub(super) visible_lane_fraction: f32,
    pub(super) lookahead_ticks: f64,
    /// SCROLL イベント (tick 昇順)。`(tick, factor)`。
    /// 区間ごとに factor を掛けて scroll 位置を畳む。空なら factor 1.0 固定。
    pub(super) scroll_integral: &'a ScrollIntegralCache,
    pub(super) reflection_tick: Option<f64>,
    /// 現在時刻の SPEED 値。beatoraja の LaneRenderer と同じく、ノーツ位置ではなく
    /// 描画時刻で求めた値をレーン全体へ一律に掛ける。
    pub(super) speed: f64,
}

impl<'a> ScrollContext<'a> {
    pub(super) fn tick_at_time(&self, time: TimeUs) -> f64 {
        scroll_tick_at_time(self.chart, self.timing_map, time)
    }

    pub(super) fn visibility_start(&self, render_now: TimeUs) -> TimeUs {
        if self.reflection_tick.is_some() { TimeUs(0) } else { render_now }
    }

    pub(super) fn simple_tick_upper_bound(&self, cursor_tick: f64) -> Option<f64> {
        if !self.speed.is_finite()
            || self.speed <= 0.0
            || !self.hispeed.is_finite()
            || self.hispeed <= 0.0
        {
            return None;
        }
        let hispeed = self.hispeed as f64;
        let visible = self.visible_lane_fraction.max(f32::EPSILON) as f64;
        // progress_from_delta rounds to f32 before multiplying by HS. Keep a
        // conservative margin so a note rounded onto the upper edge survives.
        let distance = self.lookahead_ticks * visible / (hispeed * self.speed)
            * (1.0 + 4.0 * f64::from(f32::EPSILON));
        if self.reflection_tick.is_none() {
            self.scroll_integral.tick_after_distance(cursor_tick, distance)
        } else {
            let origin = self.cursor_scroll_position(cursor_tick);
            let target = origin + distance + origin.abs() * (4.0 * f64::EPSILON);
            self.scroll_integral.tick_at_position(target)
        }
    }

    fn cursor_scroll_position(&self, cursor_tick: f64) -> f64 {
        let position = self.scroll_integral.primitive(cursor_tick);
        self.reflection_tick.map_or(position, |tick| {
            let anchor = self.scroll_integral.primitive(tick);
            anchor - (position - anchor)
        })
    }

    /// ノートの正規化進捗（0.0=判定ライン, 1.0=画面上端）。判定ラインより手前 (delta<0)
    /// と画面上端より奥のノートは `None`。SCROLL を区間積分し、SPEED を一律に掛ける。
    pub(super) fn visible_y_at_time(&self, time: TimeUs, cursor_tick: f64) -> Option<f32> {
        self.visible_y_at_tick(self.tick_at_time(time), time, cursor_tick)
    }

    pub(super) fn visible_y_at_tick(
        &self,
        tick: f64,
        time: TimeUs,
        cursor_tick: f64,
    ) -> Option<f32> {
        let delta = self.object_delta(tick, time, cursor_tick);
        if delta < 0.0 {
            return None;
        }
        let progress = self.progress_from_delta(delta);
        (0.0..=1.0).contains(&progress).then_some(progress)
    }

    /// ロングノートやフリーゾーンの端点は画面外にもなるのでクランプしない。
    pub(super) fn endpoint_progress(
        &self,
        tick: ChartTick,
        sub_tick: u32,
        time: TimeUs,
        cursor_tick: f64,
    ) -> f32 {
        let delta = self.object_delta(
            bmz_chart::timing::fractional_tick(tick, sub_tick),
            time,
            cursor_tick,
        );
        self.progress_from_delta(delta)
    }

    fn object_delta(&self, tick: f64, time: TimeUs, cursor_tick: f64) -> f64 {
        // µsへの丸めでカーソルがわずかに先行しても、到達時刻のノーツは判定線に残す。
        // 同じµsにある後続の譜面位置や、負BPMによる折り返しの距離は保持する。
        if time == self.render_time && tick < cursor_tick && self.reflection_tick.is_none() {
            return 0.0;
        }
        self.scroll_delta(cursor_tick, tick)
    }

    pub(super) fn progress_from_delta(&self, delta: f64) -> f32 {
        let visible = self.visible_lane_fraction.max(f32::EPSILON) as f64;
        (delta * self.speed / (self.lookahead_ticks * visible)) as f32 * self.hispeed
    }

    /// `from..to` の tick 区間にわたって SCROLL の factor を畳み込んだ「見かけの距離」を
    /// 返す。factor が負だと delta も負になり、visible_y_at_tick は `None` に倒れる
    /// (= 逆スクロール時は画面外として描画対象外)。SPEED は `progress_from_delta` で一律に掛ける。
    pub(super) fn scroll_delta(&self, from_tick: f64, to_tick: f64) -> f64 {
        if self.reflection_tick.is_some() {
            self.scroll_integral.primitive(to_tick) - self.cursor_scroll_position(from_tick)
        } else {
            self.scroll_integral.delta(from_tick, to_tick)
        }
    }
}

pub(super) fn visible_lane_notes(
    notes: &[NoteEvent],
    lower_time: Option<TimeUs>,
    lower_index: Option<usize>,
    upper_tick: Option<f64>,
) -> &[NoteEvent] {
    let time_start =
        lower_time.map_or(0, |lower_time| notes.partition_point(|note| note.time < lower_time));
    let start = lower_index.map_or(time_start, |lower_index| time_start.min(lower_index));
    let end = upper_tick.map_or(notes.len(), |upper_tick| {
        let end = notes.partition_point(|note| (note.tick.0 as f64) <= upper_tick);
        // Lane arrangements can reorder notes with the same microsecond. Keep the
        // boundary group so the exact position check can see every note in it.
        match &notes[end..] {
            [first, second, ..] if first.time == second.time => {
                end + notes[end..].partition_point(|note| note.time == first.time)
            }
            _ => end,
        }
    });
    &notes[start.min(end)..end]
}

/// Simple scroll では tick と画面上の順序が一致するため、二分探索で可視範囲へ
/// 絞れる。SCROLL・SPEED が有限の正数なら積分の逆変換でも絞り込める。
/// 上限が求まらないときも、beatorajaと同様に通過済みの線は除外する。
/// 負BPMの折り返しでは呼び出し元が時刻の下限を原点に戻す。
pub(super) fn visible_bar_lines(
    bar_lines: &[BarLine],
    lower_time: TimeUs,
    upper_tick: Option<f64>,
) -> &[BarLine] {
    let start = bar_lines.partition_point(|bar| bar.time < lower_time);
    let end = upper_tick.map_or(bar_lines.len(), |upper| {
        bar_lines.partition_point(|bar| bar.scroll_tick() <= upper)
    });
    &bar_lines[start.min(end)..end]
}

pub(super) fn visible_timing_events(
    events: &[bmz_chart::model::TimingEvent],
    lower_time: TimeUs,
    tick_range: Option<(f64, f64)>,
) -> &[bmz_chart::model::TimingEvent] {
    let Some((lower_tick, upper_tick)) = tick_range else {
        return events;
    };
    let start_by_time = events.partition_point(|event| event.time < lower_time);
    let start_by_tick = events.partition_point(|event| (event.tick.0 as f64) < lower_tick);
    let start = start_by_time.min(start_by_tick);
    let end = events.partition_point(|event| (event.tick.0 as f64) <= upper_tick);
    &events[start.min(end)..end]
}

pub(super) fn visible_long_notes<'a>(
    long_notes: &'a [bmz_chart::model::LongNotePair],
    index: &'a [LongNoteIndexEntry],
    lower_time: TimeUs,
    tick_upper_bound: Option<f64>,
) -> impl Iterator<Item = (usize, &'a bmz_chart::model::LongNotePair)> + 'a {
    let (range, sorted) = if let Some(upper_tick) = tick_upper_bound {
        debug_assert_eq!(long_notes.len(), index.len());
        // prefix max は単調なので、この位置より前の LN はすべて終端が判定線より前。
        let start = index.partition_point(|entry| entry.prefix_max_end_time < lower_time);
        let end = index.partition_point(|entry| {
            (long_notes[entry.pair_index].start_tick.0 as f64) <= upper_tick
        });
        (start.min(end)..end, Some(index))
    } else {
        (0..long_notes.len(), None)
    };
    range.map(move |i| {
        let pair_index = sorted.map_or(i, |entries| entries[i].pair_index);
        (pair_index, &long_notes[pair_index])
    })
}

/// `1..=end_second` のうち、単純スクロール画面に入り得る秒線を返す。
/// tick は時間に対して単調非減少なので、STOP があっても二分探索できる。
pub(super) fn visible_time_line_seconds(
    chart: &PlayableChart,
    timing_map: &TimingMap,
    end_second: i64,
    render_now: TimeUs,
    simple_tick_upper_bound: Option<f64>,
) -> Range<i64> {
    if end_second < 1 {
        return 1..1;
    }
    let Some(upper_tick) = simple_tick_upper_bound else {
        // SCROLL は負値を含み得るため、過去の秒線が再度画面に入る。SPEED が 0 以下の
        // ときも同様。この経路は単調性を仮定せず、従来どおり全候補を評価する。
        return 1..end_second.saturating_add(1);
    };
    let start = ((render_now.0.max(0).saturating_add(999_999)) / 1_000_000).clamp(1, end_second);
    let end = {
        let mut low = start;
        let mut high = end_second.saturating_add(1);
        while low < high {
            let middle = low + (high - low) / 2;
            let time = TimeUs(middle.saturating_mul(1_000_000));
            if scroll_tick_at_time(chart, timing_map, time) <= upper_tick {
                low = middle.saturating_add(1);
            } else {
                high = middle;
            }
        }
        low.saturating_sub(1)
    };
    start..end.saturating_add(1)
}

/// `segments` を階段関数として `from..to` の区間積分を返す。factor は次のイベントまで
/// 一定。`from > to` の場合は対称に負値を返す。
#[cfg(test)]
pub(super) fn accumulate_scroll(segments: &[(f64, f64)], from_tick: f64, to_tick: f64) -> f64 {
    if (from_tick - to_tick).abs() < f64::EPSILON {
        return 0.0;
    }
    let (lo, hi, sign) =
        if from_tick <= to_tick { (from_tick, to_tick, 1.0) } else { (to_tick, from_tick, -1.0) };
    let mut acc = 0.0;
    let mut prev = lo;
    let mut factor = factor_before(segments, lo);
    for &(tick, next_factor) in segments {
        if tick <= lo {
            continue;
        }
        if tick >= hi {
            break;
        }
        acc += (tick - prev) * factor;
        prev = tick;
        factor = next_factor;
    }
    acc += (hi - prev) * factor;
    acc * sign
}

/// 緑数字・HS 計算用の現在のスクロール倍率 (SCROLL × 実効 SPEED)。
pub(crate) fn current_scroll_multiplier(
    chart: &PlayableChart,
    timing_map: &TimingMap,
    render_now: TimeUs,
    constant_enabled: bool,
) -> f32 {
    let position = ScrollPosition::new(chart, timing_map, render_now, constant_enabled);
    (scroll_factor_at(chart, position.tick) * position.speed) as f32
}

/// 指定tickで有効なSCROLL倍率。イベント前は1.0。
pub(crate) fn scroll_factor_at(chart: &PlayableChart, tick: f64) -> f64 {
    let scroll_index = chart.scroll_events.partition_point(|event| event.tick.0 as f64 <= tick);
    scroll_index.checked_sub(1).map_or(1.0, |index| chart.scroll_events[index].factor)
}

/// `current_scroll_multiplier` をセッションの譜面と CONSTANT 状態で求める。
pub(crate) fn current_scroll_multiplier_for_session(
    session: &GameSession,
    render_now: TimeUs,
) -> f32 {
    current_scroll_multiplier(
        &session.chart,
        &session.timing_map,
        render_now,
        session.constant_enabled,
    )
}

/// 先頭余白は時刻をµs、イベント位置を整数tickだけ移動する。最初のBPM変化・
/// STOPまでは、元の小節線を原点にして余白の端数を拍位置に混ぜない。
/// カーソルも、秒線やリプレイ入力など時刻だけを持つ要素も同じ座標系に置く。
fn scroll_tick_at_time(chart: &PlayableChart, timing: &TimingMap, time: TimeUs) -> f64 {
    let margin = chart.metadata.start_note_margin;
    // CONSTANT は先頭余白も含めた実時刻から全ノーツを再配置済み。
    // 入力時刻の補正用に余白を残し、描画では整数 tick への丸めを適用しない。
    if chart.metadata.retimed_to_constant_bpm
        || margin.0 <= 0
        || time >= timing.segments[0].end_time
    {
        return timing.time_to_tick_f64(time);
    }
    let origin = chart.bar_lines.get(1).filter(|bar| bar.time == margin).map_or_else(
        || bmz_chart::start_margin::margin_ticks_for(margin.0, chart.metadata.initial_bpm) as f64,
        BarLine::scroll_tick,
    );
    if time < margin {
        origin * time.0.max(0) as f64 / margin.0 as f64
    } else {
        origin + timing.time_to_tick_f64(TimeUs(time.0 - margin.0))
    }
}

/// 緑数字とノーツの投影で同じカーソルと SPEED を使う。SCROLL や負 BPM の
/// 折り返しを適用する前の譜面位置なので、逆スクロール中も拍は進む。
#[derive(Clone, Copy)]
pub(super) struct ScrollPosition {
    pub(super) lane_now: TimeUs,
    pub(super) tick: f64,
    pub(super) speed: f64,
}

impl ScrollPosition {
    pub(super) fn new(
        chart: &PlayableChart,
        timing: &TimingMap,
        lane_now: TimeUs,
        constant_enabled: bool,
    ) -> Self {
        let time = scroll_render_time(lane_now);
        let tick = scroll_tick_at_time(chart, timing, time);
        let speed = speed_at(&chart.speed_events, time, tick, constant_enabled);
        Self { lane_now, tick, speed }
    }

    pub(super) fn multiplier(self, scroll_integral: &ScrollIntegralCache) -> f32 {
        (scroll_integral.factor_at(self.tick) * self.speed) as f32
    }
}

#[cfg(test)]
pub(super) fn factor_before(segments: &[(f64, f64)], tick: f64) -> f64 {
    segments
        .partition_point(|(event_tick, _)| *event_tick <= tick)
        .checked_sub(1)
        .map_or(1.0, |index| segments[index].1)
}

pub(super) fn speed_at(
    events: &[SpeedEvent],
    time: TimeUs,
    tick: f64,
    constant_enabled: bool,
) -> f64 {
    speed_from_delta(events, time, constant_enabled, |prev| tick - prev.scroll_tick())
}

pub(crate) fn speed_at_note(
    events: &[SpeedEvent],
    time: TimeUs,
    tick: ChartTick,
    sub_tick: u32,
    constant_enabled: bool,
) -> f64 {
    speed_from_delta(events, time, constant_enabled, |prev| tick_delta(prev, tick, sub_tick))
}

// MAINは実効BPMが等しいノーツをまとめる。絶対位置を先にf64にすると同じ分割でも
// 小節によって差が生じるため、差分をインポート時の整数精度で求める。
fn tick_delta(from: &SpeedEvent, tick: ChartTick, sub_tick: u32) -> f64 {
    let scale = i128::from(bmz_chart::timing::IMPORT_TICK_SCALE);
    let delta = (i128::from(tick.0) - i128::from(from.tick.0)) * scale + i128::from(sub_tick)
        - i128::from(from.sub_tick);
    delta as f64 / scale as f64
}

/// beatoraja 0.9.0 LaneRenderer.getCurrentSpeed は時刻で前後の指定を選び、
/// その間の拍位置で補間する。先頭の指定は曲の冒頭から有効。同時刻は最後の指定を使う。
fn speed_from_delta(
    events: &[SpeedEvent],
    time: TimeUs,
    constant_enabled: bool,
    elapsed: impl FnOnce(&SpeedEvent) -> f64,
) -> f64 {
    if constant_enabled || events.is_empty() {
        return 1.0;
    }
    let next = events.partition_point(|event| event.time <= time);
    let Some(prev) = events[..next].last() else {
        return events[0].factor;
    };
    let Some(next) = events.get(next) else {
        return prev.factor;
    };
    let span = tick_delta(prev, next.tick, next.sub_tick);
    if span <= 0.0 {
        return next.factor;
    }
    // At the exact event time, rounding the chart position to µs must not
    // nudge the cursor into the next interval.
    if time == prev.time {
        return prev.factor;
    }
    let ratio = (elapsed(prev) / span).clamp(0.0, 1.0);
    prev.factor + (next.factor - prev.factor) * ratio
}
