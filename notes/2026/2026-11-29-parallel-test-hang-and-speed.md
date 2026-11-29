# 並列テストの停止と実行時間の短縮

過去のテストログで並列実行時に停止していたスキャン一時停止テストの原因を調べ、修正した。
あわせて、テストの実行時間を計測し、遅い原因を2つ取り除いた。継続して守る規則と設定は
[development.md](../../docs/development.md) の「テストの一時リソースと並列実行」に反映している。

- 実施日: 2026-11-29
- 対象: `main`（`a7be3d952`）
- 環境: Windows 11（論理CPU 24、メモリ64GB）、stable MSVC。テストは既定の並列数（24）

## スキャン一時停止テストの停止

`storage::scan::pause::tests::par_map_repeats_paused_items_in_order_without_blocking_workers` は、
単独では0.05秒で通るが、全体の並列実行では60秒を超えて止まることがあった（`.local/performance/issue160-review/`
のworkspaceテストのログ、ユーザーの実行では14分以上）。

原因はテスト側のタイミング依存だった。

- 再開役のスレッドは50ms sleepしてから `set_paused(false)` を1回だけ送る。
- 一時停止は、`par_map` の4回目の `work` 呼び出しで初めて `set_paused(true)` になる。
- 並列実行中は、rayonのglobal poolが他のテストの処理で埋まる。そのため `par_map` の処理の開始が50msより遅れることがある。
- その場合、再開が一時停止より先に届いて空振りする（状態が変わらないので何もしない）。
  その後に一時停止した `par_map` の呼び出しスレッドは `wait()` に入り、再開を送るスレッドがもういないので永久に待つ。

ログで停止していたのはこのテストだけで、他のテストは完了していた。rayonのpool全体が止まったわけではない。

再現と確認:

- 4回目の呼び出しの前に100msの遅延を入れた一時的なテストで、修正前のsleep方式の再開は5秒の期限まで
  `par_map` が戻らなかった。修正後のchannel方式は同じ条件で通った。一時的なテストは削除した。
- 修正前のバイナリで `storage::scan` を繰り返すと、別のビルドでCPUが混んでいる間は12回中1回止まった（修正後は12回中0回）。
  負荷のない状態では、修正前でも40回中0回だった。CPUを過負荷にしてこのテストだけを動かした場合や、
  rayonを使う実スキン・スキャンのテストと同時に動かした場合も再現しなかった。

修正では、再開役がchannelで一時停止の発生を受け取ってから再開する。assertionは変えていない。

## 実行時間の計測

テストバイナリを直接実行し、`RUSTC_BOOTSTRAP=1` と `-Z unstable-options --report-time --format json` で
テストごとの時間を取った。`bmz-player` のlibテスト（3,506件成功、102件ignored）の結果は次のとおり。

| 条件 | 実行時間 | テストごとの時間の合計 |
|---|---:|---:|
| 修正前 | 147秒 | 3,375秒 |
| 一時停止テストの修正のみ | 151秒 | 3,513秒 |
| + SQLiteのメモリ統計を無効化 | 71秒 | 1,520秒 |
| + 依存crateをopt-level 1 | 37秒（再実行35秒） | 706秒 |
| （参考）依存crateをopt-level 2 | 36秒 | 704秒 |

修正前は、SQLiteを使うテストが単独と並列で大きく違った。例えば
`storage::score_import::tests::source_min_bp::imports_source_min_bp_for_every_format_without_rewriting_judges`
は単独で0.18秒、全体の並列実行では17秒だった。`storage::score_import` の60件だけを実行しても、
直列6.2秒に対して24並列は19.6秒と遅かった。テストはin-memoryのSQLiteだけを使い、rayonもファイルI/Oも使わない。
全体実行中のメモリは最大約16GBで、空きは24GB以上残っており、ページングは起きていなかった。

### SQLiteのメモリ統計

bundled SQLiteは既定で `SQLITE_DEFAULT_MEMSTATUS=1` になる。このとき、すべての `sqlite3_malloc` が
メモリ統計のためにプロセス共通のmutexを取る。migrationのようにメモリ確保の多い処理を多くのスレッドで
同時に行うと、このmutexで直列化される。

library DBとscore DBのmigrationをin-memoryで48組実行した計測（一時的なexample、削除済み）:

| スレッド数 | 既定 | メモリ統計なし |
|---:|---:|---:|
| 1 | 2.02秒 | 1.90秒 |
| 4 | 2.08秒 | 0.53秒 |
| 12 | 6.79秒 | 0.23秒 |
| 24 | 8.54秒 | 0.15秒 |

