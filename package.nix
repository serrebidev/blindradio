# BlindRadio as a Nix package, for Sona Linux (sonalinux.com) and other NixOS systems.
# Try it with: nix-build -E 'with import <nixpkgs> { }; callPackage ./package.nix { }'
# When a git dependency in Cargo.lock moves, its outputHashes line moves with it.
{ lib, rustPlatform, cmake, perl, pkg-config, makeWrapper, wrapGAppsHook3, wxwidgets_3_3, gtk3
, alsa-lib, libnotify, libpng, expat, libxkbcommon, libxtst, libGL, libGLU, openssl, gst_all_1, xdg-utils }:

rustPlatform.buildRustPackage {
  pname = "blindradio";
  version = (lib.importTOML ./Cargo.toml).workspace.package.version;
  src = lib.cleanSource ./.;

  cargoLock = {
    lockFile = ./Cargo.lock;
    outputHashes = {
      "live-region-0.4.0" = "sha256-mC3G3CUdfIvMmhegHwlTEJmtklFNDZOMg0ucoN6mbYA=";
      "ship-shape-0.6.0" = "sha256-sjPmjwSjkaC8BcK7QZQ9SxCkhZ255JApnCknsUXfsvI=";
      "shipfitter-0.2.5" = "sha256-5LtWCIrtbfOqKzBwZga0BivcanYtKD7DLIcoqIQqGWA=";
    };
  };
  cargoBuildFlags = [ "-p" "blindradio" ];
  # The release workflow runs the tests; some of them need the network.
  doCheck = false;

  nativeBuildInputs = [ cmake perl pkg-config rustPlatform.bindgenHook makeWrapper wrapGAppsHook3 ];
  # No gst-plugins-bad: with it wxWidgets wants libgstplayer, which wxdragon-sys never links.
  buildInputs = [ gtk3 alsa-lib libnotify libpng expat libxkbcommon libxtst libGL libGLU openssl ]
    ++ (with gst_all_1; [ gstreamer gst-plugins-base ]);
  dontUseCmakeConfigure = true;

  # wxdragon-sys downloads wxWidgets unless it is given the source.
  preBuild = ''
    cp -r ${wxwidgets_3_3.src} "$NIX_BUILD_TOP/wxWidgets"
    chmod -R u+w "$NIX_BUILD_TOP/wxWidgets"
    export WXWIDGETS_DIR="$NIX_BUILD_TOP/wxWidgets"
    # nixpkgs asks for the system library here; build the one the crate carries, as releases do.
    unset AWS_LC_SYS_USE_SYSTEM
  '';

  postInstall = ''
    install -Dm644 installer/blindradio.desktop -t $out/share/applications
    install -Dm644 crates/blindradio/assets/blindradio.png -t $out/share/icons/hicolor/256x256/apps
  '';

  preFixup = ''
    gappsWrapperArgs+=(--suffix PATH : ${lib.makeBinPath [ xdg-utils ]})
  '';

  meta = {
    description = "Internet radio player for screen reader users";
    homepage = "https://github.com/serrebidev/blindradio";
    license = lib.licenses.mit;
    mainProgram = "blindradio";
    platforms = [ "x86_64-linux" ];
  };
}
