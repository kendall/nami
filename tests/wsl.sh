#!/bin/bash
# nami in WSL 2, on a real Windows (.github/workflows/wsl.yml), a step at a time:
#   prepare [no-systemd]   as root: a user, curl; systemd turned off
#   install <folder>       as the user: the web installer of this tree (<folder>/install-web.sh), then
#                          this tree's nami over the release's (<folder>/install.sh, <folder>/nami)
#   use                    after `wsl --shutdown`: packages, projects, a service, windows, uninstall
# Exits 1 with how many checks failed.
fails=0
ok() { if eval "$2"; then echo "  ok   $1"; else echo "  FAIL $1"; fails=$((fails + 1)); fi; }
say() { echo; echo "=== $*"; }
systemd() { [ -d /run/systemd/system ]; }
root_nami() { sudo /nami/bin/nami "$@"; }
case $1 in
prepare)
  apt-get update -qq; apt-get install -yqq curl sudo ca-certificates >/dev/null 2>&1
  useradd -m -s /bin/bash ada; echo 'ada ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/ada
  [ "${2:-}" != no-systemd ] || printf '[boot]\nsystemd=false\n' > /etc/wsl.conf ;;
install)
  echo "WSL $(uname -r), PID 1: $(ps -p 1 -o comm=)"
  # The installer's address and keys, as the site fills them in.
  curl -fsSL https://namios.dev/install | grep -E '^(BASE|CHANNEL|KEY|KEYS)=' > /tmp/vars
  grep -vE '^(BASE|CHANNEL|KEY|KEYS)=' "$2/install-web.sh" | sed '/^set -eu$/r /tmp/vars' > /tmp/i.sh
  NAMI_TEST=1 sh /tmp/i.sh; ok "installed" "[ $? = 0 ]"
  ok "without the desktop app" "! ls -d /nix/store/*nami-gui* >/dev/null 2>&1"
  cp "$2/nami" "$2/install.sh" /tmp/ && cd /tmp && chmod +x nami install.sh
  sudo ./install.sh ./nami; ok "this tree's nami installed" "cmp /tmp/nami /nami/bin/nami" ;;
use)
  ok "nami is there after a restart" "[ -x /nami/bin/nami ]"
  if ! systemd; then
    say "without systemd"
    root_nami install fping; ok "root installs" "fping --version"
    ok "anyone else is told what to do" "nami install jq 2>&1 | grep -q /etc/wsl.conf"
    printf '[boot]\nsystemd=true\n' | sudo tee /etc/wsl.conf >/dev/null
    [ $fails = 0 ]; exit
  fi
  ok "the store is read-only" "grep -q ' /nix/store ext4 ro' /proc/mounts"
  nami doctor
  say "packages"
  nami install jq; ok "for one user" "jq --version"
  root_nami install fping; ok "for everyone" "fping --version"
  say "projects"
  for d in "$HOME/shop" /mnt/c/shop; do
    mkdir -p "$d"; cd "$d" || exit 1
    printf 'from nixpkgs import nodejs\n\nproject shop {\n\tpackages {\n\t\tnodejs\n\t}\n}\n' > project.nami
    ok "in $d" "nami run -- node --version"
    ok "its lock in $d" "[ -s nami.lock ]"
  done
  cd || exit 1
  say "a service"
  sed -i '$d' ~/.config/nami/user.nami
  printf '\tservices {\n\t\tweb {\n\t\t\trun "sleep 1000"\n\t\t}\n\t}\n}\n' >> ~/.config/nami/user.nami
  nami apply; ok "a user's service runs" "systemctl --user is-active web"
  say "windows"
  nami install xeyes; timeout 5 xeyes; ok "an X11 window stays open" "[ $? = 124 ]"
  say "undo"
  nami undo; ok "undone" "! command -v xeyes"
  say "uninstall"
  root_nami self-uninstall --yes 2>&1 | tail -3; ok "uninstalled" "[ ! -e /nami ]" ;;
esac
[ $fails = 0 ] || { echo "$fails failed"; exit 1; }
