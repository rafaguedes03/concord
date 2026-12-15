#!/usr/bin/env bash
# Gera server/public/concord-linux e server/public/concord.deb
set -euo pipefail
cd "$(dirname "$0")"
cargo xtask dist
echo
echo "Para instalar:  sudo apt install ./server/public/concord.deb"
