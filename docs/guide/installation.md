# Installation

## VS Code Extension

Install from the VS Code marketplace:

1. Open VS Code
2. Press `Ctrl+Shift+X` (or `Cmd+Shift+X` on macOS)
3. Search for **Language Check**
4. Click **Install**

On first activation, the extension will prompt you to download the core binary for your platform. You can also install it manually.

## VSCodium and other non-Microsoft builds

VSCodium, Code — OSS, Cursor, Windsurf, and similar builds cannot reach the Microsoft
marketplace. The same extension is published to [Open VSX](https://open-vsx.org/extension/KaiErikNiermann/language-check),
which those editors query by default:

1. Open VSCodium
2. Press `Ctrl+Shift+X` (or `Cmd+Shift+X` on macOS)
3. Search for **Language Check**
4. Click **Install**

Or from the command line:

```bash
codium --install-extension KaiErikNiermann.language-check
```

The published VSIX is platform-independent — the core binary is fetched separately on
first activation, so there is a single artifact for every editor and platform.

If your editor is not wired to Open VSX, grab the `.vsix` from
[GitHub Releases](https://github.com/KaiErikNiermann/LangCheck/releases) and install it
directly:

```bash
codium --install-extension language-check-<version>.vsix
```

### Offline or proxied installs

The extension downloads `language-check-server` from GitHub Releases the first time it
activates. On a machine without direct GitHub access, install the binary yourself
(see [CLI Binary](#cli-binary) below) and point the extension at it:

```json
{
  "languageCheck.core.binaryPath": "/usr/local/bin/language-check-server"
}
```

With that set the extension never attempts a download.

## CLI Binary

### Pre-built binaries

Download the latest release for your platform from [GitHub Releases](https://github.com/KaiErikNiermann/LangCheck/releases).

Each target is one archive, `language-check-<target>.tar.gz`, with `language-check` and `language-check-server` in it:
- `x86_64-unknown-linux-gnu` — Linux x86_64
- `aarch64-unknown-linux-gnu` — Linux ARM64
- `x86_64-apple-darwin` — macOS Intel
- `aarch64-apple-darwin` — macOS Apple Silicon
- `x86_64-pc-windows-msvc` — Windows x86_64

### Nix

The repository is a flake that builds `language-check`, `language-check-server` and `language-check-native-host` from source, on `x86_64-linux`, `aarch64-linux` and `aarch64-darwin`. No Rust toolchain is needed, but there is no binary cache for it, so the first build compiles the whole core. The commands need the `nix-command` and `flakes` [experimental features](https://nix.dev/manual/nix/latest/development/experimental-features).

Run the CLI without installing it:

```bash
nix run github:KaiErikNiermann/LangCheck -- check README.md
```

Install the three binaries into your profile:

```bash
nix profile install github:KaiErikNiermann/LangCheck
```

Or use it as an input of your own flake:

```nix
{
  inputs.lang-check.url = "github:KaiErikNiermann/LangCheck";

  # The package is `lang-check.packages.${system}.default`.
}
```

These follow the latest commit on the default branch, including changes that are not released yet. `nix profile upgrade` and `nix flake update` move to a newer one.

### From source

```bash
git clone https://github.com/KaiErikNiermann/LangCheck.git
cd LangCheck/rust-core
cargo build --release
```

The binaries are `target/release/language-check` and `target/release/language-check-server`.

### Verify the download

Each release has one `checksums.txt` for all its files. In the folder with the download:

```bash
sha256sum -c --ignore-missing checksums.txt
```

## Browser extension (beta)

A browser extension that checks Overleaf, Typst, Notion and Gmail is in beta. It has no store listing yet and is built from the repository. It needs `language-check-native-host`, which `cargo build --release` in `rust-core` builds next to `language-check-server`. See [installing the browser extension](../web/installation.md).
