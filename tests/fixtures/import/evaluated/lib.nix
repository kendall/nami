# The little of nixpkgs' lib that import/eval.nix uses, and a module system's result written by
# hand: an option is its definitions, each with the file it's in.
let
  lib = rec {
    inherit (builtins) concatMap;
    mapAttrs = builtins.mapAttrs;
    concatLists = builtins.concatLists;
    isOption = o: builtins.isAttrs o && o._type or "" == "option";
    isDerivation = v: builtins.isAttrs v && v.type or "" == "derivation";
    hasPrefix = p: s: builtins.substring 0 (builtins.stringLength p) s == p;
    hasSuffix = e: s: let n = builtins.stringLength s - builtins.stringLength e; in n >= 0 && builtins.substring n (-1) s == e;
    removePrefix = p: s: if hasPrefix p s then builtins.substring (builtins.stringLength p) (-1) s else s;
    filterAttrs = f: s: removeAttrs s (builtins.filter (n: !f n s.${n}) (builtins.attrNames s));
    getAttrs = names: s: genAttrs names (n: s.${n});
    genAttrs = names: f: builtins.listToAttrs (map (n: { name = n; value = f n; }) names);
    last = l: builtins.elemAt l (builtins.length l - 1);
    take = n: l: builtins.genList (builtins.elemAt l) (if n < builtins.length l then n else builtins.length l);
    drop = n: l: builtins.genList (i: builtins.elemAt l (n + i)) (if n < builtins.length l then builtins.length l - n else 0);
    unique = builtins.foldl' (a: x: if builtins.elem x a then a else a ++ [ x ]) [ ];
    optional = c: x: if c then [ x ] else [ ];
    attrByPath = path: d: s: if path == [ ] then s else if s ? ${builtins.head path} then attrByPath (builtins.tail path) d s.${builtins.head path} else d;
    zipListsWith = f: a: b: builtins.genList (i: f (builtins.elemAt a i) (builtins.elemAt b i)) (builtins.length a);
    splitString = sep: s: builtins.filter builtins.isString (builtins.split "\\${sep}" s);
  };
in
{
  inherit lib;
  option = file: value: { _type = "option"; inherit value; declarations = [ "/module.nix" ]; definitionsWithLocations = [{ inherit file value; }]; };
}
