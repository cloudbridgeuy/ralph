# Release Process

User manual: [docs/guide/release-process.md](../guide/release-process.md).

## What CI does

`.github/workflows/release.yml` runs on every pushed `v*` tag.

All workflows pin Linux runners to `ubuntu-26.04` instead of `ubuntu-latest`, so GitHub image moves never change CI without an explicit bump.

1. Fails unless the tagged commit is on `main` and the tag equals `v` plus the workspace version.
2. Fails unless `CHANGELOG.md` has a non-empty `## vX.Y.Z` section. That section is the release body.
3. Builds `ralph` with `--release --locked` for `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu`. No musl targets are published.
4. Packages `ralph-vX.Y.Z-<target>.tar.gz` with a `.sha256` file. See [Asset contract](#asset-contract).
5. Creates the GitHub Release with `--notes-file` and attaches all assets. The notes file is not an asset.

Linux binaries are built on `ubuntu-26.04` and link glibc dynamically. They need that release's glibc or newer; older distributions may fail to start them.

## Asset contract

`ralph upgrade` depends on the asset layout that the `Package` step of `release.yml` writes. Change both together: the workflow and `crates/core/src/upgrade.rs` (`pick_download`, `verify_checksum`, `extract_binary`, `target_triple`).

- Archive: `ralph-vX.Y.Z-<target>.tar.gz`, where the tag is `v` plus the workspace version.
- The archive holds one regular file, `ralph`, at its root.
- Checksum: `ralph-vX.Y.Z-<target>.tar.gz.sha256`, one `shasum -a 256` line: `<64 hex>  <archive name>`.
- Targets: `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`.

v0.2.0 has only the two macOS targets. Linux assets start with the first release after it.
