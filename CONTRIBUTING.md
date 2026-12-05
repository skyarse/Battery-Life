# Contributing

## Local build (Fedora)

Building from source requires Rust (edition 2024), a linker, `pkgconf-pkg-config`, `fontconfig-devel`, and `dbus-daemon` for D-Bus integration tests.

```sh
cargo test --locked
cargo run --locked -- --diagnose
cargo run --locked
```

## Release workflow

1. Implement and validate changes on `dev` and update the English release notes in `docs/releases/next.md` under **Added**, **Changed**, **Fixed**, and **Removed**.
2. Merge `dev` into `main` with a merge commit (`git merge --no-ff dev`).
3. GitHub Actions automatically bumps the patch version from the latest stable tag, builds and smoke-tests the `x86_64` AppImage, and publishes the release with SHA-256 checksum and `.zsync` update metadata.
