# Bokutachiの登録確認と順位の再取得

リザルトでは受付済みのジョブを監視するだけだったため、常駐同期が選曲まで停止していると登録結果の確認が進みませんでした。
今回分のジョブをリザルトから処理し、保存済みの受付IDを確認した時点で受付状態を表示します。
既存のジョブ取得と再試行時刻を使用します。開始済みの送信・確認は完了まで進め、画面を閉じた後の続きは常駐同期が処理します。

BokutachiがPrimaryの場合は登録成功の通知を受けて順位を更新します。
取得失敗時は表示済みの順位を維持し、2・4・8秒の間隔で再試行します。サーバーが指定した待ち時間も尊重します。

表示と操作の詳細は[Bokutachiの受付と登録完了](https://github.com/hyrorre/bmz-player/blob/ab651e8846fa614d36a22fb63fdc9ec8f97d167d/docs/bokutachi.md#受付と登録完了)を参照してください。

Windowsで `cargo fmt --check`、`cargo check -p bmz-player --locked`、
`cargo clippy -p bmz-player --all-targets --locked -- -D warnings` を確認しました。
テストの実行と実サービス・画面での動作確認は未実施です。
