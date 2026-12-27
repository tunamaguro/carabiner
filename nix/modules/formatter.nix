{
  perSystem =
    { config, ... }:
    {
      # `sqlc diff`で比べるため、生成したままの形で置く
      treefmt.settings.global.excludes = [ "crates/*/src/*/queries.rs" ];
      treefmt.programs = {
        rustfmt = {
          enable = true;
          package = config.packages.default.passthru.rustToolchain;
        };
        mdformat.enable = true;
        taplo.enable = true;
        nixfmt.enable = true;
      };
    };
}
