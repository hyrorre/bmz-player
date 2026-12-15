# 譜面を直接開いたときのViewer起動

対象は main の `e9814a0cb` です。beatorajaの参照ソース `83574048` の
`MainLoader.java` では、譜面パスの位置引数と `-s` は通常プレイです。
編集中の譜面を通常プレイとして登録・記録する事故を避けるため、BMZの位置引数はViewerを既定にします。
通常プレイの指定には `--play` と `-s` を使います。

## 起動経路

- 譜面パスだけの起動は専用Viewerを開きます。エディタ連携の `-P` では従来の常駐IPCを使います。
- 選曲画面から開くViewerは、一時ライブラリを再生ワーカーと共有します。終了すると同じウィンドウの元の選曲に戻ります。
- 再生用のIRランキング更新はViewer中に抑止します。保存とIR送信は通常プレイの既存経路に従います。

起動オプションと移行手順は [CLI起動時オプション](../../docs/cli-overrides.md)、
ドロップと再生操作は [Viewer](../../docs/viewer.md) を参照してください。

## Windowsでの検証

- `cargo fmt --all --check`、`cargo check -p bmz-player --locked`、`cargo clippy -p bmz-player --all-targets --locked -- -D warnings`、`cargo build -p bmz-player --locked` が成功しました。
- `cargo test -p bmz-player --locked` のライブラリテストは4,098件成功しました。選曲からの譜面ドロップとリプレイドロップのWinit統合テストは個別に実行して成功しました。
- 実ウィンドウで、Windowsの日本語・空白・大文字拡張子を含む相対パス、書庫内譜面、`--play`、`-a`、`-p`、`.bmzreplay`の直接起動、`-P`と`-S`のIPCを確認しました。
- 隔離プロファイルとループバックIRで、Viewerからの要求が0件であることを確認しました。同じプロファイルで通常プレイするとスコアとリプレイを送信できました。
- 6言語のマニュアルの既存テスト9件が成功しました。GPT-6.3 AstraによるCLI、ライフサイクル、データと通信の再レビューを実施しました。

追加で実行した `queued_viewer_seek_survives_natural_end_but_yields_to_exit` は、
BGAが無いフレームで `bga_base.unwrap()` が失敗しました。変更前のmainのテストバイナリでも同じ箇所で再現しました。
エクスプローラーの手操作、実際の譜面エディタからの起動操作、macOSとLinuxでの実行は未確認です。
