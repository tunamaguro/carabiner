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
          pkgs.atlas
          pkgs.cargo-flamegraph
          pkgs.sqlc
          pkgs.postgresql_19
          pkgs.versitygw
        ];
        POSTGRES_DATABASE_URL = "postgres://root:password@127.0.0.1:5432/app";
        # Atlas は空のデータベースを必要とするので、アプリが使わない `postgres` を渡す
        ATLAS_POSTGRES_DEV_URL = "postgres://root:password@127.0.0.1:5432/postgres?search_path=public&sslmode=disable";
      };
    };
}
