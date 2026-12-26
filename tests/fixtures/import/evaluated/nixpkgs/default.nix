# What eval.nix compares a package with: nixpkgs without the flake's overlays.
{ system, overlays, config }:
let
  package = pname: drvAttrs: { type = "derivation"; name = "${pname}-1.0"; version = "1.0"; meta.position = "/nixpkgs/${pname}.nix:1"; inherit pname drvAttrs; };
in
{
  jq = package "jq" { patches = [ ]; };
  hello = package "hello" { postInstall = "ln -s /nix/store/00000000000000000000000000000000-x y"; };
  bat = package "bat" { };
}
