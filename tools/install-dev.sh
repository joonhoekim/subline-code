#!/usr/bin/env bash
# Install the NixOS development commands without changing the system profile.
set -euo pipefail
if (( $# )); then
    echo 'Usage: [SLT_SOURCE=CHECKOUT] [PREFIX=DIR] tools/install-dev.sh'
    if [[ $# == 1 && ( $1 == --help || $1 == -h ) ]]; then exit 0; fi
    exit 2
fi
root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
slt=$(cd -- "${SLT_SOURCE:-"$root/../subline-terminal"}" && pwd -P)
prefix=${PREFIX:-"$HOME/.local"}
bin="$prefix/bin"
package="$prefix/share/slc-dev"
if [[ $prefix != /* || ! -f "$slt/flake.nix" ]]; then
    echo 'Expected an absolute PREFIX and a subline-terminal flake in SLT_SOURCE' >&2
    exit 1
fi
for name in slc slt-dev; do
    if [[ -e $bin/$name || -L $bin/$name ]] && [[ $(readlink "$bin/$name") != "$package/bin/$name" ]]; then
        echo "Refusing to replace $bin/$name" >&2
        exit 1
    fi
done
if [[ -e $package || -L $package ]] && [[ $(readlink "$package") != /nix/store/*-slc-dev ]]; then
    echo "Refusing to replace $package" >&2
    exit 1
fi

slc=$(SLT_SOURCE="$slt" "$root/tools/package-slc" --client-only)
mkdir -p "$bin" "$prefix/share"
nix build --impure --no-write-lock-file --out-link "$package" \
    --file "$root/tools/dev-package.nix" --argstr slt "$slt" \
    --argstr slc "$slc"
for name in slc slt-dev; do
    if [[ ! -L $bin/$name ]]; then
        ln -s "$package/bin/$name" "$bin/$name"
    fi
    echo "Installed $bin/$name"
done
