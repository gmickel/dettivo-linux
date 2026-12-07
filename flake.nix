{
  description = "Dettivo: local dictation and meeting transcription for Wayland desktops";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";

  outputs =
    { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      dettivo = pkgs.callPackage ./nix/package.nix {
        rev = builtins.substring 0 12 (self.rev or self.dirtyRev or "unknown");
      };
    in
    {
      packages.${system} = {
        inherit dettivo;
        default = dettivo;
      };
      checks.${system} = {
        inherit dettivo;
        smoke = pkgs.callPackage ./nix/smoke.nix { inherit dettivo; };
      };
    };
}
