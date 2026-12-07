let
  overlayPaths = [
    ./difit.nix
    ./gamdl.nix
    ./haskell-package-bounds.nix
    ./mdx-language-server.nix
    ./plannotator.nix
    ./ripcloc.nix
    ./sheets.nix
    ./superseedr.nix
  ];

  darwinOverlayPaths = [
    ./borders.nix
    ./launchdeck.nix
    ./omni.nix
    ./rift.nix
    ./terminal-browser.nix
    ./vmware-fusion.nix
  ];

  onlyDarwin =
    path: final: prev:
    if prev.stdenv.hostPlatform.isDarwin then (import path) final prev else { };
in
(builtins.map (path: import path) overlayPaths) ++ (builtins.map onlyDarwin darwinOverlayPaths)
