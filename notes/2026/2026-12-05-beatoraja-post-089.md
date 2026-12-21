# beatoraja 0.8.9 以降の変更と BMZ への採否

2026-12-05 に公式 `exch-bms2/beatoraja` の `0.8.9` (`83574048`) から `master` (`cdd5ffaa`、2026-11-30) までを、BMZ `de41fe156` と照合した。範囲内は 240 コミット。下表は非マージ 202 件を機能単位にまとめる。マージ 38 件には `git log --remerge-diff` 上の追加差分がなかった。未マージの PR と派生版の独自ブランチは比較範囲外。[公式リリース](https://github.com/exch-bms2/beatoraja/releases/tag/0.8.9)・[固定した比較範囲](https://github.com/exch-bms2/beatoraja/compare/83574048ba489082eb46df7fe9806b464bf1f526...cdd5ffaaef52ca228b01f1b7af2adbf7c4a4a66a)

## 採否

| 機能群 | 判断と BMZ 側の理由 |
| --- | --- |
| CONSTANT の LN | 採用。始点が表示時間内に入ってから、終点か表示境界の早い方まで胴体を描く。BMZ の TimingMap と SCROLL の区間積分を使うため BPM 変化・STOP を反映できる。 |
| 鍵盤・スクラッチ別判定 | 採用。BMZ の6チャンネルの判定履歴を共有する。公開 ID の順序、ms 単位の EARLY/LATE と PGREAT の扱いを上流に合わせ、条件名には後続コミットで変更された `judge_k1_early` 等を使う。 |
| スキンの拡縮基準点 | スキンが指定する `destination.offsetcenter` を採用。回転中心と独立した 9 点を、通常オブジェクト、相対配置、clip、ノーツに適用する。ランチャーによるスキン指定の上書きは見送り。BMZ のプロファイルに新しい設定を保存する用途は、スキンを正しく描く要件とは別に判断できる。 |
| Lua の入力参照・打鍵統計 | 入力参照 8 関数を採用。割り当て済み START・SELECT とレーン、キーボード・マウスの押下開始、マウスの押下中と座標を公開する。BMZ の E1〜E4 も参照できる。打鍵の履歴・密度・永続集計は保留。既存の論理入力 timer、PeacefulPlay の KEY LOGGER と上流の統計 API の差は後述する。 |
| Lua のファイル参照 | 現仕様を維持。BMZ は SkinPathContext でリンク先の実体を検査し、許可 root 外を拒否する。root 内で利用できているリンクを一律に禁止すると既存スキンの参照を壊す。 |
| Java ビルド・配布・起動 | 移植不要。Gradle / Ant、JavaFX、LWJGL、JVM 引数、Java 用 native 配布・テスト資材が対象。BMZ の Cargo・プラットフォーム別配布には対応する JAR やクラスパスがない。 |
| 音声・映像・フォント・描画 | 実装の移植不要。JLayer、PortAudio / ASIO4ALL、JavaCV、GLFW / EGL、LibGDX の glyph 管理に対する修正。BMZ は cpal・FFmpeg・wgpu と bmz-font を使用し、スキンの欠字 fallback・atlas も既に持つ。GPU や音声機器で同一性能という判断はしていない。 |
| 入力 backend・ライフサイクル・診断 | Java 用キュー、SDL/JInput 並列 backend、JIS キー変換、フォーカス復帰、診断器は移植不要。BMZ は専用入力スレッドと時刻付きイベント、Windows Raw Input / winit、gilrs / GameInput で処理する。上流の FIFO に溜まったチャタリングの後出しを直すパッチは、そのキューを持つ実装向け。 |
| ウィンドウ・IME・起動計測 | LWJGL の座標系、Java のクリップボード・OS 別 IME ブリッジ・起動計測は移植不要。画面、IME、入力欄は winit / egui が担当する。上流のモニター・フルスクリーン設定を BMZ に重ねて追加する必要もない。 |
| スキャン・プレビュー・難易度表読込 | プレビュー拡張子補完は通常・書庫譜面とも既存。曲 root は Vec、トロフィー比率は serde の f32 で整数も受理する。上流の隠しファイル除外と書庫の深さ制限は不採用。既登録の曲が消えるため BMZ の名前単位の除外と深い階層の探索を維持する。Junrar/JDBC 更新と Java の random フォルダ条件の早期 return 修正も BMZ の書庫実装・仮想フォルダ DSL への移植対象外。 |
| 外部ツール・ライバル・IR | OBS 録画とローカルライバルは既存。Java IR worker・同梱 JAR・旧 Twitter API は移植不要。Discord へのスクリーンショット自動投稿、個人難易度の編集と主 IR への同期は見送り。外部への投稿や新しい評価データの送受信は BMZ の現行 IR・Rich Presence の用途を広げる。 |
| 操作と設定画面 | E1/E2 の HS 微調整、キー割当、曲・コース編集は BMZ の操作を維持。F5 は曲・フォルダの更新で使用している。上流の F5 サイド切替、独立した 1P/2P 設定、JavaFX の難易度表エディタ・D&D、Practice/Autoplay の調整オーバーレイ、LN ガイド音の発音タイミング選択は見送り。プロファイル・キー割当・編集画面や聴感に新しい仕様を追加するため、スキン互換から切り離す。 |
| ノーツ位置の補間 | 上流の VSync / FPS cap 用予測器は不採用。BMZ は GameplayRuntime の状態から描画時刻の位置を投影する。ここに別の補正を加える利点を示す実測はない。 |
| 採点・リプレイ・ルール名・配置表示 | 主・比較ルールの同時採点、Result の F7、ルール別の保存キー、判定アルゴリズムのリプレイ記録、ルール名、Play の配置 ref 450〜469 は既存。上流の strict LR2 は BMZ の LR2oraja と別ルール。Pulsus / raindrop / Bemuse / Angolmois を含む新ルールと比較成績の永続化・IR 送信は不採用。判定窓だけではゲージ・LN・保存条件を再現できず、現在のスコア区分にも対応先がない。 `0def25a` のゲージ自動移行の方式・下限の復元は、12-06 にリプレイ形式 v9 として採用した（末尾の追記）。`3520a80` の 7→9 変換設定の復元は不要。BMZ の 7K 規則は入力を 7K 形式で保存し、再生時の設定へ投影する。 |
| Java / LuaJ の最適化・診断 | Java 文字列・数値ボックス、JFR、バッチの blend 切替、FFmpeg クラスの先読み等は移植不要。BMZ の Lua VM・画像デコード・wgpu パイプラインには別のコストがある。タイマーや draw 条件の共有・省略も、状態を持つ callback の呼出順と回数を維持する既存契約を優先する。 `ea7f169` の Java song bar と custom object の不具合修正は該当する Java オブジェクト寿命が BMZ にない。`aa4b61e` のプレイ準備前ガードは、今回の判定値については未設定状態で表す。 |
| 複数機能にまたがるテスト | 入力、判定、UI、リプレイなどの上流テスト。該当する機能群の仕様を参照する資料として扱う。Java 実行環境向けのテスト一式は追加しない。 |

## 照合に使った入口

- LN の表示境界とフェードは、判定時計・譜面・リプレイを変更せず、両描画経路が共有する可視 LN のスナップショットで処理する。[上流 LaneRenderer](https://github.com/exch-bms2/beatoraja/blob/cdd5ffaaef52ca228b01f1b7af2adbf7c4a4a66a/src/bms/player/beatoraja/play/LaneRenderer.java)・[BMZ の HS 仕様](../../docs/hs.md)
- スキンのサイズ変更は、通常要素の回転中心、相対配置の平行移動、ノーツの既定の左下基準を個別に照合した。判定の数値は上流の整数 ms と欠損値で公開し、BMZ 独自 ref はプロファイルの閾値設定を使う。[上流の基準点テスト](https://github.com/exch-bms2/beatoraja/blob/cdd5ffaaef52ca228b01f1b7af2adbf7c4a4a66a/test/bms/player/beatoraja/skin/SkinObjectOffsetCenterTest.java)・[上流の条件名変更](https://github.com/exch-bms2/beatoraja/commit/23e1b5a)・[BMZ のスキン仕様](../../docs/skin.md)
- ローカルと書庫のプレビュー補完、曲 root、フォルダ条件は BMZ 側の読み込み経路を照合した。[通常譜面](../../crates/bmz-player/src/chart_asset.rs)・[書庫譜面](../../crates/bmz-player/src/chart_source.rs)・[書庫の階層](../../docs/archive-songs.md)・[仮想フォルダの式](../../crates/bmz-player/src/screens/select_model/virtual_folder/query.rs)
- 入力の時刻とデバイス停止は専用スレッドが担当し、フィルタは物理入力ごとに状態を追跡する。[入力と描画の時計](../../docs/gameplay-runtime.md)・[チャタリングフィルタ](../../crates/bmz-gameplay/src/input/bounce.rs)・[描画タイミング](../../docs/frame-pacing.md)
- BMZ の同時採点で永続化する成績、リプレイに記録する設定、ライバルの参照条件と OBS 録画の扱いは個別の仕様がある。[ルールモード](../../docs/rule.md)・[保存仕様](../../docs/score-persistence.md)・[リプレイ形式](../../crates/bmz-player/src/storage/replay.rs)・[操作](../../docs/controls.md)・[OBS](../../docs/obs.md)

## 保留した機能の詳細

- **打鍵履歴**。上流の `key_log_timer`、`key_log_release_timer`、`key_log_judge` 等は、レーンごとに直近 16 回の押下と解放、対応する判定を読める。空打ちや同一描画フレーム内の複数回の打鍵も区別する。BMZ には PeacefulPlay の表示に使う順序付き入力・判定イベントがある。移植ではこの経路を再利用できるが、スキンが任意のレーンと履歴番号を指定して読む共通 API、押下・解放・判定の対応付けが必要になる。[BMZ の既存表示](../../docs/skin.md#peacefulplay互換のキーロガー)
- **打鍵密度と連打の分析**。`key_log_density`、`key_log_trend`、`key_log_renda` 等で、スキンが指定した区間の打鍵密度、推移、連打間隔の分布を表示できる。譜面のノーツ密度とは別に実際の押下を集計する。BMZ に入れる場合は上記履歴を共用し、曲開始・リトライでのリセットと描画 FPS に依存しない集計を検証する。
- **日別・通算の打鍵数**。`key_log_total` は表示側・レーンごとの累計とローカル日付の当日分に、今回のプレイの未保存分を加える。上流の加算対象は手動 Play / Practice で、Autoplay / Replay では保存済みの値を読む。BMZ では profile 別の score.db に保存し、途中終了・リトライ・日付をまたぐプレイでも二重計上しない保存経路が必要になる。
- **リプレイ設定の復元**（12-06 に一部採用）。上流は 7→9 鍵変換の配置・皿と閾値、判定窓、LN 解放猶予、ゲージ自動移行の方式・下限、判定アルゴリズムを記録時の設定から復元する。BMZ は鍵盤・皿の判定窓倍率、LN 猶予倍率、判定アルゴリズムを既に保存していた。ゲージ自動移行は末尾の追記のとおり v9 で記録する。7→9 は、7K 規則のリプレイを 7K 形式で保存して再生時の設定へ投影する BMZ の仕様のため記録しない。7→9 変換済みの beatoraja リプレイのインポートは引き続き未対応。[保存形式](../../crates/bmz-player/src/storage/replay.rs)・[保存仕様](../../docs/score-persistence.md#ゲージと自動移行)・[インポート](../../crates/bmz-player/src/storage/beatoraja_replay.rs)

## 対応する上流コミット

各 SHA は `exch-bms2/beatoraja` 内の略記。例えば `git show 23e1b5a` で、鍵盤別判定を最初に追加した後の条件名変更を確認できる。

| 機能群 | 件数 | コミット |
| --- | ---: | --- |
| CONSTANT の LN | 1 | `2c44890` |
| 鍵盤・スクラッチ別判定 | 2 | `8e300b3` `23e1b5a` |
| スキンの拡縮基準点 | 2 | `3c26022` `8eeb027` |
| Lua の入力参照・打鍵統計 | 4 | `d3cfb9a` `c02017a` `b191606` `eec77e7` |
| Lua のファイル参照 | 1 | `5239cbd` |
| Java ビルド・配布・起動 | 25 | `295bc8d` `c5d1370` `3b43825` `4baa052` `870821c` `66f0d29` `48db282` `d0fd913` `a42e40e` `ac8a7bf` `a83e8f1` `7d65e06` `bc16d0d` `11de58e` `cfec54e` `9d0fb07` `000e83e` `984b391` `743e90f` `c4ac86a` `9340253` `b906623` `2942a03` `311b8af` `47272f8` |
| 音声・映像・フォント・描画 | 21 | `fc4b24f` `01068d9` `5388697` `42fb0b5` `658f139` `466abf7` `3cba5a4` `84447a2` `2292ddc` `fa90924` `9181bb6` `82b743e` `dfafc7f` `0903137` `52ee93b` `ba9c312` `4e42169` `9e9739c` `8229e3c` `88237f9` `bf11259` |
| 入力 backend・ライフサイクル・診断 | 30 | `afe6354` `445d5a1` `6f16186` `8c9d0a6` `34cda77` `fa5ffd5` `91b668f` `5cad663` `d20cc5f` `7e4084b` `aca6fce` `c1429ba` `aae5236` `001288c` `96989f9` `82365b8` `bbc27a9` `ec4577c` `cf8c2e1` `765e440` `cf69fe9` `2472594` `bdf7039` `a748978` `e58f5f8` `db365f0` `93e704d` `7f88b4e` `63a05d6` `c6968c9` |
| ウィンドウ・IME・起動計測 | 18 | `a2d003f` `646009b` `2c197ce` `7732f52` `f0ae7ca` `f2d813a` `669ad61` `fbe810a` `6c67b50` `3b350cd` `a76a4ed` `806332d` `5a6d64c` `02567d2` `48484e3` `f95cecd` `196facb` `349c551` |
| スキャン・プレビュー・難易度表読込 | 7 | `8c84117` `c89e94b` `7e6b714` `e8ce62b` `33d100e` `e477895` `06a1b22` |
| 外部ツール・ライバル・IR | 16 | `3a31df1` `6f997c7` `2c34b39` `40d79e1` `af0da2a` `135701c` `f2bfc6a` `705ffa9` `8d608b2` `053c2c9` `4a6fdec` `2c6389b` `4307353` `5052289` `a9c69e9` `e0da61c` |
| 操作と設定画面 | 19 | `807a5ce` `e44a52a` `1ef4322` `0430bf0` `818aae6` `e2505b1` `a7defde` `6093bf0` `08ac74b` `7de55de` `a3c00b9` `641d7d0` `76afb54` `de64fd3` `7d68be7` `2c14412` `4edf6b7` `3e3df31` `c7f94b7` |
| ノーツ位置の補間 | 3 | `5f4a750` `66c4a9a` `0a73464` |
| 採点・リプレイ・ルール名・配置表示 | 27 | `10e827a` `1277f9f` `e54079c` `60f04da` `c9b80a7` `98b5f1c` `f1b7e18` `b0cf7cd` `808087f` `f8a0990` `a1ed815` `5991d5a` `3e2b8ea` `21e1871` `6530f2a` `9a07bea` `cc96cc9` `29f4dea` `75f4f1e` `059888f` `b75b5b3` `b6c5949` `ebee7a1` `3520a80` `0def25a` `97f2524` `a77ebc2` |
| Java / LuaJ の最適化・診断 | 24 | `5b7595b` `ea7f169` `8e81feb` `89d6ba9` `2b40c62` `8366ef9` `ffc0038` `1ae9188` `eb2ca9d` `29e4c33` `b666b01` `50f3c71` `62c999d` `92d3d69` `1415933` `d58ea4c` `33663bc` `beb0a0f` `aa4b61e` `71c51ac` `2675048` `36fe94a` `137d8f0` `ea4d219` |
| 複数機能にまたがるテスト | 2 | `17f9b94` `0c93731` |

再現用の履歴列挙は `git log --reverse --no-merges --oneline 83574048..cdd5ffaa`、マージ差分の確認は `git log --merges --remerge-diff --stat 83574048..cdd5ffaa` を公式リポジトリで実行する。

## 検証

- Windows の専用 worktree で `cargo fmt --check`、`cargo check --workspace --locked`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace --locked --no-fail-fast` を実行した。3 つのスキン submodule を固定 SHA で初期化し、テストでは `BMZ_REQUIRE_MZ_SELECT=1` を指定した。
- Lua 入力対応後の workspace テストは 6,452 件成功、失敗 0 件、187 件 ignore。先行分では LN の進入・保持・終端と BPM/STOP、拡縮基準点と clip、不可視ノーツと LN キャップの位置、6 チャンネルの名前・数値・タイマー・条件を確認した。Lua 入力は Auto / Compat、E1〜E4、モード別の鍵盤と皿、押下開始の寿命、座標変換を確認した。
- Windows の実ウィンドウで検証用の選曲 Lua スキンを 1,200 フレーム動かし、ウィンドウメッセージでキーボードとマウスの入力を送った。E1 / START と E2 / SELECT の一致、E3 / E4 の独立、フォルダー操作と重なる鍵盤の押下、同一フレームでのキー押下開始の再読、マウスの短いクリックと長押しをスキンの出力で確認した。実コントローラーを使った手動確認は未実施。
- 通常実行で ignore される描画テストのうち、不可視ノーツの枠 1 件と clip 2 件を Windows のオフスクリーン GPU で別途実行し、3 件とも成功した。clip テストのアダプターは RTX 5090 / DX12。beatoraja 実行画面との画像比較、実ウィンドウでの目視プレイ、macOS / Linux のローカル実行は未実施。

## 2026-12-06 追記：レビュー後の修正

- `key_just_pressed` は OS のキーリピートを押下開始に数えない。上流の libGDX も GLFW のリピートでは押下開始にしない。選曲でフォルダーを開いたキーは押下集合から選曲の保持へ移るため、押下集合だけを見る従来のリピート判定では、押し続ける間リピートのたびに true になっていた。
- `key_pressed` のキーコードも、上流 `d3cfb9a` と同じく 0〜255 の整数（数値文字列を含む）だけを受け付ける。小数は切り捨てず無効にする。
- BMZ 独自のフリーゾーンも、CONSTANT 中は LN と同じ表示境界で胴体を切る。始点が境界に入るまで描かず、正のフェード中も LN と同じく描かない。
- 上流 `3b43825` / `870821c` で Lua に渡す libGDX のキーコードが変わった点は、この記録では Java ビルド・配布に分類した。BMZ は 0.8.9 同梱の表を維持しており、上流に合わせるかは未決定。差分の内容は [PR #202](https://github.com/hyrorre/bmz-player/pull/202) に記載した。
- 検証は Windows で `cargo fmt --check`、`cargo clippy -p bmz-skin -p bmz-player --all-targets --locked -- -D warnings`、`cargo test -p bmz-skin -p bmz-player --locked --no-fail-fast` を実行し、bmz-skin 445 件、bmz-player 3,724 件が成功、失敗 0 件だった。フォルダー操作後のキーリピート、小数のキーコード、CONSTANT 中のフリーゾーンの回帰テストを追加・更新した。workspace 全体のテスト、修正前のコードでの失敗確認、実ウィンドウでのキーリピートの確認は未実施。

## 2026-12-06 追記：リプレイのゲージ自動移行

- 上流 `0def25a` のうち、ゲージ自動移行の方式と下限の復元を移植した。リプレイ形式を v9 にし、`gauge_auto_shift` と `bottom_shiftable_gauge` を保存する。単曲・スロット・コースの再生と動画出力は、選曲画面とプロフィールの現在の設定ではなくこの記録を使う。v8 以前は記録がないため、従来どおり再生時の設定を使う。[保存仕様](../../docs/score-persistence.md#ゲージと自動移行)
- `gauge_type` は記録時に選んだゲージと説明していたが、保存処理は自動移行後の結果ゲージを書いていた。再生はこの値を開始ゲージに使うため、自動移行したプレイは別のゲージから始まっていた。v9 からは開始時のゲージを書く。v6〜v8 の値は判別できないので変換しない。
- beatoraja の `.brd` からは `scoringSettings` の `gaugeAutoShift` と `bottomShiftableGauge` を取り込む。同じ `scoringSettings` にある判定窓倍率と LN 猶予の取り込みは今回の対象外。
- 7→9 の設定（`3520a80`）は記録しない。BMZ の 7K 規則は入力を 7K 形式で保存し、再生時の設定へ投影する。IR 対戦の相手のゲージは変更していない。
- 検証は Windows で `cargo fmt --check`、`cargo check -p bmz-player --locked`、`cargo clippy -p bmz-player --all-targets --locked -- -D warnings`、`cargo test -p bmz-player --locked --no-fail-fast` を実行し、3,730 件成功、失敗 0 件、128 件 ignore だった。単曲・コース・動画出力の再生と `.brd` の取り込みの新しいテスト 4 件は、再生側の変更前に失敗することを確認した。保存側は、開始ゲージと結果ゲージが異なるプレイの保存テストを追加・更新した。workspace 全体のテスト、実際のプレイで記録したリプレイの再生確認は未実施。

## 2026-12-22 追記　0.9.0 公開後の見直しと main 追従

[PR #202](https://github.com/hyrorre/bmz-player/pull/202) の `1e77508a0` に main の `846633112` をマージした。
12月5日の比較範囲はそのまま残し、今回の変更点は beatoraja の [`16d41cb6`](https://github.com/exch-bms2/beatoraja/commit/16d41cb6dd9df1c7d09f38d1858b17184e5115d2) と照合した。

- **Lua 入力**　12月6日に保留したキーコードを 0.9.0 の libGDX 1.14.2 に合わせた。
  131 は新表では F1、旧表では Escape なので、両方を同時に有効にすると別の操作が発火する。
  プロフィールごとに `skin.legacy_lua_keycodes` を選べるようにし、未設定時は新表を使う。
  [上流のキー名解決](https://github.com/exch-bms2/beatoraja/blob/16d41cb6dd9df1c7d09f38d1858b17184e5115d2/src/bms/player/beatoraja/skin/lua/MainStatePropertyLuaApiExporter.java#L557-L593) に従い、押下中と押下開始に同じ表を適用する。
  フォルダー移動や F1 でゲーム側の押下集合から外れたキーも、物理的に離すまで追跡する。
  `input_pressed` は 24K / 48K のホイールにも対応した。
  また、入力 API と Result 用 Lua API が同じ内部番号を使っていたため、呼び出し先を分けた。
  [新旧の対応表](../../docs/skin.md#lua-のキーボード入力)
- **CONSTANT**　[上流の LN 描画](https://github.com/exch-bms2/beatoraja/blob/16d41cb6dd9df1c7d09f38d1858b17184e5115d2/src/bms/player/beatoraja/play/LaneRenderer.java#L862-L890) に合わせ、
  境界で切った位置には終端画像を置かず、その分まで胴体を描く。実際の終端が範囲に入れば通常の表示条件に戻る。
  標準描画とスキン描画で LN / CN / HCN / HLN、保持中、STOP、`offsetcenter` の組み合わせを確認した。
  [表示境界の仕様](../../docs/hs.md#計算式)
- **リプレイ**　形式 v9 に main の判定仕様 revision 8 と READY 中の保持入力を反映した。
  v8 以前の自動移行は再生時の設定を使う。既存の単曲・コースに同じ `.brd` を再指定した場合、
  新しい変換処理で一度だけ読み直す。BMZ で保存したスロットの保護を維持する。
  [記録内容と旧形式の扱い](../../docs/score-persistence.md#ゲージと自動移行)
- **単曲リザルト**　[イベント 345](https://github.com/exch-bms2/beatoraja/blob/16d41cb6dd9df1c7d09f38d1858b17184e5115d2/src/bms/player/beatoraja/skin/property/EventFactory.java#L1048-L1052) と
  [送り方向](https://github.com/exch-bms2/beatoraja/blob/16d41cb6dd9df1c7d09f38d1858b17184e5115d2/src/bms/player/beatoraja/result/MusicResult.java#L170-L176) を確認した。
  `scoring_rule` を F7 / KEY4 と同じ表示切替に接続した。2P 配置を表す数値 ref 345、主ルールの保存と IR 送信は維持した。
  [指定方法と受付条件](../../docs/skin.md#result-の採点ルール切替)
- **G-BATTLE**　鍵盤・スクラッチ別 ref がゴーストの時差を 0 ms としていたため、ゴーストのレーンでは時差を欠損にした。
  実打鍵の 0 ms、閾値で隠した PGREAT の実測値、判定タイマーは維持した。
  [判定値の仕様](../../docs/skin.md#beatoraja-の鍵盤スクラッチ別判定)

### Windows での検証

- `61f6dec55` までの変更で `cargo fmt --check`、`cargo check --workspace --locked`、
  `cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo build -p bmz-player --locked` が成功した。
- 固定された3つのスキンを初期化し、`BMZ_REQUIRE_MZ_SELECT=1` で `cargo test --workspace --locked --no-fail-fast` を実行した。
  初回のテストで判明したゴーストの時差の扱いを修正後、7,759件成功、失敗0件、通常実行では231件を除外した。
  Windows の一時ディレクトリは worktree 内の短いパスを使った。
- 除外対象のうち12件を別途実行した。Winit のテスト8件で入力、クリック、比較表示、単曲・コースの手動保存、
  リトライ、外部リプレイの読み込みを確認した。オフスクリーン GPU で不可視ノーツの枠1件と clip 2件が成功した。
  clip の実行環境は RTX 5090 / DX12。
- 残り1件は [動画出力の比較](../../crates/bmz-player/src/video_export/tests.rs)。
  FFmpeg でスロットとリザルトから各237フレームを出力し、復号後の映像・音声のハッシュ、EX スコアと判定内訳が一致した。
- 実機の手動プレイとコントローラー入力、実際の ISO 配列、beatoraja との同一条件の画面比較、macOS / Linux のローカル実行は未確認。
