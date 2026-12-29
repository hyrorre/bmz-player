# Starlight 難易度表の追加と旧設定の移行

[初期表の版管理](2026-11-30-difficulty-table-default-revisions.md)を使い、Starlight を版 3 としました。
版 1 で Solar を削除した設定に初期表を表示順のまま追加すると、Starlight の後ろに版 2 の表が並びます。
そこで更新時は版 2 の追加分を先に反映してから、Starlight を Solar の直後に挿入します。
Solar がない場合は、この時点で一覧の末尾に追加します。

## Linux での確認

- `BMZ_DATA_DIR` を一時ディレクトリに向け、`songs add` で設定の読み込みと保存を確認しました。
  新規設定の 28 件は [BMZ IR の定義](../../bmz-ir-web/server/constants/difficulty_tables.ts)と URL・順序が一致しました。
  Solar の削除・無効化、Starlight の先行登録・削除、版番号のない設定などを含めて 14 ケースを確認しました。
- ビルドした Worker を Miniflare で動かし、一時 D1 に全 28 表を定期同期しました。
  外部の表には模擬データ、LN 表には同梱データを使いました。一覧と譜面のラベルは Solar、Starlight、Supernova の順で、
  `difficulty_table=starlight` とレベルを指定して譜面を絞り込めました。
- 配信元への接続制限のため、Starlight の実データの取得は未確認です。

現在の仕様は[難易度表の設定](../../docs/settings.md#難易度表)と[BMZ IR の難易度表](../../docs/ir.md#日次成果と難易度表)を参照してください。
