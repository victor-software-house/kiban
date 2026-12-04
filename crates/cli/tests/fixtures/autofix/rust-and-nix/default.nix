{ lib, k }:
{
  msg = "say \"hello\"";
  cmd = "mkdir \"$out\" && ${lib.getOutput "dev" k}/vmlinux";
}
