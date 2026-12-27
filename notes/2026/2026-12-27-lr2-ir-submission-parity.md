# LR2のIR送信値とOpenLR2の比較

[#8](https://github.com/hyrorre/bmz-player/issues/8) で頼まれた追加の確認の記録です。結果の表は[legacy-openlr2-parity.md](../../docs/legacy-openlr2-parity.md#irの送信値の比較)、手順は[scripts/legacy-compare/README.md](../../scripts/legacy-compare/README.md)にあります。

- これまでの送信値の比較は、比較ツールの`Lr2ScoreRecorder`が組み立てた値でした。今回は、本体の`GameSession`と送信値の組み立てを通した値を比べています。そのために`play_finish.rs`から`play_score_submission`を切り出しました（動作は同じです）。
- `score_as_sent`は、LR2のプレイだけ、EX-HARDをHARD、ASSIST EASYとLIGHT ASSIST EASYをFAILEDにします。LR2のスコアを送る条件は、まだ閉じています。
- オラクルは、無改変のv261101ではなく研究用ソースツリーにリンクしていました。無改変のv261101で作り直し、以前の比較の入力で同じ出力になることを確かめました。
- 最初の実行で残った差は17件でした。14件は、書き出しが中断の直前の1 msを判定していなかったため、1件は、皿を1 msの中で離して押し直す入力をオラクルにそのまま渡していたためです。どちらも比較ツールの誤りで、直しました。2件はOpenLR2が配列の外を読むプレイで、同じ入力でも出力が変わります。
- BMZの判定、ゲージ、スコアは変更していません。
