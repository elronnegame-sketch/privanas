#!/bin/bash
# Compile privanasd et publie la mise à jour (binaire + latest.json + maj.sh) dans /root/dist,
# servie sur le port 8000. À lancer dans le CT de construction :  ./iso/publish.sh "notes de version"
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$HERE")"
DIST=/root/dist
NOTES="${1:-}"
export HOME=/root PATH="/root/.cargo/bin:$PATH"

cd "$ROOT"
cargo build --release 2>&1 | tail -n 2
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
mkdir -p "$DIST"
cp target/release/privanasd "$DIST/privanasd"
SHA=$(sha256sum "$DIST/privanasd" | cut -d' ' -f1)
# Signature ed25519 du binaire (clé privée gardée sur cette machine de construction).
KEY=/root/privanas-signing/ed25519.pem
SIG=$(openssl pkeyutl -sign -inkey "$KEY" -rawin -in "$DIST/privanasd" | base64 -w0)
printf '{"version":"%s","file":"privanasd","sha256":"%s","sig":"%s","notes":"%s"}\n' "$VERSION" "$SHA" "$SIG" "${NOTES//\"/}" > "$DIST/latest.json"

# Script d'installation par SSH ou console : vérifie l'empreinte avant d'installer.
cat > "$DIST/maj.sh" <<EOF
#!/bin/bash
set -e
BASE=http://192.168.1.145:8000
echo "==> Telechargement de privanasd $VERSION"
curl -fsSL "\$BASE/privanasd" -o /tmp/privanasd.new
echo "$SHA  /tmp/privanasd.new" | sha256sum -c -
install -m 755 /tmp/privanasd.new /usr/local/bin/privanasd
rm -f /tmp/privanasd.new
systemctl restart privanasd
sleep 2
systemctl is-active privanasd && echo "PrivaNAS $VERSION installe."
EOF

if ! systemctl is-active --quiet privanas-dist; then
  systemctl reset-failed privanas-dist 2>/dev/null || true
  systemd-run --unit=privanas-dist --working-directory="$DIST" python3 -m http.server 8000 >/dev/null
  sleep 1
fi
echo "Publie : version $VERSION, sha256 $SHA"
