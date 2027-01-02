# BMZ IR（Internet Ranking）

BMZ公式IRのAPIと、BMZ Player側のIRクライアントの現在の仕様をまとめた文書です。
rianIRとの互換は[rianIR互換プロバイダー](rian-ir.md)、アシスト・特殊モードを含むスコアの保存・送信条件は[スコア保存・アシスト・IR送信条件](score-persistence.md)を参照してください。
設計時の案・未決事項・実装タスクの経緯は[BMZ IRの設計記録](../notes/2026/2026-06-04-bmz-ir-design.md)にあります。
KaleidBeat拡張を含むスコアの扱いは[KaleidBeat拡張のスコア](#kaleidbeat拡張のスコア)にまとめています。

## 概要

- 公式IRサーバーは、Nuxt + NuxtHub DB（Cloudflare D1）/ Drizzle ORMで実装しています。リプレイの本体はR2（NuxtHub blob）に保存します。
- BMZ Playerは公式IR APIに直接依存せず、IRごとのprovider実装を通して送信・取得します。公式IRもrianIR・BMS-IRも、同じqueueとproviderの仕組みで扱います。
- スコアは有効なすべてのIRへ送ります。ランキング・ライバル・難易度表の取得とIRページを開く操作は、primary providerだけで行います。
- クライアントの単曲・コースランキング通信は`ir/ranking.rs`に集約し、SelectとResultで共有します。画面ごとのキャッシュ・取得タイミング・表示状態は各画面で管理します。
- [Viewer](viewer.md)で開いた譜面のランキングを取得せず、スコア・リプレイの送信ジョブや後日送信の対象となるプレイ履歴も作成しません。
- 譜面はSHA-256を主キーにします。MD5はbeatoraja系との互換と外部IRとの連携のために保持します。
- ランキングの主軸はEXスコアです。
- スコアを分ける単位（score identity）は`chart_sha256` / `ln_policy` / `double_option` / `rule_mode` / `scoring`です。`gauge`はプレイ設定・表示用に保存しますが、ランキングを分ける条件にはしません。
- LN / CN / HCNの区別は[LN / CN / HCNの扱い](ln.md)の`LnScorePolicy`に従います。
- 改ざん検出（evidence）は、提出内容が後から変わっていないことを示すための仕組みです。改造したクライアントによる不正を防ぐものではありません。

## 単一実効LN型の正規化と過去投稿

新規単曲・コースの投稿とランキング取得には、[LN正規化規則](ln.md)の`LnScorePolicy`を使います。
AUTOのfallbackをundefined部分へ適用した結果が単一種別なら`rule.ln_policy`は対応する
`Force*`です。`rule.effective_ln_mode`は実際のプレイ種別、単曲の`chart.ln_profile`は
変換前の元譜面の情報を維持します。コースは元profile集約、constraint fallback、正規化の順です。
既存のアシスト等の送信可否条件は変わりません。現行サーバーは新Forceと旧Autoの両方を受理します。

これは新規投稿の区分変更です。過去のAuto投稿と旧クライアントからの投稿は旧区分に残ります。
過去IRランキングのAuto→Force一括統合、本番DB変更・デプロイは対象外です。

既存outboxのgameplay本文、idempotency/submission key、送信済みsnapshot、remote score ID対応、
既存replayのバイト列・hash・pathは保持します。旧outboxの再送は保存済み本文を使い、
必要な署名付与だけ既存送信処理に従います。local backfillも保存時のpolicyを維持し、
同じidempotency keyの投稿内容を新しい正規化値へ書き換えません。

## API一覧

認証が必要なAPIは、WebのセッションCookieか、BMZ Player向けのBearerトークンで呼び出します。
Cookieで認証した更新要求には、スコアの単曲・一括送信、リプレイ、設定変更、削除、管理操作を含めて同一オリジンの確認が必要です。
`GET`、`HEAD`、`OPTIONS`にはこの確認を行いません。

### 送信元の確認（CSRF対策）

1. `Sec-Fetch-Site`の値が`same-site`や`cross-site`など、`same-origin`と`none`以外なら拒否します。
2. `Origin`があれば、リクエスト先のスキーム・ホスト・ポートと照合します。`null`や不一致の場合はほかのヘッダーで補えません。
3. `Origin`がなければ`Referer`のオリジンを照合します。どちらもなければ`Sec-Fetch-Site: same-origin`が必要です。

送信元を確認できない場合は403を返します。Cloudflare WorkersではWorkerが受け取ったリクエストのURLを照合に使います。

| 操作 | 送信元の確認とCookieの扱い |
|---|---|
| ログイン・登録で`client_type`を省略、または`web`を指定 | Cookieがまだない場合も送信元を確認し、成功時にWebセッションを設定します。 |
| ログイン・登録で`desktop`を指定 | 送信元のヘッダーは不要です。トークンを発行し、既存のCookieには触れません。 |
| 通常の認証付きAPIに空でないBearerトークンを指定 | Bearer認証を優先し、送信元のヘッダーは不要です。無効なトークンはCookieが有効でも401です。 |
| `POST /api/v1/auth/refresh` | 本文の`refresh_token`で更新します。Cookieは変更しません。 |
| `POST /api/v1/auth/logout` | WebセッションのCookieまたはH3のセッションヘッダーがあれば、トークンを併用していても、すべての失効処理に先立って送信元を確認します。トークンだけなら確認は不要です。 |
| `DELETE /api/_auth/session` | NuxtによるCookieの消去にも送信元の確認が必要です。この操作だけではサーバー側のトークンは失効しません。 |

### 認証とアカウント

```http
POST   /api/v1/auth/register
POST   /api/v1/auth/login                      # email + password → provider_key + access / refresh token
POST   /api/v1/auth/refresh                    # refresh tokenのrotation + provider_key
POST   /api/v1/auth/logout                     # 提示した有効なtokenのセッショングループをログアウト
GET    /api/v1/me
GET    /api/v1/profile
PUT    /api/v1/profile                         # display_name / bio / daily_boundary_minutes
PUT    /api/v1/account/email
PUT    /api/v1/account/password
DELETE /api/v1/account
GET    /api/v1/sessions                        # ログイン中のsession一覧
DELETE /api/v1/sessions/{id}
GET    /api/v1/device-keys                     # 自分の署名鍵の一覧
POST   /api/v1/device-keys                     # 公開鍵の登録（同じ鍵は再利用）
DELETE /api/v1/device-keys/{id}                # 失効（revoked_at）
```

### スコアとリプレイ

```http
POST   /api/v1/scores                          # include=rankings&ranking_scopes=...に対応
POST   /api/v1/scores/batch                    # 最大50件をまとめて登録（ランキングは返さない）
GET    /api/v1/scores/{id}                     # スコアの詳細（公開）
POST   /api/v1/scores/{id}/attestations        # 送信済みscoreへの後付けの署名
POST   /api/v1/scores/delete-backfills         # 本人のlocal_backfill scoreをまとめて削除
GET    /api/v1/me/scores                       # 自分の送信履歴（download scores用）
POST   /api/v1/scores/{id}/replay/upload-url   # リプレイのupload先URLを発行
PUT    /api/v1/scores/{id}/replay/upload       # リプレイ本体のupload（Bearer認証と所有者の一致が必要）
POST   /api/v1/scores/{id}/replay/verify       # 保存した実体のhashを検証
GET    /api/v1/scores/{id}/replay              # download URLのmetadata（公開）
GET    /api/v1/scores/{id}/replay/raw          # リプレイ本体のdownload
```

### 譜面・コース・プレイヤー

```http
GET    /api/v1/charts                          # 譜面の一覧（?q=でタイトル検索）
GET    /api/v1/charts/{sha256}                 # 詳細 + play_count / clear_countの集計
PUT    /api/v1/charts/{sha256}/info            # 公開譜面の説明文とリンクを共同編集
GET    /api/v1/charts/{sha256}/ranking         # ランキング
GET    /api/v1/charts/{sha256}/self-scores     # 自分の履歴
GET    /api/v1/charts/{sha256}/self-scores-summary # 削除前の区分別件数と履歴の版
DELETE /api/v1/charts/{sha256}/self-scores     # 確認した履歴を譜面単位で削除
GET    /api/v1/charts/by-md5/{md5}
GET    /api/v1/charts/lookup?md5=...           # MD5からSHA-256を引く
GET    /api/v1/difficulty-tables               # 同期済み難易度表と現在のレベル
POST   /api/v1/course-scores                   # コーススコア（kind=dan / course）
GET    /api/v1/courses                         # コースの一覧（?q=）
GET    /api/v1/courses/{course_hash}           # registry + play_count
GET    /api/v1/courses/{course_hash}/ranking   # globalのみ
GET    /api/v1/courses/{course_hash}/self-scores
GET    /api/v1/players                         # プレイヤーの一覧（?q=）
GET    /api/v1/players/{id}                    # プロフィール + best scores
GET    /api/v1/daily                           # player / date / mode=allの日次成果
GET    /api/v1/analysis                        # player / table / mode の難易度表別成績分布
GET    /api/v1/analysis/charts                 # table / level / rank に該当する譜面
```

### ライバルと管理

```http
GET    /api/v1/rivals
POST   /api/v1/rivals                          # { target_player_id, action: add | remove }
DELETE /api/v1/rivals/{player_id}
GET    /api/v1/rivals/{player_id}/comparison   # score identityごとのEX / BP比較
GET    /api/v1/rivals/{player_id}/scores       # 選んだライバル1人の譜面別ベスト
POST   /api/v1/admin/difficulty-tables/sync    # 管理者による難易度表の即時同期
GET    /api/v1/admin/client-version            # 管理者: BMZ Player の最低投稿バージョン
PUT    /api/v1/admin/client-version            # 管理者: 最低投稿バージョンの設定・解除
GET    /api/v1/admin/moderation/users          # 管理者: ユーザー検索（?q=&status=&limit=&offset=）
GET    /api/v1/admin/moderation/users/{id}     # 管理者: ユーザーの状態・直近の監査ログ
POST   /api/v1/admin/moderation/users/{id}/status   # 管理者: 送信停止・BAN・解除
GET    /api/v1/admin/moderation/charts         # 管理者: 譜面検索（?q=&field=&status=&limit=&offset=）
GET    /api/v1/admin/moderation/charts/{sha256}     # 管理者: 譜面の状態・同じMD5の参考情報
POST   /api/v1/admin/moderation/charts/status  # 管理者: 確認中・非公開・ブロック・解除（最大50件）
GET    /api/v1/admin/moderation/audit-logs     # 管理者: 監査ログ（?target_type=&target_id=&actor_id=&limit=&offset=）
```

譜面はscore submitの中で登録します。難易度表は運用側のallowlistから同期します。

### 送信の制限

制限は15分ごとの枠で数え、超えた場合は429と`Retry-After`を返します。

| 対象 | user | IP |
| --- | --- | --- |
| score submit / course score / attestation | 6000 | 12000 |
| replayのupload-url / upload / verify（1件で3 request） | 900 | 1800 |
| backfillの削除（1 requestあたり最大19 score） | 6000 | 12000 |

- score submitは、単曲の送信（`POST /api/v1/scores`）とバッチ送信（`POST /api/v1/scores/batch`）で同じ枠を使い、要求数ではなくスコアの件数で数えます。バッチの不正な要素・重複した要素も1件として数えます。本文の形が不正なバッチは1件として数えます。
- バッチ送信だけは、userごとに1分1000件の短い枠（`score_submit_burst`）も確かめます。単曲の送信には適用しません。
- 1つの要求の制限の確認は、userとIP（バッチではburstも）のカウンターを1回のD1 batchでまとめて更新します。どれかが上限を超えた場合は、何も保存せずに429を返し、`Retry-After`は超えた枠のうち最も遅い解除時刻です。
- 期限切れのカウンターの削除は、そのuserの枠で最初の要求のときだけ行います（以前は要求ごと）。

## 認証と秘密情報

- BMZ Playerはメールアドレス、パスワード、`"client_type": "desktop"`を`/api/v1/auth/login`へ送り、access tokenとrefresh tokenを受け取ります。Webは`nuxt-auth-utils`のセッションCookieを使います。ログイン・登録で`client_type`を指定する場合、`web`と`desktop`以外の値は400になります。OAuth / OIDCのdevice flowは使いません。
- Webでプロフィールやメールアドレスを変更してもログインは維持されます。パスワード変更と退会では、対象アカウントのセッションを失効させます。これらの操作をBearer認証で行った場合、ブラウザのCookieは書き換えません。
- refresh tokenはrotation方式です。BMZ Player側はプロセス内のmutexでrefreshを直列化します。サーバーは直前に`rotated`になったtokenの再利用を並行retryとみなし、新しいtokenを含むsession全体の失効はしません。
- BMZ IRのログインとrefreshの応答は`provider_key`を返します。BMZ Playerはこの値を、credentials・device key・`ir_score_jobs.provider`・`primary_provider`の識別子に使います。ローカルのIRは`bmz-dev`、本番のIRは`bmz`を返します。サーバー側では`NUXT_IR_PROVIDER_KEY`で明示的に変更できます。
- 認証情報には接続先のorigin（scheme、host、port）を保存します。設定行のoriginが保存値と異なる場合、その行は未ログインとして扱います。ログアウトで別originの認証情報を削除することはありません。
- `ir logout --provider KEY` は `ir status` に表示されるキーと完全に一致する設定を優先します。省略時は `bmz-official` です。組み込みの別名（`bmz` / `bmz-official`、`bms-ir` / `bmsir` / `bms_ir`、`rian-ir` / `rianir`）だけが代替候補です。該当する設定がない場合や候補が複数ある場合は、設定と認証情報を変更せずにエラーを返します。
- CLIと設定画面では、ログイン・ログアウトの保存時に`profile.toml.lock`を取得し、読み込み後に別のプロセスが設定を変更していないか確認します。競合した場合は設定と認証情報を変更せずに終了します。最新のプロファイルを読み直してから操作をやり直してください。認証情報の保存・削除に失敗した場合は、元の`profile.toml`を復元します。
- 通信中は設定ファイルのロックを保持しません。BMZ IRのCLIログアウトでは、ローカルの保存が成功した後に、削除したセッションだけをサーバーで失効させます。失効要求が失敗した場合は警告を表示します。設定画面のログアウトはローカルの認証情報のみを削除します。
- `bmz` / `bmz-official`、`bms-ir`、`rian-ir` はそれぞれ組み込みの既定originで使います。有効な別の設定行と同じキーを異なるoriginで使うログインも拒否します。カスタムBMZ IRには組み込みと異なる`provider_key`を設定してください。
- originを記録していない既存の認証情報は、組み込みキーとその既定originがそろう場合だけ移行します。カスタムIRは再ログインが必要です。キーを返さないカスタムrianIRでは、クライアントがoriginごとに安定したキーを割り当てます。旧キーの送信ジョブは新しいキーへ自動で移しません。
- Playerで秘密情報を読み書き・削除する際は、`provider_key`を1〜64文字のASCII英数字・`-`・`_`に限定し、Windowsの予約デバイス名も拒否します。独自IRのキーもこの条件を満たす必要があります。refresh応答によるキーの変更は受け付けません。
- IP単位のレート制限は、Cloudflareの実行コンテキストがある場合だけ`CF-Connecting-IP`を使います。それ以外は接続元ソケットのIPを使い、`X-Forwarded-For`は信用しません。Nodeをリバースプロキシの背後で動かす場合はプロキシ単位の制限になります。

秘密情報（refresh token・access token・署名用の秘密鍵）は、プロファイルの`[ir] credential_store`で選んだ場所に保存します。

| 値 | 保存先 |
| --- | --- |
| `File`（既定） | プロファイル配下のJSONファイル（unixでは0600） |
| `Os` | OSのcredential store（Keychain / Credential Manager / Secret Service）。既存のファイルは初回のアクセス時に移します |

- Windowsで既存の認証情報や署名鍵のファイルを置換するとき、共有違反・ロック違反、または読み取り専用属性のない通常ファイルへのアクセス拒否が発生した場合は、同じ一時ファイルで2、4、8、16ms後に順次再試行します。置換前に元のファイルは削除しません。
- OSのcredential storeでは、serviceを`bmz.ir.<provider_key>`（token）と`bmz.ir-device-key.<provider_key>`（署名鍵）、userをプロファイルディレクトリの絶対パスにします。同じマシンの複数のプロファイルが衝突しないようにするためです。
- 既定をファイルにしているのは、開発時にKeychainの許可ダイアログが出ないようにするためです。
- LinuxのビルドはSecret Service用にlibdbusが必要です。

## プロバイダーの設定

IRの設定はプロファイル単位の状態なので、本体の`config.toml`ではなく`data/profiles/<profile>/profile.toml`の`[ir]`に保存します。

```toml
[ir]
primary_provider = "bmz"
credential_store = "File"
prefetch_global_ranking_on_score_submit = true
prefetch_rival_ranking_on_score_submit = true

[[ir.providers]]
provider = "bmz"
provider_key = "bmz"
base_url = "https://bmz-player.hyrorre.workers.dev/"
enabled = true
account_display_name = "Hyrorre"
account_id = "..."
send_policy = "always"
role = "primary"

[[ir.providers]]
provider = "rian-ir"
base_url = "https://rianir.link/"
enabled = false
send_policy = "always"
role = "submit_only"

[[ir.providers]]
provider = "bms-ir"
base_url = "https://www.bms-ir.org"
enabled = false
send_policy = "always"
role = "submit_only"
```

- 先頭の3枠は、BMZ IR / rianIR / BMS-IRの固定枠です。無効にしてもプロファイルに残し、BMZ メニューでは削除・種別の変更ができません。
- 4枠目以降は、BMZ / rianIR互換のプロトコルを選ぶカスタムURL用です。プロトコルと`base_url`はログイン前に設定します。
- 保存するのは、`provider`、`provider_key`、`base_url`、`enabled`、`account_display_name`、`account_id`、`send_policy`、`role`、`last_login_at`、`last_success_at`です。token・client secret・署名用の秘密鍵は保存しません。
- `IrProviderConfig.provider`は表示名・実装の種別として残し、識別には`provider_key`を使います。

### 旧設定の移行

旧版のBokutachi設定は、プロファイルの読み込み時に除外し、次の保存時に設定ファイルから消えます。
Primaryに指定していた場合は指定を解除し、先頭の有効なログイン済みプロバイダーを使います。
`network.db`の移行（v14）で、旧送信先の送信待ち・失敗・送信中のジョブを再送対象外にします。
ローカルのスコア、送信履歴、保存済みの認証情報は削除しません。

### 送信ポリシー

`send_policy`はbeatorajaの三択と同じです。既定は`always`です。

| 値 | 送る条件 |
| --- | --- |
| `always` | 共通の保存・送信条件を満たすリザルトを常に送る |
| `complete_song` | Esc・START+SELECT長押しなどで曲の途中に中断しておらず、最終ゲージが0より大きい場合だけ送る |
| `update_score` | 初回のプレイ、またはEXスコア・クリア・最大コンボ・BP・CBのどれかが自己ベストより良い場合だけ送る |

- 送信ポリシーはクライアント側の制御です。実効アシスト・autoplay・リプレイ再生・プラクティス・キーモード変換は、送信ポリシーより前に除外します。
- ASSIST EASY・EASY・NORMALのゲージは下限が2%で0にならないため、`complete_song`はゲージ残量とは別に、プレイヤーの操作による中断かどうかを見ます。HARD系のゲージ落ちは最終ゲージが0になるので送りません。最後まで流してクリア条件に届かなかった`Failed`は送ります。
- サーバーは受け取ったスコアを自分で比較してbestを更新します。送られたスコアを必ずbestとして採用するわけではありません。

### ランキングの事前取得

「スコア送信時に全体ランキングを取得する」（`prefetch_global_ranking_on_score_submit`）と「スコア送信時にライバルランキングを取得する」（`prefetch_rival_ranking_on_score_submit`）は、どちらも既定でONです。

| 全体 | ライバル | スコアの送信時 | タブの切り替え時 |
| --- | --- | --- | --- |
| OFF | OFF | スコアの送信だけ | 初めて開いたランキングをその都度取得 |
| ON | OFF | `global`だけを取得 | `self_and_rivals`は切り替え時に取得 |
| OFF | ON | `self_and_rivals`だけを取得 | `global`は切り替え時に取得 |
| ON | ON | `global`と`self_and_rivals`を取得 | どちらもすぐ切り替えられる |

取得済みのランキングはscopeごとに保持します。ランキングの取得に失敗しても、スコアの送信は失敗にしません。

## スコアの送信

```http
POST /api/v1/scores
POST /api/v1/scores?include=rankings&ranking_scopes=global,self_and_rivals&ranking_limit=100
```

| パラメータ | 内容 |
| --- | --- |
| `include` | `rankings`を含めると、送信と同時にランキングを返す |
| `ranking_scopes` | カンマ区切りのscope。省略時は`global` |
| `ranking_limit` | 各ランキングの最大件数。1〜200、既定100 |

バッチ送信は[バッチ送信](#バッチ送信)を参照してください。

### payload

```json
{
  "client": { "name": "BMZ", "version": "0.4.3", "platform": "windows" },
  "chart": {
    "sha256": "chart_sha256...",
    "md5": "chart_md5...",
    "ln_profile": {
      "has_undefined_ln": true,
      "has_defined_ln": false,
      "has_defined_cn": false,
      "has_defined_hcn": false
    },
    "title": "song title",
    "artist": "artist",
    "mode": "7K",
    "level": 12,
    "total": 350.0,
    "judge": 100,
    "bpm": { "min": 150.0, "max": 180.0 },
    "notes": { "total": 1800, "ln": 120, "cn": 0, "hcn": 0, "mine": 0 },
    "features": { "random": false, "stop": true, "ln": true, "cn": false, "hcn": false, "mine": false }
  },
  "rule": {
    "play_mode": "single",
    "key_mode": "7K",
    "gauge": "Normal",
    "ln_policy": "ForceLn",
    "effective_ln_mode": "ln",
    "judge_algorithm": "bmz_v1",
    "scoring": "bms_ex_score_v1",
    "rule_mode": "Beatoraja"
  },
  "result": {
    "clear": "Hard",
    "played_at": 1780569296,
    "duration_ms": 123456,
    "judges": {
      "fast": { "pgreat": 500, "great": 100, "good": 20, "bad": 3, "poor": 2, "empty_poor": 1 },
      "slow": { "pgreat": 480, "great": 90, "good": 15, "bad": 4, "poor": 2, "empty_poor": 1 }
    },
    "ex_score": 2140,
    "max_combo": 1234,
    "notes": 1800,
    "min_bp": 12,
    "min_cb": 10
  },
  "play_options": {
    "device_type": "keyboard",
    "option": "random",
    "arrange_1p": "random",
    "arrange_2p": "off",
    "double_option": "off",
    "applied_double_option": "off",
    "source_kind": "local",
    "seed": "123456789",
    "seed_scheme": "beatoraja_24bit_v1",
    "rule_mode": "Beatoraja"
  },
  "replay": { "hash": "replay_sha256...", "format": "bmz-replay-gzip-v1", "upload_intent": "later" },
  "evidence": {
    "schema": "bmz-score-evidence-v1",
    "canonical_hash": "sha256_of_canonical_submission",
    "client_signature": "base64url_signature",
    "public_key_id": "key_..."
  },
  "idempotency_key": "bmz-score-v2-<UUID v4>"
}
```

サーバーが必須として確認する項目は次のとおりです。

- `client` / `chart` / `rule` / `result` / `play_options` / `idempotency_key`
- `chart.sha256`（小文字の16進64桁）。`chart.md5`を送る場合は小文字の16進32桁
- `rule.ln_policy`（`AutoLn` / `AutoCn` / `AutoHcn` / `ForceLn` / `ForceCn` / `ForceHcn`）、`rule.rule_mode`（`Beatoraja` / `Lr2Oraja` / `Dx`）、`rule.effective_ln_mode`（`ln` / `cn` / `hcn`）、`rule.scoring`（`bms_ex_score_v1`）
- `result`の`ex_score` / `max_combo` / `notes` / `min_bp` / `min_cb`と、`judges.fast` / `judges.slow`の各判定数（0以上の安全な整数）
- EXは`2 × (fast/slowのPGREAT合計) + (fast/slowのGREAT合計)`と一致し、`notes × 2`以下。`max_combo`・任意の`pass_notes`・EMPTY POORを除く判定数合計は`notes`以下
- `play_options.source_kind=lr2`では、POORに空POORが含まれるため、判定数合計の検証からPOORも除きます。PGREAT・GREAT・GOOD・BADの合計上限、EXとの一致、コンボ・処理済みノーツの上限は維持します
- Failedの未処理ノーツ、EMPTY POOR、取り込み元が独立して保存した最小BP/CBを許容します。整合性エラーはHTTP 400を返します。コースのEX・最大コンボも`max_ex_score`・`max_ex_score / 2`以下に限定します。これらの検証はプレイの真正性を保証するものではありません
- `play_options.device_type`（`keyboard` / `controller` / `midi`）

各項目の扱いは次のとおりです。

- `played_at`は、BMZ Playerからはunix秒で送ります。ISO文字列も受け付け、サーバーで正規化して保存します。クライアントの時計に由来する値なので、順位や監査の基準時刻にはサーバーが付ける`server_received_at`を使います。
- 単曲・コースともに`result.played_at`の省略と`null`を許可します。日時に変換できない値は保存前に400で拒否し、一括送信では該当する項目だけを拒否します。
- `play_count` / `clear_count`は送りません。サーバーが投稿履歴から集計します。
- `device_type`はスコアを記録した主な入力デバイスです。判定のルールは[判定・EXスコア・クリアランプ](#判定exスコアクリアランプ)を参照してください。ランキングを分ける条件ではなく、表示・検索・検証の補助に使います。
- `rule.ln_policy`は、プロファイルの設定と譜面のLN情報からBMZが正規化した値で、ランキング・best・集計の単位に使います。`rule.effective_ln_mode`は実際に降らせたLNの種別を示す補助情報です。`chart.ln_profile`はサーバーが譜面情報を補完・検証するための参考情報で、bestを分ける単位にはしません。
- `play_options.double_option`はランキングを分ける単位で、`off` / `battle` / `battle_auto_scratch`のどれかです（`flip`は`off`として扱います）。実際に適用したDPオプションは`applied_double_option`（`off` / `flip` / `battle` / `battle_auto_scratch`）に入れ、個別のスコアの履歴に残します。
- 単曲の即時送信と一括送信では、元譜面の`chart.mode`を`rule.key_mode`にも使います。`rule.play_mode`は元から10K / 14K / 48Kなら`double`、それ以外は`single`です。
- D-BATTLE / BATTLE ASの`chart.mode`・`rule.key_mode`は元譜面の5K / 7K / 24Kです。`chart.notes`の種別別件数と既定TOTALは、LNポリシーを適用した元のレーン構成から求めます。自動演奏する皿やホイールも含みます。`result.notes`は実際の採点対象数です。BATTLE ASでは自動演奏した両側のスクラッチまたはホイールを除き、一括送信でも記録時の採点対象数を送ります（[スコア保存](score-persistence.md#auto-scratchの採点)）。
- G-BATTLEでも`chart.mode`と`rule.key_mode`は元の5K / 7K / 24K、`rule.play_mode`は`single`、`double_option`は`off`です。対戦相手の有無にかかわらず、表示用の2Pレーンをノーツ内訳や既定TOTALに含めません。元から10K / 14K / 48Kの譜面はDPのままです。
- SPのG-BATTLEでは2Pに自分の配置を複製しても、保存・送信するseedは1P分だけです。表示用の2P配置は記録せず、`arrange_2p`は`normal`を送ります。
- BMZでプレイしたBATTLE ASのスコアには、`play_options.auto_scratch_scoring = "unscored"`を付けます。自動演奏したスクラッチを採点から外したことを示します。サーバーは、この印が無い`battle_auto_scratch`のスコアのうち、`source_kind`が`local`または省略されたものを旧採点として扱います。`accepted = false`（`rejection_reason = "battle_auto_scratch_legacy_scoring"`）で保存し、bestとランキングに含めません。応答も`accepted: false`です。旧クライアントは`accepted`を見ないため、jobは完了し、再送しません。beatorajaなどの取り込み記録は印が無くても受理します。
- D1 migration 0021は、0020の旧採点判定で除外された取り込み記録を復元し、受理済みのBATTLE ASからbestを指標ごとに再構築します。復元した記録は元のスコアIDを維持し、同じidempotency keyで再送した場合も受理済みとして返ります。
- BMZ IRの本人スコア取得APIは、印付きの記録に`auto_scratch_scoring`を返します。`download-scores`は、この印を返さない旧サーバーから受け取ったBMZプレイ由来のBATTLE ASを取り込み対象から外します。
- `play_options.option`は初期のpayloadとの互換用で、`arrange_1p`と同じ値です。
- `seed` / `random_seed`は10進数の文字列で送ります。数値も過去のpayloadとの互換のために受け付けます。
- `result.ghost`には、通常のプレイでbeatoraja形式のghostを入れます。
- `gauge`は、保存値・返却値を`AssistEasy` / `Easy` / `Normal` / `Hard` / `ExHard` / `Hazard` / `Class` / `ExClass` / `ExHardClass`にそろえます。小文字や旧名称も受け付けます。

初回のスコア送信で共有の譜面情報を登録します。既存の譜面情報は、通常の送信で`NULL`や空文字の項目だけを補います。
`battle` / `battle_auto_scratch` と `local_backfill` は既存の空欄補完の対象外です。
`hasRandom`は送信経路にかかわらず、一度でも`true`が届くと`true`を保持します。
RANDOMが検出されていない譜面でノーツ数やBPM、譜面フラグなどが異なる場合、保存済みの値を保ち、差分の項目名をサーバーログへ記録します。
判定数やEXスコアの上限確認には、各送信の`result.notes`を使います。

### 入力の上限

単曲送信で入力または署名の検証に失敗して400を返すときは、Workers Logsの `IR score rejected` に理由の分類とクライアントのリリース番号を記録します。バージョンは数値3組に正規化し、解釈できない値とプレリリースは `unknown` とします。要求本文、署名、アカウントID、例外メッセージはこのログに含めません。

通常の要求本文は256 KiB、`PUT /api/v1/scores/{id}/replay/upload`だけは4 MiBまでです。
Cloudflareでは、退会と譜面別削除の `DELETE` 本文もWorkerで制限し、NitroのCloudflareコンテキストに残るRequestから読み取ります。Workerに届いたGET・HEADにストリームがある場合も上限を検査します。検査後は静的ファイルにも転送できるよう、本文とその長さを示すヘッダーを除いた新しいRequestを渡します。
Cloudflare WorkerではNitroが本文をbuffer化する前に、Nodeの開発用サーバーではmiddlewareで
ストリームを制限します。Content-Lengthがない場合や申告値より大きい本文も検査し、超過は413を返します。

単曲・コースのスコア送信には次の上限を適用し、超過は400を返します。

| 対象 | 上限 |
|---|---:|
| 譜面のtitle・subtitle・artist・genre・difficulty、コースのtitle | 各1,024文字 |
| 譜面のurlsの各値、コースのsource_url | 各2,048文字 |
| subartists | 32件、各1,024文字 |
| コースのcharts | 64件 |
| play_options | JSONのUTF-8で128 KiB |
| evidence（後からの署名も含む） | JSONのUTF-8で16 KiB |

`play_options`は既存のキーを保持します。64曲の`entry_randomizations`等を含むクライアントの
送信と、Kaleid解析情報（`play_options.kaleid`）を受け付けるため、4 KiBより大きい上限にしています。取り込み（`local_backfill`）にも同じ上限を適用します。
登録とプロフィール変更の表示名は、trim後に1〜64文字で、制御文字を含まない値に限定します。

### KaleidBeat拡張のスコア

KaleidBeat拡張を使った譜面と、拡張に部分対応した結果も、原本の譜面単位のランキングへ集約します。
機能ごとの解釈とBMS-IR・rianIRでの条件は[KaleidBeat拡張](kaleid.md#機能別ir条件)を参照してください。

- HLNの構成、解釈情報、動的分岐の採択経路を保存します。
- ノーツ数が異なる分岐ごとに、独立したベストを許容します。
- 実際のプレイのEX・判定数などの整合性検査は、通常の譜面と同じく適用します。
- `play_options.kaleid`はdevice evidenceとは別に署名の対象へ含めます。
- サーバーにはSQLite migration 0017が必要です。

### 譜面単位の履歴削除

`self-scores-summary` は本人の `player_id` と、同じトランザクションで取得した履歴の版 `revision` と削除予定件数を返します。
`DELETE` には対象区分（`bucket` または `all_buckets`）と、確認時の `player_id` と `revision` が必要です。
削除対象は認証中の本人に限ります。確認後にログイン先が変わった場合は、版番号が同じでも削除せず409を返します。
画面に別のアカウントが表示されている場合はページを再読み込みしてください。
本人の履歴が変わった場合も削除せず409を返し、画面では件数を取得し直して再確認を求めます。

### idempotency key

- 新しいプレイのkeyは、queueへ入れる前に`bmz-score-v2-<UUID v4>`を一度だけ生成し、payloadに保存します。HTTPのretryでは保存済みのkeyを使います。ローカルのscore IDは、keyの一意性には使いません。
- 通常のリザルトの送信では、既存スコアの再送や既存jobの再enqueueはしません。
- local backfillのkeyは、`score_history`ごとに永続化したUUIDを使います。score DBのmigrationで既存の履歴にkeyを割り当て、新しい履歴は保存のtransaction内で生成します。同じ履歴を再実行したり、DBを開き直したりしてもkeyは変わりません。別のプロファイルで同じhistory IDになっても、keyは衝突しません。プロファイルのDBを複製した後に、それぞれで別の履歴を追加した場合も、新しいkeyを生成します。
- 外部スコアを削除してから同じプロファイルへ取り込み直すと、元の送信キーを引き継ぎます。旧履歴 ID で同じ送信先・アカウントへ送信済みの場合、通常の一括送信と再送のどちらでも新しい履歴 ID からは送信しません。[外部スコアのキー保存](score-persistence.md#ir送信条件)
- dry-runはkeyを割り当てません。既存のqueueからの再送では、保存済みのpayloadとkeyをそのまま使います。
- 同じプレイヤー・同じ`idempotency_key`で、保存済みのプレイ内容と一致する投稿には、既存の`score_id`を返し、履歴とbestは変えません。譜面のSHA-256、ルール、成績、判定の内訳、プレイオプション、リプレイ情報などが異なる場合は409 Conflictを返します。retryごとに変わり得るevidence、client version、譜面の表示用metadataは比較しません。旧形式のkeyも受け付けますが、衝突時は同じく409を返します。

### 応答

```json
{
  "accepted": true,
  "score_id": "...",
  "best_updated": true,
  "updated_fields": { "ex_score": true, "clear": false, "max_combo": true, "min_bp": false, "min_cb": false },
  "server_received_at": "2026-06-04T12:35:01Z",
  "previous_best": { "clear_type": "Normal", "ex_score": 2100, "max_combo": 1200, "min_bp": 15, "min_cb": 12 },
  "rankings": {
    "global": { "succeeded": true, "previous_rank": 25, "data": { "...": "Ranking APIと同じ形式" } },
    "self_and_rivals": { "succeeded": false, "error": "Failed to fetch rival ranking" }
  }
}
```

- `rankings`には、要求したscopeだけが入ります。scopeごとの取得に失敗した場合は`succeeded: false`と`error`を返し、スコアの送信は成功として扱います。
- `previous_best`と`updated_fields`は、スコアとベストを書き込むD1バッチ内の更新前後の値から求めます。
- `previous_rank`は、送信したスコアを除いた自己ベストを、応答を作った時点の全体ランキングへ仮に置いたときの順位です。初回のプレイでは`0`です。リザルトスキンの`NUMBER_IR_PREVRANK(182)`に使います。
- 不正な署名や不正なpayloadは400で拒否します。
- リプレイのupload URLは応答に含めません。`POST /api/v1/scores/{id}/replay/upload-url`で別に取得します。

サーバーは次の順で処理します。ランキングは必ずbestを更新した後に取得します。

1. access tokenと送信の制限を確認する
2. payloadを検証する
3. アカウントと譜面の制限を確認する（[アカウント・譜面の制限](#アカウント譜面の制限)。拒否した場合はscore・譜面を作らない）
4. `idempotency_key`を確認する（重複なら既存のscoreを使う）
5. 譜面を登録・確認する
6. scoreを保存する
7. bestを更新するか判定する
8. `include=rankings`ならランキングを取得する
9. 応答を返す

### バッチ送信

```http
POST /api/v1/scores/batch
```

```json
{ "scores": [ { "...": "POST /api/v1/scoresと同じpayload" } ] }
```

過去のスコアの一括送信など、ランキングを表示しない送信のためのAPIです。
各要素を単曲の送信と同じ規則で検証・登録し、要素ごとの結果を送った順に返します。

- 1回の要求は1〜50件（`MAX_BATCH_SCORES`）です。51件以上は400（`data.code`は`BATCH_TOO_LARGE`、`data.max_scores`は50）、`scores`が配列でない・空の場合は400（`INVALID_BATCH`）で、要求全体を拒否します。
- 本文の上限は単曲と同じ256 KiBです。バッチのために広げません。超えた要求は413です。
- 認証、アカウントの送信停止・BAN、送信の制限（429）は要求全体の結果です。この場合はどの要素も保存しません。
- ランキング、`previous_best`、`previous_rank`は返しません。`include=rankings`などのquery parameterは無視します。

```json
{
  "results": [
    { "index": 0, "idempotency_key": "...", "status": "created", "accepted": true, "score_id": "...",
      "best_updated": true, "updated_fields": { "ex_score": true, "clear": false, "max_combo": true, "min_bp": false, "min_cb": false },
      "server_received_at": "2026-12-08T12:35:01.000Z" },
    { "index": 1, "idempotency_key": "...", "status": "existing", "accepted": true, "score_id": "...", "...": "..." },
    { "index": 2, "idempotency_key": "...", "status": "rejected",
      "error": { "status": 403, "message": "...", "code": "CHART_BLOCKED" } },
    { "index": 3, "idempotency_key": "...", "status": "failed",
      "error": { "status": 503, "message": "score was not saved; retry with the same idempotency key", "code": "TEMPORARY_FAILURE" } }
  ]
}
```

| `status` | 意味 | 保存 |
| --- | --- | --- |
| `created` | 新しく登録した | する |
| `existing` | 同じ`idempotency_key`で登録済み（単曲の再送と同じ。履歴とbestは変えない） | 済み |
| `rejected` | 恒久的な拒否。`error.status`は単曲で同じ理由のときのHTTP status | しない |
| `failed` | 一時的な失敗。同じkeyとpayloadで送り直す | しない |

- `accepted`・`score_id`・`best_updated`・`updated_fields`・`server_received_at`は、単曲の応答と同じ値です。v0.5.3までのBATTLE ASの記録は、単曲と同じく`accepted: false`で履歴だけに保存します。
- `rejected`の`error.code`は、`INVALID_PAYLOAD`（400）、`INVALID_EVIDENCE`（400）、`IDEMPOTENCY_CONFLICT`（409）、`CLIENT_VERSION_UNSUPPORTED`（422、`minimum_version`付き）、`SCORE_DELETED`（410。本人がWebから削除した投稿の`idempotency_key`）、譜面の制限のコード（403、[エラーコード](#エラーコード)）です。
- 要素の判定順は単曲と同じです（payloadの検証 → 譜面の制限 → 削除済みの`idempotency_key` → 既存の`idempotency_key` → 最低バージョン → 署名）。同じkeyが1つの要求に2回あれば、2回目は1回目を保存した後の再送として`existing`（内容が違えば409）になります。
- 結果は1つの要素に1件です。クライアントは`index`と`idempotency_key`で照合し、欠けた要素・重複した要素・keyの合わない要素・未知の`status`は保存を確認できなかったものとして扱います。

サーバーは次のように処理します。

1. access tokenを確認し、本文を読み、件数で送信の制限を消費する（D1の呼び出し1回、枠の最初の要求だけ削除で1回）
2. 各要素を検証する（不正な要素だけ`rejected`）
3. 1回のD1 batchで、ユーザーの制限、要求に含まれる譜面の制限、最低バージョン、署名に使うdevice key、削除済みの`idempotency_key`（`deleted_score_tombstones`）、既存の`idempotency_key`をまとめて読む。ユーザーが送信停止・BANなら要求全体を403で拒否する
4. 25件（`BATCH_WRITE_CHUNK_SCORES`）ずつ、1回のD1 batch（1トランザクション）で、その譜面のbestの読み取り、譜面のUPSERT（同じ内容は1回）、scoreのINSERT、bestのUPSERTを書く。同じ譜面のスコアが続いても、単曲を順に送った場合と同じくbestを順に更新し、`updated_fields`も同じ値になる
5. 同時の送信と`idempotency_key`が衝突したchunk、または読み取りの後に本人が削除した投稿を含むchunk（INSERTのトリガーが`SCORE_DELETED`で止める）は、削除済みの要素を`rejected`（410）、既存になった要素を`existing`にして、残りを書き直す（最大3回）。それ以外の書き込みの失敗では、そのchunk以降を`failed`にする。D1 batchは全体がロールバックされるため、`failed`の要素は保存されていない

50件の要求のD1の呼び出しは、送信の制限・読み取り・書き込み2回の計4〜5回です（単曲では1件あたり約8回）。
scoreとbestは同じトランザクションで書くため、単曲の送信・バッチ・履歴の削除が並行しても、bestは履歴と一致します。
譜面のmetadataの更新規則は単曲と同じです。

BMZ Playerは、サーバーがこのAPIに対応していない（404 / 405）と分かると、そのoriginへのバッチ送信を1時間止めて単曲の送信を使います。サーバーは、クライアントより先に更新してください。

## ランキング

```http
GET /api/v1/charts/{sha256}/ranking?scope=global&limit=100&offset=0&rule_mode=Beatoraja
```

| パラメータ | 内容 |
| --- | --- |
| `scope` | `global`（既定） / `self_and_rivals` / `rivals` / `self` / `around_self` |
| `limit` | 最大件数。1〜200、既定100 |
| `offset` | ページング用。0〜100000、既定0 |
| `ln_policy` | 省略可。指定した場合だけ、その`LnScorePolicy`で絞り込む |
| `double_option` | `off`（既定） / `battle` / `battle_auto_scratch` |
| `rule_mode` | 省略可。`Beatoraja` / `Lr2Oraja` / `Dx`。省略時と`ALL`はすべてのルールを対象にする |
| `scoring` | `bms_ex_score_v1`だけに対応 |

| scope | 内容 |
| --- | --- |
| `global` | 全体のランキング |
| `self_and_rivals` | 自分 + ライバル |
| `rivals` | ライバルだけ（自分を含めない） |
| `self` | 自分だけ |
| `around_self` | 全体のランキングで、自分の前後5件ずつ。未ログインや自分のスコアがない場合は`global`と同じ |

### 順位と並び順

- 条件に合うbestをプレイヤーごとに1行へまとめます。`ln_policy`や`rule_mode`を省略して複数のbestがある場合は、項目ごとに最も良い値を合わせます。
- 並び順は、EXスコアの降順、クリアの降順、BPの昇順、CBの昇順、最大コンボの降順、プレイ日時の昇順です。日時まで同じ場合はプレイヤーID順でページの境界を固定します。
- `rank`は常に全体ランキングでの順位で、EXスコアが同じなら同じ順位です。`self_and_rivals`などでも`rank`は全体の順位を返します。
- `scope_rank`はscope内での表示順（`offset`からの通し番号）です。
- 全体順位とクリア率、scope内の総件数を求めてから応答ページを決めます。配置、判定内訳、プレイヤー名の取得は、表示ページと本人行が対象です。

例えば全体で3位の自分と7位のライバルだけがいる場合、`self_and_rivals`では次のようになります。

```txt
rank=3, scope_rank=1  自分
rank=7, scope_rank=2  ライバル
```

### 応答

```json
{
  "chart": { "sha256": "chart_sha256..." },
  "rule": { "scoring": "bms_ex_score_v1", "ln_policy": "ForceLn", "effective_ln_mode": "ln", "double_option": "off", "rule_mode": "Beatoraja" },
  "ranking": {
    "scope": "self_and_rivals",
    "sort": "ex_score_desc",
    "clear_rate": 72,
    "entries": [
      {
        "rank": 3,
        "scope_rank": 1,
        "player": { "id": "...", "display_name": "Hyrorre" },
        "score": {
          "score_id": "...",
          "clear": "Normal",
          "ex_score": 3000,
          "max_combo": 1234,
          "min_bp": 12,
          "min_cb": 10,
          "gauge": "Normal",
          "ln_policy": "ForceLn",
          "double_option": "off",
          "rule_mode": "Beatoraja",
          "device_type": "controller",
          "arrange_1p": "random",
          "played_at": "2026-06-04T12:34:56Z",
          "verification": "verified_play",
          "judges": { "fast": { "...": 0 }, "slow": { "...": 0 } },
          "source_score_ids": { "ex_score": "...", "clear": "...", "max_combo": "...", "min_bp": "...", "min_cb": "..." }
        },
        "relation": { "is_self": true, "is_rival": false }
      }
    ],
    "self": { "rank": 3, "score_id": "...", "included_in_entries": true, "entry": { "...": "entriesと同じ形式" } },
    "pagination": { "limit": 100, "offset": 0, "total": 2, "has_more": false }
  }
}
```

- `clear_rate`は、全プレイヤーのうちNoPlay / Failedを除いたプレイヤーの割合（%）です。スコアがない場合は`null`です。
- `pagination.total`はscope内の総件数です。
- `score.judges`は、EXスコアが最も高いプレイの判定の内訳です。過去の行にはありません。
- `score.source_score_ids`は、EXスコア・クリア・最大コンボ・BP・CBのそれぞれの最良値を記録したscoreです。

## 譜面

譜面詳細の先頭にはモード・レベル・ノーツ数・プレイ数・クリア数を等幅の5列で表示します。その下に難易度表、共同編集した情報、外部サービス、MD5・SHA256をまとめ、YouTubeプレイヤーは表の直下に折りたたまず表示します。

公開譜面の詳細画面で、ログインしたユーザーが説明文1欄（最大2000文字）と本体・差分・動画のリンクを共同編集できます。URLは1行に1件、各種10件まで、HTTPまたはHTTPSのみです。空欄で保存するとその項目を削除します。

差分が本体に含まれる場合は「同梱」にチェックを入れます。保存すると差分URLを置き換え、既存の差分欄に`["同梱"]`を保存します。動画は外部リンクで表示し、YouTubeの動画URL（短縮URL、Shorts、ライブ、埋め込み形式を含む）にはページ内プレイヤーも表示します。

詳細APIの `info` は未編集時に `null` です。更新時は `revision`（初回は0）、`description`、URL配列の `body`、`diff`、`video` をまとめて送ります。保存すると版番号が1増え、競合時は409を返します。編集者IDと各版を `chart_info` に記録します。スコア送信由来のメタデータとは独立しています。

- 譜面は、score submitの中で登録・更新します。既存の譜面の正規のmetadataは、local backfillでは上書きしません。
- `GET /api/v1/charts/{sha256}`は、譜面の情報と、全体・ログイン中の本人それぞれの`play_count` / `clear_count`（`stats.global` / `stats.self`）を返します。
- `play_count`は、対象の投稿のうち受け付けた数、`clear_count`はそのうちクリアがNoPlay / Failed以外の数です。どちらもサーバーが投稿履歴から集計し、payloadの値は使いません。

## リプレイ

1. score submitのpayloadの`replay`に、hash・形式（`bmz-replay-v1` または `bmz-replay-gzip-v1`）・`upload_intent`（現在は`later`）を入れます。
2. 送信が成功してscore IDを受け取ったら、BMZ Playerは`kind=replay`のjobを作ります。scoreの成功履歴の保存とreplay jobの投入は、同じtransactionで確定します。
3. `POST /api/v1/scores/{id}/replay/upload-url`でupload先を取得します。応答は`upload_url` / `path` / `required_hash`です。submitでhashを申告していないscoreには409を返します。
4. 応答の`upload_url`（`upload_id` queryを含む）へPUTでリプレイ本体を送ります。未検証のときはURL発行ごとに新しい世代を作り、古いURLは拒否します。
5. `POST /api/v1/scores/{id}/replay/verify`で、保存した実体のSHA-256と申告したhashを比べます。一致すれば`verified`、一致しなければ`rejected`になります。

- リプレイの状態は`replay_objects.status`（`metadata_only` / `pending_upload` / `uploaded` / `verified` / `rejected`）で管理します。スコアの`verification`とは別です。
- 検証済みのリプレイを再送するときは、URLを再取得した時点でも公開を続けます。PUTは送信内容のSHA-256が一致した場合だけ保存済みのまま成功し、不一致なら409を返します。保存先に実体がないと確認できたときは新しい世代で再送できます。
- 未検証のPUTごとに別のblobを保存し、現在のpending世代と一致した要求だけを`uploaded`にします。検証も読み出した保存先・hashとDBの現在値が一致するときだけ反映し、競合時は409を返します。再試行時はupload URLを取得し直します。古い世代・競合で採用されなかったblobは削除を試みます。
- 本文は4 MiBまでです。Content-Lengthの有無・申告値にかかわらずストリームを読みながら制限し、超過時は読み取りを中止して413を返します。Cloudflare Worker・Nodeの両方で、リプレイアップロード以外の本文は256 KiBまでに制限します。
- `GET /api/v1/scores/{id}/replay`は、`uploaded` / `verified`のリプレイについて、`download_url` / `expires_in`（300秒） / `hash` / `format` / `size_bytes` / `status`を返します。リプレイはランキングと同じく公開情報として扱います。
- BMZ Playerは保存したファイルまたは展開後のTOMLが4 MiB（4,194,304バイト）を超えると、ローカルのファイルとハッシュを維持してスコアだけを送ります。上限ちょうどのファイルは送信できます。
- upload / verifyに失敗しても、成功したscoreは送信済みのままです。通常の一時障害ではreplay jobだけを再試行します。既存のreplay jobで送信前に容量超過を検出した場合や、BMZ IRから413が返った場合は、そのjobの自動再試行を止め、失敗理由を残します。手動での再送は可能です。
- `rejected`になったblobは削除し、DBのstatus・hash等は記録として残します。削除に失敗した場合は参照を保持し、定期清掃で再試行します。
- `pending_upload`または未検証の`uploaded`の状態で24時間を過ぎた世代は、定期清掃で`rejected`にしてblobを削除します。時刻はその状態に移った`updated_at`を使います。再送時は新しいupload URLを取得します。`verified`は定期清掃の対象外です。
- `bmz-player ir replay <SCORE_ID>`でダウンロードし、`bmz-player --boot-replay-file <PATH>`で再生できます。
- BMZ Playerは、設定したIRと同じoriginから、最大4 MiBの公開リプレイをダウンロードします。この上限はCLIとG-BATTLEの両方に適用します。

### ファイル形式と配信

`scores.replay_format` と `replay_objects.format` は受け渡すファイルの形式です。
`replay_hash` / `hash` はそのファイル全体のSHA-256、`size_bytes` は同じファイルのバイト数です。
新規保存時に圧縮を完了してからhashとformatをスコアに含めて署名します。
送信・再送では保存済みファイルをそのままPUTします。既存の署名・送信待ち本文・ファイルは変更しません。
backfillはファイルの内容から形式を判定します。

旧形式は非圧縮TOML、新形式はgzip圧縮済みTOMLです。R2は受け取ったファイルをそのまま保存し、
WorkerはPUT・verify・配信のいずれでもリプレイを圧縮・展開しません。
PUTでは4 MiBの受信上限と形式宣言に対するgzipマジックの一致を確認します。
verifyと配信ではさらにファイルのサイズとSHA-256を照合します。
`verified` は保存したファイルの整合性を示します。壊れたgzipでも申告と一致すれば通るため、
ゲーム側で展開上限、単一member、CRC、UTF-8、TOMLを検証します。
Webは新旧とも `.bmzreplay`、`application/octet-stream` で配信し、HTTPの `Content-Encoding: gzip` は付けません。
[ローカルの再生・調査手順](score-persistence.md#リプレイファイル)も参照してください。

### 導入と将来の一括移行

D1に `0029_replay_storage.sql`（清掃時の参照確認用索引）まで適用し、両形式に対応したサーバーを先に配備してから新版を配布します。
旧形式の送信・取得は継続します。旧版でのgzip再生は保証せず、変換配信は行いません。

既存R2のTOMLは今回変更しません。v0.5.5以前のIR送信終了後にWorker外で一括圧縮する計画です。
新版のbackfill・未送信ジョブからも旧形式が届くため、移行前に受付終了条件と残存ジョブの扱いを決めます。
署名対象の `scores.replay_hash`・`replay_format` とevidenceは保存し、配信用の
`replay_objects.hash`・`format`・`size_bytes` はgzipファイルに合わせ、gzipのまま配信します。
移行時は元のhashと展開結果の照合、新キーへの保存と条件付き切り替え、旧キーの保持と復元、
旧ジョブの再送による上書き防止を実装してから実行します。

## 改ざん検出（evidence）

- device keyは、初回のスコア送信時、または`bmz-player ir device-key`やBMZ メニューの署名鍵の操作をしたときに、provider keyごとにlazyに生成します。秘密鍵は[秘密情報](#認証と秘密情報)の保存先に、公開鍵はサーバーに登録します。
- canonical formは、payloadからトップレベルの`evidence`を除き、キーを昇順に並べて空白なしで文字列化したJSONです（RFC 8785 JCSと同じ規則）。数値はECMAScriptの`JSON.stringify()`と同じ表現になるため、`160.0`と`160`は同じbytesになります。コースでは小数を送らず、ゲージを整数の%に丸めます。
- 署名は`Ed25519(秘密鍵, SHA256(canonical form))`です。`evidence`には`schema`（単曲は`bmz-score-evidence-v1`、コースは`bmz-course-score-evidence-v1`）、`canonical_hash`、`client_signature`（base64url）、`public_key_id`を入れます。
- サーバーは、登録済みで失効していない公開鍵で検証し、hashと署名を保存します。署名が不正な場合は保存せずに400で拒否します。
- 有効なdevice keyは1アカウント10件までです。同じ有効な鍵の再登録は既存IDを返し、新しい鍵で上限を超える場合は409を返します。不要な鍵を失効させてから追加してください。
- 鍵の登録APIは15分の窓でユーザー30回・IP 120回までとし、超過は429を返します。失効から90日を過ぎた鍵は定期清掃で削除します。過去のscoreとbestの検証状態は保存済みの値を維持します。

スコアの`verification`は次の3つです。

| 値 | 意味 |
| --- | --- |
| `unverified` | 署名がない |
| `signed_backfill` | ローカルの`score.db`の履歴を、後からdevice keyで署名した（`play_options.submission_source = "local_backfill"`） |
| `verified_play` | 通常のプレイ結果をdevice keyで署名した |

署名のない送信済みのscoreには、`POST /api/v1/scores/{id}/attestations`（schemaは`bmz-score-attestation-v1`）で後から署名を付けられます。score本文は送り直さず、所有者のdevice keyでscore IDに署名して`verification`だけを更新します。

### 定期清掃

`ir:storage-cleanup`を1時間ごとの毎時00分に実行します（`0 * * * *`）。
WranglerのCronトリガーとNitroのタスク設定の両方に登録します。
期限切れリプレイの状態変更、rejectedのblob削除、失効鍵の削除は、それぞれ1回40件まで実行します。
D1のbind上限100に収め、期限付きロックで同時実行を防ぎます。世代と状態を条件付きで更新し、新しいPUT・検証済みのリプレイを保護します。
スコア削除時はDBから消える前にblobのキーを同じトランザクションで`replay_blob_deletions`へ記録します。
アップロードURLの再発行で世代を置き換える場合も、旧キーを置き換えと同じトランザクションで記録します。
未検証のPUTはR2への書き込み前に新しいキーを24時間後の削除対象として登録します。
期限内にDBがその世代を採用した場合だけ、採用と同じトランザクションで削除予約を取り消します。
古い世代や競合で採用されなかった実体はすぐに削除を試みます。削除の失敗や処理の中断で残った実体は定期清掃で回収します。
退会時もスコア削除のトリガーと外部キーの連鎖削除を使います。退会が確定するとリプレイはAPIから取得できなくなり、R2の実体は後続の定期処理で削除します。D1の処理がロールバックされた場合、退会に伴う削除予約も取り消されます。
削除待ちのキーは40件ずつ、1回最大5バッチ処理します。R2削除に失敗すると警告を出して1時間後に再試行し、3回目の失敗からは24時間間隔に切り替えます。
Workerの更新前にD1のmigration `0018_score_cleanup_consistency.sql`と`0019_score_cleanup_review.sql`を適用します。

## 判定・EXスコア・クリアランプ

- EXスコアは`(FAST PGREAT + SLOW PGREAT) * 2 + FAST GREAT + SLOW GREAT`です。
- 判定数はBMZの`ScoreState`のJudgeCountsと同じで、FAST / SLOWそれぞれの`pgreat` / `great` / `good` / `bad` / `poor` / `empty_poor`です。BMZでは「Miss」という判定名は使わず、見逃しは`poor`、空押しは`empty_poor`です。`empty_poor`にもFAST / SLOWがあるため、丸めずに保存します。
- APIの`bp`は`bad + poor + empty_poor`、`cb`は`bad + poor`です。BMZはプレイ終了時の処理済みノーツ数を`pass_notes`で送り、途中FAILEDでは未処理ノーツを加えた記録値を`min_bp` / `min_cb`で送ります。単曲のスコア詳細にはそのプレイの`min_bp`と`min_cb`を表示し、自己ベストは項目ごとに各プレイの記録値の最小を取ります。
- `device_type`は、プレイ中の人による押下入力（`InputSource::Human`の`InputKind::Press`）を数え、最も多い入力元を`keyboard` / `controller` / `midi`で記録します。同数のときはキーボード、コントローラー、MIDIの順に優先します。`mixed`はありません。スクラッチだけをキーボード入力へ変換している環境でも、鍵盤がコントローラーなら`controller`になります。device情報のない古いリプレイは`keyboard`として扱います。
- ローカルのscore DBは、`score_history` / `score_best` / `replay_slots`に`bp` / `cb`を、`score_history` / `score_best`に`device_type`を保存します。IRのpayloadは`score_history`の値から作ります。BMZでは`miss_count`という名前は使いません。

クリアは`ClearType::as_str()`のPascalCaseで送り、保存・応答もこの値にそろえます。`hard_clear`などの別名も受け付けます。
サーバーでbestを比べるときの順位（`clear_rank`）は次のとおりです。

| クリア | `clear_rank` |
| --- | --- |
| `NoPlay` | 0 |
| `Failed` | 1 |
| `AssistEasy` / `LightAssistEasy` | 2 |
| `Easy` | 3 |
| `Normal` | 4 |
| `Hard` | 5 |
| `ExHard` | 6 |
| `FullCombo` | 7 |
| `Perfect` | 8 |
| `Max` | 9 |

### bestの更新

サーバーは、score identityごとに次のbestを保持します。

- ランキングの代表は、EXスコアが高い、クリアが高い、BPが低い、CBが低い、最大コンボが高い、プレイ日時が早い、スコアIDが小さい、の順で決めます。プレイ日時がない場合は受信日時を使います。投稿時、履歴の削除後、複数の区分をまとめたランキングのいずれでも、同点の比較には各プレイ自身の記録を使います。
- クリア・最大コンボ・BP・CBは、それぞれの最良値と、その値を記録したscoreを別に保持します（beatorajaの`IR_SEND_UPDATE_SCORE`と同じく、項目ごとに更新します）。
- 同じクリアランクではプレイ日時が早い、EXスコアが高い、スコアIDが小さい順に選びます。最大コンボ・BP・CBの各値が同じ場合は、受信日時が早い、スコアIDが小さい順に選びます。参照先だけが変わった場合は単曲・一括ともに`best_updated`と`updated_fields`の全項目が`false`になります。
- `best_scores.device_type`は、代表のスコアを記録した投稿の値で上書きします。
- `GET /api/v1/players/{id}`は公開譜面のベストスコアを返します。`limit`（1〜200、既定50）、`offset`（0〜100000、既定0）、`ln_policy`、`rule_mode`を指定できます。`pagination.total`は絞り込み後の件数です。LNの選択肢を決める`ln_filters`は、ページや絞り込みにかかわらず、そのプレイヤーの公開ベスト全体を基準にします。

## ライバル

- `POST /api/v1/rivals`の本文は`{ "target_player_id": "...", "action": "add" | "remove" }`です。自分自身は登録できません。
- `GET /api/v1/rivals`は、登録したライバル（`rivals`）と、自分をライバルに登録しているプレイヤー（`reverse_rivals`）を返します。各行は`player_id` / `relation_type`（`rival`） / `created_at` / `profile`です。
- 比較API（`/rivals/{player_id}/comparison`）は、score identity（`chart_sha256 + ln_policy + double_option + rule_mode + scoring`）が一致する共通の譜面だけを対象に、EX SCOREとMIN BPの勝敗・差分を返します。
- `GET /api/v1/rivals/{player_id}/scores?rule_mode=Beatoraja`は、認証したプレイヤーが登録している相手1人の公開譜面のベストを返します。自分のプレイ履歴にない譜面も含みます。
- `rule_mode`は必須で、集計は`bms_ex_score_v1`を対象にします。`limit`は1〜1,000（既定1,000）です。応答の`next_cursor`が文字列なら次の要求の`cursor`に渡し、`null`で完了します。
- `scores`の各行は、`chart_sha256`・`ln_policy`・`double_option`で区別します。EX・クリア・最大コンボ・MIN BPは各指標のベストを返します。配置、実際に適用したDPオプション、`play_seed`はEXベストの元スコアから取ります。`play_seed`はサイド別24 bit方式（`beatoraja_24bit_v1`）の値が保存されている場合に返ります。

## コーススコア

- コース詳細・ランキング・本人履歴のパスのハッシュは小文字の16進数64桁です。形式が不正な場合や、ランキング・本人履歴で無効な`rule_mode`を指定した場合は400を返します。公開対象のコースが見つからない場合、詳細とランキングは404を返します。
- コースのidentityは`course_hash`です。プレイ順の譜面のSHA-256の配列と制約から`{"charts": [...], "constraints": {...}}`を作り、evidenceと同じ規則でcanonical JSONにしたもののSHA-256です。タイトルや出典URLは含めません。サーバーは受け取った定義から再計算し、一致しない場合は拒否します。
- 初回のコーススコア送信で共有のコース情報を登録します。以降の送信は`NULL`や空文字の項目を補い、保存済みのタイトル・種別・出典URLを保持します。
- ローカルの`courses.course_key`とは独立に計算します。BMS-IR向けには、LR2互換の長い`course_key`を`course.course_key`として一緒に送ります。BMS-IRから取得した表はサーバーが提供したkeyをそのまま使い、それ以外は標準のDan headerと譜面順のMD5から作ります。rianIR用のhashとは別です。
- BMZ IRのscore identityは`course_hash + gauge + ln_policy + double_option + rule_mode + scoring`です。段位（class系の制約）ではゲージが制約で決まりますが、通常のコースではユーザーが選ぶため、gaugeを含めます。`ln_policy`は、コース内の全譜面のLN情報とコースのLN制約から、単曲と同じ規則で正規化します。
- BMZ IRとBMS-IRには段位・コースの`play_options.double_option`を送ります。途中FAILEDを含むプレイ済みの各曲から、最初に適用したD-BATTLE（`battle`）またはBATTLE AS（`battle_auto_scratch`）を採用します。どの曲にも適用しなかった場合はFLIPを含めて`off`です。コース定義のハッシュは変わりません。
- BMZ Playerはコースランキングの取得時に`rule_mode`を指定し、該当ルールの順位と参加人数を表示します。LR2のランキングはローカルのみです。
- BMZ IRのランキングと本人履歴（`self-scores`）は`double_option`で区分を指定します。省略時は`off`です。順位・参加人数・自分の順位も区分ごとに集計します。WebのDOUBLEで切り替えられます。
- 選曲画面とF11では、全曲がBATTLE非対応と分かる場合だけ通常区分に固定します。未所持の譜面などでキーモードが不明でも、コースのハッシュが分かれば選択中の区分を参照できます。AUTO SCRATCHが有効ならD-BATTLEをBATTLE ASとして扱います。Course Resultでは実際にプレイした区分を使います。
- [移行0030](../server/db/migrations/sqlite/0030_course_double_option.sql)は既存の履歴とベストをIDごと保持し、すべて`off`に移します。旧データからBATTLEを特定できないためです。区分を送らない旧クライアントの投稿も`off`で受け付けます。ローカルの`score.db`に変更はありません。
- `AssistEasy`ゲージで完走したコースの`result.clear`は`LightAssistEasy`です。従来の`AssistEasy`表記も受理し、同じクリア順位で扱います。途中FAILEDの場合はゲージにかかわらず`Failed`です。
- bestは、EXスコア、クリア、BP（小さいほうが良い）、最大コンボの順で比べます。比較と更新を同じSQLで行います。
- 同じプレイヤー・同じ`idempotency_key`の重複投稿には、既存の`course_score_id`を返します。bestの書き込みが完了していなければ再試行し、実際に更新した場合だけ`best_updated=true`を返します。
- `GET /api/v1/courses/{course_hash}/ranking`はglobalだけで、`gauge` / `ln_policy` / `rule_mode`（それぞれ`ALL`で全体）で絞り込めます。`limit`（1〜200、既定100）と`offset`（0〜100000、既定0）でページを指定します。同点の順位はページをまたいでも同じです。認証付きの取得では、表示範囲外でも`ranking.self`に自分の順位を返します。`ranking.pagination.total`は条件に合う全プレイヤー数です。BMZ Playerは、ログイン済みならコースランキングも認証付きで取得し、Course Resultの自分の順位と参加人数に使います。
- BMZ Playerは、コースの終了時に`CourseResultSummary`からpayloadを作り、`ir_score_jobs`へ`kind=course`のjobを入れます。`local_score_id`にはローカルのcourse score ID、`chart_sha256`には先頭譜面のSHA-256を入れます。
- 同じアカウントで複数の端末やプロファイルから遊んでも送信が重複しないよう、プレイごとに`bmz-course-v2-<UUID v4>`を生成します。再送時は旧形式のjobも含め、保存済みのpayloadにある`idempotency_key`をそのまま使います。
- 未登録の譜面がコースに含まれる場合は、metadataなしでSHA-256だけを登録します。

```json
{
  "client": { "name": "BMZ", "version": "0.4.3", "platform": "macos" },
  "course": {
    "course_hash": "sha256_of_course_definition",
    "title": "Example Course",
    "kind": "dan",
    "charts": ["chart1...", "chart2..."],
    "constraints": { "gauge": "Class", "ln": "AutoLn" }
  },
  "rule": { "gauge": "Class", "ln_policy": "AutoLn", "effective_ln_mode": 1, "rule_mode": "Beatoraja", "scoring": "bms_ex_score_v1" },
  "result": {
    "clear": "Normal",
    "course_clear": true,
    "course_failed": false,
    "played_entries": 2,
    "trophies": [],
    "ex_score": 8000,
    "max_ex_score": 10000,
    "total_notes": 5000,
    "max_combo": 4000,
    "bp": 50,
    "judges": { "pgreat": 3000, "great": 500, "good": 100, "bad": 20, "poor": 25, "empty_poor": 5 },
    "gauge_value": 82,
    "entries": [
      { "sha256": "chart1...", "ex_score": 4000, "max_combo": 2000, "bp": 20, "clear": "Normal", "gauge_end": 88 },
      { "sha256": "chart2...", "ex_score": 4000, "max_combo": 2000, "bp": 30, "clear": "Normal", "gauge_end": 82 }
    ],
    "played_at": 1780569296
  },
  "play_options": { "device_type": "keyboard", "option": "random", "double_option": "off", "seed": "123456789", "entry_randomizations": [] },
  "evidence": { "schema": "bmz-course-score-evidence-v1", "canonical_hash": "...", "client_signature": "...", "public_key_id": "..." },
  "idempotency_key": "..."
}
```

## 一覧APIのソート

一覧APIの`sort`で種別を、`order=asc`または`order=desc`で方向を指定します。検索と公開範囲の絞り込みを反映し、ソートしてから`limit`と`offset`を適用します。

下表の3つの一覧と`/api/v1/courses/{course_hash}/self-scores`は、`limit`を1〜100件（既定50件）、`offset`を0以上（既定0）で受け付けます。`limit=0`は既定の50件です。小数は整数部を使い、有限の数値に変換できない指定は既定値に戻します。

| API | 既定 | ほかの`sort`と既定方向 |
|---|---|---|
| `/api/v1/players` | `last_score_at desc` | `display_name asc`、`created_at desc`、`best_score_count desc`、`best_course_score_count desc` |
| `/api/v1/charts` | `created_at desc` | `title asc`、`artist asc`、`level asc`、`notes asc`、`table_level asc` |
| `/api/v1/courses` | `created_at desc` | `title asc`、`chart_count asc` |

`last_score_at`は、公開対象の譜面・コースへの受理済みスコアのうち、サーバー受理日時が最新の投稿です。スコアのないユーザーは両方向で末尾に表示します。`table_level`には`difficulty_table`を指定します。複数レベルに載る譜面は、絞り込みの対象内で表の定義順が最初のレベルを使います。

## 日次成果と難易度表

- 日次成果は`/api/v1/daily?player=<id>&date=YYYY-MM-DD&mode=all`で公開します。`player`を省略すると、ログイン中の本人を対象にします。
- 成果日の切り替わりは、プロフィールの`daily_boundary_minutes`（JST 00:00からの分、既定0）で設定できます。範囲は-300〜2699です。UTC-12:00〜UTC+14:00のどの地域でも、現地の任意の時刻を切り替わりにでき、成果日の日付が現地の日付と一致します。成果日`date`は`date`のJST 00:00に`daily_boundary_minutes`を足した時刻から24時間です。
- 日報を開いたまま成果日が切り替わると、「今日」ボタンの移動先と選択できる最終日が更新されます。バックグラウンドのタブに戻った場合も、その時点の成果日を使います。閲覧中の日付はそのままです。
- プロフィールでは、切り替わりの選択肢を閲覧中のタイムゾーンの00:00〜23:30で表示し、その日のUTCとの差でJST基準の分に換算して保存します。保存値はタイムゾーン名を持たないため、夏時間のある地域では季節によって現地の切り替わりが1時間ずれます。切り替わりが閲覧者の現地日付で別の日になる場合は、成果日から何日前・何日後かを時刻に添えます。
- 日次成果の日付は区間の名前として表示し、閲覧者のタイムゾーンでは変換しません。切り替わり時刻は、その日の区間の開始を閲覧者のタイムゾーンで、タイムゾーンの略称付きで表示します。
- 難易度表は、運用側のallowlistを6時間ごとにD1へ世代単位で同期します。公開IDは [難易度表の定義](../bmz-ir-web/server/constants/difficulty_tables.ts) の `id` に `stella` や `satellite` のような短い値を指定します。公開IDを変更しても、取得元URLに紐付く既存の同期世代を利用します。日次API、譜面の一覧・詳細APIではMD5を優先し、SHA-256をfallbackとして`difficulty_labels`を返します。
- 難易度表の一覧と譜面のラベルでは、Stella → Satellite → Supernova → Solar → [Starlight](https://stellabms.xyz/sr/table.html)（`starlight`）の順に並びます。
  同期に成功した表はallowlistの順に表示優先度を更新します。取得に失敗した表は前回の同期世代と優先度を維持します。
- `GET /api/v1/difficulty-tables`は、現在の同期世代に収録譜面がある難易度表の`id`、`name`、`symbol`、`levels`を返します。レベルには難易度表の定義順を使います。従来のハッシュIDを持つ表では、互換用に`legacy_id`も返します。分析の`table`と譜面一覧の`difficulty_table`には公開IDと従来のハッシュIDの両方を使えます。
- 譜面一覧APIでは`difficulty_table`（`difficulty_labels[].table_id`）のみを指定すると、その表のバッジが付く公開譜面を全レベルから返します。`difficulty_level`（`difficulty_labels[].level`）を指定すると、そのレベルに絞り込みます。タイトル検索の`q`と組み合わせられます。
- `GET /api/v1/analysis`は同期済みの難易度表の譜面をレベルごとに集計します。`player`を省略するとログイン中の本人、`table`を省略すると同期済みの優先順で先頭の表です。`mode=lamp`（既定値）は譜面ごとの最高クリア、`mode=score`は採点対象ノーツ数に基づく最高スコアランクです。どちらも通常のランキングと同じ`double_option=off`を対象にし、LN・RULEの区分をまたいで最高値を使います。該当する記録がない公開譜面とIR未登録譜面は、両方のモードで`NO PLAY`に集計します。非公開・ブロック済みの譜面は集計から除外します。
- `include=first_pages`を指定した分布APIは、区画ごとの総件数に加え、一覧の先頭50件を`segments[].first_page`に返します。
- 難易度表にMD5だけが載るIR未登録譜面も、同期中のいずれかの表の有効世代で非公開・ブロック済みのSHA-256と対応すれば、分布と譜面一覧の両方から除外します。
- `GET /api/v1/analysis/charts`は`table`、`level`、`rank`（集計結果の`segments[].rank`）、任意の`player`と`mode`で区画内の譜面を取得します。`limit`（1〜100、既定50）と`offset`（0〜100000、既定0）でページを指定します。IR未登録譜面の`sha256`は`null`で、タイトルとアーティストは難易度表の情報を返します。
- 両方の分析APIは、指定された`table`が未登録または同期済みでなければ`404 Difficulty table not found`を返します。
- 難易度表を即時に同期する管理APIは、ログイン済みのユーザーのうち`NUXT_IR_ADMIN_USER_IDS`（カンマ区切り）に含まれるIDだけが実行できます。未設定の場合は全員を拒否します。
- Cronと管理APIが重なった場合は、D1の期限付きのロックで片方を`already_running`としてスキップします。
- 難易度表で絞り込んだ譜面一覧では、選択中の表の有効世代から登録済み譜面を引き、同じ譜面を1件にまとめてから件数とページを計算します。公開の表・レベル選択肢はWorkerごとに最長60秒保持します。同期が成功したWorkerでは直ちに破棄し、同期前に開始した読み取り結果もキャッシュに戻しません。
- 同期の失敗は、Cloudflare LogsへURLと原因を最大10件、各500文字まで記録します。全件が失敗した場合は、最初の原因を管理APIの502エラーにも含めます。

### 第3期LN難易度表の保存版

BMZ IR は [奈那樹氏の第3期LN難易度表](http://flowermaster.web.fc2.com/lrnanido/bmsln.html) の
[2018年8月17日更新分](http://flowermaster.web.fc2.com/lrnanido/LNHistory.html) と
[第3期LN段位認定#1](http://flowermaster.web.fc2.com/lrnanido/LNclass.html) を旧Mocha互換のbmstable形式で配布します。
[ヘッダー](../bmz-ir-web/public/table/ln_header.json) は `/table/ln_header.json`、
[485譜面の一覧](../bmz-ir-web/public/table/ln_data.json) は同じディレクトリの `ln_data.json` です。
原典のURL欄に混入していたHTML断片1件は空欄としました。楽曲・譜面ファイルは含みません。

全13段位の順序、段位名、各4譜面のMD5と曲順、制約 `grade_mirror`・`gauge_lr2`・`ln`、トロフィー3種を維持します。
BMZ IRのコース識別子は制約、rianIRの識別子は段位名にも依存します。
beatoraja同梱のjbmstable-parserが達成条件をDoubleとして読むため、`missrate` と `scorerate` は整数値も小数で記述します。

Cron・管理APIからの同期はWorkersの `ASSETS` で同じ保存版を読みます。公開IDは `ln`、保存IDは `legacySourceUrl` の旧Mocha URLから計算します。
Playerは旧設定の取得先だけを読み替え、ライブラリのキーを維持します。Playerを配布する前に、BMZ IRでヘッダーと一覧の両方を公開してください。

## クライアントバージョンの制限

BMZ IR の管理画面で「クライアントバージョン」を開き、投稿を受理する最低バージョンを設定します。
初期設定は制限なしです。`0.5.4`（または `v0.5.4`）を保存すると、v0.5.3 以下の BMZ Player が作った未登録の投稿を拒否します。空欄で保存すると解除できます。
設定は D1 に記録し、保存後に判定を開始する投稿から適用します。

- `POST /api/v1/scores` と `POST /api/v1/course-scores` で、`client.name` が `BMZ`（大文字・小文字を区別しない）の投稿に適用します。ログイン・ランキング閲覧・既存スコアのリプレイ操作は引き続き利用できます。
- アカウント・譜面の制限を先に判定します。その判定を通過し、同じ idempotency key で保存済みの内容と一致する再送には、元のスコア ID を返します。キーが同じで内容が異なる投稿は 409 です。最低バージョンは新規に登録する投稿で判定します。
- `client.version` を SemVer の優先順位で比較します。最低バージョンには正式版を指定します。`0.5.4-rc.1` は `0.5.4` より古く、`0.5.10` は新しいバージョンとして扱います。ビルドメタデータは比較に使いません。
- 制限中にバージョンが古いか、空欄・不正な形式の場合は、スコアやランキングに書き込む前に HTTP 422 を JSON で返します。`data.code` は `CLIENT_VERSION_UNSUPPORTED`、`data.minimum_version` は必要な最低バージョンです。
  本文は `statusCode`・`statusMessage`・`data` だけです。Nitro 標準のエラー本文は `"error": true` を含み、v0.5.4 以前の BMZ Player はその本文の `statusMessage` を送信ログに表示できないため、この応答だけ直接返します。
- バージョンは投稿本文の自己申告値です。取り込み由来のスコアも、取り込み元の版にかかわらず、投稿本文を生成した BMZ Player のバージョンで判定します。受理後は既存の集計規則に従います。

管理 API の PUT は `{ "minimum_version": "0.5.4", "expected_revision": 0 }` を受け付けます。`minimum_version` が `null` の場合は解除します。
`expected_revision` には取得時の `revision` を使い、競合時は 409 を返します。変更ごとに設定値、更新者、日時を D1 に保存します。
「クライアントバージョン」タブには最新の設定と更新者を表示します。設定変更の全履歴は D1 の `ir_client_version_policies` で確認できます。「操作履歴」タブはユーザー・譜面の操作が対象です。

本番の初回配備では D1 migration `0025_ir_client_version_policies.sql` を Worker 更新前に適用します。
有効化の前に、旧バージョンの送信待ちを同期してから更新するようプレイヤーへ案内します。
アップデート後の再送でもキューに保存した本文の `client.version` は元の値を使います。下限未満の版で作った未登録の投稿は、下限を下げるか解除するまで拒否されます。
拒否された投稿は従来の失敗ジョブとしてキューに残り、制限の解除後は送信キューから手動で再送できます。

## アカウント・譜面の制限

不正なスコアの送信者や、公開に問題がある譜面を、管理者がサーバー側で制限する仕組みです。
制限はすべてサーバーで判定し、クライアントの表示や設定に頼りません。自動検出・通報・外部DBとの連携はまだありません。

### 状態

ユーザー（`user_moderation`）と譜面（`chart_moderation`）は、行が無ければ`active`として扱います。既存のテーブルには列を足していません。

| 対象 | 状態 | 新規送信 | ログイン・token | 公開の表示 |
| --- | --- | --- | --- | --- |
| ユーザー | `active` | 可 | 可 | 表示 |
| ユーザー | `submit_suspended` | 403 `ACCOUNT_SUSPENDED` | 可 | 表示（過去のスコアは残る） |
| ユーザー | `banned` | 403 `ACCOUNT_BANNED` | login / refreshは403、既存のsessionとrefresh tokenは失効 | ランキング・プレイヤー一覧・プロフィール・統計・ライバル比較から除外 |
| 譜面 | `active` | 可 | - | 表示 |
| 譜面 | `under_review` | 可 | - | 表示（管理者の確認用の印） |
| 譜面 | `hidden` | 403 `CHART_HIDDEN` | - | 譜面一覧・詳細・MD5検索・ランキング・プロフィールのbest・日次成果・ライバル比較から除外 |
| 譜面 | `blocked` | 403 `CHART_BLOCKED` | - | `hidden`と同じ |

- 送信の判定は、score submit・course score・attestation・replayのupload-url / upload / verifyで行います。ユーザーを先に、次に譜面を確認し、複数の譜面が該当すると`blocked`を優先します。
- 判定は`idempotency_key`の照合より前に行います。制限中に同じ内容を再送しても、以前に受理されたscoreの応答は返しません。拒否したrequestでは譜面もscoreも作りません。
- コーススコアは、コースに含まれる譜面のどれかが`hidden` / `blocked`なら拒否します。単曲の制限をコース経由で回避できません。非公開の譜面を含むコースは、コースの一覧・詳細・ランキングからも除外します。
- MD5だけを根拠に、別のSHA-256の譜面を自動で制限することはしません。管理画面では、同じMD5の別の譜面を参考情報として表示するだけです。タイトル・アーティストによる自動の制限もありません。
- 本人は、自分の送信履歴（`/api/v1/me/scores`、self-scores）とscoreの詳細・リプレイを、制限中も閲覧できます。他のユーザーには404を返します。
- 管理者のアカウントは制限できず、管理者は自分の状態を変更できません。
- IPアドレスでの恒久的なBANや、端末のfingerprintは使いません。既存の送信の制限（429）とCSRFの対策はそのまま有効です。

### 非公開データの扱いと復元

- 制限は読み取り時の条件（`NOT EXISTS`の相関subquery）で反映し、`scores` / `best_scores`の行は変更・削除しません。順位・件数・クリア率・ページングは、除外した後の結果で計算します。
- 解除（`active`へ戻す）すると、再計算をせずに以前のスコアとランキングがそのまま表示に戻ります。`accepted`とは別の扱いのため、元から不受理だったスコアは解除後も表示しません。
- BANで失効したsessionとrefresh tokenは復元しません。解除後に、ユーザーがログインし直します。
- 失効済みのrefresh tokenが使われた場合、全セッションを失効させる（再利用検知）のは、rotation済みのtokenが5分の猶予を過ぎて使われたときと、再利用検知で失効したtokenが使われたときだけです。ログアウト・パスワード変更・BANで失効したtokenは拒否するだけで、その後のログインで作られたセッションには影響しません。ログアウト・個別のセッション失効では対象のセッショングループ、パスワード変更・BANではそのユーザーの全セッションについて、それより前にrotation済み（または再利用検知済み）のtokenも同じ失効理由に付け替えます。そのため、古い世代のtokenが後から使われても拒否されるだけで、その後のログインで作られたセッションや、対象外の端末のセッションは失効しません。その後に発行されたtokenと、対象外のセッショングループでは、再利用検知が通常どおり働きます。失効済みのtokenを提示したログアウトでは付け替えません。再利用検知による全セッションの失効は、「提示されたtokenが今も`reuse_detected`、または猶予を過ぎた`rotated`である」ことを条件にした1文のUPDATEで行います。tokenを読み取った後にログアウト・BAN・パスワード変更で失効理由が付け替わっていれば、何も失効させず拒否だけします。
- refreshでは、旧tokenのrotationを「旧tokenが有効でユーザーがBANされていない」ことを条件にした1文で、新しいtokenの組の追加を「旧tokenがこのrotationの結果のまま残っていてBANされていない」ことを条件にした1文で行います。D1は書き込みを1文ずつ原子的に適用するため、BANがどの時点に割り込んでも、BAN後に有効なtokenは残らず、BANによる失効をrotationで上書きしません。同じtokenでの並行refreshは1つだけが成功します。新しいtokenの追加に失敗した場合はtokenを返さず、ユーザーはログインし直します。
- ログイン・登録のtokenの組も、「ユーザーがBANされていない」ことを条件にした1文で追加します。BANの確認の後にBANが確定した場合はtokenを発行せず`ACCOUNT_BANNED`を返し、追加の後にBANが確定した場合はBANがそのtokenを失効させます。
- BANによるセッションの失効と付け替えは、書き込み時点でもユーザーがBAN中の場合だけ行います。refreshがBANを読み取った後に解除・再ログインがあっても、解除後のセッションは失効しません（そのrefreshには、読み取った時点の結果として403を返します）。
- ログアウト（`POST /api/v1/auth/logout`）は、Bearerのaccess token、本文の`refresh_token`、Webセッションに対応するグループを失効させます。提示していない端末のセッションには触れません。Webセッションの送信元を確認できない場合は403を返し、一緒に送られたトークンも失効させません。失効済み・期限切れのトークンだけを提示した場合は、何も変更せず成功を返します。
- ログアウトとrefreshが同時に実行され、refreshが先に完了した場合、新しいトークンも同じグループとして失効します。rotationと新しいトークンの追加の間にログアウトが確定すれば、追加は成立しません。
- 制限の判定とscoreの保存は、同じrequestの中で続けて行いますが、1つのtransactionではありません。判定の直後に制限した場合、そのrequestのscoreは保存されることがあります。そのscoreは制限より前に送られたものと同じ扱いになり、制限中は公開の表示から除外され、解除後に表示されます。
- 公開APIの応答には、制限の理由・メモ・管理者のIDやメールアドレスを含めません。制限中の対象は「存在しない」（404）として扱います。

### エラーコード

制限による拒否は、どれもHTTP 403で、応答bodyの`data.code`に次のコードを入れます。`statusMessage`は英語の固定文です。

| `data.code` | `statusMessage` |
| --- | --- |
| `ACCOUNT_SUSPENDED` | Score submission is suspended for this account |
| `ACCOUNT_BANNED` | This account is banned from BMZ IR |
| `CHART_HIDDEN` | Score submission is temporarily disabled for this chart |
| `CHART_BLOCKED` | Score submission is blocked for this chart |

`data.code`の無い403（権限不足など）と、401は、従来どおり認証のエラーです。

### 管理者の設定と管理画面

- 管理者は、サーバーの`NUXT_IR_ADMIN_USER_IDS`（カンマ区切りのユーザーID、runtime configの`ir.adminUserIds`）だけで決めます。未設定の場合は全員を拒否します。requestのbodyやqueryにある操作者のIDは使いません。
- 管理APIは未ログインに401、管理者以外に403を返します。`/api/v1/me`は`is_admin`と`account_status`を返し、Webのナビゲーションに管理画面を出すかどうかだけに使います。
- Webの`/admin/moderation`（noindex）には、ユーザー・譜面・監査ログのタブがあります。
  - ユーザー: ID・表示名・メールアドレスで検索し、送信停止・BAN・解除を行います。
  - 譜面: SHA-256・MD5・タイトル・アーティストで検索し、確認中・非公開・ブロック・解除を行います。未登録のSHA-256も、先に制限できます。ページをまたいで選択し、最大50件をまとめて変更できます。結果は譜面ごとに`changed` / `unchanged` / `conflict`で表示します。選択した譜面は、選択した時点の`revision`で送ります。一覧を読み込み直しても`revision`は更新せず、他の管理者が先に変更した譜面は`conflict`として選択から外し、最新の状態を確認して選択し直すまで送りません。
  - 監査ログ: 対象の種別・ID・操作者で絞り込みます。
- 変更には理由（最大1000文字）が必須で、確認ダイアログを経由します。ダイアログを開いた時点の対象と`revision`を固定し、詳細の読み込み中や送信中は操作できません。選択を切り替えると古い詳細は破棄し、最後に選んだ対象の応答だけを表示します。譜面には内部向けのメモ（最大2000文字）も付けられます。
- 各行は`revision`を持ち、画面が読んだ`expected_revision`と現在値が違う場合は409（譜面の一括変更では`conflict`）で上書きを防ぎます。同じ状態への変更は`unchanged`で、監査ログを増やしません。同じrequestの再送は安全です。

運用の手順は次のとおりです。

1. 管理者にするユーザーのIDを`NUXT_IR_ADMIN_USER_IDS`へ設定してdeployする
2. 管理者のアカウントでWebにログインし、`/admin/moderation`を開く
3. 対象を検索し、状態と理由を入力して確定する（BANはそのユーザーのsessionを即時に失効させる）
4. 解除は同じ画面で「解除（active）」を選ぶ。表示はすぐに元に戻る
5. 経緯は監査ログのタブで確認する

### 監査ログ

`moderation_audit_logs`は追記専用で、SQLiteのtriggerがUPDATE / DELETEを拒否します。

- 1件の状態変更ごとに、操作者、対象の種別とID、操作（`user_suspend` / `user_ban` / `user_restore` / `chart_review` / `chart_hide` / `chart_block` / `chart_restore`）、変更前後の状態、理由、metadata（一括変更の`batch_id`、譜面のメモなど）、時刻を記録します。
- 状態の更新、監査ログの追加、BAN時のsessionの失効は、D1の`batch`で同時に適用します。どれかが失敗した場合は、どれも適用しません。並行した変更では、`revision`の条件で片方だけが成功し、ログも1件だけ残ります。
- 監査ログのAPIは、操作者と対象の表示名を返しますが、メールアドレスは返しません。

### migration

`server/db/migrations/sqlite/0015_moderation.sql`は、`user_moderation` / `chart_moderation` / `moderation_audit_logs`の3つのテーブル、index、追記専用のtriggerを追加します。既存のテーブルとデータは変更しません。

- ローカルでは`bun run db:migrate`で適用します。
- 本番のD1への適用は、運用者が承認した上で既存のmigrationの手順で行います。適用の前に`bun run db:export:remote`などでbackupを取り、適用後に3つのテーブルが空で作られたことを確認します。全ユーザー・全譜面は`active`のまま始まります。
- migrationより先に新しいWorkerをdeployすると、制限の判定と公開APIの条件が存在しないテーブルを参照して失敗します。migrationを先に適用します。
- rollbackが必要な場合も、既存のテーブルには影響しません。新しいテーブルを削除するとすべての制限が解除されますが、監査ログも失われるため、先にexportします。

### ユーザーへの案内

制限されたユーザーには、BMZ PlayerとWebで「送信が停止されている」「BANされている」ことだけを表示し、理由は表示しません。問い合わせ先は、運用側で決めたBMZ IRの窓口を案内します。ローカルのスコアは保持されるため、解除された後に手動で再送できます。

## BMZ Playerのクライアント

### CLI

`bmz-player ir login|logout|status|ranking|sync|upload-local|download-scores|attest-submitted|cleanup-imported|cleanup-duplicate|rivals|device-key|replay`です。
「BMZ メニュー → IR」からもログインできます。

### 曲フォルダのIR通信設定

BMZ メニューの「ライブラリ → 曲フォルダ」で「IR通信を無効化」をオンにします。既定はオフです。変更は自動で保存され、全プロフィールと全IRプロバイダーに適用されます。

- 対象譜面のスコア・リプレイ・署名の送信、譜面照合、ランキング、IRのゴーストやリプレイの取得、外部IRへの譜面リンクを止めます。ログイン、アカウント管理、譜面を指定しない一括取得、許可された譜面の送信は利用できます。
- 判定は譜面ファイルの位置に基づきます。重複するルートはいずれかの禁止を優先し、スキャン対象から外したルートや非再帰のルートも配下全体を保護します。書庫内の譜面は書庫ファイルの位置で判定します。元の場所を識別できない場合は、登録済みの同一ハッシュのコピーのどれかが保護対象なら通信を止めます。選曲と、履歴を保存しないオートプレイ・リプレイの共有ランキングキャッシュも、ハッシュで照会します。
- コースや段位は未プレイのステージも含めて判定します。保護対象の譜面を含む回のコースとステージ履歴はIR送信を止め、ローカル記録とリプレイは通常どおり保存します。
- 禁止中に記録したローカル履歴には送信禁止が残ります。譜面の移動、設定解除、フォルダ設定の削除、別アカウント、`upload-local --all --resend` でも解除されません。許可中に作成した送信待ちジョブは、禁止中は保留し、設定解除後に条件を再確認して送信できます。ルート設定を変えずに譜面の登録先や実ファイルを直した場合は、手動同期で保留中のジョブを再確認できます。ペイロード、署名の材料、idempotency key は保持します。
- 導入前の履歴にはプレイ元のパスがありません。現在のライブラリに登録された同一ハッシュの場所を確認します。過去の配置を復元できないため、登録から消えた場所だけに存在した旧譜面までは判定できません。CLIの `ir replay <SCORE_ID>` は、保護ルートがある間はローカルの送信台帳から譜面を確認できるIDを利用できます。
- 送信済みのデータは残ります。送信直前の判定後に既に開始したHTTP要求は取り消せません。複数段階の送信では、次に開始する要求に設定を適用します。

### 送信queue

- リザルトの確定時に、譜面の時間を`result.duration_ms`へ入れ、送信ポリシーを判定してから`network.db`の`ir_score_jobs`へjobを入れます。単曲は`kind=score`、コースは`kind=course`、リプレイは`kind=replay`です。
- リザルト画面ですぐに送信し、残りはアプリに常駐するworkerが30秒間隔で処理します。
- リザルト画面は、今回のプレイのスコアを単曲のAPIで送り、ランキングを表示します。この送信はバッチにしません。
- リザルト画面の残りの枠（1回20件から今回分を引いた件数、`IR_SYNC_BATCH_LIMIT`）と常駐worker（1回に最大20手）は、BMZ IRのscore jobを[バッチ送信](#バッチ送信)で最大50件ずつ送ります。送ったスコア1件あたり240ms（`IR_BACKGROUND_BATCH_SCORE_SPACING_MS`、1分あたり最大250件）を空けます。作成から120秒以内のjob（`IR_BATCH_FRESH_JOB_SECONDS`）はまとめて送らず、リザルト画面のランキング付きの送信に任せます。
- バッチの対象にならないjob（コース・リプレイ・attestation、BMS-IR・rianIR、バッチAPIのないサーバー）は、これまでどおり1件ずつ、job間を3.1秒空けて送ります（`IR_SYNC_JOB_SPACING_MS`）。
- CLIの`ir sync`、local backfill、BMZ メニューの一括操作は、1回の実行で最大100件を送ります（`IR_CLI_SYNC_BATCH_LIMIT`）。BMZ IRのscore jobはバッチで最大50件ずつ送り、送ったスコア1件あたり160ms（`IR_BATCH_SCORE_SPACING_MS`、1分あたり最大375件）を空けます。それ以外のjobは1件ずつ200ms間隔です（`IR_CLI_SYNC_JOB_SPACING_MS`）。どちらもサーバーの送信の制限（15分6000件・バッチは1分1000件）を下回ります。
- 対象のjobは取得するときに`sending`としてclaimするため、リザルトの送信と常駐workerが並行しても、同じjobを二重に送りません。
- CLIの`ir sync`と`ir upload-local --sync`は、単曲の送信では1件ずつclaimし、`[N/100]`の進捗を表示します。バッチ送信ではclaimした範囲を`[N-M/100]`で表示します。Ctrl+Cで残る`sending`は処理中の要求の分（バッチでは最大50件）で、5分後に再び取得します。

バッチ送信は、queueの処理単位とHTTPの要求を分けます。

- 1回のclaimでは、最初に送るべきjobと同じprovider / accountのscore jobを、送る順に最大50件取ります。
- claimしたjobを、本文（`{"scores":[...]}`を含む）が256 KiBと50件に収まるよう、送る順に要求へ分けます。1件だけで本文に入らないjobは、単曲のAPIで送ります（上限は同じ256 KiB）。サーバーが413や`BATCH_TOO_LARGE`を返した場合は、要求を半分に分けて送り直します。
- 署名・device keyの確認・認証情報の確認は、claimごとに1回だけ行います。payloadは単曲の送信と同じ方法で整え、同じidempotency keyを使います。
- 結果は要素ごとに、単曲の送信と同じ方法で記録します（成功台帳、remote score ID、replay job、失敗とbackoff、制限による拒否）。`created`と`existing`を成功、`failed`を一時的な失敗（backoffの後に送り直す）とします。`rejected`は同じpayloadを送り直しても結果が変わらないため、制限による拒否と同じく自動では送り直しません（`IR_JOB_NO_AUTO_RETRY_AT`。送信キューの再送では送り直せます）。`CLIENT_VERSION_UNSUPPORTED`もpayloadに送信時のバージョンが入っているため同じ扱いです。`SCORE_DELETED`（410）は単曲の送信と同じく`ineligible`にし、失敗分の一括の再送でも送りません。契約に反して5xx・429・401などのstatusの`rejected`が返った場合は、一時的な失敗として扱います。
- 応答で保存を確認できなかったjob（応答の欠落、要素の不足・重複、keyの不一致、未知の`status`）は成功にせず、一時的な失敗としてbackoffの後に同じkeyとpayloadで送り直します。サーバーで保存済みなら`existing`が返ります。
- 通信障害・5xxでは、同じ要求を最大2回まで送り直します（同じkeyのため二重に登録しません）。それでも失敗した場合は、要求に含めたjobを失敗にして、その回の送信を止めます。単曲のAPIへ切り替えて送り続けることはしません。
- 401 / 403・アカウントの制限・429は、要求に含めたjobに単曲と同じ扱いをして、その回の送信を止めます。常駐workerは、429の`Retry-After`まで次の回を始めません。
- 未ログイン・認証切れでは、単曲の送信と同じく先頭の1件だけを失敗にし、残りはclaim前の状態に戻します。
- 1回の要求の待ち時間は最大60秒です。claimから180秒を過ぎたら新しい要求を始めず、送っていないjobを、試行回数と再試行の時刻を変えずにclaim前の状態（状態と更新時刻）に戻します。lease（300秒）の間に処理を終えるためです。
- DBの更新・成功台帳の記録などに失敗して送信状態を確定できなかった場合は、送信中のまま残ったjobをclaim前の状態に戻して止めます（通常の一括送信・失敗分の一括の再送とも、次のバッチへ進みません）。サーバーに保存済みのjobも、再開時に同じkeyとpayloadで送り直すと`existing`になります。戻せなかったjobはlease（300秒）の後に再び取得します。
- サーバーにバッチAPIがない（404 / 405）場合は、claimしたjobを送らずに戻し、そのoriginへのバッチ送信を1時間止めて単曲の送信を使います。1時間後に一度だけ確かめ直します。通信障害・5xx・429・認証エラーでは、単曲の送信へ切り替えません。
- 単曲送信への切り替え時には、送信前に削除されたジョブの記録や分割送信で確定した結果を引き継ぎます。手動の一括再送では、未処理のジョブだけを単曲送信します。常駐workerとリザルト画面での送信間隔には、切り替え前にHTTPで送った件数も反映します。

jobの状態は`pending` / `sending` / `succeeded` / `failed` / `ineligible`です。

- 同期の残件数には`pending`、`sending`、`failed`を数えます。キューの一覧には`ineligible`も含めます。旧バージョンの完了状態（`no_change`、`not_cleared`）はDBに残し、残件数と未完了一覧から除外します。
- `pending` / `failed`は、`next_attempt_at`を過ぎると送信の対象になります。
- `sending`は通常はworkerが処理中であることを示しますが、プロセスの終了などで残ることがあるため、`updated_at`から300秒（lease）を過ぎたものは再び送信の対象にします。
- ローカルスコア削除のために送信を一時停止するときは、送信担当が取得した更新時刻と試行回数が両方とも一致する場合に限り、ジョブを戻します。別の担当が引き継いだ送信や、rianIRで結果が未確定の送信は上書きしません。
- 再試行の間隔は、1分 → 5分 → 30分 → 2時間 → 以降24時間です。429が`Retry-After`を返した場合は、通常のbackoffより優先してその時刻まで待ちます。
- 成功したjobはpayloadを空にし、同期の後に、30日以内または最新の500件だけを残します。未送信・失敗・送信中のjobは削除しません。
- サーバーが制限のコード（[エラーコード](#エラーコード)）で拒否したjobは、`failed`のまま`next_attempt_at`を自動再試行が届かない時刻（`IR_JOB_NO_AUTO_RETRY_AT`、9999年末）にし、`last_error`の末尾に`[CHART_BLOCKED]`などのコードを残します。payloadとローカルのスコアは消しません。送信キューの画面では再試行の時刻を表示しません。
- アカウントの停止・BANを受けたバッチでは、同じprovider / accountの残りのjobを送らずに同じ扱いにします。token refreshがBANで拒否された場合も、ログインし直しを促す認証エラーではなく、制限として扱います。5xx・通信障害・429は、従来どおりbackoffで再試行します。
- 制限が解除された後は、送信キューの再送（個別・失敗分の一括）で送り直せます。再送はbackoffを無視するため、制限中のjobも対象になります。

成功の判定とremote score IDの紐付けは、jobとログの保持期間とは別に、成功台帳（`ir_score_success_ledger`）にも保存します。

- 台帳は、upload-localの送信済みの判定、download-scoresの既存の履歴へのリンク、attestation、IR cleanupで使います。
- 成功時には、元のrequest payload、譜面のhash、LN policyも同じtransactionで台帳へ保存します。jobを削除した後でも、元の内容のまま`--resend`できます。成功した履歴ごとに、元のrequest bodyの分の容量を使います。
- 元のpayloadが残っていない古い成功履歴は、本文を作り直さず再送不可として数え、CLIは非ゼロで終了します。
- IR cleanupでは、snapshotも台帳と同じtransactionで削除します。
- migrationでは、残っている成功submissionから台帳を作ります。以前に削除済みのsubmissionにしかなかったremote IDと紐付けは復元できません。

### primary providerとランキングの取得

- `primary_provider`を明示している場合、ランキングの取得・表示はそのproviderだけを使います。空の場合は、先頭の有効なproviderを使います。
- submit-onlyのproviderにはスコアを送りますが、送信の応答へランキングを含めるよう要求しません。
- リザルト画面でのランキングAPIの取得は、primaryの今回分の送信が終わってから始めます。secondary providerやbacklogの送信は待ちません。
- リザルト画面のオーバーレイには、送信対象なし・送信対象外・成功・失敗をproviderごとに表示します。
  - 送信対象なしは、送信ポリシーで送らなかったproviderです。
  - 送信対象外は、providerの受入条件で送らなかったproviderです。譜面の拡張解釈・オプション・ルール・コースのIR公開設定などの理由を併記します。単曲は`kind=score`、コースは`kind=course`のjobを作るときの判定です。
  - 送信対象外のproviderにはjobを作らないため、primaryでもスキンの送信状態と`TIMER_IR_CONNECT_BEGIN/SUCCESS/FAIL`は送信対象なしと同じです。
  - providerごとに表示できない理由（provider_keyが無い、jobの作成に失敗した等）は、オーバーレイの上部に表示します。
- オートプレイとリプレイ再生のリザルトでは、スコアを送らず、選曲画面で取得したランキングを表示します（beatorajaと同じ）。
  - 選曲画面での取得がプレイ中に終わった場合も、その結果を使います。取得中なら、終わるのを待って表示します。
  - 選曲画面で一度も取得していない場合は、リザルトで1回だけ取得し、選曲画面のキャッシュへ入れます。選曲画面に戻っても取得し直しません。
  - コースのオートプレイ・リプレイの単曲リザルトも同じです。
  - フォルダの連続オートプレイではリザルト画面をスキップします。
  - リプレイの条件（LNの扱い・DOUBLE・ルール）が選曲画面の今の設定と異なる場合は、選曲画面のキャッシュを使わず、そのリザルトだけの取得を1回行います。
  - 送信しないため、`TIMER_IR_CONNECT_BEGIN/SUCCESS/FAIL`は動かしません。順位は、サーバーにある自己ベストの順位です。`previous_rank`は出しません。

### local backfill

`bmz-player ir upload-local [--dry-run] [--limit N] [--sync] [--all] [--resend] [--include-course-stages] [--include-replay]`は、`score.db`の既存の`score_history`を、`local_backfill`のscore submitとしてqueueへ入れます。

候補の選び方は次のとおりです。

- 送信済みの履歴と、queueにある履歴は既定で飛ばします。
- `download-scores`で同じprovider / accountから取得したscoreも、IRにscoreがあるため候補から除き、`--resend`でも入れ直しません。別のprovider・別のaccountへの送信は候補になります。取得元の印はBMZ IR / BMS-IR共通の`bmz_ir`で、providerとaccountも照合します。
- コース中の単曲とautoplayは既定で除きます。コース中の単曲は`--include-course-stages`で含められます。
  各曲の保存時点でコース中のプレイを記録するため、コースの途中や、アシストのためコース成績に紐付かない場合も除外します。`--resend`でも同じです。明示的に含めた場合は新しい送信内容に`play_options.course_stage=true`を付けます。
- 通常ベストの対象外にした履歴（`normal_best_eligible = 0`。v0.5.3までのBATTLE ASの記録）は、候補に含めません（[スコア保存](score-persistence.md#auto-scratchの採点)）。
- 値を解釈できない履歴や、譜面情報・リプレイファイルを読めない履歴は、その行だけを飛ばし、`invalid`として件数と理由を出力します。ほかの履歴の投入は続け、1件以上あれば最後に非ゼロで終了します。`--all`では、同じ実行の中で失敗した行を読み直しません。
- local backfillは未登録の譜面を作成できますが、既存の譜面の正規のmetadataは上書きしません。

投入と同期の動作は次のとおりです。

- 投入のbatchの既定は200件です。
- `--sync`で既存の未完了のscore jobがある場合は、queueを増やさず、先に最大100件を同期します。同期で失敗したjobが残った場合や、他のプロセスの`sending` jobだけが残って進まない場合は、非ゼロで終了します（失敗したjobはqueueに残ります）。
- `--all`は`--sync`を含む完走モードで、既存のqueueの送信と次のbatchの投入を、候補がなくなるまで繰り返します。履歴は`(played_at, id)`の順に512行ずつ読み、次のbatchは前のbatchが止まった行の次から読みます。
- dry-run（GUIでの件数の見積もりを含む）は、譜面の解析情報を読みません。リプレイを含める場合はファイルと展開後のサイズを確認し、hashは計算しません。
- `--all`はキューの件数を調べる前に、中断したローカルスコア削除の状態を照合します。履歴が残っているjobは送信対象に戻し、削除済みの履歴の未送信jobは取り消します。
- 1回の実行で、各jobは最大1回だけ送ります。実行の開始前から残っている`failed` jobは、backoffを無視して1回だけ再送し、実行中に失敗したjobは取り直しません。
- 送信に失敗したjobはqueueに残したまま次へ進み、全件を処理した後に失敗の件数を報告して非ゼロで終了します。失敗したjobは、常駐workerのbackoffに従う再試行、送信キューからの再送、次回の`--all`で再び送られます。
- 他のプロセスの`sending` jobだけが残って進まない場合も非ゼロで終了します。5分のleaseの後に再実行してください。
- upload-localの同期の対象と進捗の件数は、指定したprovider / accountのscore jobだけです。

次の場合は途中で打ち切り、非ゼロで終了します。

- 401 / 403、未ログイン、providerの設定の不備：以降のjobも失敗するため、すぐ止めます。
- 429：サーバーの送信制限に従い、すぐ止めます。
- それ以外の失敗（4xxの内容エラー、5xx、通信エラー）が10件続いた場合（`IR_MANUAL_CONSECUTIVE_FAILURE_LIMIT`）：サーバーの障害中に全jobのbackoffを伸ばさないためです。成功が1件あれば数え直します。
  - バッチ送信では、要素の結果を送った順に数え、10件目を含むバッチの後で止めます。そのバッチの後続の要素が成功しても止めます。譜面単位の拒否は数えません。
  - 通信障害・5xx・応答の欠落で保存を確認できなかったバッチの後は、件数によらず止めます。

`--resend`の動作は次のとおりです。

- 失敗したjobと成功snapshotを、同じidempotency keyとrequest payloadでqueueへ入れ直します。入れ直したjobは試行回数を0に戻し、次に失敗したときのbackoffを初回（1分）から数え直します。
- 既存の`pending` jobと有効な`sending`のleaseは変更しません。`enqueued`は実際に入れ直した件数です。
- `--all --resend`は、1回の実行で各履歴を最大1回だけ処理します。
- `--dry-run --resend`は状態を書き換えず、元のpayloadが足りずに再送できない履歴も別のカウンターで報告します。

payloadと署名は次のとおりです。

- 送信の直前にdevice keyで署名し、サーバーでは`signed_backfill`として保存します。
- `source_kind`、1P / 2Pの配置、実際に適用したDPオプションも送り、ランキング用の`double_option`とは別に、個別のスコアの履歴に保持します。
- `--include-replay`を付けると、ファイルと展開後の両方が4 MiB以内のリプレイについてscore payloadにupload intentを付け、scoreが成功した後にreplay jobを作ります。上限を超える場合は対象の履歴IDと理由を表示し、スコアは送信対象に残します。`--dry-run`でもサイズを確認します。replay jobは通常のworkerか`ir sync`が処理します。
- 一括送信の`pass_notes`は保存済みの判定数から作り、`empty_poor`を除きます。BMZのローカル履歴でBP・CBに同数の未処理ノーツが記録されている場合は、総ノーツ数からその数を引きます。非消費BADなどで判定数と処理済み数が異なる途中FAILEDも、download-scoresで同じBP・CBに復元できます。
- `pass_notes == notes`のまま保存されたFailedのスコアは、BP / CBの増分が同じ正の数で、そこから推定した処理済みの数が判定数と一致する場合だけ復元します。以前のbackfillと、`pass_notes`を省略していた以前の即時送信が対象です。非消費BADなどで判定数と処理済み数が異なる履歴は推定と一致しないため、取り込まずにエラーにします。
- 履歴ごとのghostは、現在の`score_history`に保持していないため送りません。

### 送信済みscoreへの署名（attestation）

`bmz-player ir attest-submitted --all`は、署名のない送信済みのscoreに、ローカルの成功台帳に残るremote score IDを使って後から署名を送ります。

- 成功台帳は、jobやログを削除した後もremote score IDを保持します。
- 成功台帳を追加する前にjobを削除してremote score IDを失った古いDBの履歴は、復元できないため対象外です。これに対応するには、サーバー側で一括してattestationするAPIが必要です。

### download scores

`bmz-player ir download-scores [--limit N] [--dry-run]`は、IRにある自分のscoreをローカルへ取り込みます。

- 自分が送信したscoreは新しい履歴として取り込まず、既存のローカルの履歴に`bmz_ir`の取得元を紐付けます。
- 照合では、成功台帳のremote score IDを優先します。引けない場合は、`GET /api/v1/me/scores`が返す投稿時の`idempotency_key`を、成功台帳・未完了のjobの`submission_key`、local backfillの`score_history_ir_identity`の順に照合します。
- 応答を失った送信、score IDのない応答、送信中のjob、台帳を追加する前に削除された履歴も、重複して取り込みません。
- keyで引いた履歴は、譜面のhashが一致する場合だけ紐付けます。keyを返さないproviderでは、remote score IDだけで照合します。
- 各行の取り込みの失敗数を集計してから出力し、1件以上あれば通常の実行・dry-runとも非ゼロで終了します。通常の実行ではほかの有効な行を保存し、再実行しても重複して登録しません。dry-runでは保存しません。
- 途中のページの取得に失敗した場合も、それまでのページで保存した件数を出力してから非ゼロで終了します。
- 無効にしたproviderからは取得しません。認証情報のaccountが設定の`account_id`と異なる場合も取得しません。取り込み元の記録と、upload-localでの送り返しの除外を、同じaccountで照合するためです。

### BMZ メニューからの操作

「BMZ メニュー → IR」の「スコアの一括操作」と「IR送信キュー」は、CLIと共通の`ir::manual`（`upload_local_batch` / `upload_local_all` / `sync_jobs` / `download_scores` / `resend_job` / `resend_failed_jobs`）で処理します。CLIは進捗の通知を出力へ変換するだけです。

- 対象はprimary providerだけです。ローカルスコアの一括送信はBMZ IR、スコアの取得はBMZ IRとBMS-IRに対応します。未ログインやアカウントが決まっていない間は、ボタンを無効にします。
- 「ローカルスコアを一括送信」は`ir upload-local --all`と同じ完走モードで、`include_replay`と`include_course_stages`はCLIの既定値（どちらもfalse）です。
- 確認画面を開くと、dry-runと同じ方法で候補の件数を数え（送信待ちの既存のjobも加えます）、送信間隔から求めた最短時間の目安を表示します。BMZ IRへバッチで送る場合は`件数 × IR_BATCH_SCORE_SPACING_MS`、それ以外は`(件数 − 1) × IR_CLI_SYNC_JOB_SPACING_MS`です。
- 失敗したjobの扱いと打ち切りの条件は`--all`と同じです。leaseの待ちから再開しても同じ実行開始時刻を使い、その実行で失敗したjobは再送しません。失敗が残った完了・連続の失敗・認証エラー・送信制限・アカウントの送信停止 / BANは、それぞれ別のトーストで通知します。アカウントの制限では即座に止め、譜面単位の拒否は連続の失敗に数えずに次のjobへ進みます。
- 「IRからスコアを取得」は`ir download-scores`と同じで、CLIの既定の上限（200件）を付けず、全件を対象にします。取り込み済みのscoreは除くため、中断した後の再実行は続きから進みます。
- 新しいscoreを保存した場合は、完了・中断・エラーの通知時に、選曲画面の一覧、フォルダの集計、player statsを更新します。既存の履歴へのリンクだけで新しい保存がない場合は更新しません。取得結果には取り込み・紐付け・失敗の件数を表示し、一部の失敗は通常の完了と区別します。
- 送信は`IR_CLI_SYNC_BATCH_LIMIT`（100）件ずつです。BMZ IRのscore jobは最大50件ずつバッチで送り、進捗はバッチの範囲と成功・失敗の件数で表示します。100件の区切りやキューへの追加をまたいでも[送信queue](#送信queue)の送信間隔を維持します。最後の送信後に追加の待機はありません。中断は、要求の間・batch間・送信間隔の待ちの間に確認し、処理中の要求（バッチでは最大50件）は終えてから止まります。
- 書き込みを伴う操作は、同時に1つだけ実行します。要求ごとの世代番号で、古い結果・進捗・一覧の読み込みを破棄します。専用スレッドのcurrent-thread runtimeで動き、設定ウィンドウを閉じても続きます。完了・失敗・中断はトーストで通知します。
- 実行中は常駐workerを一時停止し、終了・失敗・中断のどれでも再開します。
- 他のプロセスや、停止前にclaim済みのjobが`sending`のまま進まない場合は、15秒間隔で再試行します。進まないまま6分（lease 5分 + 余裕）続くと、止めて報告します。待っている間も中断できます。失敗したjobがあった場合は、待たずに止めます。
- 実行中はプロファイルの切り替えを始められません（UIも無効にします）。アプリの終了時は中断を要求し、処理中の要求（バッチでは最大50件）を最大3秒待ちます。待ち切れなかったjobは`sending`のまま残り、5分のleaseの後に再び取得します。
- 送信キューの画面は、`list_ir_score_jobs` / `ir_score_job_status_counts`で読み、状態ごとの件数、状態のフィルター（既定は失敗）、1ページ50件のページングを持ちます。並びは`failed` → `sending` → `pending` → `succeeded`、次に更新日時の新しい順です。DBの読み込みは別のスレッドで行い、UIスレッドでは開きません。一覧は操作の完了後に自動で読み込み直します。
- 再送（個別・失敗分の一括）は状態を直接書き換えず、通常の送信と同じclaimを経由し、再試行の待ち時刻（backoff）を無視して送ります。`Immediate`トランザクションの中で`sending`へ更新するため、常駐workerや他のプロセスが送信中のjobは二重に送らず、「送信中のため送らなかった」件数として数えます。失敗分の一括の再送は、開始時点の`failed`の一覧を対象に固定します。そのうちBMZ IRのscore jobは、一覧の中から最大50件ずつバッチで送ります。
- 決定画面・プレイ画面の表示中は、IR設定と同様に操作できません。

### 重複したスコアの整理

`bmz-player ir cleanup-imported [--apply]`は、取り込みで重複した旧`source_kind=Local`の履歴を整理します。

- Beatorajaの行と、譜面のhash、プレイ日時、EX、全判定の内訳、BP、CB、最大コンボ、random seedが一致する履歴を、dry-runで表示します。
- `--apply`は、選んだprovider / accountの明示的な`local_backfill` scoreだけをサーバーで削除し、影響する`best_scores`を残りの履歴から作り直します。ローカルの重複に対応する通常のプレイや、旧形式のIRのscoreは残します。
- 再集計中に同じプレイヤーの履歴が変わった場合は、最新の履歴を読み直してやり直します。3回続けて競合した場合はHTTP 409を返します。
- 次に、ローカルのIRのjob / submissionの台帳を削除してから、`score.db`の履歴、`score_best`、`player_stats`を集計し直します。
- 単曲の履歴と同じ番号のコース送信記録は残します。
- 別のIR accountへの送信済みの候補がある場合は、IR側のscore IDが未記録でも削除を止めます。選んだaccountのID未記録分は、ローカルだけを整理します。
- サーバーへの削除対象がある場合は、選んだ送信先のaccountとログイン中のaccountが一致することも確かめます。一致しない場合はサーバーにもローカルにも削除を適用しません。
- サーバーへの削除は1 requestあたり最大19 scoreで、batch間を200ms空けます。

`bmz-player ir cleanup-duplicate <HISTORY_ID> [--apply]`は、同じsource kindの中で、譜面のhash、プレイ日時、EX、全判定の内訳、BP、CB、最大コンボ、random seedが一致する履歴がちょうど1件だけあることを確かめてから、指定した履歴を削除します。
対応する`local_backfill`のIR score、networkのjob / submission、ローカルの集計も、同じ順序で整理します。

### スキンとプレイへの反映

- リザルト・選曲スキンでは、`NUMBER_IR_RANK(179)` / `NUMBER_IR_TOTALPLAYER(180/200)` / `NUMBER_IR_CLEARRATE(181)` / `OPTION_IR_LOADING/LOADED/NOPLAYER/FAILED(601..604)`を使えます。LR2 CSVの選曲・決定スキンでは、600..608を1つの状態として排他的に評価します（[スキン仕様](skin.md)の600..608を参照してください）。BMZ IRが非公開・ブロック中の譜面への送信を拒否したリザルトでは、ランキングの取得失敗をLR2の`IRstatus`のBAN曲（605）として渡します。beatoraja系のスキンには対応するpropertyが無いため、従来どおり取得失敗（604 / 608）で表示し、組み込みのリザルトは`IR RESTRICTED`と表示します。
- 選曲スキンでは、`STRING_RIVAL(1)` / `NUMBER_RIVAL_SCORE(271)` / `NUMBER_RIVAL_MAXCOMBO(275)` / `NUMBER_RIVAL_MISSCOUNT(276)` / `OPTION_(NOT_)COMPARE_RIVAL(624/625)`を使えます。
- リザルト画面には、eguiのオーバーレイも表示します。
- `TARGET: RIVAL`（`TargetOption::Rival`）は、選曲時に選んだIRライバルのベストEXを、プレイ中のゴーストとリザルトでの差分に使います。
- IRライバルの成績は主ルールごとに保持します。混在一覧の各行とRANDOM SELECTの抽選先には、その譜面の主ルールで取得した成績だけを使います。未取得のときはライバルの成績を表示せず、配置やシードも引き継ぎません。
- `ir rivals`を実行すると、`profile.rival.entries`（`source=Ir`）へ同期します。
- IRページを開く操作（既定F11）は、primary providerの`<base_url>/charts/<sha256>`、コースでは`<base_url>/courses/<course_hash>`を開きます。

### Webの表示

- ヘッダーから譜面・コース・ユーザーへ移動できます。「マニュアル」を開くと章一覧と各章のリンクが表示されます。ログイン中のアカウントメニューには「マイページ」「本日の成果」「分析」の順で表示します。狭い画面ではヘッダー左のメニューボタンにリンクをまとめます。マニュアルの章は各記事の上部でも切り替えられます。
- ユーザーページからライバルを登録・解除できます。
- プレイヤー詳細は、公開譜面のベストスコアを50件ずつ表示します。`score_page`、`ln_policy`、`rule_mode`をURLに保持し、絞り込みを変えると1ページ目に戻ります。ユーザー一覧から開いた詳細では、一覧へのリンクに検索語とページ番号を引き継ぎます。
- プレイヤー詳細の譜面欄には難易度表バッジを、クリア欄にはベストランプを表示します。公開スコアにLN譜面があればLNの列と絞り込みを表示し、定義LNと未定義LNが同じ譜面に共存する場合は`AUTO`を選べます。RULE・OPTIONの表記は譜面ランキングと共通です。
- `/rivals`では、自分をライバルに登録しているプレイヤーの一覧と、score identityごとのEX / BPの比較を表示します。
- 譜面のランキングは、全体と「自分＋ライバル」を切り替えられます。
- 譜面・コース・プレイヤーの一覧では検索語を`q`、ページ番号を`page`、ソート種別と方向を`sort`・`order`に保持します。詳細から一覧に戻るリンクでもこれらを引き継ぎます。ソートを変更すると検索語と絞り込みを維持して1ページ目を表示します。ライバル比較では比較相手を`player`、ページ番号を`page`に保持します。
- ユーザー一覧の既定は、公開譜面・コースへの受理済みスコアの最終投稿が新しい順です。表示名、登録日、譜面・コースのベスト件数でも並び替えられます。譜面・コース一覧の既定はIRへの登録が新しい順です。譜面は譜面名、アーティスト、譜面レベル、ノーツ数、選択中の難易度表の定義順で並び替えられます。コースはコース名と構成譜面数でも並び替えられます。
- 譜面・コースのランキングは現在の条件に合う参加者数を表示し、100人ずつ閲覧できます。ランキングのページ番号は`ranking_page`、LNとRULEの選択は`ln_policy`と`rule_mode`に保持します。単曲の表示範囲は`scope`に保持します。条件変更時はランキングの1ページ目を表示します。譜面・コースのランキングとプレイヤーのベストスコアでは、URLのページ番号が最終ページを超える場合、絞り込み条件を保ったまま最終ページを表示します。
- 譜面一覧から難易度表とレベルを直接選べます。表を変更するとその表の全レベルを表示します。難易度表バッジからは同じ表・レベルが選択された一覧を開けます。譜面一覧で表・レベルを変更したり難易度の絞り込みを外したりすると、タイトル検索を引き継いで1ページ目を表示します。
- 譜面詳細ではMD5とSHA-256を並べて表示し、押した方のハッシュ値をコピーできます。コピーに成功すると、一時的にチェックマークが表示されます。「外部サービス」からは、その譜面のMD5またはSHA-256で外部IRのランキングや検索結果を別タブで開けます。MD5を必要とするリンクは、譜面にMD5が登録されている場合に表示します。
- 「分析」ページ（`/analysis`）ではプレイヤーのクリアランプ分布とスコアランク分布を切り替えられます。プレイヤー詳細の「分析」から対象を指定できます。最後に選んだ難易度表と表示種別をCookieに保存し、次回開いたときに復元します。URLで指定された表や表示種別を優先します。URLで指定した表が利用できない場合は「難易度表を選び直す」から表の指定を外して開けます。Cookieにだけ保存されていた表が利用できなければ、設定を消して既定の表を表示します。難易度ごとの棒の区画を選ぶと、取得済みの先頭50件を表示します。2ページ目以降はページ移動時に取得します。IR登録済みの譜面名からはランキングに移動でき、未登録譜面には「IR未登録」を表示します。譜面一覧を開いたときはプレイヤー、表示中の難易度表、表示種別、区画をURLに保持します。
- 「分析」と「本日の成果」では、結果をPNGに保存したり、画像や共有URLをクリップボードにコピーしたりできます。「Xで投稿」は結果の説明とURLを入れた投稿画面を開きます。共有URLには対象プレイヤーと、分析の表・表示種別、または成果の日付を含めます。画像を投稿に添えるときは、貼り付けるか、保存したPNGを添付できます。
- ランキングと「本日の成果」のクリアランプ・スコアランクのバッジは、分析ページの凡例の色を基に、淡い背景と細い枠で表示します。「本日の成果」の更新前後にも、表示しているランプとランクの色を使います。スコア表では`FULL COMBO`を`FC`と表示します。
- 譜面・コースのランキング、プレイヤー詳細、自己スコア履歴、「本日の成果」では、EX SCORE列にスコア・満点と達成率、RANK列にランクと最も近いランク境界との差を表示します。「本日の成果」は更新前後のスコアとランクをそれぞれの列に表示します。
- MAX COMBO欄では、最大コンボと、そのプレイの総ノーツ数を表示します。単曲のベスト一覧では最大コンボを記録したプレイから総ノーツ数を取得します。コースでは投稿された満点の半分を使います。総ノーツ数が取得できない記録では最大コンボだけを表示します。
- 譜面・コースのランキング、プレイヤー詳細、自己スコア履歴ではBPの隣にCBを表示します。コースのCBは記録BPから空POORを引いた値です。空POORの記録がないコーススコアのCBは`-`で表示します。
- 単曲ランキング、プレイヤー詳細、単曲の自己スコア履歴、ライバル比較では、行の右端にある「…」から個別プレイの判定内訳、スコアの署名状態、リプレイを確認できます。表を横スクロールしても「…」は右端に表示します。EXベストとクリアベストが別のプレイの場合は行内で切り替えられ、入力デバイスと日時も選択したプレイの値を表示します。詳細は開いたときに取得します。旧`/scores/{id}`のURLは、スコアが閲覧できる場合に、その譜面のランキングへ301で転送します。非公開譜面のランキングは投稿者本人にも公開しません。
- 単曲・コースのランキングと自己スコア履歴、プレイヤー詳細、ライバル比較では、行の「…」に、送信時のバージョンを`bmz-player 0.5.4`の形式で表示します。単曲ではリプレイダウンロードボタンの下に表示します。ローカル履歴の一括送信では、一括送信に使用したバージョンが表示されます。
- IR Webの日時は閲覧者のタイムゾーンで表示します。ブラウザのタイムゾーンを`ir-time-zone` Cookieに保存し、SSRもその値で描画します。Cookieがない初回のSSRとhydrationは日本標準時で描画し、表示後にブラウザのタイムゾーンへ切り替えます。譜面・コースのランキング、プレイヤー詳細、自己スコア履歴の日時列では、日付を1行目、時刻を2行目に表示します。画面幅1280px未満では譜面ランキングとプレイヤー詳細の入力・日時列、コースランキングと自己スコア履歴の日時列をたたみます。入力デバイスと日時は行の「…」で表示できます。
- LNのフィルターと列はLNを含む場合に表示します。定義LNが複数種類ある場合は`AutoLn`、定義LNと未定義LNが共存する場合は`AutoLn`・`AutoCn`・`AutoHcn`を選べます。コースでは構成譜面のLN情報を集約します。IR未登録の構成譜面がある場合は、公開対象のコーススコアに記録されたLN区分も使います。コースのランキングと自己履歴はゲージをまとめて表示します。
- 単曲スコアの区分を指定して削除するときは、選択したルールとDOUBLE区分に合う自己履歴の件数を表示します。LNフィルターがない譜面で複数のLN区分に履歴がある場合は、削除画面で件数を確認して対象のLN区分を選びます。
- `OPTION`の配置は10K・14K・48Kと、D-BATTLE・BATTLE ASを適用した5K・7K・24Kで両サイドを表示します。コースでも譜面ごとに判定し、9KなどのBATTLE非対応のSP譜面は1P側だけを表示します。BATTLE区分でキーモードが未登録の曲は両サイドを表示します。配置は譜面順に並べ、同じ表記をまとめます。配置の保存に対応する前のコーススコアでは`-`を表示します。

### BMS-IR

`https://www.bms-ir.org`を3番目の固定providerとして保持します。

- 既定では無効です。BMS-IRの数値IDとLR2のgame tokenを、秘密情報の保存先に保存します。
- ログインした後はprimary providerに選べ、既存のqueueから単曲と、最後のコース / 段位のscoreを送ります。
- ランキング、登録したライバルとbestの同期、BMS-IRの難易度表、サーバーからローカルへの自己スコアの同期を、providerごとのcacheで扱います。ライバルの追加・解除はWebで行います。
- 単曲・段位・コースのランキングは、BMS-IRのWeb設定「ランキングに含める本体」に従います。たとえば「LR2系すべて」を選ぶと、BMZ Playerで出した自分の記録も一覧から外れます。プレイに使うルールやスコアの送信先は変わりません。
  - ログイン応答の `capabilities.ranking_all_rules` が `true` の場合、`/ranking` と `/course-ranking` に `all_rules: true` を追加します。従来のルール・LN・BATTLEの指定は維持します。保存済みのgame tokenで起動した場合は最初の取得時に機能を確認します。非対応のサーバーでは従来の要求を使います。
  - `capabilities.old_ir_ghost` が `true` の場合、単曲の `/ranking` に `old_ir_ghosts: true` を追加し、旧IRの記録についてもゴーストの有無と配置seedを問い合わせます。全ルール取得の対応状況とは独立に判定し、コースには追加しません。
  - CN / HCNやBATTLEなどで `all_rules.applied` が `false` の場合は同じルールの記録だけを表示します。選曲・リザルト・CLIでは、名前の前にサーバーの `name_prefix`（`[N]`、`[O]`、`[N/s]`、`[O/s]`、`[s]` または空文字）を付けます。Webで非表示にした印は補いません。
  - リザルトのF1「IR ランキング」とCLIでは、対象本体（`all_rules.clients`）と各記録の本体・ルール（`record.client_kind`、`record.rule_mode`）を確認できます。
  - 選曲のキャッシュは全ルール取得の可否を保持するログイン単位で分けます。単曲ではSHA-256、MD5、採点対象のノーツ数、ルール、LN、BATTLEの条件が一致した場合だけ、取得中の要求と取得済みの結果を再利用します。MD5やノーツ数の有無が変わった場合も取り直します。
  - 選曲の表示、G-BATTLEの候補、プレイ目標、リザルトから選曲へ戻す順位やライバル情報も同じ条件で照合します。曲やオプションを変えた直後に、変更前の候補は使いません。
  - `/score` で全ルール取得を指定できないため、対応時と機能確認前は送信後に `/ranking` を取得します。取得条件の違う送信応答の順位や `previous_rank` は使いません。
  - 選曲の単曲・コースランキングで一時的な通信障害やサーバーエラーが続いた場合は、取得失敗から10秒以上経って再選択すると再取得します。HTTP 429・503でより長い待ち時間が指定された場合は最大300秒まで待ちます。カーソルを置いたままのときや、曲フォルダの通信禁止・非対応ルールの場合は再試行しません。
  - 単曲の全体ランキングとライバルの取得中にWebの集計条件が変わった場合、全体と条件が異なるライバル情報は使いません。上と同じ待ち時間が経ってから再選択すると、全体とライバルをまとめて取得し直します。
  - `capabilities.lr2_rule_submit` が `true` の場合だけ、[範囲内のLR2ルールのスコア](score-persistence.md#lr2ルールのスコア)を送ります。`capabilities.lr2_rule_ranking` は読むだけで、LR2のランキングはまだ照会しません。LR2ルールではランキングを照会しないため、使用中のルールがLR2の間は、送信処理とは別のタスクがログインしてcapabilityを確認します。認証エラーは認証情報が変わるまで再試行せず、それ以外の失敗は30秒から最長1時間まで間隔を倍にして再試行します（`Retry-After`が長ければそれに従います）。送信の直前に使うのもこのログインの値です。`/login`が429、または`Retry-After`付きの応答を返した場合は、接続先とアカウントごとの待機期限を事前確認、送信、ランキング取得で共有し、期限まではどれも`/login`を送りません（`Retry-After`の無い429は60秒）。期限前に送信の番が来たLR2のジョブは、同じ429を受けた場合と同じ扱いで期限まで延期します。設定画面やCLIから手動で行うログインは期限前でも送り、成功すると待機を解除します。失敗した場合は、今の期限と新しい期限の遅い方を残します。確認の前に終わったプレイは送りません。
  - LR2ルールの記録の本体は `bmz-lr2rule` で、`BMZ (LR2)` と表示します（`bmz-lr2` はLR2orajaルールのBMZです）。自己スコアの同期では、LR2ルールの行を取り込みません。
- プライマリIRがBMS-IRの場合、選曲の数字キー`7`または対応スキンのライバル選択から、登録済みの相手を1人選べます。選択中の相手のベストを比較とプレイ目標に使います。`NONE`では通常のランプを表示します。DXルールはライバル選択の対象外です。
- [G-BATTLE](controls.md#g-battle)では、単曲ランキングで `score_id` があり、`record.ghost_available` が `true` の行を決定したときだけ、`POST /api/bmz-player/v1/ghost` でゴーストを取得します。カーソル移動時や登録ライバルのベスト同期時には取得しません。
  - 旧IRの記録（`score_id` が `old-ir:` で始まる行）では、対応を確認したログインのまま、選んだ行を取得したときの `chart_sha256`、`rule_mode`、`ln_policy`、`double_option` を送ります。`chart_md5`、`all_rules`、`total_notes` も元の要求に含めた場合だけ送ります。異なるルールの記録を選んだ場合や `all_rules.applied` が `false` の場合も元の指定を使います。新IRの記録では認証情報と `score_id` だけを送ります。
  - `record.seed_replayable` が `true` で、形式と値を解釈できるseedだけを配置のプレビューと対戦に使います。従来の応答で利用可否がない場合もseedの形式と範囲を確認します。beatoraja形式ではSPは24 bit、DP・D-BATTLE・BATTLE ASは48 bitまで、LR2形式では0〜32766が有効です。
  - ランキングの`seed_scheme`はseedの読み方を示します。現在のランキングとゴーストの応答からはS-RANDOMの実際の配置方式を特定できません。LR2形式のseedでも、S-RANDOMにはBMZの既定方式を使います。入力リプレイや[MYBESTの配置記録](score-persistence.md#g-battleのゴースト)にある左右の配置方式は、これらの応答には含まれません。
  - 応答の`score_id`と判定列から求めたEXを選択した行と照合します。`beatoraja-judge-history`の判定配列・gzip圧縮したBase64url文字列と、`lr2-ghost-text`の圧縮文字列に対応します。応答は4 MiB、展開後の判定は200万件が上限です。
  - 有効なゴーストがあれば、seedがない場合や無効な場合もローカルのseedで配置して開始できます。`score_id`がない場合、`ghost: null`、不正な応答、通信失敗の場合は、有効なseedがあれば相手側をAUTOPLAYにし、なければエラーを表示します。
  - 読み込んだ相手譜面の採点数と判定列の件数（空POORを除く）が合わない場合や動的分岐がある場合も、ゴーストは使えません。有効なseedがあれば相手側をAUTOPLAYに切り替え、なければ読み込み時に対戦を中止します。
- 登録ライバルのベスト同期の`play_seed`は形式を判別できないため、ライバルの配置オプションとローカルのseedを使います。[本番応答の確認記録](../notes/2026/2026-11-17-bms-ir-lr2-seed-review.md)
- 選曲では、Kaleid解析情報が未記録の旧ライブラリでも、単曲・コースのランキングを取得できます。旧プレイのスコア送信には、プレイ時のKaleid解析情報が必要です。
- オートプレイ・リプレイ再生のResultで選曲キャッシュを使えない場合は、コース中間の単曲Resultを含め、実際に再生した譜面のKaleid解析情報でランキング取得可否を判定します。
- BMS / PMSはMD5、BMSONはBMS-IR互換のSHA hashで照合します。
- 単曲は旧IRの記録を検索できるよう、ファイルMD5が分かる場合に `chart_md5`（小文字32桁の16進）を `chart_sha256` と一緒に送ります。BMSONとCLIの `ir ranking` でも登録済みのMD5を使います。
- 全ルール取得時は採点対象のノーツ数が分かる場合に `total_notes` も送ります。
  - CLIと選曲では分岐のある譜面で省略します。
  - 選曲時のBATTLEは元譜面の2倍、BATTLE AS（BATTLEとAUTO SCRATCHの併用を含む）はスクラッチ・ホイールを除いた数が未確定のため省略します。G-BATTLEでは相手のノーツを含めません。
  - 読み込み完了後のDecide・Play・リザルトでは、分岐と配置を反映した自分の採点数を使います。通常プレイのAUTO SCRATCHなど、アシストが実際に効いたときは省略します。起動時の `--auto-scratch on` も、譜面を読み込んでからプレイ目標を決めます。
  - 7Kから6K・8Kへの変換を適用するときは、選曲時も読み込み後も省略します。配置できないノーツがBGMに移ることがあり、問い合わせる元の7K譜面と採点数が異なるためです。
- 送信の対象は、Beatoraja / LR2orajaのルール、実際のLN / CN / HCN、Off / Flip / Battle / Battle ASの、4 / 5 / 6 / 7 / 8 / 9 / 10 / 14 / 24 / 48Kです。BattleとBattle ASは別の区分、G-BATTLEは通常の区分を使います。4 / 6 / 8KもBMS-IRの正規のキーモードとして送ります。
- LR2ルールのスコアの `play_options` には、`freq_semitones`（整数の半音値）、`constant_used`（採点中にCONSTANTを一度でもONにしたか）、`g_battle`、`gauge_auto_shift`（`Off` / `Continue` / `HardToGroove` / `BestClear` / `SelectToUnder`）を加えます。seedは`seed_scheme: "lr2"`とLR2のseed（10進数の文字列）で、配置にseedがなければ両方を省きます。`seed`は送りません。`freq_semitones`が0でない、または`constant_used`が`true`の送信内容は、キュー登録時と送信直前の確認で拒否します。
- DX、full autoplay、リプレイ再生、プラクティス、実効アシスト、リプレイファイルの送受信、local backfillは対象外です。
- クリアは`Failed` / `Easy` / `Normal` / `Hard` / `ExHard` / `FullCombo` / `Perfect` / `Max`と、`gauge`が`AssistEasy`の`LightAssistEasy`を送ります。後者はASSIST EASYゲージ（GASの最終ゲージを含む）のクリアで、実効アシストのプレイはqueueに入りません。実効Assistのランプである`AssistEasy`は送りません。ランプを`Easy`などへ置き換えて送ることもしません。
- コース中の単曲のスコアには`course_stage=true`を付け、保存時と同じくNoPlay / FullCombo / Perfect / Maxへ丸めたランプを送ります。ゲージ枯渇や手動中断でNoPlayとなった曲も、送信するBP・CBと`UpdateScore`の比較値にはその曲の未処理ノーツを含めます。最後のコース / 段位のscoreは別のjobとして送ります。
- ローカルでの結合確認用のビルドだけは、`cargo build`の時に`BMZ_BMS_IR_BASE_URL`を指定すると、固定のendpointを差し替えられます。通常のビルドでは本番のURLに固定で、プロファイルの設定からgame tokenの送信先を変えることはできません。

### random seed

- 新しいプレイでは、beatorajaと同じサイド別の24 bitのseedを使います。SPはP1、DPは`P1 + P2 * 2^24`を、`play_options.seed` / `random_seed`に10進数の文字列で送ります。
- D-BATTLE / BATTLE ASのseedは、`rule.key_mode`が5K / 7K / 24KでもDPと同じ`P1 + P2 * 2^24`です。ランキング行やライバルのベストから配置を写すときは、`double_option`がBattle / Battle ASの行をこの形式で展開します。G-BATTLEはP1だけを使い、D-BATTLE同士のライバル複製は両サイドを使います。
- `seed_scheme=beatoraja_24bit_v1`と、BMSの`#RANDOM`の選択列（`bms_random_choices` / `bms_switch_choices`）を、別のmetadataとして送ります。
- LR2形式のseedを使ったG-BATTLEでは、自分側の鍵盤配置に一致するbeatoraja形式のseedを、読み込み時に求めてスコア保存とIR送信に使います。リプレイにはLR2の分岐用seedも保存します。以前のリプレイにある固定配置を24 bit seedで再現できない場合は、その配置を使い、送信時の配置seedを省略します。
- F-RANDOM / MF-RANDOMを含むオプションを送るかどうか、外部のIDへどう対応させるかは、共通の層では拒否せず、将来のprovider側の対応状況とユーザーの設定で決めます。

### ローカルでの動作確認

```bash
bun install
bun run db:migrate
bun run build
bun run cf:types
bun run dev                                   # http://localhost:3000
bmz-player ir login --email <EMAIL> --base-url http://localhost:3000
bmz-player ir status                          # key: bmz-dev / connection: OK を確認する
# 1曲プレイすると、リザルトで送信とリプレイの自動アップロードを行う
bmz-player ir ranking <SHA256> --ln-policy ForceLn
```

`ir ranking` はライブラリに登録済みの譜面なら元譜面のキー数、未登録なら7Kの主ルールを使います。
主ルールがLR2の場合は、IRのランキングを取得しません。

## 開発環境と実装の入口

Node.js / Bunを用意し、リポジトリrootから操作します。
コマンドの定義は[package.json](../package.json)、ディレクトリ対応とruntime設定は
[nuxt.config.ts](../nuxt.config.ts)を確認します。

- Node.jsはNuxt 4.6の要件（`^22.22.3`、`^24.15.0`、`>=26.0.0`のいずれか）を満たす版を使います。
  `bun run` / `bunx` は `nuxt`・`wrangler`・`vue-tsc` などをPATH上の `node` で起動し、`bun test` はBunで実行します。
- `typescript` は ^6 を明示しています。`vue-tsc` とtypescript-eslintがTypeScript 7にまだ対応していないためです。
- 依存を更新した後は、`node_modules` を消して `bun install --frozen-lockfile` で入れ直します。
  差分インストールでは、lockにない古い入れ子のパッケージが残り、Workerのbundleに入ることがあります。

### アプリ構成

| 場所 | 責務 |
|---|---|
| [bmz-ir-web/app](../bmz-ir-web/app/) | Nuxt UIです。pages、components、layouts、composables等 |
| [bmz-ir-web/server](../bmz-ir-web/server/) | Nitro API、middleware、services、repositories等 |
| [bmz-ir-web/shared](../bmz-ir-web/shared/) | app/server共通の型・schema・定数・純粋関数です。secretやDB queryは置かない |
| [bmz-ir-web/public](../bmz-ir-web/public/) | root URLから配信する静的ファイル |
| [Rust IR client](../crates/bmz-player/src/ir/) | client、credentials、device_key、sync、secret_store |
| [Rust IR CLI](../crates/bmz-player/src/ir_cmd.rs) | `bmz-player ir`の各サブコマンド |

Result / Selectの連携は`crates/bmz-player/src/screens/result_ir.rs` / `select_ir.rs`、
skin IDの解決は`crates/bmz-render/src/skin/`を確認します。
秘密情報の保存先はprofileの`[ir] credential_store = "File" | "Os"`で選びます。
APIの一覧は[API一覧](#api一覧)、ローカルでの操作例は[ローカルでの動作確認](#ローカルでの動作確認)を参照してください。

### ローカルの準備

```bash
# Install dependencies
bun install

# Apply local SQLite migrations
bun run db:migrate

# Build Cloudflare Worker output and web dependency notices
bun run build

# Generate Cloudflare Worker bindings/types
bun run cf:types
```

`bun run build`はNuxt buildとWeb依存ライセンス生成を実行します。
Worker設定が必要な`cf:types`はbuild後に実行します。
画面のLucideアイコンはインストール済みの `@iconify-json/lucide` をWorkerに同梱し、SSR中に配布元への取得待ちが発生しないようにします。
開発サーバーは`bun run dev`です。現行scriptは`TMPDIR=/tmp nuxt dev`を使うため、
実行環境のshellと一時ディレクトリがこの指定に対応していることを確認します。

### 本番Workerの配備

1. 公式IR以外で公開する場合は、ビルド前に `NUXT_PUBLIC_SITE_URL` を公開元のURLに設定します。canonicalと各言語のhreflangには既定で `https://bmz-player.hyrorre.workers.dev` を使います。
2. `bun run build` はSQLファイル名の一覧を `.output/server/ir-migrations.json` に記録します。`bun run deploy:check` は一覧と作業ツリー、ルートと生成済み設定のD1 binding `DB` のIDを照合し、本番の `d1_migrations` に全SQLファイル名があることを読み取り専用で確認します。一覧がない場合や異なる場合は再ビルドします。NuxtHubが生成した設定の `_hub_migrations` はこの手順の履歴には使いません。
3. 不足時は配備を止め、対象DB、バックアップと適用内容を確認し、承認後に `bun run db:migrate:remote` を実行します。migration用のコマンドではルートの `wrangler.jsonc` を明示します。特に `0026_deleted_score_tombstones.sql` はスコア送信・削除に必要です。
4. `bun run deploy` は配備直前にも同じ確認を行います。照合不能・未適用時は失敗し、migrationの自動適用は行いません。Wranglerのdeployを直接呼ぶとこの確認を通りません。

#### 段位・コースの移行0030

新Workerを事前にビルドし、**DB移行 → Worker更新 → 新クライアント配布**の順で進めます。

1. D1に[移行0030](../server/db/migrations/sqlite/0030_course_double_option.sql)を適用します。既存の履歴とベストは`off`になります。
2. 直後に0030対応のWorkerを配備し、切り替えを確認します。旧Workerのベスト更新SQLは変更後の一意インデックスに一致しません。復旧時も0030対応のWorkerを使います。
3. 新Workerへの切り替えを確認してから、段位の`double_option`を送るクライアントを配布します。先行配布済みの場合は、切り替え完了まで段位・コースの送信受付を停止します。

移行中に旧Workerが履歴だけを保存した場合、`off`の投稿は新Workerに同じ送信キー・同じ内容で再送するとベストを復旧できます。
旧WorkerはD-BATTLE・BATTLE ASも`off`として保存するため、該当する履歴に対して元のBATTLE区分で再送するとHTTP 409になります。別の送信キーで再投稿すると誤った履歴が残るため、対象の履歴とベストを個別に確認してください。

### DB / blob

- schemaの正は[bmz-ir-web/server/db/schema.ts](../bmz-ir-web/server/db/schema.ts)です。
  NuxtHub DB + Drizzle ORMを使います。
- migrationは[server/db/migrations/sqlite](../server/db/migrations/sqlite/)に集約します。
  schema変更時の生成は`bun run db:generate`、ローカル適用は`bun run db:migrate`です。
- Cloudflare向け設定はbuildが生成する`.output/server/wrangler.json`を使います。
  D1 bindingは`DB`、R2 bindingは`BLOB`です。配布先の定義は[wrangler.jsonc](../wrangler.jsonc)を確認します。
- `bmz-player` は Observability の取り込み量を抑えるため、Traces の記録率を 5% に設定します。
  Workers Logs と呼び出しログは全件記録する設定です。個別のリクエストに対応する Trace が残らない場合があります。
- replay blobは`hub:blob`経由で保存し、ローカルは`.data/blob`を使います。
  配布先のbinding・環境変数は設定と[.env.example](../.env.example)を確認します。
- `.env`、認証token、production dataはコミットしません。
  production / remoteへの破壊的書き込みは、対象と内容への明示的な承認後に実行します。

### 旧版で選ばれた同点の代表スコアを修復する

旧版で独立したクリアやBPなどを使って同点を比較した場合、新しい投稿だけでは過去の代表を訂正できません。
[`0027_repair_best_score_representatives.sql`](../server/db/migrations/sqlite/0027_repair_best_score_representatives.sql) は、同じプレイヤー・譜面・LN・DOUBLE・ルール・採点方式で、現在の代表と同じEXの採用済み履歴を再比較します。
代表自身のクリア、BP、CB、最大コンボを順に比べて上回る記録がある行だけを更新します。各指標の独立ベストと元の投稿履歴は保持します。全指標が同一なら現在の代表を維持します。

続く[`0028_resolve_best_score_ties.sql`](../server/db/migrations/sqlite/0028_resolve_best_score_ties.sql) は、同じ区分の採用済み履歴が複数ある場合に、日時とスコアIDまで含めて代表と各指標の参照先を再計算します。
5項目のベスト値が保存値と一致し、参照先が異なる行だけを更新します。代表に付随する入力機器・日時・検証状態なども更新されるため、移行時に同点内の表示順が変わる場合があります。元の投稿履歴と各ベスト値は変更しません。

1. ローカルでは `bun run db:migrate` で適用します。隔離したDBを使う場合は `bunx wrangler d1 migrations apply DB --config wrangler.jsonc --local --persist-to <検証用ディレクトリ>` を使います。
2. 本番は運用担当者が対象DB、復旧用バックアップ、未適用の移行一覧と実行時間を確認し、旧版からの書き込みを止めてから、承認を得た範囲で `bun run db:migrate:remote` を実行します。修正版に切り替えてから投稿を再開します。
3. 適用済み一覧で0027と0028を確認し、同点の履歴がある譜面で代表の `score_id` と `best_ex_score_id`、各項目の参照先が正しいプレイを指すことを照合します。再実行時に参照先が正しければ更新は発生しません。

旧版の0028が `too many columns in result set` で停止した場合は、対象DBの `d1_migrations` で0027が適用済み、0028が未適用であることを確認し、修正版で上の手順を再開します。0028が適用済みなら再適用は不要です。移行履歴を手動で変更する必要はありません。

### 検証

変更対象のファイルに対してPrettierを確認し、型検査と関連テストを実行します。

```bash
bunx vue-tsc --noEmit
bun run test:ir
```

`bun run test:ir` は一時ディレクトリのローカルD1にWranglerで全移行を適用し、移行履歴を照合します。libSQLのテストだけでは検出できないD1の列数制限もこの経路で確認します。
翻訳変更では`bun run test:i18n`も使います。Webのみの変更にRust全テストは原則不要です。

スコア送信の負荷は`bun run bench:ir:score-batch`で、単曲とバッチの要求数・D1の呼び出し・SQL文・処理時間を比べられます。
隔離したin-memory SQLiteを使い、外部へは送りません。件数は`BMZ_IR_BENCH_SIZES=100,1000`で変えられます。
結果の例は[作業記録](../notes/2026/2026-12-08-ir-batch-score-submission.md)を参照してください。
共通の作業・コミット規約は[AGENTS.md](../AGENTS.md)を参照します。
