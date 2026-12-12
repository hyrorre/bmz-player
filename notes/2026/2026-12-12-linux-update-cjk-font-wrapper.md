# Linux 更新画面の CJK フォント登録と Windows の警告

`install_egui_cjk_fonts` の呼び出し元は Linux の tar.gz 更新画面だけなので、関数も `target_os = "linux"` に限定した。BMZ メニューは引き続き各 OS で `runtime::install_cjk_fonts` を使う。

Windows で `cargo fmt --check`、`cargo check -p bmz-player --locked`、`cargo clippy -p bmz-player --all-targets --locked -- -D warnings` が成功した。`cargo test -p bmz-player --locked -- --test-threads=1` は3,917件成功、失敗0件、無視138件。Linux のビルドと更新画面の起動確認は未実施。
