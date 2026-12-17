{
  description = "Read-only terminal monitor for Iris jobs";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-26.05";
    systems.url = "github:nix-systems/default";
    home-manager = {
      url = "github:nix-community/home-manager/release-26.05";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      systems,
      home-manager,
      ...
    }:
    let
      forEachSystem = nixpkgs.lib.genAttrs (import systems);
      module = home: import ./nix/module.nix { inherit home; };
    in
    {
      nixosModules.default = module false;
      homeManagerModules.default = module true;

      packages = forEachSystem (system: {
        default = self.packages.${system}.iristop;
        iristop = nixpkgs.legacyPackages.${system}.callPackage ./nix/package.nix { };
      });

      devShells = forEachSystem (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = pkgs.mkShell {
            inputsFrom = [ self.packages.${system}.iristop ];
            packages = with pkgs; [
              clippy
              cloudflared
              nixfmt
              rust-analyzer
              rustfmt
            ];
          };
        }
      );

      formatter = forEachSystem (system: nixpkgs.legacyPackages.${system}.nixfmt);

      checks = forEachSystem (
        system:
        import ./nix/checks.nix {
          inherit
            self
            nixpkgs
            home-manager
            system
            ;
          pkgs = nixpkgs.legacyPackages.${system};
        }
      );
    };
}
