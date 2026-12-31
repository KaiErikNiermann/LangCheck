{
  description = "LangCheck: a multilingual prose linter (CLI, language server, native messaging host)";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      forEachSystem = f: lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});

      manifest = (lib.importTOML ./rust-core/Cargo.toml).package;

      # Only what `cargo build` reads, so that a change elsewhere in the
      # repository does not rebuild. The workflow's path filters mirror this.
      src = lib.fileset.toSource {
        root = ./.;
        fileset = lib.fileset.unions [
          ./proto/checker.proto
          ./rust-core/Cargo.toml
          ./rust-core/Cargo.lock
          ./rust-core/build.rs
          ./rust-core/src
          ./rust-core/lang-check-str-match/Cargo.toml
          ./rust-core/lang-check-str-match/src
          # Cargo refuses a manifest whose declared bench target is missing.
          ./rust-core/benches
          ./rust-core/data
          ./rust-core/dictionaries/affixes
          ./rust-core/dictionaries/bundled
          ./rust-core/dictionaries/names/names.fst
          ./rust-core/tree-sitter-bibtex/src
          ./rust-core/tree-sitter-forester/src
          ./rust-core/tree-sitter-org/src
          ./rust-core/tree-sitter-tinylang/src
          ./rust-core/tree-sitter-typst/src
        ];
      };

      mkPackage =
        pkgs:
        pkgs.rustPlatform.buildRustPackage {
          pname = "language-check";
          inherit (manifest) version;
          inherit src;
          sourceRoot = "${src.name}/rust-core";
          cargoLock.lockFile = ./rust-core/Cargo.lock;

          nativeBuildInputs = [
            pkgs.pkg-config
            pkgs.protobuf
          ];
          # nixpkgs' cargo hook tells these `-sys` crates to link the system
          # library instead of building their bundled copy: aws-lc-sys (TLS,
          # through reqwest) and zstd-sys (through wasmtime, for plugins).
          buildInputs = [
            pkgs.aws-lc
            pkgs.zstd
          ];

          # The test suite reads files from all over the repository (examples,
          # the extension's schema, a WASM plugin), which would put them all in
          # `src`. It runs in the Rust test workflow instead; here the built CLI
          # is checked by `versionCheckHook` and by `checks.spelling`.
          doCheck = false;
          doInstallCheck = true;
          nativeInstallCheckInputs = [ pkgs.versionCheckHook ];

          meta = {
            inherit (manifest) description homepage;
            license = lib.licenses.mit;
            mainProgram = "language-check";
            platforms = systems;
          };
        };
    in
    {
      packages = forEachSystem (pkgs: rec {
        language-check = mkPackage pkgs;
        default = language-check;
      });

      checks = forEachSystem (pkgs: {
        spelling = pkgs.runCommand "language-check-spelling" { } ''
          export HOME="$TMPDIR"
          bash ${./scripts/check-cli-spelling.sh} \
            ${lib.getExe self.packages.${pkgs.stdenv.hostPlatform.system}.default}
          touch "$out"
        '';
      });

      devShells = forEachSystem (pkgs: {
        default = pkgs.mkShell {
          # cargo, rustc and protoc come from the package itself.
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
          packages = [
            pkgs.cargo-deny
            pkgs.clippy
            pkgs.rustfmt
          ];
        };
      });
    };
}
