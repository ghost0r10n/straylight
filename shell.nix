# Tools to develop and test Straylight. Rust comes from rustup.
{ pkgs ? import <nixpkgs> { } }:
pkgs.mkShell {
  packages = [ pkgs.passt pkgs.tcpdump pkgs.python3 ];
  shellHook = ''
    export CARGO_BUILD_JOBS=''${CARGO_BUILD_JOBS:-4}
    # settings for this computer (for example CARGO_TARGET_DIR), not in git
    [ -f ./shell.local.sh ] && . ./shell.local.sh
  '';
}
