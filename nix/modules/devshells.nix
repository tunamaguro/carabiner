{
  perSystem =
    { config, pkgs, ... }:
    let
      app = config.packages.release;
    in
    {
      devShells.default = app.passthru.craneLib.devShell {
        checks = config.checks;
        inputsFrom = [ app ];
        packages = [
          config.treefmt.build.wrapper
          pkgs.cargo-flamegraph
          pkgs.sqlc
          pkgs.postgresql_19
        ];
      };
    };
}
