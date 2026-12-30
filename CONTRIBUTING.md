# Contributing

Questions, corrections and new cases are welcome. Open an issue first if you plan a large change.

Coding, commit and git style follow the [`librustzcash` style guides](https://github.com/zcash/librustzcash/blob/main/CONTRIBUTING.md#styleguides). The rules below are specific to this project.

## Reporting a wrong result

If the suite misjudges your server or wallet, open an issue with:

- the server software and version
- the case ID, such as `tx.unknown`
- the output of `cargo run -- --json <server>`
- what you think the answer should be, and why

If you believe the server is right and the reference is wrong, say so. A difference is a question to settle, not proof of a bug.

## Adding a case

Cases live in `corpus/cases.json`. Each one needs:

- a stable `id` in the form `area.what-happens`. Do not rename or reuse published IDs.
- the request, with block heights relative to the tip where possible
- the expected status code, taken from the reference server's source or the protocol files

Explain in the pull request where the expected answer comes from.

Add a wallet rule only if you can link to the wallet code that reads the error.

## Testing safely

- Send only read-only requests to public servers, and keep the rate low.
- Run `--allow-send` cases, reorgs and heavy tests only on servers you control.

## Before opening a pull request

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Runner changes need a test in `tests/runner.rs`. Keep each commit to one change, with a short message that says why.

By contributing, you agree that your work is released under the MIT licence.
