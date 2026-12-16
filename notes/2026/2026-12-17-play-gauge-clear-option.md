# Playのゲージクリア条件とPeacefulPlayの表示

[Issue #280](https://github.com/hyrorre/bmz-player/issues/280) の再現に PeacefulPlay 1.3.1 と合成譜面を使った。
修正前の `d5348f59a` では、9KEYS 版と 7 to 9 版のどちらも、ゲージが満タンになっても
`CLEAR/FAILED` のパネルに FAILED 色が残った。
合成 CHP を使った 9KEYS 版では、クリア条件を満たした曲の終了時に 1P が負け、2P が勝ちのモーションになった。
満タンでも `1P FEVER WIN` に `1P LOSE` が重なった。

PeacefulPlay はパネル色の Lua 条件と CHP の描画先の `op` で
`OPTION_1P_BORDER_OR_MORE`（`1240`）を使う。
BMZ はこの ID を、スキンの設定で有効になるオプションとして評価していた。
beatoraja の実装に合わせ、Play 中の現在のゲージが0より大きく、
そのゲージのクリアボーダー以上なら `1240` が成立するようにした。
[Playのゲージクリア条件](../../docs/skin.md#playのゲージクリア条件)

## 検証

- 回帰テストは修正前に2件とも失敗した。修正後は Windows の `bmz-render` 全テストで
  1,172件成功し、40件は既定で除外された。
- 両スキンの Lua を Auto と Compat で読み込み、残量0、ボーダー0で正の残量、
  ボーダー直前と同値、満タンの5条件でパネル色と勝敗モーションの選択を確認した。
- Windows の 1920×1080 オフスクリーン描画で、両スキンのパネルがボーダー未満の青から、
  到達後の橙へ切り替わった。合成 CHP の描画では、クリア時は 1P の WIN と 2P の LOSE、
  満タン時は 1P の FEVER WIN と 2P の LOSE が表示された。
- 描画検証はスタック予約量を増やしたデバッグ実行ファイルのコピーで行った。
  検証用プロファイル、譜面、CHP、出力ログはローカルの `.local/issue-280-audit/` に保存した。