ルートに `.cargo/config.toml` を追加し、`LIBSQLITE3_FLAGS = "-DSQLITE_DEFAULT_MEMSTATUS=0"` を設定した。
libsqlite3-sysのbuild scriptはこの環境変数を読み、変更時に再ビルドする。SQLiteの推奨compile-time optionの1つで、
BMZは `sqlite3_status`・`sqlite3_memory_used`・heap limitを使わない。アプリ本体でも、複数スレッドが
DBを使うときの競合が減る。Flatpakはリポジトリのディレクトリをソースとしてビルドするので、同じ設定が適用される。
`bmz-player` のlibでは `storage::score_import` の合計が454秒から12.7秒、`storage::score_db` が304秒から6.6秒、
`screens::select_model` が306秒から6.3秒になった。

### 依存crateの最適化

残りの時間の大半は、実スキンを読むテスト（画像・フォントのdecode、Lua）だった。ルートの `Cargo.toml` に
`[profile.dev.package."*"] opt-level = 1` を追加し、workspace外の依存crateだけを最適化した。
workspaceのcrateは最適化せず、デバッグと差分ビルドの速さを保つ。`cargo test` は `cargo build` と成果物を共有する。

`bmz-player` libテストのクリーンビルド（`cargo test -p bmz-player --lib --no-run`、別のtarget dir）は、
opt-level 0が193秒、1が279秒、2が258秒だった。各1回の計測で、揺れは評価していない。
依存crateを変えない差分ビルドの時間は変わらない。opt-level 2は1と実行時間がほぼ同じだったため、1にした。

## 速くなった後に出た保存の失敗

上記の変更後、workspace全体の実行で
`song_download::manager::tests::bounded_queue_accepts_more_work_and_waits_for_db_registration` が1回失敗した。
展開したstagingフォルダを最終名へ移す `rename` が `アクセスが拒否されました。 (os error 5)` になった。
11月19日の記録にある `system_proxy_is_preserved_but_local_redirects_and_metadata_never_reach_it` の失敗も、
ダウンロードの保存時の同じエラーだった（同じrenameかは、当時のログが無いため未確認）。

展開したファイルは、自プロセスではrenameの前にすべて閉じている。Windowsでは、フォルダ内のファイルを
読み取り共有だけで開いている間、そのフォルダのrenameは拒否される。この環境ではDefenderのリアルタイム保護が有効で、
作成直後のファイルを開くスキャンが重なったと考えている。スキャナが実際にファイルを開いていたことは確認していない。
`song_download::` のテストだけを15回繰り返した実行では再現しなかった。

保存処理の `commit_staged` は、Windowsで `PermissionDenied` のときだけ、待ち時間の合計が2秒になるまで
10msから倍々（最大250ms）の間隔でrenameをやり直す。待機中もキャンセルを確認する。他のエラーと他のOSはすぐ失敗する。
仕様は [chart-downloads.md](../../docs/chart-downloads.md) に記載した。
回帰テスト `staged_folder_commit_waits_for_a_scanner_to_close_an_extracted_file` は、読み取り共有だけで
ファイルを開いてrenameが拒否されることを確かめ、そのファイルを閉じた後に保存が完了することを確認する。
リトライを無効にすると、このテストが失敗することを確認した。

## 検証

- `cargo fmt --check`、`cargo check --workspace --locked`、
  `cargo clippy --workspace --all-targets --locked -- -D warnings` が成功した。
- `cargo test --workspace --locked --no-fail-fast` を2回実行し、どちらも失敗0件だった（6,099件・6,100件成功、154件ignored。
  件数の差は、`bmz-render` のテスト内で子プロセスとして動く1件の結果行が、別の行と混ざったことによる集計上の差）。ビルド済みの2回目は62秒で、`bmz-player` のlibは34秒だった。
- 比較のため、同じコードを修正前のビルド設定（`LIBSQLITE3_FLAGS=-DSQLITE_DEFAULT_MEMSTATUS=1`、
  `--config 'profile.dev.package."*".opt-level=0'`、別のtarget dir）で2回実行した。ビルド済みの2回目は245秒で、
  `bmz-player` のlibは130秒だった。1回目は `antique_bpm_preview_moves_with_lift_and_judge_offsets_when_available` が
  60秒を超えた。この設定の `--no-run` ビルドは、exampleのコンパイル中にWindowsのページングファイル不足
  （os error 1455）で一度失敗した。続くテスト実行の再ビルドでは完了した。

## 未対応・未確認

