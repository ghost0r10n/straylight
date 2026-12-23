# Strumenti per sviluppare e provare Straylight. Rust arriva da rustup.
{ pkgs ? import <nixpkgs> { } }:
pkgs.mkShell {
  packages = [ pkgs.passt pkgs.tcpdump pkgs.python3 ];
  shellHook = ''
    export CARGO_BUILD_JOBS=''${CARGO_BUILD_JOBS:-4}
    # impostazioni di questo PC (per esempio CARGO_TARGET_DIR), non versionate
    [ -f ./shell.local.sh ] && . ./shell.local.sh
  '';
}
