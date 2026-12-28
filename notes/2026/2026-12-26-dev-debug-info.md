# 開発ビルドのdebuginfo縮小

開発・テスト用profileのdebuginfoを減らし、ビルドとテストバイナリ生成の時間を短縮する。
基準commitは`7f5294340`。

- 実施日: 2026-12-26
- 環境: Windows 11、Core i5-12490F（6コア12スレッド）、メモリ16GB、stable MSVC（rustc 1.101.0）
- 条件: 個人のCargo設定で`sccache`と`rust-lld`を使用。計測は各1回で、別worktreeの作業と同時に動いていた時間帯を含む。

## 変更

- `[profile.dev] debug = "line-tables-only"`: workspace crateの行情報を残し、変数・型のdebuginfoを省く。
- `[profile.dev.package."*"] debug = false`: workspace外の依存crateのdebuginfoを省く。`opt-level = 1`は維持する。

設定の意図と一時的な上書き方法は[開発環境](../../docs/development.md)にも記載する。

## 計測

`crates/bmz-player/src/lib.rs`をtouchしてからの差分ビルド。変更前後で同じ`target`を使い、
変更後はprofile変更で依存crateを作り直した状態から計測した。

| 項目 | 変更前 | 変更後 |
|---|---:|---:|
| `cargo build -p bmz-player` 合計 | 45.65秒 | 18.61秒 |
| build script実行 | 1.75秒 | 1.44秒 |
| bmz-player lib | 26.04秒 | 11.57秒 |
| bmz-player bin | 16.12秒 | 4.15秒 |
| `cargo test -p bmz-player --lib --no-run` 合計 | 53.63秒 | 33.15秒 |
| test対象のbmz-player lib | 50.24秒 | 28.51秒 |

`cargo test -p bmz-player --lib --no-run`でテスト対象を新規にビルドした時間は、
変更前が216.45秒（コマンド全体219.56秒）、変更後が151.94秒（コマンド全体153.50秒）。
変更後にtouchしてからの`cargo check -p bmz-player`は9.61秒。

PDBの大きさは次のとおり。

- `bmz_player.pdb`: 932,159,488バイトから286,838,784バイト
- テストバイナリのPDB: 1,186,553,856バイトから418,148,352バイト

変更前後でbuild scriptが再実行される条件は変えていない。変更前の計測ではbuild scriptが
1.75秒から1.88秒、binのコンパイルが16.12秒から28.42秒とばらついた。単発の計測であり、
CPU負荷やファイルキャッシュの影響は分離していない。

### `debug = 0`との比較

`CARGO_PROFILE_DEV_DEBUG=0`を指定し、依存crateを`debug = false`のままworkspace crateだけ0にした場合も計測した。

| 項目 | `line-tables-only` | `debug = 0` |
|---|---:|---:|
| テスト対象の新規ビルド（unit） | 151.94秒 | 109.51秒 |
| `cargo test --lib --no-run` 合計 | 153.50秒 | 144.27秒 |
| touch後のtest対象 | 28.51秒 | 24.04秒 |
| touch後の`cargo build`合計 | 18.61秒 | 17.46秒 |
| touch後のbmz-player lib | 11.57秒 | 11.52秒 |
| touch後のbmz-player bin | 4.15秒 | 3.60秒 |

初回のテストビルドは`debug = 0`の方が速いが、日常の差分ビルドでは差が小さい。
backtraceの行番号を残すため、既定は`line-tables-only`にする。

## 判断と未確認

panic時のbacktraceで行番号を残すため、`debug = "line-tables-only"`を採用した。
完全なdebuginfoが必要なときは`CARGO_PROFILE_DEV_DEBUG=2`で上書きする。

- macOS / Linuxでのビルド時間は未計測。profile設定はOSに依存しない。
- 実行時のテスト時間は計測していない。debuginfoだけの変更で、`opt-level`は変えていない。
