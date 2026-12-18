final: prev:

{
  opentimelineio = prev.opentimelineio.overrideAttrs (old: {
    cmakeFlags = (old.cmakeFlags or [ ]) ++ [
      (prev.lib.cmakeFeature "CMAKE_OSX_ARCHITECTURES" prev.stdenv.hostPlatform.darwinArch)
    ];

    postPatch = (old.postPatch or "") + ''
      substituteInPlace CMakeLists.txt \
        --replace-fail 'set(CMAKE_OSX_ARCHITECTURES "arm64;x86_64" CACHE STRING "")' ""
    '';
  });
}
