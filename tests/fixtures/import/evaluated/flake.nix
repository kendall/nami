{
  inputs.secrets.url = "git+ssh://git@example.invalid/ada/secrets";

  outputs = { self, secrets }:
    let
      inherit (import ./lib.nix) lib option;
      mine = option "${self}/hosts.nix";
      nixpkgs = import ./nixpkgs { system = "x86_64-linux"; overlays = [ ]; config = { }; };
    in
    {
      nixosConfigurations.laptop = {
        inherit lib;
        pkgs = { path = ./nixpkgs; stdenv.hostPlatform.system = "x86_64-linux"; };
        config.sops.secrets.token = { sopsFile = "${secrets}/token.yaml"; path = "/run/secrets/token"; };
        options = {
          time.timeZone = mine "Europe/Copenhagen";
          sops.secrets = mine { };
          i18n.defaultLocale = option "/nixpkgs/i18n.nix" "en_US.UTF-8";
          networking = {
            hostName = mine "laptop";
            # An error nothing can catch, and a value from the input that isn't there.
            domain = mine (abort "no domain");
            hostId = mine secrets.hosts.laptop.id;
          };
          environment.systemPackages = mine [
            (nixpkgs.jq // { drvAttrs.patches = [ ./hosts/fix.patch ]; })
            # The same step, with another build of what it names.
            (nixpkgs.hello // { drvAttrs.postInstall = "ln -s /nix/store/11111111111111111111111111111111-x y"; })
            (nixpkgs.bat // { drvAttrs.postInstall = "true"; })
            (nixpkgs.bat // { pname = "tool"; name = "tool-1.0"; meta.position = "${self}/hosts/tower.nix:3"; })
            { type = "derivation"; name = "greet"; drvAttrs = { text = "#!/bin/sh\necho hi\n"; destination = "/bin/greet"; }; }
          ];
          environment.variables = option "<unknown-file>" { EDITOR = "nvim"; COLOR = { outPath = "red"; }; TOKEN = secrets.token; };
        };
      };
      nixosConfigurations.server = {
        inherit lib;
        # As an older nixpkgs has an option.
        options.networking.hostName = { _type = "option"; files = [ "${self}/server.nix" ]; definitions = [ "server" ]; };
        # A service, whose module (/module.nix) writes a unit.
        options.services.web = { enable = mine true; port = mine 80; };
        options.systemd.services = option "/module.nix" { web = { }; };
        config.systemd.services.web = {
          enable = true;
          environment.PORT = 80;
          path = [ ];
          wantedBy = [ "multi-user.target" ];
          requiredBy = [ ];
          startAt = [ ];
          unitConfig.Description = "Web";
          serviceConfig = { ExecStart = "/bin/web"; User = null; };
        };
      };
      # Put together from the input: with what it adds left out.
      nixosConfigurations.tower = { inherit lib; config = { }; options = assert builtins.isAttrs secrets.hosts.${"tower"}; { time.timeZone = mine "UTC"; }; };
      darwinConfigurations.mini = { inherit lib; config = { }; options.homebrew = { enable = mine true; casks = mine [ "iina" ]; }; };
      # A module of the input that isn't there does nothing.
      homeConfigurations."ada@laptop" = assert secrets.homeModules.default == { }; { inherit lib; config.home = { homeDirectory = "/home/ada"; file = { }; }; options.home.sessionVariables = mine { PAGER = "less"; }; };
    };
}
