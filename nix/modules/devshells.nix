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
        # The PostgreSQL server in compose.yaml.
        POSTGRES_DATABASE_URL = "postgres://root:password@127.0.0.1:5432/app";
      };
    };
}
