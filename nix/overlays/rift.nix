final: prev:
let
  version = "0.9.4";

  src = prev.fetchFromGitHub {
    owner = "acsandmann";
    repo = "rift";
    tag = "v${version}";
    hash = "sha256-y87GZv+zRi6ILJzvZARHVOWXDVk6dt2xwcZyTZjLzYk=";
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
      hash = "sha256-N06wPm7OwESqltwoKXeQPTlbd6DHdnnWmte7nGPv0Qw=";
    };
  });
}
