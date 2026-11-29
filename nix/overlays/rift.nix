final: prev:
let
  version = "0.8.7";

  src = prev.fetchFromGitHub {
    owner = "acsandmann";
    repo = "rift";
    tag = "v${version}";
    hash = "sha256-XHawtqDtlBPj+4kKgwx2IlxWzIeYzI2MZmRyY7kuVM0=";
  };
in
{
  rift-wm = prev.rift-wm.overrideAttrs (old: {
    inherit version src;

    patches = (old.patches or [ ]) ++ [
      ./patches/rift/regular-xpc-apps.patch
    ];

    doCheck = false;

    cargoDeps = prev.rustPlatform.fetchCargoVendor {
      inherit src;
      name = "rift-wm-${version}";
      hash = "sha256-M3gAHJ8t923mq7FeJGDhTAEeGNwTw1z3m5I/y2kLIrQ=";
    };
  });
}
