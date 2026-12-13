{
  pkgs,
  revision ? null,
}:
let
  inherit (pkgs) lib;
  name = "stremio-anime";
  version =
    (builtins.fromTOML (builtins.readFile ../crates/stremio-anime/Cargo.toml)).package.version;
  cert = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
  addon = pkgs.rustPlatform.buildRustPackage {
    pname = name;
    inherit version;
    src = lib.fileset.toSource {
      root = ../.;
      fileset = lib.fileset.unions [
        ../Cargo.lock
        ../Cargo.toml
        ../crates/stremio-anime/media/message.mp4
        (lib.fileset.fileFilter (f: f.name == "Cargo.toml" || f.hasExt "rs") ../crates)
        (lib.fileset.fileFilter (
          f: f.hasExt "html" || f.hasExt "json"
        ) ../crates/anime-providers/tests/fixtures)
      ];
    };
    cargoLock.lockFile = ../Cargo.lock;
    cargoBuildFlags = [
      "-p"
      name
      "--bin"
      name
    ];
    cargoTestFlags = [
      "-p"
      name
    ];
    nativeBuildInputs = [
      pkgs.pkg-config
      pkgs.cacert
    ];
    buildInputs = [ pkgs.aws-lc ];
    preCheck = "export SSL_CERT_FILE=${cert}";
  };
in
{
  inherit addon;
  image = pkgs.dockerTools.buildLayeredImage {
    inherit name;
    tag = "local";
    config = {
      Entrypoint = [ "${addon}/bin/${name}" ];
      Env = [
        "SSL_CERT_FILE=${cert}"
        "STREMIO_ANIME_BIND=0.0.0.0"
      ];
      User = "65532:65532";
      ExposedPorts."7010/tcp" = { };
      StopSignal = "SIGINT";
      Labels = {
        "org.opencontainers.image.source" = "https://github.com/ghislainpiot/stremio-anime";
        "org.opencontainers.image.version" = version;
      }
      // lib.optionalAttrs (revision != null) {
        "org.opencontainers.image.revision" = revision;
      };
    };
  };
}
