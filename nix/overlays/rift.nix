final: prev:
let
  version = "0.8.8";

  src = prev.fetchFromGitHub {
    owner = "acsandmann";
    repo = "rift";
    tag = "v${version}";
    hash = "sha256-yH/TLU0n+Ul7EaQabVqrx91eSWYW9VFZJFtbp3UzOy4=";
  };
in
{
  rift-wm = prev.rift-wm.overrideAttrs (old: {
    inherit version src;

    patches = (old.patches or [ ]) ++ [
      ./patches/rift/regular-xpc-apps.patch
    ];

    cargoDeps = prev.rustPlatform.fetchCargoVendor {
      inherit src;
      name = "rift-wm-${version}";
      hash = "sha256-+Kw80bH2Mg5nYv9yd9L3j7mlRis2CrjGOFTkPhC7WJo=";
    };
  });
}
