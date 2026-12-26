#!/usr/bin/env bash
# System packages for building on Ubuntu, as listed in docs/DEVELOPMENT.md.
set -euo pipefail
sudo apt-get update
sudo apt-get install -y build-essential curl file pkg-config libwebkit2gtk-4.1-dev libayatana-appindicator3-dev \
  librsvg2-dev libxdo-dev libdbus-1-dev xdg-utils openssh-server
