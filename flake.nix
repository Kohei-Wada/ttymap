{
  description = "The world in your terminal. Pan it, tilt it into 3D, fly over it, and script all of it in Lua.";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
    in
    {
      packages = forAllSystems (pkgs: {
        default = pkgs.rustPlatform.buildRustPackage {
          pname = "ttymap";
          inherit (cargoToml.workspace.package) version;
          src = self;
          cargoLock.lockFile = ./Cargo.lock;
          # CI's check job runs every test on Linux, macOS and Windows.
          doCheck = false;

          nativeBuildInputs = [
            pkgs.pkg-config
            pkgs.makeWrapper
          ];
          buildInputs = pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.openssl ];

          # Laid out as a checkout (share/ttymap/{runtime,plugins}) so
          # ttymap.pack loads the plugins of this build instead of fetching a tag.
          postInstall = ''
            mkdir -p $out/share/ttymap
            cp -r runtime plugins $out/share/ttymap/
            wrapProgram $out/bin/ttymap \
              --set-default TTYMAP_RUNTIME $out/share/ttymap/runtime \
              --suffix PATH : ${pkgs.lib.makeBinPath [ pkgs.git ]}
          '';

          meta = {
            description = "The world in your terminal. Pan it, tilt it into 3D, fly over it, and script all of it in Lua.";
            homepage = "https://github.com/Kohei-Wada/ttymap";
            license = with pkgs.lib.licenses; [
              mit
              asl20
              ofl
            ];
            mainProgram = "ttymap";
          };
        };
      });

      # The package's toolchain and build inputs, the docs checks (`make docs`) and the
      # Lua checks (`make lua-lint`), at the versions flake.lock pins.
      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
          packages = with pkgs; [
            clippy
            rustfmt
            cargo-machete
            typos
            rumdl
            vale
            mdbook
            lychee
            (python3.withPackages (p: [ p.pillow ]))
            stylua
            lua54Packages.luacheck
            lua-language-server
          ];
        };
      });

      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.default}/bin/ttymap";
          meta.description = "The world in your terminal. Pan it, tilt it into 3D, fly over it, and script all of it in Lua.";
        };
      });
    };
}
