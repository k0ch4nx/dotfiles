final: prev:

{
  vvenc = prev.vvenc.overrideAttrs (old: {
    env = (old.env or { }) // {
      NIX_CFLAGS_COMPILE = "${old.env.NIX_CFLAGS_COMPILE or ""} -Wno-error=deprecated-declarations";
    };
  });
}
