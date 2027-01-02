final: prev:
let
  version = "0.9.7";

  src = prev.fetchFromGitHub {
    owner = "acsandmann";
    repo = "rift";
    tag = "v${version}";
    hash = "sha256-OBasjoOC3Mbv7fwmpDYrRRmVtH3eNpOZijIZ5QL/+a8=";
  };
in
{
  rift-wm = prev.rift-wm.overrideAttrs (old: {
    inherit version src;

    doCheck = false;

    patches = (old.patches or [ ]) ++ [
      ./patches/rift/regular-xpc-apps.patch
    ];

    cargoDeps = prev.rustPlatform.fetchCargoVendor {
      inherit src;
      name = "rift-wm-${version}";
      hash = "sha256-Y/NwjjNei19IoTIYy80e3e+8z5U42rdMmwqi7BcB7YQ=";
    };
  });
}
