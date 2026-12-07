{ pkgs, ... }: pkgs.callPackage ../bootstrap/package.nix { root = ../..; }
