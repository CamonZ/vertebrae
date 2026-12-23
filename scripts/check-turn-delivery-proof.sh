#!/usr/bin/env bash
set -euo pipefail

tools="$PWD/target/verification"
export ELAN_HOME="$tools/elan"
export PATH="$tools/bin:$ELAN_HOME/bin:$PATH"

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64)
    platform=aarch64-apple-darwin
    hax=fd7716eb410bcdf67b63e54da6857ba523f303c26c5f8fa9f8dcf0c06f91f9f1
    elan=168e74a381e01c4d6d322f04dc72ab08fec416cbfb3aaa7805f209231f61acf6
    ;;
  Linux-x86_64)
    platform=x86_64-unknown-linux-gnu
    hax=5ac30d212d682b9e4f83ae7de3611b03a9e1eb716a7c308909c166418e3941a9
    elan=797beeb1244d07a6887942f85b32b5c03339c5a69adbb24ffa6ca747eb6bd5e4
    ;;
  Linux-aarch64)
    platform=aarch64-unknown-linux-gnu
    hax=618e30d212d682b9e4f83ae7de3611b03a9e1eb716a7c308909c166418e3941a9
    elan=bcbd317af7c5b6a14c55cbaa601045f4bd2513ec36ae38cc0764bd894e270695
    ;;
  *) echo "Unsupported verification platform" >&2; exit 1 ;;
esac

install_archive() {
  local url=$1 checksum=$2 archive="$tools/${1##*/}"
  curl -fsSL --retry 3 "$url" -o "$archive"
  echo "$checksum  $archive" | shasum -a 256 -c -
  tar -xf "$archive" -C "$tools/bin"
}

mkdir -p "$tools/bin"
if [[ ! -x "$tools/bin/cargo-hax" ]]; then
  install_archive "https://github.com/pereq-dev/hax/releases/download/cargo-hax-v0.5.1/cargo-hax-$platform.tar.zst" "$hax"
fi
if [[ ! -x "$ELAN_HOME/bin/elan" ]]; then
  install_archive "https://github.com/leanprover/elan/releases/download/v4.5.0/elan-$platform.tar.gz" "$elan"
  elan-init -y --no-modify-path --default-toolchain none
fi

cd verification/turn-delivery
rm -rf proofs/lean/TurnDelivery/{Extraction,Assumptions} proofs/lean/.lake/build/lib/lean/TurnDelivery
cargo hax into lean

cd proofs/lean
if [[ ! -d .lake/packages/mathlib ]]; then
  lake exe cache get
fi
lake build TurnDelivery.Verification.ProofObligations
lake env lean ../../Check.lean
