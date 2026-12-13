#!/usr/bin/env sh
# One-line zero-Rust installer for Challenger Light (macOS & Linux).
# Downloads the prebuilt binary from GitHub Releases — no Rust or Cargo required.
set -eu

REPO="LJ-XRPL/challenger"
DEFAULT_TAG="light-v0.4.0"
INSTALL_DIR="${HOME}/.local/bin"

OS="$(uname -s)"
ARCH="$(uname -m)"

case "${OS}:${ARCH}" in
  Darwin:arm64)  ASSET="challenger-light-macos-arm64.tar.gz" ;;
  Darwin:x86_64) ASSET="challenger-light-macos-x86_64.tar.gz" ;;
  Linux:x86_64)  ASSET="challenger-light-linux-x86_64.tar.gz" ;;
  *)
    echo "Unsupported platform: ${OS}/${ARCH}" >&2
    echo "Download manually from https://github.com/${REPO}/releases" >&2
    exit 1
    ;;
esac

# Resolve the latest light-v* release tag (GitHub /releases/latest may point to relay-v* tags).
TAG="${CHALLENGER_LIGHT_VERSION:-}"
if [ -z "$TAG" ]; then
  TAG="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases?per_page=20" 2>/dev/null \
    | grep -o '"tag_name"[[:space:]]*:[[:space:]]*"light-v[^"]*"' \
    | head -n 1 \
    | sed 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/' || true)"
fi
if [ -z "$TAG" ]; then
  TAG="$DEFAULT_TAG"
fi

URL="https://github.com/${REPO}/releases/download/${TAG}/${ASSET}"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

echo "Downloading ${ASSET} (${TAG})..."
curl -fsSL "$URL" -o "${TMP}/${ASSET}"
tar -xzf "${TMP}/${ASSET}" -C "$TMP"

mkdir -p "$INSTALL_DIR"
mv "${TMP}/challenger-light" "${INSTALL_DIR}/challenger-light"
chmod +x "${INSTALL_DIR}/challenger-light"

echo ""
echo "Installed challenger-light (${TAG}) to ${INSTALL_DIR}/challenger-light"
case ":${PATH}:" in
  *":${INSTALL_DIR}:"*) ;;
  *) echo "Add to PATH:  export PATH=\"\$HOME/.local/bin:\$PATH\"" ;;
esac
echo "Run it with:  ${INSTALL_DIR}/challenger-light"
