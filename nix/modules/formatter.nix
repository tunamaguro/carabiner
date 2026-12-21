{
  perSystem =
    { config, ... }:
    {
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
