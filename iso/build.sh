#!/bin/bash
# Construit l'ISO installable de PrivaNAS.
# À lancer en root sur une Debian 13 (trixie) : VM ou CT privilégié (live-build a besoin de monter des systèmes de fichiers).
#
#   sudo ./iso/build.sh
#
# Résultat : iso/build/privanas-amd64.hybrid.iso
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$HERE")"
BUILD="$HERE/build"
DIST="${DIST:-trixie}"

if [ "$(id -u)" != 0 ]; then
  echo "Lance ce script en root (sudo ./iso/build.sh)." >&2
  exit 1
fi

echo "==> Dépendances de construction"
apt-get update
apt-get install -y --no-install-recommends \
  live-build debootstrap squashfs-tools xorriso isolinux syslinux-common \
  grub-efi-amd64-bin grub-pc-bin mtools dosfstools \
  curl ca-certificates build-essential pkg-config \
  librsvg2-bin fonts-dejavu-core

echo "==> Compilation de privanasd"
if ! command -v cargo >/dev/null 2>&1; then
  if [ ! -x "$HOME/.cargo/bin/cargo" ]; then
    curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
  fi
  export PATH="$HOME/.cargo/bin:$PATH"
fi
(cd "$ROOT" && cargo build --release)

echo "==> Préparation de live-build"
if [ -d "$BUILD" ]; then
  (cd "$BUILD" && lb clean --purge) || true
  rm -rf "$BUILD"
fi
mkdir -p "$BUILD"
cd "$BUILD"

lb config \
  --distribution "$DIST" \
  --debian-installer-distribution "$DIST" \
  --archive-areas "main contrib non-free non-free-firmware" \
  --binary-images iso-hybrid \
  --debian-installer live \
  --debian-installer-gui true \
  --firmware-binary true \
  --firmware-chroot true \
  --security true \
  --updates true \
  --memtest none \
  --image-name privanas \
  --iso-application "PrivaNAS" \
  --iso-volume "PrivaNAS" \
  --iso-publisher "PrivaNAS" \
  --bootappend-live "boot=live components locales=fr_FR.UTF-8 keyboard-layouts=fr hostname=privanas"

# Notre configuration par-dessus le squelette généré par lb config.
cp -a "$HERE/config/." config/
install -D -m 755 "$ROOT/target/release/privanasd" config/includes.chroot/usr/local/bin/privanasd
# Les permissions sont perdues si le dépôt a transité par Windows.
chmod +x config/hooks/normal/*.hook.chroot

# Canal de mise à jour pré-réglé uniquement si PRIVANAS_UPDATE_URL est fourni : les NAS installés
# depuis cette ISO se mettront alors à jour seuls (binaires signés ed25519, vérifiés par privanasd).
# Sans variable : aucun canal, l'administrateur le règle dans l'interface web.
rm -f config/includes.chroot/etc/privanas/update.json
if [ -n "${PRIVANAS_UPDATE_URL:-}" ]; then
  case "$PRIVANAS_UPDATE_URL" in
    *'"'*|*'\'*) echo "PRIVANAS_UPDATE_URL invalide (guillemet ou antislash)." >&2; exit 1 ;;
  esac
  install -d -m 700 config/includes.chroot/etc/privanas
  printf '{"url":"%s","auto":true}\n' "$PRIVANAS_UPDATE_URL" > config/includes.chroot/etc/privanas/update.json
  chmod 600 config/includes.chroot/etc/privanas/update.json
  echo "Canal de mise à jour : $PRIVANAS_UPDATE_URL (automatique)"
else
  echo "Canal de mise à jour : aucun (définir PRIVANAS_UPDATE_URL pour en pré-régler un)"
fi

echo "==> Menus de démarrage et visuel PrivaNAS"
# Nos menus remplacent ceux de live-build ; les fichiers manquants (binaires, etc.) viennent des modèles par défaut.
for b in grub-pc syslinux_common isolinux; do
  mkdir -p "config/bootloaders/$b"
  cp -rn "/usr/share/live/build/bootloaders/$b/." "config/bootloaders/$b/"
done
rsvg-convert -w 640 -h 480 "$HERE/branding/splash.svg" -o config/bootloaders/syslinux_common/splash.png
cp config/bootloaders/syslinux_common/splash.png config/bootloaders/isolinux/splash.png
rsvg-convert -w 800 -h 600 "$HERE/branding/splash.svg" -o config/bootloaders/grub-pc/splash.png
# Bandeau en haut de chaque écran de l'installateur graphique.
install -d config/includes.installer/usr/share/graphics
rsvg-convert -w 800 -h 75 "$HERE/branding/banner.svg" -o config/includes.installer/usr/share/graphics/logo_debian.png
cp config/includes.installer/usr/share/graphics/logo_debian.png config/includes.installer/usr/share/graphics/logo_debian_dark.png

echo "==> Construction de l'ISO (compte 15 à 40 minutes)"
lb build 2>&1 | tee "$BUILD/build.log"

ISO="$(ls -1 "$BUILD"/*.iso 2>/dev/null | head -n1 || true)"
if [ -z "$ISO" ]; then
  echo "La construction a échoué : voir $BUILD/build.log" >&2
  exit 1
fi

# Menus de démarrage personnalisés : un @VARIABLE@ de live-build non remplacé donnerait un menu cassé.
# Exception : GRUB remplace lui-même au démarrage @TIMEOUT_NOTIFICATION_*@ et @KEYMAP_*@ dans un
# thème, mais seulement quand le jeton constitue toute la valeur de « text ».
GRUB_TOKENS='^[[:space:]]*text[[:space:]]*=[[:space:]]*"@(TIMEOUT_NOTIFICATION|KEYMAP)_(LONG|MIDDLE|SHORT)@"[[:space:]]*$'
LEFTOVER=""
for d in "$BUILD/binary/boot/grub" "$BUILD/binary/isolinux"; do
  [ -d "$d" ] || continue
  found="$(grep -rIlE '@[A-Z_]+@' "$d" 2>/dev/null | while IFS= read -r f; do
    grep -vE "$GRUB_TOKENS" "$f" | grep -qE '@[A-Z_]+@' && echo "$f"
  done || true)"
  if [ -n "$found" ]; then
    LEFTOVER="$LEFTOVER$found"$'\n'
  fi
done
if [ -n "$LEFTOVER" ]; then
  echo "Variables live-build non remplacées dans les menus de démarrage :" >&2
  while IFS= read -r f; do
    if [ -n "$f" ]; then
      grep -nHoE '@[A-Z_]+@' "$f" >&2 || true
    fi
  done <<< "$LEFTOVER"
  echo "ISO rejetée : corrige config/bootloaders puis relance." >&2
  exit 1
fi

echo
echo "ISO prête : $ISO ($(du -h "$ISO" | cut -f1))"
