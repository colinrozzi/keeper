{
  description = "keeper: keeps an ntwk machine's apps up, in one Theater runtime";

  inputs = {
    # Its packages: the wasms ntwk-host and ntwk-syncer embed. The same revision as those in
    # Cargo.lock: tools/update-deps.sh moves both
    ntwk.url = "github:colinrozzi/ntwk";

    # the same Rust as ntwk's
    nixpkgs.follows = "ntwk/nixpkgs";

    # The first app kept up, and its commands: only the tests use it
    ntwk-agents.url = "github:colinrozzi/ntwk-agents";
  };

  outputs = { self, nixpkgs, ntwk, ntwk-agents, ... }:
    let
      inherit (nixpkgs) lib;
      eachSystem = f: lib.genAttrs (lib.attrNames ntwk.packages) (system:
        f nixpkgs.legacyPackages.${system} ntwk.packages.${system} ntwk-agents.packages.${system});

      # What's wrong if Cargo.lock and flake.lock have different ntwks, or ""
      mismatch =
        let
          source = (lib.findFirst (p: p.name == "ntwk-host") { } (lib.importTOML ./Cargo.lock).package).source or "";
          crates = lib.last (lib.splitString "#" source);
          wasms = ntwk.rev or "a local checkout";
        in
        lib.optionalString (crates != wasms) ''
          two different ntwks: tools/update-deps.sh takes the newest for both
            Cargo.lock (ntwk-host, ntwk-syncer): ${if source == "" then "a local checkout (tools/local-deps.sh is on: use ./build.sh)" else crates}
            flake.lock (its wasms): ${wasms}'';

      vendored = lockFile: { inherit lockFile; allowBuiltinFetchGit = true; };

      # What build.sh needs, and what the tests need besides
      shell = pkgs: ntwkPkgs: more: pkgs.mkShell ({
        packages = (with pkgs; [ cargo rustc clippy rustfmt lld pkg-config ]) ++ more.packages or [ ];
        buildInputs = [ pkgs.openssl ] ++ lib.optional pkgs.stdenv.hostPlatform.isDarwin pkgs.libiconv;
        # build.sh stops on this
        NTWK_MISMATCH = mismatch;
        shellHook = ''
          export NTWK_WASMS="''${NTWK_LOCAL_WASMS:-${ntwkPkgs.default}}"
        '';
      } // removeAttrs more [ "packages" ]);
    in
    {
      packages = eachSystem (pkgs: ntwkPkgs: _:
        let
          # The keeper actor, built as build.sh does
          actor = pkgs.stdenv.mkDerivation {
            name = "keeper-actor";
            src = lib.fileset.toSource { root = ./actor; fileset = ./actor; };
            cargoDeps = pkgs.rustPlatform.importCargoLock (vendored ./actor/Cargo.lock);
            nativeBuildInputs = with pkgs; [ cargo rustc lld rustPlatform.cargoSetupHook ];
            buildPhase = ''
              runHook preBuild
              cargo build --release --offline --locked --target wasm32-unknown-unknown --target-dir target
              runHook postBuild
            '';
            installPhase = ''
              runHook preInstall
              install -Dm644 -t $out target/wasm32-unknown-unknown/release/keeper_actor.wasm
              runHook postInstall
            '';
            # the wasm as cargo made it
            dontFixup = true;
          };
        in
        {
          default =
            if mismatch != "" then throw mismatch else
            pkgs.rustPlatform.buildRustPackage {
              pname = "keeper";
              version = (lib.importTOML ./Cargo.toml).package.version;
              src = lib.fileset.toSource {
                root = ./.;
                fileset = lib.fileset.unions [ ./Cargo.toml ./Cargo.lock ./src ];
              };
              cargoLock = vendored ./Cargo.lock;
              nativeBuildInputs = [ pkgs.pkg-config ];
              # nixpkgs has aws-lc-sys and zstd-sys use the system's
              buildInputs = [ pkgs.aws-lc pkgs.zstd ];
              # ntwk-host and ntwk-syncer embed the node and the syncer from here
              NTWK_WASMS = "${ntwkPkgs.default}";
              # where src/lib.rs embeds the actor from
              preBuild = ''
                install -Dm644 -t actor/target/wasm32-unknown-unknown/release ${actor}/keeper_actor.wasm
              '';
              # the tests run tmux, and talk over loopback
              doCheck = false;
              meta.mainProgram = "keeper";
            };

          # What the tests compile that isn't this repo's: every dependency, built as `cargo test
          # --release` does in the dev shell, over an empty crate. It changes with Cargo.toml,
          # Cargo.lock, the toolchain and ntwk's wasms, not with the code. `nix develop .#ci` has it as
          # $CI_DEPS, and tools/ci-cargo.sh puts it in target/
          ci-deps =
            let
              # without this package's version, so a new one alone leaves this as it is
              unversioned = file: lib.replaceStrings
                [ "name = \"keeper\"\nversion = \"${(lib.importTOML ./Cargo.toml).package.version}\"" ]
                [ "name = \"keeper\"\nversion = \"0.0.0\"" ]
                (lib.readFile file);
              vendor = pkgs.rustPlatform.importCargoLock {
                lockFileContents = unversioned ./Cargo.lock;
                allowBuiltinFetchGit = true;
              };
            in
            pkgs.stdenv.mkDerivation {
              name = "keeper-ci-deps";
              dontUnpack = true;
              # as the dev shell's, so cargo finds nothing to do again there
              nativeBuildInputs = with pkgs; [ cargo rustc lld pkg-config zstd ];
              buildInputs = [ pkgs.openssl ] ++ lib.optional pkgs.stdenv.hostPlatform.isDarwin pkgs.libiconv;
              NTWK_WASMS = "${ntwkPkgs.default}";
              cargoToml = unversioned ./Cargo.toml;
              cargoLock = unversioned ./Cargo.lock;
              passAsFile = [ "cargoToml" "cargoLock" ];
              buildPhase = ''
                runHook preBuild
                # A build script can name a file by its path here, and cargo then looks whether it is
                # still there: so target/ is made where it stays
                export CARGO_HOME=$PWD/cargo-home CARGO_TARGET_DIR=$out/target
                mkdir -p $CARGO_HOME src
                sed 's|^directory = .*|directory = "${vendor}"|' ${vendor}/.cargo/config.toml > $CARGO_HOME/config.toml
                cp $cargoTomlPath Cargo.toml
                cp $cargoLockPath Cargo.lock
                touch src/lib.rs
                echo 'fn main() {}' > src/main.rs
                cargo test --release --no-run --offline --locked
                # the empty crate: only the dependencies stay
                cargo clean --release --offline -p keeper
                runHook postBuild
              '';
              installPhase = ''
                runHook preInstall
                cp $CARGO_HOME/config.toml $out/
                tar -C $out/target -c . | zstd -T0 -10 -o $out/target.tar.zst
                find $out/target -type f -not -path "*/build/*/out/*" -delete
                find $out/target -type d -empty -delete
                runHook postInstall
              '';
              dontFixup = true;
            };
        });

      devShells = eachSystem (pkgs: ntwkPkgs: agentsPkgs: rec {
        default = shell pkgs ntwkPkgs { };

        # with the app the tests keep up, its commands, and the tmux its agents run in
        test = shell pkgs ntwkPkgs {
          packages = [ pkgs.tmux ];
          NTWK_AGENTS_APP = "${agentsPkgs.app}";
          NTWK_AGENTS = lib.getExe agentsPkgs.default;
        };

        # and what CI's tests run in: tools/ci-cargo.sh puts the dependencies, compiled, in target/
        ci = test.overrideAttrs (old: {
          nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.zstd ];
          CI_DEPS = "${self.packages.${pkgs.stdenv.hostPlatform.system}.ci-deps}";
        });
      });
    };
}
