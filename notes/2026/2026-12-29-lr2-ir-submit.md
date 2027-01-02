# LR2ルールのスコアをBMS-IRに送る

[#8](https://github.com/hyrorre/bmz-player/issues/8) で合意した範囲を実装しました。条件の一覧は[score-persistence.md](../../docs/score-persistence.md#lr2ルールのスコア)、送信形式は[ir.md](../../docs/ir.md#bms-ir)にあります。サーバーが`lr2_rule_submit`を返すまで、動作は変わりません。

## OpenLR2の該当箇所

v261101の次の処理に合わせました。

- 保存する条件（処理ノーツとGOOD以上が必要）: `Main.cpp` 1733-1751行
- 全コンボは閉店やゲージより優先してFULL COMBO: `LR2_statplay.cpp` `CheckClear`（163-192行）

## 決めたこと

1. CONSTANTを一度でも使ったLR2のプレイはLight Assistにします。BPMが固定の譜面でも同じです。
2. GOOD以上が無いか処理ノーツが0の単曲は、保存も送信もしません。コースの各曲は今までどおりです。
3. 閉店した全コンボは、ローカルのランプもFULL COMBOにします。コースの失敗は閉店で判定します。
4. 配置は、記録したLR2のseedからOpenLR2の手順で作るものと同じ場合だけ送ります。
5. 相手の配置をコピーしたG-BATTLEも、4を満たせば送ります。
6. SPで2P側のオプションがNORMAL以外でも、1Pの配置が変わらなければ送ります（送信値は`normal`）。OpenLR2は1Pの配置表を2Pより先に引くためです。1PがS-RANDOMで2PがRANDOMの場合だけ送りません。
7. capabilityを確認できるまでは何も積みません。送信の直前に確かめるのも、そのログインで受け取った値です。過去の履歴は、CONSTANTを使ったかが残っていないので送りません。

## 確認

送信値を無改変のOpenLR2 v261101と11,882件比べ、原因の分からない差は0件でした。内訳は[legacy-openlr2-parity.md](../../docs/legacy-openlr2-parity.md#irの送信値の比較)にあります。サーバーとの通信は、模擬サーバーを使うテストだけで確かめています。

## 後続

- EX-HARD / ASSIST EASYのプレイ時の正規化
- R-RANDOM / F-RANDOM / MF-RANDOMのseed
- FREQ、段位ゲージとコース、9鍵、DP FLIP、D-BATTLE、10 / 14鍵のG-BATTLE
- LR2のランキング照会、rival-scores、`me/scores`の取り込み
- SPで2P側にノーツがある譜面、1P S-RANDOMで2P RANDOMのプレイ（#318）
