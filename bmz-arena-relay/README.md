# bmz-arena-relay

対戦（アリーナ）の中継です。Cloudflare Worker と、部屋ごとの Durable Object で動きます。
仕様は [docs/arena.md](../docs/arena.md#中継bmz-arena-relay) を参照してください。

**第3段階（BMZ IR の認証と入室券）まで配備しないでください。** 入室券を検証しないため、
`package.json` に配備用の script は置いていません。
**トンネル（cloudflared、ngrok など）やリバースプロキシで外に出さないでください。** `Host` を
`localhost` に書き換える手段を使うと、公開を防ぐ検査が効きません。また `wrangler dev` は、要求の
`MF-Original-URL` ヘッダーで中継が見る `Host` を置き換えます。このヘッダーは中継のコードに届かない
ので、`Host` を書き換えないトンネルでも、外から検査を通り抜けられます。

リポジトリの root で実行します。

```sh
bun run relay:dev    # http://127.0.0.1:8787 で起動する（open-local）
bun run test:relay
bun run relay:types  # 型検査の前に一度。worker-configuration.d.ts を生成する
bunx tsc -p bmz-arena-relay --noEmit
```

起動した wrangler に WebSocket でつなぐ通しテストは、指定したときだけ実行します（テストが
`wrangler dev` を起動して止めます）。

```sh
ARENA_RELAY_E2E=1 bun test bmz-arena-relay/tests/e2e.test.ts
```
