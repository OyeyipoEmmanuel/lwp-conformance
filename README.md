# lwp-conformance

Shared error cases for Zcash light wallet servers, and a runner that checks any server against them.

Servers mostly agree when a request succeeds. They differ when it fails, and wallets depend on those answers. This project records the failure cases as plain data ([`corpus/cases.json`](corpus/cases.json)) so any server project can test them in any language.

## Run it

```sh
cargo run -- lwd.zfnd.org:443
cargo run -- --plaintext 127.0.0.1:9067          # a local server
cargo run -- --plaintext --allow-send 127.0.0.1:9067
```

`--allow-send` adds the eight cases that send transactions. Use it only on a server you run. Everything else is read-only. `--json` prints the full recorded answers.

| Exit code | Meaning |
|---|---|
| 0 | Every case that ran matches |
| 1 | At least one case differs or breaks a wallet |
| 2 | A server or case could not be checked |

## Local test network

```sh
localnet/run.sh
```

This starts a private network in Docker and runs all 23 cases against lightwalletd, Zinder, ztreamer and Zaino. It takes about a minute once the images are downloaded. Stop it with `docker compose -f localnet/compose.yaml down`.

Zebra provides the chain, with every upgrade up to NU8 active. Zaino 0.10.2 [cannot read blocks from NU7 onward](https://github.com/zingolabs/zaino/issues/1731), so it gets its own chain that stops at NU6.3.

## Reading the results

| Result | Meaning |
|---|---|
| Match | Same status code as the reference, and readable by the wallets we model |
| Differs | The answer is not the same as the reference |
| BreaksWallet | A wallet's published source code would misread this answer |
| Inconclusive | The server was busy or timed out, or refused a transaction for a reason the case is not about |

**A difference is not always a bug.** The reference is lightwalletd at the commit named in the corpus. The protocol files do not define most error codes, so some differences are choices for server and wallet developers to settle. Where they agree on something else, the corpus should change.

`BreaksWallet` comes from reading wallet source code. The suite does not run the wallet. Each rule links to the code it models.

## Add a wallet rule

A rule describes how one wallet reads an error. Add it to `wallet_rules` in [`corpus/cases.json`](corpus/cases.json), then list its `id` under `wallet_rules` in each case it applies to.

| Field | Meaning |
|---|---|
| `id`, `client`, `source` | A name for the rule, the wallet or library, and a link to the code |
| `reads`, `if_not_met` | What the code looks for, and what the user loses without it |
| `message_contains_any` | The error text must contain at least one of these |
| `ignore_case` | Ignore upper and lower case in that search |
| `needs_min_items` | The wallet needs the case's `min_items` stream items |

For a refused transaction, the error text is `SendResponse.errorMessage` when `errorCode` is not 0, or the gRPC status message when the call fails. A rule therefore gives the same answer whichever field a server uses. Using the wrong field is still reported as a difference.

## Local results, 31 December 2026

All 23 cases, on released versions with a Zebra 8.0.1 node. Full answers: [`results/2026-12-31-local-network.json`](results/2026-12-31-local-network.json).

| Software | Match | Differs | Breaks wallet | Inconclusive |
|---|---|---|---|---|
| lightwalletd 0.7.0 | 23 | 0 | 0 | 0 |
| Zinder 1.0.0-beta.4 | 21 | 1 | 1 | 0 |
| ztreamer 0.4.7 | 17 | 5 | 1 | 0 |
| Zaino 0.10.2 | 7 | 15 | 0 | 1 |

- **Refused transactions:** lightwalletd, Zinder and ztreamer pass on the node's reason in `SendResponse`. Zaino returns the gRPC status `INTERNAL` instead, with the reason inside the text.
- **Sending the same transaction twice:** the second refusal contains "already" on all four servers, but Zaino's is again an `INTERNAL` status. Some wallets treat "already" as success. Zkignal suggested this case.
- **One extra byte after a transaction:** ztreamer drops it and sends the rest, so the node checks the transaction. The others report a malformed transaction.
- **Unknown transaction:** Zinder and ztreamer have fixed the text that the Swift SDK's Tor path could not recognise. Zaino returns `INTERNAL`, [reported by We3bh](https://github.com/zingolabs/zaino/issues/1751).
- **Error codes:** for a transaction that breaks a consensus rule, Zebra returns `-25` the first time and `-1` if it is sent again before the next block. The suite does not check those codes.
- **Corrections:** Anirudh-712 found that two cases did not test what they claimed. `send.expired` was refused for its branch ID on Zaino's chain, and `send.trailing-byte` became a repeat of another case on ztreamer. A full check then found that `taddr.no-range` sent a Mainnet address to test networks. All three are fixed, no result changed, and the suite now checks the reason for a refusal.
- **Inconclusive:** Zaino's chain still allows version 4 transactions, so the old-version case does not apply there. Its node keeps looking for the missing input until the request times out.

## Public server results, 31 December 2026

15 read-only cases per server. Full answers: [`results/2026-12-31-public-servers.json`](results/2026-12-31-public-servers.json).

| Server | Software | Match | Differs | Breaks wallet |
|---|---|---|---|---|
| zec.rocks | lightwalletd 0.7.0 | 15 | 0 | 0 |
| zec-node.cakewallet.com | lightwalletd 0.7.0 | 15 | 0 | 0 |
| lwd.zfnd.org | Zinder 1.0.0-beta.4 | 14 | 0 | 1 |
| testnet.lwd.zfnd.org | Zinder 1.0.0-beta.4 | 14 | 0 | 1 |
| na.fastz.cash, eu.fastz.cash | ztreamer 0.4.5 | 8 | 4 | 3 |
| lightwalletd.mainnet.cipherscan.app | ztreamer 0.4.4 | 8 | 4 | 3 |
| shield.fastz.cash | ztreamer 0.4.5 | 10 | 4 | 1 |

- **Block range that crosses the tip:** lightwalletd sends the blocks it has, then returns `OUT_OF_RANGE`. Zinder and ztreamer refuse the whole request. The Swift SDK's `SDKSynchronizer` makes this request near the tip, so its sync cannot finish on those servers. Its newer `SlipstreamSynchronizer` does not use this code. Zkignal [found this on an iPhone](https://github.com/OyeyipoEmmanuel/lwp-conformance/issues/1), traced it to the SDK, [fixed it in their copy](https://github.com/Zkignal/zignal/blob/main/vendor/zcash-swift-wallet-sdk/ZIGNAL-PATCHES.md) and suggested the case. The SDK bug is [reported here](https://github.com/zodl-inc/zodl-swift-wallet-sdk/issues/132).
- **Unknown transaction:** all servers return `NOT_FOUND`, but three ztreamer servers use text that the Swift SDK's Tor path does not recognise. Zinder's servers did too [on 30 December](results/2026-12-30-public-servers.json), before they moved to beta.4.
- **No block given:** ztreamer returns block 0. lightwalletd and Zinder return `INVALID_ARGUMENT`. Height 0 and "no height" look the same on the wire, so this needs an agreed answer.
- **Tree state above the tip:** ztreamer returns `OUT_OF_RANGE`; lightwalletd and Zinder return `INVALID_ARGUMENT`.
- **Mempool exclude suffix over 32 bytes:** ztreamer accepts it; the others reject it.

## Not covered yet

- Zaino on NU7 and later
- Refusals from a Zakura node; the local network uses Zebra
- Reorgs, mempool stream endings, activation heights and NU9 formats

## Licence

MIT. The files in `proto/` come from [zcash/lightwallet-protocol](https://github.com/zcash/lightwallet-protocol) under their own MIT licence.
