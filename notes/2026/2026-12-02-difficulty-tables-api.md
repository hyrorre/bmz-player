# Issue #187 難易度表APIの設計確認

2026-12-02 に `.local/issue187-brief.md` と `.local/design.md` の決定事項を `66885264` のコードと照合した。
個別テキストrefの番号衝突がブリーフの停止条件に該当するため、第1段階で終了した。

## 設計の穴確認

- **致命的 — 個別テキストref `20204〜20207`。** 新規の4〜7件目に指定された番号は、選曲画面のG-BATTLEで相手名、1P配置、2P配置、DPオプションに割り当て済み。同じ選曲画面で両方の値が必要になる。名前付き参照も数値IDに解決され、テキスト取得はIDで分岐するため、同一のtext IDで両方の仕様を満たせない。[既存定数](../../crates/bmz-skin-document/src/schema/constants.rs)・[名前解決](../../crates/bmz-skin-document/src/property_names/bmz.rs)・[描画側の実装](../../crates/bmz-render/src/skin/state_values/text_state.rs)・[G-BATTLEの公開仕様](../../docs/skin.md#g-battle一覧の相手情報)
- **致命的 — `20200..=20299` のブロック予約。** `20200〜20229` はG-BATTLE相手情報、`20230〜20277` は単曲Resultのレーン別ランク・EX RATE・BPが使用している。text `20200` と既存option `20200`、option `20211` と既存number `20211` は種別が異なるため、それぞれの値は区別できる。ブロック全体を難易度表用として予約する決定は既存の割り当てと両立しない。再割り当て候補として `20300..=20399` を調べた範囲では、追跡対象のクレート・ドキュメント・デフォルトスキンに参照が見つからなかった。[既存定数](../../crates/bmz-skin-document/src/schema/constants.rs)・[レーン別Result仕様](../../docs/skin.md#単曲リザルトのレーン別ランクex-ratebp)
- **軽微 — SHA-256優先と全件の取得順。** 既存の2クエリはそれぞれ `ORDER BY dte.rowid` で返し、返却型にはrowidが含まれない。結果の連結では混在時に全体のDB登録順を復元できない。また譜面全体でSHA-256が1件でも見つかるとMD5検索を省く解釈では、別の表のMD5のみの所属を落とす。表の行単位でSHA-256を優先し、比較できない場合はMD5で照合する単一の検索を提案する。比較可能なハッシュが矛盾する行は、既存の表フォルダでの譜面照合に合わせて除外する。全体を `dte.rowid` 順に受け、`(source_url, level)` の初出を残せば、同じ表の異なるレベルを保持できる。既存の別々のクエリだけで済むという想定は見直しが必要だが、テーブル構造はそのまま使える。[DBの照会](../../crates/bmz-player/src/storage/difficulty_table_db.rs)・[表フォルダのハッシュ照合](../../crates/bmz-player/src/storage/library_db/database_catalog.rs)
- **軽微 — 既存の難易度表表示と取得対象。** `TEXT_TABLE1..3` 用の取得にはMD5優先、設定上の取得元順、選択中の表を優先する処理がある。新APIは専用の所属取得経路とする。収録範囲の記述は「DBに登録済み」で、現行の選曲一覧は設定済みの取得元と現在のIRアカウントの表で絞っている。無効な取得元や別アカウントのキャッシュが混ざらないよう、取得元の絞り込みは選曲一覧と揃え、対象行はDB順で返す解釈を提案する。表の再取得では行を削除して再登録するため、更新後の表示順が変わり得る。[従来の表テキスト](../../crates/bmz-player/src/screens/select_model.rs)・[選曲一覧の取得元](../../crates/bmz-player/src/app/select_support/items.rs)・[表の更新処理](../../crates/bmz-player/src/storage/difficulty_table_db.rs)
- **問題なし — Selectの譜面行・コース行。** `SelectItem::Chart` からSHA-256とMD5を取得でき、難易度表の未所持譜面にも既知のハッシュがある。コースとフォルダは別の行種別なので空として扱える。G-BATTLE一覧のカーソルを動かしても元の譜面は同じなので、元の選択行を使う。[選曲行の型とハッシュ](../../crates/bmz-player/src/screens/select_model.rs)・[Selectのスナップショット構築](../../crates/bmz-player/src/app/select_flow/snapshot.rs)
- **軽微 — シーンと引き継ぎ。** Select、Play、Resultはそれぞれ `SelectSnapshot`、`RenderSnapshot`、`ResultSnapshot` を使用する。Playの各ステージは開始時に譜面を確定できる。途中Resultは終了したステージ、コース全体のResultは既存の譜面ハッシュ参照と同様に最後にプレイしたステージを使う。対象に挙げられていないDecideなどのシーンと、譜面のハッシュを特定できない状態は空と解釈する。[シーンのスナップショット構築](../../crates/bmz-player/src/app/scene_state.rs)・[Play開始時の状態確定](../../crates/bmz-player/src/app/play_flow/launch/start.rs)・[コースResultの譜面ハッシュ](../../crates/bmz-player/src/app/result_runtime.rs)
- **問題なし — 空・上限・値の一貫性。** 4フィールドはDB返却型の文字列で構成できる。同じ配列から各ラベルを `{symbol}{level}` で作り、全件をスペースで連結する。先頭10件だけが個別スロットの対象で、未所属と空きスロットは空文字。visibleは配列の件数にかかわらず連結結果が空文字かどうかで判定する。[DB返却型](../../crates/bmz-player/src/storage/difficulty_table_db.rs)・[既存text生成経路](../../crates/bmz-render/src/skin/state_values/text_state.rs)
- **軽微 — Luaとテキストrefの経路。** スタブに空テーブルを返す関数を置き、runtimeの安定アクセサー登録と操作分岐の両方に未使用の操作番号を追加できる。操作分岐では1始まりのLua配列を返す。トップレベルでスタブの戻り値を保存すると空のままなので、現在値の利用はruntimeコールバック内に案内する。`RenderLuaMainState` の入力は `SkinDrawState` と生成済みのtext mapなので、所属配列も描画状態から読めるようにする。描画側のtext生成に加え、Luaに渡すtext ID一覧とoption評価にも登録する必要がある。[スタブ](../../crates/bmz-skin/src/lua/sandbox/main_state.rs)・[runtimeディスパッチ](../../crates/bmz-skin/src/lua/runtime.rs)・[アプリ側のLua状態](../../crates/bmz-player/src/skin_loader/install.rs)・[text参照一覧](../../crates/bmz-render/src/skin/state_values/text_state.rs)・[option評価](../../crates/bmz-render/src/skin/condition/options.rs)
- **軽微 — キャッシュと更新。** Selectのスナップショット構築は描画・ポインター処理から繰り返し呼ばれる。ハッシュの組で空結果もキャッシュし、表の取得・削除や有効な取得元の変更時には同じ譜面でも更新する。Playではステージ開始時に取得した不変の所属と表示用ラベルを共有し、Resultへ引き継ぐ案で、毎フレームのDB参照・全件join・文字列の複製を抑えられる。Lua配列はruntimeで呼ばれたときに生成する。[Selectの呼び出し元](../../crates/bmz-player/src/app/select_flow/pointer.rs)・[表取得後の一覧更新](../../crates/bmz-player/src/app/background_jobs/tables.rs)・[Playのスレッド構成](../../docs/gameplay-runtime.md#snapshot-とイベント)

## 実装

第2段階の実装は完了した（下記「## 2026-12-02 第2段階の実装」参照）。origin/main 比で 55ファイル +1298/−85（この記録 54行を含む。実装・docs・テストのみでは 54ファイル +1244/−85）。作業ツリーの変更はこの記録と実装・docs・テストのみで、`.local/` は含めない。

## 検証

- fmt: `cargo fmt --check` 通過（2026-12-02）。
- Clippy: `cargo clippy --workspace --all-targets --locked -j 1`、警告・エラーなしで `Finished`（10分06秒、ログ `~/workspace/issue187-verify-clippy2-2026-12-02.log`）。
- テスト: `cargo test -p bmz-skin-document -p bmz-skin -p bmz-render -p bmz-player --locked --no-fail-fast -j 1`（ログ `~/workspace/issue187-verify-test-2026-12-02.log`）。bmz-skin-document / bmz-skin / bmz-render は全件通過。bmz-player は 3571 passed / 33 failed。33件中29件は既知ベースライン（`baseline-failures-vm.txt`）のテスト名と一致し、残り4件（detail_options の legacy 2件、mz_detail_options の folder_distribution 2件）は全件実行時に同梱スキン submodule の `music_select.luaskin` がまだ存在せず `path.exists()` で失敗したもの（実行終了 00:09:50 UTC に対し、同ファイルの更新時刻は 00:37 / 00:43 UTC）。その後に単独再実行したところ、既定の legacy 1件を含む5件すべて通過した。ベースラインの旧1件（`detail_experimental_off_keeps_legacy_and_on_shows_numbers_without_buttons`）は main 側で3件に分割されており、今回の実行では既定の1件が通過し、残り2件が上記の理由で失敗した。実装起因の新規失敗はゼロ。
- 既知の失敗はVM環境要因（同梱スキン submodule の素材が無いための早期 return、ロケール差異など）で、実装起因ではない。
- 実機でのスキン表示確認は未実施。

## 2026-12-02 第2段階の実装

- 難易度表用に `20400..=20499` を予約した。`20400` は全件のラベル、`20401〜20410` は先頭10件の個別ラベル、`20411` は全件ラベルが空文字でないときの表示条件。Luaの `main_state.difficulty_tables()` は `symbol`、`level`、`name`、`source_url` を持つ1始まりの配列を呼び出しごとに返す。ロード時は空テーブルで、Autoモードでも現在値を読むコールバックは実行時評価に残す。[公開仕様](../../docs/skin.md#bmz-difficulty-table-refs)
- mainへのリベース時に、`20300`・`20301` がシステムメッセージ（`bmz_system_message`）に割り当て済みだったため、難易度表用の予約を `20400..=20499` に移した。[既存定数](../../crates/bmz-skin-document/src/schema/constants.rs)
- `library.db` から1クエリで候補行を取得する。行単位でSHA-256を優先し、比較できない場合はMD5を使う。比較可能なハッシュが矛盾する行を除き、DBの `rowid` 順で同じ取得元・レベルの最初の行を残す。有効な設定済み取得元と現在のIRアカウントで絞る。既存行との照合ではハッシュの前後の空白と英字の大文字小文字を吸収する。[DB照会](../../crates/bmz-player/src/storage/difficulty_table_db.rs)
- Selectは譜面ハッシュの組で空結果もキャッシュする。有効な取得元とIRアカウントをキャッシュキーに含め、表取得・削除の完了でも無効化する。単曲Decideは開始する譜面、Playはステージの譜面を使用する。Play開始時の所属とラベルは単曲Resultと共有する。コース・フォルダ選択、コースDecide、コース中のステージResult、コースResultは空にする。[シーンとキャッシュのテスト](../../crates/bmz-player/src/app/difficulty_table_memberships/tests.rs)
- 動画出力もPlayスキンを評価するため、出力準備時に利用者のライブラリを読み取り専用で参照し、同じ所属とラベルを各フレームへ渡す。Windowsの直結出力には準備済みの所属を引き継ぐ。[動画出力の準備](../../crates/bmz-player/src/video_export/prepare.rs)
- 名前解決12件、全件連結・個別枠・表示条件、Luaのロード時と実行時、DB順・ハッシュ矛盾・重複・取得元、選曲切替、シーン境界と動画出力を自動テストでカバーした。[対応状況](../../docs/skin-compatibility.md)

## 2026-12-02 Astraレビュー対応

- GUI動画出力では、IR設定を除いたプロファイルをキューへ渡していたため、出力準備時にIR表の取得元を確定できなかった。キュー登録時に出力用プロファイルから取得元のプレフィックスを保存し、workerの所属照会へ渡す。現在のプロファイルと別の出力用プロファイルの両方を、IR表だけに所属する譜面で検証する。[キュー登録](../../crates/bmz-player/src/ui/chart_tools.rs)・[出力準備](../../crates/bmz-player/src/video_export/prepare.rs)
- 選曲の所属照会は既存の2つのハッシュ索引を使用する。保存時とlibrary DB v43への移行時に前後の空白を除き、ASCII英字を小文字化する。移行は既存の行ID、レベル、取得元を維持する。Select起動時に移行を適用し、v41以前からのアップグレードではv42の索引作成も同時に適用する。旧DBを読み取り専用で開くオフライン出力では、従来の正規化照会を使用する。照会は引き続きDB登録順で、比較できるハッシュの矛盾を除く。[DB照会](../../crates/bmz-player/src/storage/difficulty_table_db.rs)・[移行](../../crates/bmz-player/src/storage/migration/library.rs)
- 未所持譜面を選曲行にする際にもSHA-256の前後の空白を除く。実際の難易度表フォルダからSHA-256のみの未所持行を作り、所属照会を検証する。[表フォルダ](../../crates/bmz-player/src/screens/select_model/table.rs)
- `songlist.text` のテキスト評価にも描画状態の所属を渡す。選択行の表示条件20411と個別テキスト20402を、所属がある場合と空の場合で検証する。[選曲バー](../../crates/bmz-render/src/skin/document_render/select/graph.rs)
- Selectの照会失敗時は1秒後に再試行できるようにする。0件で成功した結果は通常どおりキャッシュする。一時的なSQLエラーからの復旧をテストで検証する。[Selectのキャッシュ](../../crates/bmz-player/src/app/difficulty_table_memberships.rs)
- 共有Gitインデックスとオブジェクト領域が読み取り専用のため、作業用のインデックスとオブジェクト領域で2つの新規Rustファイルとこの記録をintent-to-addし、`.local/issue187.diff`を生成する。既存のRmz-skinサブモジュール差分は除外する。

### レビュー修正の検証

- SQLite 3.45.1のインメモリDBに48,000行を入れ、両ハッシュがある1譜面の照会を比較した。中央値は修正前29.56 ms（20回）、修正後0.019 ms（200回）。`EXPLAIN QUERY PLAN`では旧照会の`SCAN dte`が、両ハッシュ索引の検索と候補rowidの主キー検索に変わった。Rustテストでも旧DBの読み取り、移行後の一致結果、両索引の利用を確認した。
- 対象テストは`difficulty_table`フィルターで54件、`video_export`フィルターで27件が通過した。動画出力のGPU実機テスト2件とベンチマーク1件は既定のignore。選曲スナップショット14件のうち3件は既知ベースラインと同じ言語設定による失敗で、日本語ロケールを指定した再実行では14件とも通過した。
- `cargo fmt --all --check`、`cargo check --workspace --locked -j 1`、`cargo clippy --workspace --all-targets --locked -j 1 -- -D warnings`は通過した。ビルドには指定の`LIBCLANG_PATH`とCargoのPATHを使用し、既存のビルド成果物に合わせてデバッグ情報とインクリメンタルビルドを無効にした。
- `cargo test --workspace --locked --no-fail-fast -j 1`ではbmz-playerが3496 passed、112 failed、77 ignoredで、他のクレートとdoc-testは通過した。修正前の同一サンドボックスのbmz-playerバイナリは3492 passed、112 failed、77 ignored。失敗した112件のテスト名はすべて一致し、VMベースラインの30件とも照合した。一致した4件以外も、ソケット・D-Busの権限拒否を含め修正前に再現した。詳細ログはローカルの`.local/issue187-verification/brief4/`に保存した。
- 最終の`cargo test -p bmz-skin-document -p bmz-skin -p bmz-render -p bmz-player --locked --no-fail-fast -j 1`でもbmz-playerは3496 passed、112 failed、77 ignored。失敗したテスト名はworkspace実行と修正前の実行の両方に全件一致した。bmz-renderは1092件、bmz-skinは446件、bmz-skin-documentは42件が通過した。
- 最終差分について`git diff --check`と、ベース`66885264`の展開コピーに対する`git apply --check`が通過した。実機でのスキン表示と動画エンコードは未実施。

## 2026-12-02 Play所属キャッシュの鮮度

- Opusレビューの任意指摘（同じ譜面を続けてプレイすると前回の所属を使い、間の表再取得やIRアカウント切り替えが反映されない場合がある）に対応した。Playの所属は譜面ハッシュだけでなく、有効な取得元、IRアカウント、表の更新回数（`difficulty_table_revision`）を合わせて照合する。表の取得完了・削除・アカウント表の更新では、Selectのキャッシュを捨てると同時に更新回数を進める。[所属キャッシュ](../../crates/bmz-player/src/app/difficulty_table_memberships.rs)・[表の更新処理](../../crates/bmz-player/src/app/background_jobs/tables.rs)
- 通常のPlay入場（Decide・リトライ）はもともと入場時に所属を取り直していた。照合をハッシュだけで行っていたのは、準備済み譜面の反映時とプレイセッション開始時の再確認で、練習モードの各ラウンドはこの経路だけを通る。これらで古い所属を使い続けることがなくなる。