- macOS / Linuxでは実行していない。SQLiteのフラグと依存crateのopt-levelはOSに依存しない設定だが、効果は未計測。
- GitHub ActionsとFlatpakのビルドは実行していない。
- 過去の記録にある次の並列時の失敗は、今回の実行では再現せず、調べていない。
  ゲームパッドbackend（gilrs-core）の `SendError` panic（11月2日・8日）、Viewer IPCのerror 233（11月7日）、
  動画の `clocked_decoder_holds_final_picture_until_the_next_full_loop` の待機期限（11月6日）。
  制限環境でのローカルHTTPテストの停止は、実行環境の通信制限によるもの。
- 実スキンのテストは、同じスキンを何度もdecodeするものが多い。例えば
  `antique_bpm_preview_moves_with_lift_and_judge_offsets_when_available` は、描画時の値だけが違う場合にもdecodeを繰り返す。
  減らせる余地はあるが、今回は変更していない。

計測の生ログはセッションのscratchpadにだけ置き、共有していない。

## 11月29日追記　詳細オプションのテストでのフォント再利用

mz-selectの1回のdecode約2.5秒のうち約1.9秒がビットマップフォントだった。
最大2048×2048のページ画像が44枚あり、テスト全体で同じスキンを約25回読んでいた。
Luxez-Flatも1回約1.6秒のdecodeを約15回繰り返していた（引き継ぎ時の計測）。

詳細オプションの実スキンテストで、本番と同じフォントキャッシュをテストプロセス内で共有した。
上限は2 GiBで、同じパスの初回decodeが済むまで後続のテストが待つ。各回のオプションに応じた
文書・Lua VM・画像は毎回読み直す。フォントを書き換えるテストは専用のキャッシュを使う。

引き継ぎ時のWindows計測では `bmz-player` libが約34秒から約30秒に短縮した。
引き継ぎ後、同じcheckoutでfmt、workspaceのcheck・all-targets Clippy（`-D warnings`）と
通常のWindows環境でのworkspaceテストが成功した。この実行の `bmz-player` libは
3,507件成功、102件ignored、34.68秒だった。

## 11月29日追記　実スキン、リプレイ、Windowsのテスト準備

フォント共有を入れた `e360b4aff` を基準に、同じcheckoutの実スキンとWindowsの24並列で、
ビルド済みlibテストをプロセスごとに起動した。次の時間にはビルドを含まない。
変更前のバイナリも保存し、変更後を計測した後でもう一度変更前・変更後を順番に計測した。

| libテスト | 追加変更前 | 追加変更後 | 成功件数の変化 |
|---|---:|---:|---:|
| `bmz-player` | 27.39～33.47秒（3回） | 21.68～24.34秒（3回） | 3,507 → 3,511 |
| `bmz-gameplay` | 7.28～9.02秒（2回） | 2.51～2.60秒（2回） | 412 → 418 |
| `bmz-skin` | 5.31～6.18秒（2回） | 4.10～4.19秒（2回） | 434 → 437 |

テスト数の増加分は既存のケースをlibtestの並列実行単位に分けた分。以下の個別時間は、
同じフィルターだけを新しいプロセスで各1回実行した結果。

- **同梱の選曲スキン**　mz-selectのフォルダ分布、mz-select / Luxez-FlatのG-BATTLE、
  Luaの描画・入力テストにもフォント共有を適用した。Auto / Compatと、ライブラリrootを明示する
  テストの条件を維持した。ModernChicの任意ケース用のエントリはこの環境にない。
- **Antique**　予告位置TYPE A～Dはロード時、LIFTと判定オフセットは描画時に決まる。
  各TYPEでrendererを1個作り、そのまま各状態を描画した。基準位置4件と移動後7件を維持したまま
  decodeは11回から4回、単独で1.25秒から0.46秒になった。
- **Starseeker Result**　ランク差分テストが読むのは数値定義とLuaコールバックだけだった。
  同じライブラリrootとロード時の値で文書・VMを読み、ロード後にスコアを変える検証も残した。
  画像・フォントのdecodeを省き、単独で2.73秒から0.22秒、最大ワーキングセットは1,342 MiBから25 MiBになった。
- **LR2とWMII**　LR2の10エントリを5パッケージに分割した。変更前後で10エントリすべての
  画像ソース数が一致し、LR2 Selectの兄弟ディレクトリにあるDecide画像の検証も通った。
  単独で11.79秒から5.79秒になり、並列化で最大ワーキングセットは555 MiBから857 MiBに増えた。
  `bmz-player` lib全体で観測した最大ワーキングセットは11,207～11,380 MiBから7,083～8,035 MiBに下がった
  （変更前2回、変更後3回、WindowsのPeakWorkingSetを100 ms間隔で取得）。
  `bmz-skin` ではWMII_FHDの8エントリ×4シーン条件を鍵数別の4テストに分割した。
