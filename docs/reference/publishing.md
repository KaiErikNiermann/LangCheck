# Package Registry Publishing

Where each release goes, and what a maintainer sets up once. Pushing a `v*` tag runs [`release.yml`](https://github.com/KaiErikNiermann/LangCheck/blob/main/.github/workflows/release.yml), which builds and tests the binaries, creates the GitHub release and publishes from there.

| Registry | What | Published by | Secret |
|---|---|---|---|
| GitHub releases | `language-check-<target>.tar.gz`, the VSIX, `checksums.txt` | `release.yml` | none |
| crates.io | the `lang-check` crate | `release.yml` | `CARGO_REGISTRY_TOKEN` |
| VS Code Marketplace | the VSIX | `publish-extension.yml` | `VSCE_PAT` |
| Open VSX | the same VSIX | `publish-extension.yml` | `OVSX_PAT` |
| Homebrew tap | the `lang-check` formula | `release.yml` | `HOMEBREW_TAP_TOKEN` |

There is no winget, AUR or Debian package.

## crates.io

The crate is `rust-core`. To see what would be uploaded:

```bash
cd rust-core
cargo publish --dry-run
```

It depends on `lang-check-str-match`, the `match_str!` macro in `rust-core/lang-check-str-match`, which the release workflow does not publish. After a change to the macro, and before the release that uses it:

1. Bump `version` in `rust-core/lang-check-str-match/Cargo.toml` and in the dependency in `rust-core/Cargo.toml`.
2. Commit, then run `just publish-macro` (`just publish-macro-dry` shows whether it would go through).

The release workflow dry-runs the upload of `lang-check` before it makes the GitHub release, and stops there if the macro's version is missing.

## Open VSX (VSCodium)

VSCodium, Code — OSS and other non-Microsoft builds cannot query the Microsoft
marketplace; they read [Open VSX](https://open-vsx.org). The release workflow publishes
the same VSIX to both registries, so no separate build is needed — the artifact is
platform-independent and the core binary is fetched at first activation.

**One-time maintainer setup:**

1. Sign in at [open-vsx.org](https://open-vsx.org) with the GitHub account that owns the
   repository, then create an access token under *Settings -> Access Tokens*.
2. Create the publisher namespace (it must exist before the first publish):

   ```bash
   npx ovsx create-namespace KaiErikNiermann -p "$OVSX_PAT"
   ```

3. Add the token as the `OVSX_PAT` repository secret in GitHub
   (*Settings -> Secrets and variables -> Actions*).

Optionally, claim namespace ownership by opening an issue on
[EclipseFdn/open-vsx.org](https://github.com/EclipseFdn/open-vsx.org/issues) — this
removes the "unverified publisher" notice. Publishing works without it.

**Per release:** nothing. The `open-vsx` job of `publish-extension.yml` pushes to Open VSX whenever `OVSX_PAT`
is set, and emits a workflow warning when it is not. To publish by hand:

```bash
export OVSX_PAT=...
just publish-vsix
```

**Note on `engines.vscode`:** VSCodium lags upstream VS Code by days to weeks, and Open
VSX serves the newest VSIX the client's version allows. Keep `extension/package.json`'s
`engines.vscode` at the oldest API level the code actually compiles against (verify by
pinning `@types/vscode` to the same version and running `pnpm typecheck`) rather than at
the current VS Code release, or fresh versions become uninstallable on VSCodium.

## Homebrew (macOS/Linux)

The release fills in the version and checksums of [`.github/homebrew-formula.rb`](https://github.com/KaiErikNiermann/LangCheck/blob/main/.github/homebrew-formula.rb) and pushes it to the tap. To install from it:

```bash
brew install KaiErikNiermann/lang-check/lang-check
```
