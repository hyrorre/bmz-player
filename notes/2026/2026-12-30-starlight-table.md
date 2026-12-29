# Starlight 難易度表の追加と旧設定の移行

[初期表の版管理](2026-11-30-difficulty-table-default-revisions.md)を使い、Starlightを版3としました。
新規設定とBMZ IRではSupernovaをSolarの前に移し、Solarの直後にStarlightを追加しました。
保存済みの設定では、Starlightが未登録でSolarとSupernovaが隣り合う場合にだけ、この2表を同じ順にそろえます。
離れている場合はStella、Satellite、Supernova、Solarのうち最後にある表の直後に挿入し、既存の表は移動しません。
Starlightが登録済みの場合も版3を記録し、以後の削除や並べ替えを維持します。

版1で4表すべてを削除した設定に初期表を表示順のまま追加すると、Starlightの後ろに版2の表が並びます。
そこで更新時は版2の追加分を先に反映し、この場合もStarlightが末尾に来るようにしました。

## Linux での確認

- `BMZ_DATA_DIR`を一時ディレクトリに向け、CLIで30ケースを確認しました。
  新規設定と更新前の初期設定（27表）からの移行で、全28表のURLと順序が[BMZ IRの定義](../../bmz-ir-web/server/constants/difficulty_tables.ts)と一致しました。
  SolarとSupernovaが離れている場合、無効な表、Starlightの先行登録、移行後の削除や並べ替えも検証しました。
  移行前後で`library.db`に保存済みの4表と収録譜面の行が変わらないことを確認しました。
- ビルドしたWorkerをMiniflareで動かし、一時D1に全28表を定期同期しました。
  外部の表には模擬データ、LN表には同梱データを使いました。
  一覧と譜面のラベルはStella、Satellite、Supernova、Solar、Starlightの順で、
  `difficulty_table=starlight`とレベルを指定して譜面を絞り込めました。
- 更新前の定義で同期したローカルDBを使い、再同期後も既存4表のIDとURLが変わらないことを確認しました。
  Solarの取得に失敗した場合は、前回の同期世代、表示優先度、譜面のラベルが残りました。
- 配信元への接続制限のため、Starlightの実データの取得は未確認です。

現在の仕様は[難易度表の設定](../../docs/settings.md#難易度表)と[BMZ IRの難易度表](../../docs/ir.md#日次成果と難易度表)を参照してください。
