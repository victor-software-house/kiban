{ pkgs, lib, k }:
{
  msg = "say \"hello\"";
  cmd = "mkdir \"$out\" && ${lib.getOutput "dev" k}/vmlinux";
  init = pkgs.writeShellScript "init" ''
    set -euo pipefail
    echo hi
  '';
  app = pkgs.writeShellApplication {
    name = "run";
    text = ''
      set -euo pipefail
      echo hi
    '';
  };
  postInstall = ''
    if ! test -x "$out/bin/tool"; then
      exit 1
    fi
  '';
  gen = pkgs.runCommand "gen" { } ''
    mkdir -p "$out"
    echo hi > "$out/out.txt"
  '';
  src = ../scripts;
  sops = ../../secrets/host.yaml;
}
