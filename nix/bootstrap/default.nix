# Entry point for `scripts/bootstrap.sh`:
#
#   nix build --file nix/bootstrap
#
# It deliberately avoids evaluating the flake: a `path:` flake would copy the
# whole checkout (untracked files included) into the Nix store, and the
# flake's nixConfig would pull in the private R2 cache before its credentials
# exist. nixpkgs is pinned to the revision in flake.lock instead.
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
