final: prev:

{
  lldb = prev.lldb.overrideAttrs (old: {
    cmakeFlags = (old.cmakeFlags or [ ]) ++ [
      (prev.lib.cmakeFeature "CMAKE_CODESIGN" "true")
    ];
  });
}
