# Decide中の簡易Play画面

[Issue #179](https://github.com/hyrorre/bmz-player/issues/179) の添付動画では、選曲後に7鍵レーンと
`READY`が約0.6秒表示され、その後に設定されたPlayスキンへ切り替わった。

Decideの描画項目が空のときに、既定のキーモードが7鍵のスナップショットを簡易Play描画に渡していた。
Decideは黒背景を使い、有効なスキンの描画項目の後に共通オーバーレイを重ねるようにした。
スキンがない状態でのFPS表示と、フェード用スキンの描画項目がゼロから有効に変わる状態を回帰テストに含めた。
[Decideの描画仕様](../../docs/skin.md#decideの描画)

Windowsでは修正前に追加・強化した2件のテストの失敗を確認した。修正後は整形チェック、
`bmz-render`の型検査・全ターゲットClippy・テスト1,088件と、`bmz-player`のDecide関連テスト30件が通過した。
後者の実素材テストではmz-select、ModernChicOld、ModernChic471をロードした。ModernChicは素材欠落でスキップした。
実ウィンドウの目視確認は未実施。
