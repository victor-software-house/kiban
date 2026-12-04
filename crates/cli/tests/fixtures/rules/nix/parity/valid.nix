{ pkgs, repoRoot }:
{
  cmd = ''mkdir "$out" && objcopy "$out/vmlinux"'';
  plain = "no quotes here";
  with_newline = "line1\n\"quoted\"";
  link = pkgs.linkFarm "shims" { "bin/tool" = ./tool.sh; };
  init = pkgs.writeShellScript "init" (builtins.readFile ./scripts/init.sh);
  app = pkgs.writeShellApplication {
    name = "run";
    text = builtins.readFile ./scripts/run.sh;
  };
  preBuild = "bash ${./scripts/trim.sh}";
  copy = pkgs.runCommand "copy" { } "cp ${./a} $out";
  buildCommand = builtins.readFile ./scripts/build-rootfs.sh;
  src = ./nix/scripts;
  path = repoRoot + "/nix/host.nix";
}