- **リプレイ**　同じテスト内でLN・CN・HCN・HLNを順番にシミュレーションしていた。
  速度・判定境界の2テストをそれぞれ4種別に分割した。本人・対戦相手、速度変化、
  入力境界、表示オフセット、各時点のスコア・ゲージを比較するケースと更新間隔は従来どおり。
- **Windowsのディレクトリリンク**　スキン・効果音・ディレクトリ走査テストの共通fixtureが、
  ジャンクション1個ごとにPowerShellを起動していた。同じジャンクションを `cmd.exe` の
  `mklink /J` で作り、リンク先の検証も残した。8個のリンクを作る走査テストは5.86秒から0.12秒になった。
  空白・`&`・`%TEMP%`・`!` を含む一時パスでの走査と後片付けも確認した。

最終コードで `cargo fmt --check`、workspaceのcheckとall-targets Clippy（`-D warnings`）、
`cargo test --workspace --locked --no-fail-fast` が成功した。workspaceの集計は
6,111件成功、失敗0件、154件ignored（テストが内部で起動する子プロセスの結果は二重計上しない）。
ビルド済みworkspaceの同じコマンドで、出力ログの作成から最終書き込みまでが65.42秒から43.93秒になった
（各1回。変更後にコマンドをStopwatchでも測ると44.09秒）。macOS・Linux・CIの時間は未計測。
ローカルの計測ログは `.local/performance/test-speed-*` に保存した。

## 11月29日追記　動画出力、描画停止、選曲スキンのクリック判定

`a5195adbf` のテスト実行ファイルを保存し、変更後と同じWindows環境・実スキン・24並列で比較した。
以下は各行のテストだけを新しいプロセスで実行した経過時間（各1回、ビルド時間を除く）。

| 検証対象 | 変更前 | 変更後 |
|---|---:|---:|
| 動画出力の30・60・120 FPS | 6.47秒 | 2.06秒 |
| Luxez-Flatの詳細オプション全項目のクリック | 7.04秒 | 1.65秒 |
| mz-selectの詳細オプション全項目のクリック | 4.76秒 | 1.55秒 |
| 描画停止時のautoplay・replay（両モード合計の経過時間） | 6.75秒 | 3.09秒 |
| 両スキンのスコア表示条件とmz-selectの日次統計（3テストを同時実行） | 1.33秒 | 0.31秒 |

- 動画出力はFPSごとに一時ディレクトリとシミュレーションを持ち、12秒間の全フレームを並列に処理した。
  消費側の5 ms停止を各FPSで再現し、30 FPSを基準に全PCMサンプル、スコア、終了時刻が一致することを確認する。
  ライブラリDB・スコアDBの未作成とプロファイルの内容もFPSごとに検証する。
- 描画停止はautoplayとreplayを別のテストに分けた。各モードで0・16・33・100・250 msの停止条件を再現し、
  ゲーム進行、判定結果、音声のスケジューリングを従来と同じ条件で検証する。
- 詳細オプションのテストでは、同じスナップショットに対するクリック領域を一度だけ組み立てる。
  言語・項目・スクロール位置を変えて描画するたびに領域を取り直し、各選択肢と透過部分の座標を調べる。
  通常のクリック処理と、座標変換、最前面の領域選択、イベントの絞り込みを共有する。
- スコア表示条件と日次統計は、選曲スキンの文書とLua VMから検証できた。
  3件をまとめて実行したときの最大ワーキングセットは1,608 MiBから49 MiBになった（100 ms間隔で観測）。

`bmz-player` lib全体は前後の実行順を入れ替え、成功した各3回を比較した。
変更前は21.43～22.27秒（中央値22.10秒）、変更後は19.38～20.04秒（中央値19.56秒）で、約11.5%短縮した。
成功件数は3,511件から3,512件になった（描画停止テストの分割で1件増加、各102件ignored）。
プロセス全体の最大ワーキングセットの中央値は7,844 MiBから8,669 MiBに増えた。
変更前の追加1回は書庫の `select_prefetch_reuses_the_play_set_and_still_drops_unused_entries` が
世代付きパスの不一致で失敗した。これは成功3回の集計から除外した。同じ変更前バイナリの再実行は成功した。

ビルド済みの `cargo test --workspace --locked --no-fail-fast` の経過時間は、Stopwatchで
43.57秒から40.16秒になった（前後各1回、どちらもCargoのビルド確認は0.56秒）。
最終計測は6,112件成功、失敗0件、154件ignored。fmt、workspaceのcheckとall-targets Clippy
（`-D warnings`）も成功した。macOS・Linux・CIは未計測。生ログは `.local/performance/test-speed-r2-*` に保存した。
