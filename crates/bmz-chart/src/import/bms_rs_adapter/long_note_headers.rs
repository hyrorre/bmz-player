//! bms-rs がまだ解釈しない種別付き LNOBJ と HLN ヘッダの前処理。
//! RANDOM 解決後のテキストを使い、元ファイルのハッシュは変更しない。
use crate::model::LongNoteMode;

/// `#LNMODE` の値を beatoraja / LR2orajaED-rian と同じく trim 後の整数として読む
/// (`Integer.parseInt` 相当で、先頭の `+` と 0 埋めを受け付ける)。
/// BMZ は 1〜4 を有効とし、0・負数・範囲外・小数・余分なトークンは無効とする。
pub(super) fn parse_lnmode(value: &str) -> Option<LongNoteMode> {
    match value.trim().parse::<i32>().ok()? {
        1 => Some(LongNoteMode::Ln),
        2 => Some(LongNoteMode::Cn),
        3 => Some(LongNoteMode::Hcn),
        4 => Some(LongNoteMode::Hln),
        _ => None,
    }
}

pub(super) fn preprocess(text: &str) -> (String, bool) {
    let mut parsed = String::with_capacity(text.len());
    let mut hln_mode = false;
    for line in text.lines() {
        let header = line.trim_start().strip_prefix('#').map(str::trim_start);
        let (name, value) = header
            .map(|body| body.split_once(char::is_whitespace).unwrap_or((body, "")))
            .unwrap_or(("", ""));
        if ["CNOBJ", "HCNOBJ", "HLNOBJ"].iter().any(|command| name.eq_ignore_ascii_case(command)) {
            parsed.push('\n');
        } else if name.eq_ignore_ascii_case("LNMODE")
            && let Some(mode) = parse_lnmode(value)
        {
            // 有効値は bms-rs が同じ値を読むよう正規化する。無効値は後勝ちを変えないよう
            // そのまま渡す。HLN は bms-rs が未対応のため LN として渡す。
            hln_mode = mode == LongNoteMode::Hln;
            parsed.push_str(match mode {
                LongNoteMode::Ln | LongNoteMode::Hln => "#LNMODE 1\n",
                LongNoteMode::Cn => "#LNMODE 2\n",
                LongNoteMode::Hcn => "#LNMODE 3\n",
            });
        } else {
            parsed.push_str(line);
            parsed.push('\n');
        }
    }
    (parsed, hln_mode)
}
