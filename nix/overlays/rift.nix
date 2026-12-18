final: prev:
let
  version = "0.9.2";

  src = prev.fetchFromGitHub {
    owner = "acsandmann";
    repo = "rift";
    tag = "v${version}";
    hash = "sha256-NGCGupBQh4ZfasYmDuvt4CW7KjLGNiPuFWtuSYYJexE=";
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
      hash = "sha256-PutKVbxr6P6esyRmfkbfZ9u9nwUQ229ziowTDe+6XXE=";
    };
  });
}
