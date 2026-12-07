{
  system ? builtins.currentSystem,
}:
let
  root = ../..;

  lock = builtins.fromJSON (builtins.readFile (root + "/flake.lock"));
  nixpkgsNode = lock.nodes.${lock.nodes.${lock.root}.inputs.nixpkgs};
  nixpkgs = builtins.fetchTree nixpkgsNode.locked;

  pkgs = import nixpkgs {
    inherit system;
    config = { };
    overlays = [ ];
  };
in
pkgs.callPackage ./package.nix { inherit root; }
