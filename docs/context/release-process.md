# Release Process

Spec: [docs/contributing/release-process.md](../contributing/release-process.md).

## What CI does

All workflows pin Linux runners to `ubuntu-26.04` instead of `ubuntu-latest`, so GitHub image moves never change CI without an explicit bump.

Linux binaries are built on `ubuntu-26.04` and link glibc dynamically. They need that release's glibc or newer; older distributions may fail to start them.

## Asset contract

`ralph upgrade` depends on the asset layout that the `Package` step of `release.yml` writes. Change both together: the workflow and `crates/core/src/upgrade.rs` (`pick_download`, `verify_checksum`, `extract_binary`, `target_triple`).

- Archive: `ralph-vX.Y.Z-<target>.tar.gz`, where the tag is `v` plus the workspace version.
- The archive holds one regular file, `ralph`, at its root.
- Checksum: `ralph-vX.Y.Z-<target>.tar.gz.sha256`, one `shasum -a 256` line: `<64 hex>  <archive name>`.
- Targets: `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`.

v0.2.0 has only the two macOS targets. Linux assets start with the first release after it.
