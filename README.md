# lwp-conformance

Shared error cases for Zcash light wallet servers, and a runner that checks any server against them.

Servers mostly agree when a request succeeds. They differ when it fails, and wallets depend on those answers. This project records the failure cases as plain data ([`corpus/cases.json`](corpus/cases.json)) so any server project can test them in any language.

## Run it

```sh
cargo run -- lwd.zfnd.org:443
cargo run -- --plaintext 127.0.0.1:9067          # a local server
cargo run -- --plaintext --allow-send 127.0.0.1:9067
```

`--allow-send` adds the two `SendTransaction` cases. Use it only on a server you run. Everything else is read-only. `--json` prints the full recorded answers.

| Exit code | Meaning |
|---|---|
| 0 | Every case that ran matches |
| 1 | At least one case differs or breaks a wallet |
| 2 | A server or case could not be checked |

## Reading the results

| Result | Meaning |
|---|---|
| Match | Same status code as the reference, and readable by the wallets we model |
| Differs | The answer is not the same as the reference |
| BreaksWallet | A wallet's published source code would misread this answer |
| Inconclusive | The server was busy or timed out |

**A difference is not always a bug.** The reference is lightwalletd at the commit named in the corpus. The protocol files do not define most error codes, so some differences are choices for server and wallet developers to settle. Where they agree on something else, the corpus should change.

`BreaksWallet` comes from reading wallet source code, not from running the wallet. Each rule links to the code it models.

## Results, 29 December 2026

14 read-only cases per server. Full answers: [`results/2026-12-29-public-servers.json`](results/2026-12-29-public-servers.json).

| Server | Software | Match | Differs | Breaks wallet |
|---|---|---|---|---|
| zec.rocks | lightwalletd 0.7.0 | 14 | 0 | 0 |
| zec-node.cakewallet.com | lightwalletd 0.7.0 | 14 | 0 | 0 |
| lwd.zfnd.org | Zinder 1.0.0-beta.1 | 12 | 0 | 2 |
| testnet.lwd.zfnd.org | Zinder 1.0.0-beta.1 | 12 | 0 | 2 |
| na.fastz.cash, eu.fastz.cash | ztreamer 0.4.5 | 8 | 4 | 2 |
| lightwalletd.mainnet.cipherscan.app | ztreamer 0.4.4 | 8 | 4 | 2 |
| shield.fastz.cash | ztreamer 0.4.5 | 10 | 4 | 0 |

- **Unknown transaction:** all servers return `NOT_FOUND`, but Zinder and three ztreamer servers use text that the Swift SDK's Tor path does not recognise.
- **No block given:** ztreamer returns block 0. lightwalletd and Zinder return `INVALID_ARGUMENT`. Height 0 and "no height" look the same on the wire, so this needs an agreed answer.
- **Tree state above the tip:** ztreamer returns `OUT_OF_RANGE`; lightwalletd and Zinder return `INVALID_ARGUMENT`.
- **Mempool exclude suffix over 32 bytes:** ztreamer accepts it; the others reject it.

## Not covered yet

- Zaino (no public server tested)
- `SendTransaction` refusals on a real server; those two cases have only run against the test server
- Reorgs, mempool stream endings, activation heights and NU9 formats

## Licence

MIT. The files in `proto/` come from [zcash/lightwallet-protocol](https://github.com/zcash/lightwallet-protocol) under their own MIT licence.
