# ゼロ埋めした#LNMODEでIR送信が止まる不具合の修正

調査時のBMZ Playerは `73141cec3`（v0.5.5相当）。報告譜面は `_7_overdrive.bms`（The 5,142,631,537th Cycle [SP OVERDRIVE]、MD5 `1fd6ee9ba17d3146b326e6ef4d07922f`、3737ノーツ、`#LNOBJ 01` と `#LNMODE 01`）。BMZ IRは送信・ランキング取得ができ、rianIRだけがリザルトで「送信対象なし」になっていた。

## 原因

- Kaleid対応で追加した `parse_resolved_with_layout()` の妥当性判定が、`#LNMODE` の値を `"1"|"2"|"3"|"4"` の文字列で比較していた。`01` は `invalid #LNMODE 01; ignored` の診断になり、`KaleidProvenance::partial()` が真になる。rianIR・BMS-IRは部分対応の結果を保留するため、送信もランキング取得も止まる。
- HLNの前処理（`long_note_headers::preprocess`）も `"4"` の文字列比較だった。`04` はHLNにならず、bms-rsが1〜3以外として捨てるため既定のLNになっていた。
- `01`〜`03` はbms-rsが `u8` として読むため、採点の解釈は正しかった。誤っていたのは診断だけである。

## 上流との比較

| 実装 | 解析 | 有効な値 | 無効な値 |
|---|---|---|---|
| beatoraja（`exch-bms2/jbms-parser` `9c99046`、同梱jarも同じ） | trim後に `Integer.parseInt` | 0〜3。0は未定義に戻す | 警告して無視 |
| LR2orajaED-rian（`rian-eimu/jbms-parser` `b18d812`） | trim後に `Integer.parseInt` | 0〜4。0は警告なしで変更しない | 警告して無視 |
| bms-rs 1.0.0 | `args.parse::<u8>()` | 1〜3 | 警告して無視 |

- いずれも先頭の `+` と0埋めを受け付け、小数・負数・余分なトークン・範囲外は無効、複数宣言は最後の有効値が残る。
- `Integer.parseInt` はUnicodeの数字（全角の `１` 等）も読むが、bms-rsとBMZはASCIIだけを読む。修正前から同じ差で、今回は変更していない。

## 修正

- `parse_lnmode()` で、trim後の値を `i32` として読み、1〜4だけを有効とする。妥当性判定とHLNの前処理の両方がこれを使う。
- 前処理は有効な値を `#LNMODE 1` / `2` / `3` に書き直してbms-rsへ渡す（HLNは `1` とHLNフラグ）。無効な値はそのまま渡し、bms-rsが無視するので、最後の有効値が残る順序は変わらない。原本のバイト列・ハッシュ・`bms_headers` は変えない。
- 0は従来どおり診断に残す。BMZは無効な値の `#LNMODE` 行でもLN種別を指定済み（defined）として扱い、beatoraja / EDの未定義LNと解釈が異なるため、IRの保留を外さない。
- library.db 45で、`kaleid_json` に `invalid #LNMODE` を含む譜面の `import_version` を-1にする。文字コードの上書きと同じ仕組みで、ファイルや書庫が同じでも次回のスキャン（通常の更新）で取り込み直す。全削除・再登録は不要。
- `KaleidProvenance::INTERPRETATION_VERSION` と `CHART_IMPORT_VERSION` は上げていない。score.db・Replayの各プレイの証拠も書き換えない。

## 類似箇所の監査

Kaleid対応のコミット `886988462` 以降の解析処理を確認した。

