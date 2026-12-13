# 48K G-BATTLEの配置再現

1Pが固定レーンの並び、2PがS-RANDOMのリプレイで、1Pのseedが空だと2Pのseedも引き継がれなかった。
`RIVALCHART`と`RIVALCHART MIRROR`の両方で、保存された並びと2Pのseedを一緒に使うようにした。
相手譜面の読み込みでも48Kをダブルとして扱い、beatoraja形式の上下24bitから両側のseedを取り出す。

52レーンのBMSONを使った回帰テストで、リプレイの2P配置と、相手の1P・2P配置をノートID・時刻・レーンで比較した。
相手の2P seedが明示的な0の場合も検証した。修正前は2件とも失敗し、修正後は両方成功した。
Windowsでfmt、bmz-playerのcheck、全ターゲットのClippy、テストが成功した。ユニットテストは4,051件成功、失敗0件、142件除外。
Astraの再レビューで追加の指摘はなかった。実機でのG-BATTLEと本番IRは未確認。

現在の仕様は[操作方法](../../docs/controls.md)を参照。
