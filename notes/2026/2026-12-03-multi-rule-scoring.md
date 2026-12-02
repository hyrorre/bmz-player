# 複数ルール採点の初版と処理時間

beatoraja の開発版では Result のルール切替に既定で F7 を使う。BMZ は F7 に加えて論理 KEY4 でも切り替えられるようにした。数字の 4 とテンキーの 4 はリプレイスロットに使う。[beatoraja のキー定義](https://github.com/exch-bms2/beatoraja/blob/cdd5ffaaef52ca228b01f1b7af2adbf7c4a4a66a/src/bms/player/beatoraja/input/keyboard/KeyboardShortcut.java)

BMZ の初版は通常の単曲プレイを対象に、確定済みの配置・条件分岐と入力列を各判定器に渡す。保存と IR キューの作成は主ルールで一度行う。操作と適用条件は [controls.md](../../docs/controls.md)、[rule.md](../../docs/rule.md)、[score-persistence.md](../../docs/score-persistence.md) に記載した。

## 終了操作と分岐の回帰テスト

1 ノーツを PGREAT にした 100 ms 後に終了するケースで、比較ルールが途中終了になった。修正後は比較ルールも MAX になり、同じ終了時点に未判定ノーツを残した判定器では見逃しが 1 回記録される。

条件分岐では、比較ルールだけが DEFAULT 側の LN を先に押していた状態を作ると、選ばれた枝への切替で保持中の LN が消失した。修正後は同じ LN の終端まで採点される。先に判定したタップと同時刻に別 ID のタップが現れるケースも、総ノーツ数・判定済み数ともに 1 になる。いずれも譜面時計と入力を制御した自動テストで確認した。

### 主ルールへの影響

同時刻の先頭ノーツを除く処理は主ルールにも適用される。DEFAULT 側のタップを分岐時刻の 10 ms 前に押した後、選ばれた枝が同じレーン・時刻に別 ID のタップまたは LN 始点を置くケースを比べた。

| 置換ノート | 修正前 | 修正後 |
| --- | --- | --- |
| タップ | 総ノーツ 2、BP 1 | 総ノーツ 1、BP 0 |
| LN | 総ノーツ 2、BP 1（LN が残る） | 総ノーツ 1、BP 0（LN を除く） |

修正前は一度の押下で旧ノーツだけが判定され、置換ノートが見逃しになっていた。回帰テストは `early_primary_press_suppresses_the_selected_head_at_its_lane_and_time`（bmz-gameplay）。

この条件に当たる既存のリプレイは、再シミュレーションの結果が保存済みスコアと一致しない場合がある。Kaleid の `INTERPRETATION_VERSION` は上げていない。上げると保存済みのプレイ結果は後から BMS-IR / Bokutachi へ送れなくなり、条件分岐を含む既存リプレイすべてに検証の注意が出る。挙動が変わるのは早押しと置換が同じレーン・時刻で重なる譜面に限られるため、既存の結果全体に及ぶバージョン更新は見送った。

## Windows での採点負荷

7KEY の合成譜面に4ノーツの同時押しを25 ms間隔で400回配置し、1 ms刻みの譜面時計で `advance_session_frame` の経過時間を測定した。各条件の1周目をウォームアップとし、順序を入れ替えた3周を集計した。主ルールは Beatoraja、追加順は Lr2Oraja、Dx。単位は µs。

| ルール数 | 全更新 p50 | 全更新 p95 | 全更新 p99 | 入力あり p50 | 入力あり p95 | 入力あり p99 |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 5.9 | 21.5 | 56.4 | 44.9 | 63.9 | 100.1 |
| 2 | 9.9 | 35.8 | 127.7 | 80.2 | 140.2 | 194.9 |
| 3 | 13.9 | 51.6 | 188.5 | 113.7 | 207.3 | 284.7 |

Cargo の test profile（未最適化、debug info 無効）、仮想入力、音声スケジューラを使用した。計測区間は入力をキューに入れた後の gameplay 更新で、描画、実デバイスの入力配送、音声出力は含まない。再現コマンドは以下。

```sh
cargo test -p bmz-player --lib --locked measure_dense_chart_rule_scoring -- --ignored --nocapture --test-threads=1
```
