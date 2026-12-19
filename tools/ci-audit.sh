#!/usr/bin/env bash
# Public release binaries for Linux x86-64. Digests are pinned to the reviewed assets.
set -euo pipefail
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
install_checker() {
  local repository=$1 tag=$2 archive=$3 digest=$4 executable=$5
  curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 --max-time 90 \
    "https://github.com/$repository/releases/download/$tag/$archive" -o "$scratch/$archive"
  printf '%s  %s\n' "$digest" "$scratch/$archive" | sha256sum -c -
  tar -xzf "$scratch/$archive" -C "$scratch" "$executable"
}
install_checker rhysd/actionlint v1.7.12 actionlint_1.7.12_linux_amd64.tar.gz \
  8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8 actionlint
install_checker gitleaks/gitleaks v8.30.1 gitleaks_8.30.1_linux_x64.tar.gz \
  551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb gitleaks
"$scratch/actionlint" -color
"$scratch/gitleaks" git --redact --no-banner --ignore-gitleaks-allow --log-opts="HEAD" .
