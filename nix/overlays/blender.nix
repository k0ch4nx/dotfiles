final: prev:

{
  blender = prev.blender.overrideAttrs (old: {
    patches = map (
      patch:
      if prev.lib.hasSuffix "darwin.patch" (toString patch) then
        ./patches/blender/darwin.patch
      else
        patch
    ) (old.patches or [ ]);
  });
}
