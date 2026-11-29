# 宣言形式の詳細パネル

`type: 5` のスキンはルートの `bmzDetailMenu` で詳細オプションを定義できます。
`destination` 配列にメニューと同じ `id` を持つマーカーを一つ置きます。
本体はスキン読み込み時にその位置へレイヤーを展開します。

## 枠と項目

- `slots` は可視枠数（1〜32）、`center` は 0 始まりの選択枠です。
  `step: [dx, dy]` は枠 0 から次の枠への移動量です。座標は通常の destination と同じ左下原点です。
  本体がスクロール用の補助枠を両端に置きます。
  項目数が枠数以下なら、選択枠を含む連続した範囲に項目を一つずつ置き、残りを空欄にします。
- `order` に先頭へ並べる安定した項目 ID を指定します。重複は最初の指定を採用し、未知の ID は読み飛ばします。
  未指定の項目と本体に追加された項目は標準順で末尾に並びます。
  カーソル移動、値変更、説明と位置表示は同じ一覧を参照します。スキンの切り替え時は選択中の項目 ID を維持します。
  矢印操作は左右で項目、上下で値を変える既存の割り当てを使います。
- `rows` は枠 0 の座標で記述する共通レイヤーの配列です。
  `choices: true` のレイヤーは、`choicePositions` の各 `[dx, dy]` へ候補を一つずつ展開します。
  `choicePositions` は最大 32 要素です。背景、選択中の装飾、文字をそれぞれレイヤーにすると、
  全候補の背景を描き終えてから装飾と文字を描けます。
- `items: [{id, replace}]` は項目別の差し替えです。`replace` は共通レイヤーの `key` をキーにし、
  その描画位置に入るレイヤーを指定します。
- `background` は全枠の前に、`footer` は全枠の後に描画します。どちらも画面座標で指定でき、
  論理的な選択項目のデータを参照します。`choices` と `action` は行で使います。

## レイヤー

`transition: {dx:-1920, time:300, acc:2}` のように、静止位置から画面外への変位 `dx` / `dy` と
所要時間 `time`（1〜300ms）を設定できます。省略した変位と加減速 `acc` は 0 です。
`acc` は 0 が等速、1 が加速、2 が減速、3 が終端での切り替えです。
各レイヤーの `destination` には静止位置を表すキーフレームを一つ指定します。
本体が登場・退場を生成し、クリック領域も登場に合わせて動かします。`action` 付きのレイヤーは登場時だけ生成します。

個別にアニメーションさせるレイヤーは、従来どおり `open` と任意の `close` に通常の destination を指定します。
本体は timer 22 と 32 を適用します。暗幕のように位置を変えずフェードさせる場合に使えます。
`background`・`footer` のレイヤーは `always: true` とタイマーを持たない `destination` を指定すると、
メニューの描画中に登場・退場の変位を受けずに表示されます。

スキン設定に合うキーフレームがないレイヤーは読み飛ばし、有効な行を表示します。
操作を持つレイヤーも `close` で描画できます。別のパネルへ切り替えた場合も、退出中のレイヤーは
クリック、スライダー操作、検索欄への入力を受け取りません。
退出時は最大 300ms、閉じた瞬間のスナップショットを使います。`raise` は選択枠を通過する際に適用する
Y 方向の持ち上げ量です。`overscanStart` は補助枠が現れる開き側の時刻（ms）で、0 が既定です。
0 より大きい場合は、スキン設定に合う条件付きフレームを含め、その時点までに指定したフレームの確定位置を使います。
`time` を省略したフレームは、通常枠と同様に直前の時刻を引き継ぎます。
`overscanClose` で退出にも補助枠を描画できます。

選択譜面の STAGEFILE・BACKBMP・BANNER は、画像の `src` に `100`・`101`・`102` を指定するか、
destination の `id` に `-100`・`-101`・`-102` を指定して参照できます。
譜面画像と代替の静的素材がどちらもなければ、その画像は表示されません。

`bind` で同じ ID の画像セット・文字・数値定義にデータを渡します。
文字を束縛すると、元の固定文字列・式・判定表示に代えて束縛先の値を表示します。

