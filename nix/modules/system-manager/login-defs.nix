{ lib, pkgs, ... }:

{
  options.security.loginDefs.settings = lib.mkOption {
    description = "UID/GID ranges read by nixpkgs' userborn module.";
    type = lib.types.submodule {
      freeformType = (pkgs.formats.keyValue { }).type;
      options = {
        UID_MIN = lib.mkOption {
          description = "Range of user IDs used for the creation of regular users by useradd or newusers.";
          default = 1000;
          type = lib.types.ints.u32;
        };

        UID_MAX = lib.mkOption {
          description = "Range of user IDs used for the creation of regular users by useradd or newusers.";
          default = 29999;
          type = lib.types.ints.u32;
        };

        GID_MIN = lib.mkOption {
          description = "Range of group IDs used for the creation of regular groups by useradd, groupadd, or newusers.";
          default = 1000;
          type = lib.types.ints.u32;
        };

        GID_MAX = lib.mkOption {
          description = "Range of group IDs used for the creation of regular groups by useradd, groupadd, or newusers.";
          default = 29999;
          type = lib.types.ints.u32;
        };
      };
    };
    default = { };
  };

  config.systemd.services.userborn.environment.USERBORN_PREVIOUS_CONFIG =
    lib.mkForce "/var/lib/userborn/previous-userborn.json";
}
