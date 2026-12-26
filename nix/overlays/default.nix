let
  overlayPaths = [
    ./difit.nix
    ./gamdl.nix
    ./mdx-language-server.nix
    ./plannotator.nix
    ./ripcloc.nix
    ./sheets.nix
    ./superseedr.nix
  ];

  darwinOverlayPaths = [
    ./blender.nix
    ./borders.nix
    ./jolt-physics.nix
    ./launchdeck.nix
    ./lldb.nix
    ./omni.nix
    ./opentimelineio.nix
    ./rift.nix
    ./terminal-browser.nix
    ./vmware-fusion.nix
    ./vvenc.nix
    ./wezterm.nix
  ];

  onlyDarwin =
    path: final: prev:
    if prev.stdenv.hostPlatform.isDarwin then (import path) final prev else { };
in
(builtins.map (path: import path) overlayPaths) ++ (builtins.map onlyDarwin darwinOverlayPaths)
