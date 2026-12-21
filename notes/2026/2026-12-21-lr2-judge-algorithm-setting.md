# 主ルールがLR2のときのJUDGE ALGO

2026-12-21 に hyrorre/bmz-player の issue #328 に対応した。主ルールがLR2のとき、`JUDGE ALGO` の設定は判定に使われない。

## 調査

- LR2の押下判定は `RuleJudge::Legacy` の `press_candidate` を通る。`core.algorithm` を読むのは `standard.rs` だけで、`legacy/` は参照しない。
- 実効ルールは常に `profile.play.rule_mode` で、譜面ごとのルール選択はない。`additional_rules` は比較用の副セッションだけに使い、LR2は含まれない。
- そのため、非適用の条件は `rule_mode == Lr2` だけにした。beatoraja / LR2oraja / DX は従来どおり。
- `judge.judge_algorithm` を変更できる経路は、選曲の設定フォルダ、DETAIL OPTIONS 703、スキンイベント 340、BMZ メニューの4つ。

## 変更

- `SettingsEntryId::availability` を追加し、`adjust_settings_value` の冒頭で非適用の設定を拒否する。表示・保存・復元は保存値のままで、値は書き換えない。
- 選曲の設定フォルダでは、行を隠さず灰色（未所持譜面と同じバー）で表示し、説明欄に理由、ジャンル欄に `[非適用]` を出す。決定しても編集は始まらない。
- DETAIL OPTIONS 703 は、LR2の間は editable=false / effective=false で、値は保存値を表示する。
- スキンイベント 340 はLR2の間 no-op。ref 340 は保存値を返す（3状態の画像indexに「無効」がないため）。
- BMZ メニューの判定アルゴリズムは、LR2の間は操作不可にして理由を表示する。
- DETAIL OPTIONS の行キャッシュのキーに各行の適用可否（`availability_signature`）を含めた。主ルールだけ変えて再び開いても、703 の editable と理由が古いまま残らない。

## 判断

DETAIL OPTIONS の他の非適用項目（GAS下限など）は次回用に編集できる。703 だけはLR2で編集不可にした。issue への回答（灰色・操作不可）に合わせ、遮断を registry の1か所に置いたため。

仕様は [settings.md](../../docs/settings.md)、[rule.md](../../docs/rule.md)、[skin.md](../../docs/skin.md)、[select-detail-options.md](../../docs/select-detail-options.md) に反映した。

## 未確認

default スキンと LR2スキンでの実機確認は未実施。リプレイ再生・G-BATTLE・リザルトの 340 表示と、リプレイ・IRへの記録は変更していない。
