# LR2のスクラッチ回転とAll offset

[#237](https://github.com/hyrorre/bmz-player/issues/237)

LR2 Playの設定定義が「All offset(%)」をID 1に登録していたため、`#DST_IMAGE`の
`op4=1`を使う画像に、回転角と一緒に位置・サイズの補正値が加わっていた。
設定画面の共通定義も同名のID 10を追加するため、設定値が両方のIDに保存されると、
その画像には画面全体の補正も重なっていた。
beatorajaの`SkinProperty`と描画処理に合わせ、All offsetを全体描画用のID 10へ揃えた。
設定画面は共通定義を1行だけ表示する。LR2 Playのプロファイルとスキン履歴に保存された
旧ID 1のAll offsetは読み込み時に移行し、ID 10に保存済みの値があればそちらを使う。

WindowsでWMIX HDのWIDE 7KEYS（1P）、同梱の「BMZ Sample Playable」、All offset
X +8 / Y +6 / W +20 / H +20で比較した。旧設定でID 1と10に同じ値が保存された状態を使った。
1280×720・60 fpsのGPUオフスクリーン動画の4秒地点で、修正前は回転マークが皿の中心からずれ、
修正後は皿とマークが揃った。
修正後の5秒地点でも中心は揃い、マークの角度が変化した。物理スクラッチ入力と他OSは未確認。

[現在の仕様](../../docs/skin.md#lr2のplay描画)
