{ inputs, ... }:
{
  perSystem =
    { lib, pkgs, ... }:
    let
      mkPackage = import ../toolchain.nix { inherit inputs; };
      app = mkPackage pkgs;
      release = app.override {
        profile = "release";
        dontStrip = false;
      };

      debug = app.override {
        profile = "dev";
        dontStrip = true;
      };
    in
    {
      packages = {
        default = debug;
        inherit debug release;
      }
      // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
        container = pkgs.dockerTools.buildLayeredImage {
          name = "carabiner";
          tag = "latest";
          contents = [ pkgs.cacert ];
          config = {
            Entrypoint = [ (lib.getExe' release "carabiner") ];
            Cmd = [ "serve" ];
            Env = [
              "CARABINER_LISTEN=0.0.0.0:8080"
              "SSL_CERT_FILE=/etc/ssl/certs/ca-bundle.crt"
            ];
            ExposedPorts."8080/tcp" = { };
          };
        };
      };
    };
}