| 受け取り先 | フィールド |
|---|---|
| 文字 | `label`、`valueLabel`、`caption`（英語のカテゴリ表記）、`categoryLabel`（翻訳された表記）、`status`、`description`、`reason`、`auxiliary`、`choiceLabel`、`title`、`scopeLabel`、`guide`、`position` |
| 数値・画像セット・`numberRef` を指定した文字 | `itemId`、`category`、`value`、`scope`、`choiceCount`、`valueIndex`、`min`、`max`、`step`、`choiceValue` |

`when` と `unless` に `present`、`selected`（表示窓の選択枠）、`editable`、`effective`、
`outsideChoices`、`numeric`、`canDecrease`、`canIncrease`、`choicePresent`、`choiceSelected`、
`choiceEditable` を配列で指定できます。`categories` は表示するカテゴリ ID の配列です。
固定のカテゴリ ID・項目 ID は [v1 の表](skin.md#bmz-select-detail-options-v1) にあります。

`action` は `select`、`choose`（候補レイヤー）、`decrease`、`increase` です。
操作の対象は画面に提示した項目を基準に解決し、共通の設定更新・保存処理に渡します。
登場とスクロールによる変位、選択枠の持ち上げ、文字の揃え位置、destination のクリップをヒット判定にも適用します。
数値項目は `numeric` と `valueLabel` を使って表示できます。

## Lua と JSON の例

4 枠の左端を選択枠にし、項目 201 と 104 を先頭に置きます。`main` はスキン内のフォント ID です。

```json
{
  "type": 5,
  "text": [{"id":"detail-name", "font":"main", "size":20}],
  "destination": [{"id":"detail-menu", "bmzDetailMenuOnly":true}],
  "bmzDetailMenu": {
    "id":"detail-menu", "slots":4, "center":0, "step":[240,0], "order":[201,104],
    "transition":{"dx":-1920, "time":300, "acc":2},
    "rows": [{
      "bind":"label", "action":"select",
      "destination":{"id":"detail-name", "dst":[{"x":20,"y":160,"w":220,"h":30}]}
    }]
  }
}
```

```lua
table.insert(skin.text, {id = "detail-name", font = "main", size = 20})
table.insert(skin.destination, {id = "detail-menu", bmzDetailMenuOnly = true})
skin.bmzDetailMenu = {
    id = "detail-menu", slots = 4, center = 0, step = {240, 0}, order = {201, 104},
    transition = {dx = -1920, time = 300, acc = 2},
    rows = {{
        bind = "label", action = "select",
        destination = {id = "detail-name", dst = {{x = 20, y = 160, w = 220, h = 30}}},
    }},
}
```

## 既存スキンとの互換性

Lua の `bmz.get_option("bmz_detail_menu", "0") == "1"` で対応本体を、
`bmz.get_option("bmz_detail_options", "0") == "1"` で実験設定の有効化を確認できます。
共通の開閉テンプレート、`background`、`always` の対応は
`bmz.get_option("bmz_detail_menu_templates", "0") == "1"` で確認できます。
`bmzLegacyAssist: true` を付けた旧 Assist の destination は新メニューの展開に成功した場合に除きます。
実験設定 OFF、定義が不正な場合、選択中のスキン設定で登場する行がない場合、中身のない画像セット、
参照先のオブジェクトや表示に必要な画像の読み込み失敗では
`bmzDetailMenuOnly: true` の destination を除き、旧 Assist を使います。
`bmzDetailMenu` の解析や展開に失敗すると、選曲画面に旧 Assist へ戻ったことと原因を通知します。
BMZメニューのデバッグ表示では、`using legacy Assist panel` の警告でスキンのパスと、
原因になったフィールドやレイヤーを確認できます。
`imageset` 内の `-1` は、同じ ID の画像定義があればその画像を参照します。未定義の `-1` は空欄です。
同じ ID の画像が複数ある場合は、通常の描画と同じく最後の定義を使います。
ルートに新旧両方の宣言がある場合は新定義を優先します。
mz-select と Luxez-Flat では、v2 パーツが読み込めれば、列挙順に関わらず v1 パーツをマージしません。
v2 パーツが提供されない場合は、利用できる v1 パーツをマージします。
旧 ref/event の行番号は同じ順序の一覧を 7 可視枠・中央 3 で参照します。
