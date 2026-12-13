# Contributing

## Local build (Fedora)

Building from source requires Rust (edition 2024), a linker, `pkgconf-pkg-config`, `fontconfig-devel`, and `dbus-daemon` for D-Bus integration tests.

```sh
cargo test --locked
cargo run --locked -- --diagnose
cargo run --locked
```

## Release workflow

- **Automated dependency updates & weekly patch releases:** Dependabot opens grouped weekly PRs against `main` every Friday at 09:00 UTC. Non-major updates auto-merge once CI (`appimage`) and Trivy (`security`) checks pass, sync back to `dev`, and ship in the weekly stable patch release every Friday at 19:00 MSK (16:00 UTC) when build-affecting changes exist.
- **Manual feature releases:** Implement and validate changes on `dev`, update `docs/releases/next.md` (optional; falls back to auto-generated notes), and merge `dev` into `main` with a merge commit (`git merge --no-ff dev`). CI builds, scans with Trivy, and publishes the `x86_64` AppImage with `.sha256` and `.zsync` metadata.
