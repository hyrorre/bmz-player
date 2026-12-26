# LN / CN / HCN / HLNの扱い

BMZはbeatoraja完全互換ではなく、譜面が宣言したLNMODEとユーザーの希望するLNMODEを分けて扱います。
ユーザーはprofileの設定で、譜面のLN宣言を尊重するか、特定のLN種別へ強制するかを選べます。
KaleidBeat拡張のHLNの扱いは[HLN（KaleidBeat拡張）](#hlnkaleidbeat拡張)を参照してください。

## 用語

- undefined LN: BMS側に`#LNMODE`などの明示的なLN種別宣言が無いlong noteです。現在のBMSで主流の形です。
- defined LN/CN/HCN/HLN: BMS / BMSON側が明示した`LN`, `CN`, `HCN`, `HLN`のlong noteです。
- profile policy: ユーザーが`profile.toml`に設定する希望です。
- score policy: score DBの保存キーに使う、実プレイ結果の区別単位です。
- effective LN mode: 実際に降らせるLN種別です。`LN`, `CN`, `HCN`, `HLN`、混在は`Mixed`です。

## 4K・6K・8Kの終端レーン

`#4K`・`#6K`・`#8K`を宣言したBMSでは、`#LNOBJ`・`#CNOBJ`・`#HCNOBJ`・`#HLNOBJ`の終端に
始点と同じレーン変換を適用します。`#LNMODE`などの指定で終端に重ねた音を復元する場合も、同じレーンに置きます。
たとえば`#6K`のチャンネル15のLNは始点も終端も4鍵に置き、同時刻のチャンネル18のタップは5鍵に残ります。

## プロファイル設定

`profile.toml`の`[source_options.7k]`などに、元譜面のキー数ごとに`ln_mode_policy`を保存します。
従来の`[play]`の値は移行時に各キー数へコピーします。[キー数別設定](settings.md#プレイ)を参照してください。

設定値:

- `auto_ln`
- `auto_cn`
- `auto_hcn`
- `force_ln`
- `force_cn`
- `force_hcn`

`auto_*`は譜面の明示LN種別を尊重し、未定義LNだけをユーザー設定の種別として解釈します。
`force_*`は譜面の明示LN種別に関係なく、指定した種別としてプレイします。

### HLN（KaleidBeat拡張）

HLN（LNMODE 4、HLNOBJ、BMSONの`ln_type` / `t=4`）にも、上記の6個の設定をそのまま使います。
HLNを選ぶ設定は追加していません。状態遷移・終端音・IR条件は[KaleidBeat拡張](kaleid.md)を参照してください。

- `auto_*`は、譜面が定義したHLNを維持します。
- `force_ln` / `force_cn` / `force_hcn`は、元のHLNも指定した種別へ変換します。
- スコア区分の`LnScorePolicy::ForceHln`は、区分を集約するための内部の値です。プロファイルの設定値にはありません。

## ライブラリDB

BMSフォルダスキャン時に、各譜面のlong note構成を`library.db`に保存します。

`charts`に保存するflags:

- `has_undefined_ln`
- `has_defined_ln`
- `has_defined_cn`
- `has_defined_hcn`
- `has_defined_hln`

BMZ内部では`ChartLnProfile`として扱います。

`#LNMODE`が明示されていないBMSのlong noteはundefined LNとします。
`#LNMODE`が明示されているBMSのlong noteは、そのモードのdefined LN/CN/HCNとします。
`#LNMODE`の値は整数として読むため、`01`と`1`は同じ指定です（詳細は[kaleid.md](kaleid.md)）。

## スコアの区分（score policy）

score DBには`LnScorePolicy`を保存します。

保存値:

- `AutoLn`
- `AutoCn`
- `AutoHcn`
- `ForceLn`
- `ForceCn`
- `ForceHcn`
- `ForceHln`（元HLNのみのAUTO集約用。設定値ではありません）

score policyはprofile policyとchart LN profileから決めます。

| Chart LN profile | `auto_ln` | `auto_cn` | `auto_hcn` | `force_ln` | `force_cn` | `force_hcn` |
| --- | --- | --- | --- | --- | --- | --- |
| LNなし | `ForceLn` | `ForceLn` | `ForceLn` | `ForceLn` | `ForceLn` | `ForceLn` |
| undefined LNのみ | `ForceLn` | `ForceCn` | `ForceHcn` | `ForceLn` | `ForceCn` | `ForceHcn` |
| defined LNのみ | `ForceLn` | `ForceLn` | `ForceLn` | `ForceLn` | `ForceCn` | `ForceHcn` |
| defined CNのみ | `ForceCn` | `ForceCn` | `ForceCn` | `ForceLn` | `ForceCn` | `ForceHcn` |
| defined HCNのみ | `ForceHcn` | `ForceHcn` | `ForceHcn` | `ForceLn` | `ForceCn` | `ForceHcn` |
| defined HLNのみ | `ForceHln` | `ForceHln` | `ForceHln` | `ForceLn` | `ForceCn` | `ForceHcn` |
| defined LN/CN/HCN/HLN混在 | `AutoLn` | `AutoLn` | `AutoLn` | `ForceLn` | `ForceCn` | `ForceHcn` |
| undefined + defined LNのみ | `ForceLn` | `AutoCn` | `AutoHcn` | `ForceLn` | `ForceCn` | `ForceHcn` |
| undefined + defined CNのみ | `AutoLn` | `ForceCn` | `AutoHcn` | `ForceLn` | `ForceCn` | `ForceHcn` |
| undefined + defined HCNのみ | `AutoLn` | `AutoCn` | `ForceHcn` | `ForceLn` | `ForceCn` | `ForceHcn` |
| undefined + defined HLNのみ | `AutoLn` | `AutoCn` | `AutoHcn` | `ForceLn` | `ForceCn` | `ForceHcn` |
| undefined + 複数のdefined種別 | `AutoLn` | `AutoCn` | `AutoHcn` | `ForceLn` | `ForceCn` | `ForceHcn` |

補足:

- LNが無い譜面はLN種別でスコアを分ける意味が無いため、常に`ForceLn`に正規化します。
- undefined LNのみの譜面では、実際にはユーザー設定の種別しか降らないため`auto_*`も`force_*`に寄せて保存します。
- defined単一種別のみの譜面では、`auto_*`は譜面定義に寄せて`Force*`として保存します。
- defined種別が混在する譜面では、beatoraja互換の固定挙動に寄せず、譜面の混在を表す`AutoLn`として保存します。
- AUTOはdefined種別を維持し、undefined部分にだけfallbackを適用します。その結果が単一種別なら、その`Force*`へ正規化します。複数種別が残りundefinedもある場合は、fallbackに応じた`AutoLn` / `AutoCn` / `AutoHcn`を保存します。

これは保存区分の正規化仕様の拡張です。従来から変わるのは、undefined + defined LNのみの
AUTO(LN)、undefined + defined CNのみのAUTO(CN)、undefined + defined HCNのみの
AUTO(HCN)の3ケースだけです。profile.tomlの希望設定、元譜面のflags・型別件数は変更しません。
各pairの実効型、判定、ゲージ、採点対象数、最大EXは元のAUTOと同じです。
CNとHCNの混在は、採点対象数が同じでもゲージが異なるため`ForceHcn`にまとめません。

## 実際に使うLN種別（effective LN mode）

score policyからundefined LNのfallback種別を決めます。

- `AutoLn` / `ForceLn` -> `LN`
- `AutoCn` / `ForceCn` -> `CN`
- `AutoHcn` / `ForceHcn` -> `HCN`

defined種別が混在する譜面ではscore policyは`AutoLn`になります。
実プレイではnoteごとのdefined種別を尊重し、undefined部分だけfallback種別で解釈します。

`force_*`の場合はdefined / undefinedに関係なく全long noteを指定種別として扱います。

## 実行時の判定

始点 / 終点の扱いはbeatorajaの`JudgeManager`を基準にします。ここでいうLN / CN / HCNは、
profile policyを適用した後のeffective LN modeを指します。

LN / CN / HCN / HLNはいずれも、早押しが始点判定として受理されると、その入力時刻から本体を保持中として描画し、
スキンのHOLDタイマーを開始します。HCNのactive/damageタイマーは譜面上の始点から、HLNのactive/damageタイマーは
受理した入力時刻から動きます。早押しした場合の保持ゲージは、どちらも譜面上の始点から時間を数えます。

- LNは始点押下時の判定を保持し、終点まで維持できた時点で1ノーツ分として確定します。
  始点と終点を別々のスコア対象にはしません。
- beatoraja modeのLNを終点のGOOD幅以内で早く離した場合は、上流と同じく終点時刻まで判定を保留します。
  終点前に押し直すと早離しを取り消し、始点の判定で確定します。押し直さなければ、離した時刻の
  判定（始点と終点の悪い方）を終点通過時に確定します。BAD以下は離し猶予が0ならその場で確定し、
  9Kでは猶予切れと終点通過のうち先に到達した時点で、保留中の離し判定を確定します。
  LR2oraja / DX modeは上流と同じく離した時点で確定します。
- CN / HCNは始点と終点を別々のスコア対象として扱います。始点は押下時、終点は離した時に
  それぞれ判定します。
- CN / HCNの始点を見逃した場合、beatorajaと同じく始点と対応する終点の両方を
  その時点でPOORにします。終点時刻まで追加POORを遅延させません。
- CN / HCNの終点を離して判定する場合は通常ノート窓ではなくlong-note end窓を使います。
- 方向付きスクラッチCN / HCN (BSS)は、始点と同じ方向のReleaseがlong-note end窓内なら
  そのReleaseで終点を判定します。beatorajaはこのReleaseを無視して逆方向Pressを待つが、
  BMZはスクラッチを止める操作だけでも終点を取れるよう、ここを意図的に変更しています。
- 上記Releaseの直後30ms以内（30msちょうどを含む）に来た最初の逆方向Pressは1回だけ
  吸収し、通常ノート、空POOR、同時刻のMine、フォールバックキー音を起動しません。
  採点確定後の入力音も同じ条件で抑止します。後続の地雷を保持したまま通過すれば被弾します。
  2回目以降のPress、同方向Press、30msを超えたPressは通常どおり処理します。Releaseを伴わず逆方向Pressで終点を取る場合は、終点だけを判定し、
  同じ入力を直後の通常ノートへ流しません。
- オートプレイとオートスクラッチは、長押し開始時の方向を終端のReleaseに引き継ぎます。
  終端でKEYOFFを1回だけ開始し、押下から80ms後の自動解放予約を取り消します。
  オートの次のPressは譜面上の別のノートに対応するため、上記の反転操作の吸収対象から外します。
  同じレーンにHLNが重なる場合は、残る長押しがある間はKEYONを保ち、最後の終端でKEYOFFを開始します。
- CN / HCNを離さず終点を通過した場合の見逃し確定時刻は、long-note endの
  BAD終端ではなく通常ノートのlate BAD終端を使います。
- 9Kのbeatoraja PMSとDX POPのrelease marginはそれぞれ200msと165msです。BAD / POOR相当の
  早離しは直ちに確定せず、この猶予内に押し直すと取り消します。猶予を過ぎると保留判定を確定します。
  それ以外の通常レーンとlong scratchのmarginは0です。
- HCNの`passing`参照自体は現在時刻が始点を通過すると設定されるが、始点stateが未判定の
  `0`の間はactive/damageタイマーとゲージ増減を動かしません。始点が判定済みになった後、
  HCN区間では回復中の経過時間を加算し、減衰中は減算します。累計が+200msを超えると回復、
  −200msを下回るとダメージを1回適用し、超過分を次へ繰り越します。離鍵・押し直し・終端までの経過時間は
  その直前の状態で数えます。HCNとHLNが別レーンで重なる場合も、各レーンのゲージ増減を
  閾値を超えた譜面時刻順に適用します。ゲージ増加の表示タイマーも回復した譜面時刻から始まります。
  HARDなどの途中終了ゲージが尽きた時点で採点を閉じます。
- BMZは4ルール共通で、同じレーンの実効HCN本体を通過中に選ばれた空POORを抑止します。
  保持復帰操作への追加ペナルティを避けるための仕様で、DXは上流と同じ、
  beatoraja / LR2orajaは意図的な互換例外です。
  補正済みの判定時刻で `start_time <= input_time < end_time` を確認します。
  途中離しや始端見逃しで保持の管理状態が解除された後も、この区間内は対象です。
  空POORの判定表示・音・履歴を発生させず、押下状態と既存の保持復帰・音量復帰は通常どおり更新します。
  始端・終端の失敗、離している間の継続ダメージ、通常ノーツの判定とMultiBad、地雷は維持します。

参照箇所:

- beatoraja: `.local/beatoraja/src/bms/player/beatoraja/play/JudgeManager.java`
- beatoraja判定窓: `.local/beatoraja/src/bms/player/beatoraja/play/JudgeProperty.java`
- LR2oraja Endless Dream DX: `.local/lr2oraja-endlessdream/core/src/bms/player/beatoraja/play/JudgeManager.java`
- DX判定窓: `.local/lr2oraja-endlessdream/core/src/bms/player/beatoraja/play/JudgeProperty.java`

## スコアDB

score DBはprofileごとに分かれています。
LN policyはprofile内のスコア・リプレイをさらに分けるキーとして扱います。

保存先:

- `score_history.ln_policy`
- `score_best.ln_policy`
- `replay_slots.ln_policy`
- `course_scores.ln_policy`
- `course_replay_slots.ln_policy`

主キー:

- `score_best`: `(chart_sha256, ln_policy)`
- `replay_slots`: `(chart_sha256, ln_policy, slot)`
- `course_scores`の検索キー: `(course_hash, ln_policy, rule_mode)`
- `course_replay_slots`: `(course_hash, ln_policy, rule_mode, slot)`

単曲の`ln_policy`は譜面ごとに正規化した`LnScorePolicy`を保存します。コースも
全譜面の`ChartLnProfile` flagsを論理和で集約し、コースLN constraintによる
undefined LN fallbackを反映してから、同じ`score_ln_policy`規則で正規化した
`LnScorePolicy`を保存します。したがって、全譜面にLNが無いコースは設定にかかわらず
`ForceLn`、単一のdefined種別だけを含むコースのAUTOはその`Force*`、defined
種別が混在するコースのAUTOは`AutoLn`になります。undefinedとdefinedが混在する
場合は、fallback適用後に単一種別へ揃えば`Force*`、複数種別が残ればfallbackに応じた
`AutoLn` / `AutoCn` / `AutoHcn`を区別します。ユーザーの明示FORCEはconstraintより優先します。
AUTOを先にFORCEへ正規化してからconstraintを適用することはありません。
例えばundefinedのみのstage + defined CNのみのstageでは、AUTO(LN) + constraint CNは
`ForceCn`です。defined HCNのstageならCNとHCNが残るため`AutoCn`です。
保存policyを`as_setting()`で復元しても各stageの実効型を維持します。
既存のコーススコアは設定値を一意に復元できないため、migrationでは
`ForceLn` bucketへ移します。

通常リプレイファイルは`score_history`が個別pathを持つため、ファイル名衝突は起きにくいです。
replay slotは同じchart SHA256 / slot番号を複数policyで使うため、新規保存時のslot replayファイル名に`ln_policy`を含めます。

今回の3ケースの既存ローカル記録（旧`Auto*`区分）は移行も互換参照もしません。
対象の譜面はほとんど無いため、旧記録は旧区分のまま残し、新規プレイは`Force*`側に保存します。
旧区分のBEST・replay slotは新区分の選曲表示やリザルト比較には現れません。

## 外部スコアDBの取り込み（LR2 / beatoraja / LR2oraja）

スコアインポートは「BMZ メニュー → データ移行」の「スコアインポート」から行います。

### 経路

| 種別 | ソースDB | 照合キー | 保存`rule_mode` | `ln_policy` |
| --- | --- | --- | --- | --- |
| LR2 | LR2 `score` | MD5 | `Lr2` または `Lr2Oraja`（初期値） | 常に`ForceLn` |
| beatoraja | `score` / `scoredatalog` | SHA256 | `Beatoraja` | `score.mode` + 正規化 |
| LR2oraja | beatoraja形式 | SHA256 | `Lr2Oraja` | 同上 |
| LR2oraja (DX) | beatoraja形式 | SHA256 | `Dx` | 同上 |

元DBの`minbp`は判定内訳由来の履歴BPと分けて保存し、独立したBEST BPへ反映します。
旧版で失われたminbpも、修正版で同じ元DBを再インポートすると既存履歴へ補完できます。
値の意味、未知値、再インポート・削除時の扱いは[スコア保存仕様](score-persistence.md#外部スコアdbの最小bp)を参照します。

### beatoraja / LR2oraja の `score.mode`

beatoraja系の`mode`はkey modeではなくLNMODEです。

- `0` = LN, `1` = CN, `2` = HCN
- undefined LNがある譜面だけ`mode`が分かれます。無い譜面は常に`0`

インポート時は`mode`を`AutoLn` / `AutoCn` / `AutoHcn`にマップし、libraryの`ChartLnProfile`と合わせて`score_ln_policy`で正規化します。

### ノーツ数チェック

外部DBのノーツ数と、**正規化後の`ln_policy`における期待スコア対象ノーツ数**を比較します。

- beatoraja系は`score.notes`、純LR2は`score.totalnotes`を外部DBのノーツ数として使う
- 期待値 = `Tap + LongStart`（library / chart `total_notes`）+ effective CN/HCNのlong pair数
- library `total_notes`自体はln_policy非考慮のため、生値だけでは比較しない
- 現行の解析バージョンで保存した`ChartLnCounts`と`scored_total_notes()`を使い、件数確認のためにBMSを再読込しません。譜面ファイルが移動・消失していても検証できる
- 同一ハッシュの古い解析情報より新しい情報を優先します。最新の情報が無い場合は再スキャンが必要な理由を表示する
- 不一致かつpolicyが`ForceLn`以外なら`ForceLn`で期待値を再計算して再比較（ビルド差フォールバック）
- それでも不一致ならその行は`failed`としてスキップする
- あわせて`EX score <= 外部ノーツ数 * 2`、`max combo <= 外部ノーツ数`を検証する

判定合計はノーツ数チェックに使いません。beatoraja系は途中FAILEDで未処理ノーツが判定に含まれず、非消滅判定では同じノーツに複数判定が付く場合があります。純LR2の`poor`にはEmpty Poorも含まれるため、いずれも判定合計とノーツ数の一致は保証されません。

結果には未所持、重複、ノーツ数不一致、読み込み失敗、譜面情報の更新が必要、不正なスコア、未対応を分けて件数と代表理由を表示します。
ノーツ数不一致では元件数・選ばれたLN policyの期待値・各FORCE設定の期待値を表示します。
未定義LN譜面で`mode=0`にCN相当の`notes`が保存されていても、CNとして取り込む補正はしません。
再スキャンはlibraryの解析情報を更新する操作で、読み取り専用で開く外部score DBの`mode` / `notes`は修正しません。

純LR2はCN/HCNが無いため常に`ForceLn`とし、`score.totalnotes`と期待ノーツ数を照合します。

BMZのscore DB schema migrationで既存行へ付けた`ForceLn`既定値は、上記インポートとは別件です。

## 実装の入口

- policy calculation / expected scored notes: `crates/bmz-player/src/ln_policy.rs`
- external score import: `crates/bmz-player/src/storage/score_import.rs`
- runtime judgement: `crates/bmz-gameplay/src/judge/engine/mod.rs`
- HCN passing / gauge: `crates/bmz-gameplay/src/session.rs`
- profile config: `crates/bmz-player/src/config/profile_config.rs`
- chart LN profile persistence: `crates/bmz-player/src/storage/library_db.rs`
- score DB persistence: `crates/bmz-player/src/storage/score_db.rs`
- play start / result wiring: `crates/bmz-player/src/screens/play_start.rs`, `crates/bmz-player/src/screens/play_finish.rs`
- select screen lookup: `crates/bmz-player/src/screens/select_model.rs`
