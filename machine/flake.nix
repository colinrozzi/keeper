{
  description = "keeper-machine: runs what its machine's ntwk says to";

  # A flake of its own, beside ../flake.nix, as it has an ntwk of its own: today's keeper can't take a newer one
  # until its app has (ntwk-agents, ticket t-ea5af1). They're one again when that keeper goes.
  inputs = {
    # Its packages: the wasms ntwk-host and ntwk-syncer embed, and ntwk-compose. The same revision as those in
    # Cargo.lock: ../tools/update-deps.sh machine moves both
    ntwk.url = "github:colinrozzi/ntwk";

    # the same Rust as ntwk's
    nixpkgs.follows = "ntwk/nixpkgs";
  };

  outputs = { nixpkgs, ntwk, ... }:
    let
      inherit (nixpkgs) lib;

      # What's wrong if Cargo.lock and flake.lock have different ntwks, or ""
      mismatch =
        let
          source = (lib.findFirst (p: p.name == "ntwk-host") { } (lib.importTOML ./Cargo.lock).package).source or "";
          crates = lib.last (lib.splitString "#" source);
          wasms = ntwk.rev or "a local checkout";
        in
        lib.optionalString (crates != wasms) ''
          two different ntwks: tools/update-deps.sh machine takes the newest for both
            machine/Cargo.lock (ntwk-host, ntwk-syncer): ${if source == "" then "a local checkout (tools/local-deps.sh is on)" else crates}
            machine/flake.lock (its wasms): ${wasms}'';
    in
    {
      # What build.sh and the tests need
      devShells = lib.genAttrs (lib.attrNames ntwk.packages) (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          ntwkPkgs = ntwk.packages.${system};
        in
        {
          default = pkgs.mkShell {
            packages = (with pkgs; [ cargo rustc clippy rustfmt lld pkg-config ]) ++ [ ntwkPkgs.ntwk-compose ];
            buildInputs = [ pkgs.openssl ] ++ lib.optional pkgs.stdenv.hostPlatform.isDarwin pkgs.libiconv;
            # build.sh stops on this, unless local-deps.sh is on
            NTWK_MISMATCH = mismatch;
            shellHook = ''
              export NTWK_WASMS="''${NTWK_LOCAL_WASMS:-${ntwkPkgs.default}}"
            '';
          };
        });
    };
}
