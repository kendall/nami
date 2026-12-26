# A flake called from its lock file, as Nix itself calls one, but an input that can't be fetched (a
# private repo of secrets) is a stand-in and the rest still evaluates.
#
# src: the locked copy, for fetchTree; dir: where the flake is in it. gone: lock nodes that can't be
# fetched -> { name (the input's), used (what the files take from it: attribute paths, "*" for a
# computed name) }. names: what a computed name may be. lenient: a stand-in's values are empty sets
# rather than errors, for a configuration put together from them. plain: nodes to fetch exactly as
# the lock file says.
{ src, dir ? "", gone ? { }, names ? [ ], lenient ? false, plain ? [ ] }:
let
  root = builtins.fetchTree src;
  below = p: d: if d == "" then p else p + "/" + d;
  lock = builtins.fromJSON (builtins.readFile (below root.outPath dir + "/flake.lock"));

  # An input is a node's name, or (follows) a path of inputs from the root.
  node = spec: if builtins.isList spec then at lock.root spec else spec;
  at = from: path: if path == [ ] then from else at (node lock.nodes.${from}.inputs.${builtins.head path}) (builtins.tail path);

  # A GitHub repo fetched with git is cloned with its history; the same files (the hash says so)
  # are one archive.
  archive = l:
    let
      repo = builtins.match "https://github\\.com/([^/]+)/([^/]+)/?" (l.url or "");
      name = builtins.elemAt repo 1;
      bare = builtins.match "(.*)\\.git" name;
    in
    if l.type or "" == "git" && repo != null && l ? rev && l ? narHash && !(l.submodules or false) && !(l.lfs or false) then
      { type = "github"; owner = builtins.head repo; repo = if bare == null then name else builtins.head bare; inherit (l) rev narHash; }
    else null;
  fetch = key: l:
    let a = archive l; in
    if a == null || builtins.elem key plain then builtins.fetchTree (removeAttrs l [ "dir" ])
    else (if l ? revCount then { inherit (l) revCount; } else { }) // builtins.fetchTree a;

  has = re: builtins.any (s: builtins.match ".*(${re}).*" s != null);
  standIn = key: { name, used ? [ ] }:
    let
      # A module or overlay does nothing; any other value fails, and only what uses it with it.
      leaf = path:
        if lenient || has "[mM]odule|[pP]rofile" path then { }
        else if has "[oO]verlay" path then (_: _: { })
        else throw "it needs the input ${name}, which couldn't be fetched";
      tree = path: uses:
        let
          deeper = builtins.filter (u: u != [ ]) uses;
          heads = map builtins.head deeper;
          sub = k: tree (path ++ [ k ]) (map builtins.tail (builtins.filter (u: builtins.head u == k) deeper));
          all = builtins.concatMap (k: if k == "*" then [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ] ++ names else [ k ]) heads;
        in
        if deeper == [ ] then leaf path
        else builtins.listToAttrs (map (k: { name = k; value = if builtins.elem k heads then sub k else sub "*"; }) all);
      outPath = builtins.toFile "nami-not-fetched-${builtins.replaceStrings [ "/" " " ] [ "-" "-" ] name}" "";
    in
    (if used == [ ] then { } else tree [ ] used) // { inherit outPath; sourceInfo = { inherit outPath; }; inputs = { }; _type = "flake"; };

  nodes = builtins.mapAttrs
    (key: n:
      let
        l = n.locked or { };
        relative = l.type or "" == "path" && builtins.substring 0 1 (l.path or "/") != "/";
        source =
          # (What a checkout with changes has, for a flake that shows its own commit.)
          if key == lock.root then { dirtyRev = "0000000000000000000000000000000000000000-dirty"; dirtyShortRev = "0000000-dirty"; } // root
          else if relative then let up = nodes.${at lock.root (n.parent or [ ])}; in up.sourceInfo // { outPath = up.outPath + "/" + l.path; }
          else fetch key l;
        outPath = below source.outPath (if key == lock.root then dir else l.dir or "");
        flake = import (outPath + "/flake.nix");
        inputs = builtins.mapAttrs (_: spec: nodes.${node spec}) (n.inputs or { });
        outputs = flake.outputs (inputs // { self = result; });
        result = outputs // source // { inherit outPath inputs outputs; sourceInfo = source; _type = "flake"; };
      in
      if gone ? ${key} then standIn key gone.${key}
      else if n.flake or true then result
      else source // { inherit outPath; sourceInfo = source; })
    lock.nodes;
in
nodes.${lock.root}
