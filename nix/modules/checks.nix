{ inputs, lib, ... }:
{
  perSystem =
    { config, pkgs, ... }:
    let
      package = config.packages.debug;
      inherit (package.passthru) commonArgs cargoArtifacts craneLib;
      checkArgs = commonArgs // {
        inherit cargoArtifacts;
      };
    in
    {
      checks = {
        build = config.packages.default;

        clippy = craneLib.cargoClippy (
          checkArgs
          // {
            cargoClippyExtraArgs = "--all-targets -- --deny warnings";
          }
        );

        test = craneLib.cargoTest (
          checkArgs
          // {
            nativeCheckInputs = [
              pkgs.postgresql_19
              pkgs.postgresqlTestHook
            ];
            postgresqlTestUserOptions = "LOGIN CREATEDB";
            postgresqlTestSetupPost = ''
              export POSTGRES_DATABASE_URL="postgresql://$PGUSER@/$PGDATABASE?host=$PGHOST"
            '';
          }
        );

        # スキーマから作るマイグレーションと、sqlcの生成コードが最新かを確かめる
        schema =
          let
            # `sqlc.yaml`のプラグインと同じもの。ハッシュが違うとsqlcがエラーにする
            sqlcGenRust = pkgs.fetchurl {
              url = "https://github.com/tunamaguro/sqlc-gen-rust/releases/download/v0.1.15/sqlc-gen-rust.wasm";
              sha256 = "1a209d4d158abda86b774e163c523863733baaefcd2d704646bf76dac1c0a6b3";
            };
          in
          pkgs.stdenvNoCC.mkDerivation {
            name = "carabiner-schema";
            src = lib.fileset.toSource {
              root = ../../.;
              fileset = lib.fileset.unions [
                ../../crates
                ../../sqlc.yaml
              ];
            };
            nativeCheckInputs = [
              pkgs.atlas
              pkgs.postgresql_19
              pkgs.postgresqlTestHook
              pkgs.sqlc
            ];
            env = {
              ATLAS_NO_ANON_TELEMETRY = "1";
              ATLAS_NO_UPDATE_NOTIFIER = "1";
            };
            dontBuild = true;
            doCheck = true;
            checkPhase = ''
              runHook preCheck

              export HOME="$TMPDIR"
              sed -i 's|url: https://.*|url: file://${sqlcGenRust}|' sqlc.yaml
              sqlc diff

              export ATLAS_POSTGRES_DEV_URL="postgres://$PGUSER@/$PGDATABASE?host=$PGHOST&search_path=public"
              for config in crates/*/atlas.hcl; do
                crate=$(dirname "$config")
                cp -r "$crate/migrations" expected
                for env in postgres sqlite; do
                  (
                    cd "$crate"
                    atlas migrate validate --env "$env"
                    atlas migrate diff outdated --env "$env"
                  )
                done
                diff -r expected "$crate/migrations"
                rm -r expected
              done

              runHook postCheck
            '';
            installPhase = "touch $out";
          };

        audit = craneLib.cargoAudit {
          inherit (commonArgs) src pname version;
          advisory-db = inputs.advisory-db;
        };

        deny = craneLib.cargoDeny {
          inherit (commonArgs) src pname version;
        };
      };
    };
}