- CONDITIONALの評価位置とWHENの値は `f64` として読んでおり、文字列比較ではない（EDも `Double.parseDouble`）。
- CNOBJ / HCNOBJ / HLNOBJの値とKaleidチャンネルのオブジェクトは `ObjId` として読む。固定2桁・基数に意味がある値なので整数化しない。チャンネル（ST、SF〜SI、17 / 27、F〜O）も固定の2文字で判定する。
- Kaleidチャンネルの抽出では、`#BASE 62` を行全体の文字列で判定している。ただしオブジェクトの妥当性と `00` の判定は基数で変わらず、ポーションの回復値は常にbase36で読むため、結果は変わらない。変更していない。
- `#BASE 062` をbase62とするか（EDは62、bms-rsは36）は、Kaleid以前からの一般のパーサーの差であり、今回は扱っていない。
- `bms_has_explicit_ln_mode()` は値にかかわらず `#LNMODE` 行があればdefinedとする。無効な値の扱いだけがbeatoraja / EDと異なる。score keyに関わるため変更していない（上記の0と同じく診断でIRは保留される）。

## ローカルDBでの影響

`data/library.db`（開発用runtime data、読み取り専用で集計）では、`invalid #LNMODE` の診断を持つ譜面が281件あった。内訳は `01` が219件、`02` が33件、`03` が26件、`0` が3件。修正後は `0` の3件だけが部分対応のまま残る。

報告譜面を修正後のパーサーで読むと、MD5は同じで、3737ノーツ、スクラッチのLNOBJ（バックスピン）2本、defined LN、Kaleidの診断なしになった。DBの旧行（3737ノーツ、診断あり）とノーツ数は一致する。

## 検証

- 譜面のテスト（`crates/bmz-chart/src/import/tests/cases_02.rs`）は、`1`〜`4` と `01`・`001`・`+1` 等で、ハッシュと生ヘッダーを除く解釈全体と警告が一致することを、バックスピン2本を含むLNOBJ譜面で確認する。RANDOMの採択・不採択と複数宣言の優先順位、無効な値（`0`・`-1`・`5`・`1.0`・`1 2`・`x`・空）で診断と直前の有効値が残ることも確認する。修正前のパーサーでは、新しい2件のテストが失敗することを確認した。
- IRのテスト（`crates/bmz-player/src/ir/kaleid.rs`）は、rianIR / BMS-IRの送信・選曲時のランキング取得の可否が通常表記とゼロ埋めで一致し、HLN（BMS-IR）・ダミーノーツ・無効な値の保留が残ることを確認する。
- 移行のテスト（`crates/bmz-player/src/storage/migration.rs`）は、旧版の診断を再現した行だけが移行で-1になり、次回のスキャンで取り込み直され、無効な値の譜面は診断が残ることを確認する。最小構成の `charts` で移行を通す既存テスト3件は、実スキーマに常にある `import_version` 列を仮スキーマへ追加した。
- `data/library.db` をsqliteのbackup APIでscratchpadへ複製し、`BMZ_DATA_DIR` を複製先にして `songs load "G:/BMS/OTHERS/[bta26_ogg]cycle"` を2回実行した。1回目に移行（44→45）が適用されて同じフォルダの9譜面（すべて `#LNMODE 01`）が取り込み直され、診断が消え、ノーツ数は9譜面とも変わらなかった。2回目はすべてスキップした。元のDBには書き込んでいない。
- `cargo check --workspace --locked`、`cargo clippy --workspace --all-targets --locked -- -D warnings` が成功した。`cargo test --workspace --locked --no-fail-fast` は上記の仮スキーマの3件だけが失敗した。修正後に `bmz-player` のfmt・check・all-targets Clippy・テストを再実行し、すべて成功した（libは3722件成功、128件ignored）。`bmz-chart` のunitテストは231件成功、6件ignored。

## 未確認・残課題

- 実機での選曲画面のランキング表示・rianIRへの送信は確認していない。本番IRへの送信は行っていない。
- 修正前に保存したプレイ（`01`〜`03` の譜面）は、採点の解釈は同じだが、証拠に診断が残るため、backfill・再送でもrianIR / BMS-IRの保留が続く。プレイ時の解釈を個別に確かめずに証拠を書き換えることはしない。
- `#LNMODE 04` の譜面は解釈がLNからHLNに変わる。ローカルDBには該当がなかった。
- リザルトのIRパネルは、譜面の非対応で送信しなかったproviderも「送信対象なし」と表示する。理由は上部の注記に1件だけ出る（複数のproviderでは後のものが残る）。providerごとの理由表示は別の作業とする。
