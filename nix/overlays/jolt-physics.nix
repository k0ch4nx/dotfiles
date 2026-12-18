final: prev:

{
  jolt-physics = prev.jolt-physics.overrideAttrs (old: {
    cmakeFlags = (old.cmakeFlags or [ ]) ++ [
      (prev.lib.cmakeBool "JPH_USE_MTL" false)
      (prev.lib.cmakeBool "TARGET_UNIT_TESTS" false)
    ];
  });
}
