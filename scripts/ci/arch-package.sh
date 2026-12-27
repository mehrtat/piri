#!/bin/sh
# Arch's piri-bin from a release's .deb, with contrib/linux/arch/PKGBUILD, so
# that `piri update` has a package to give pacman. On any machine with Docker:
#
#   scripts/ci/arch-package.sh target/packages
#
# Leaves piri-bin-<version>-1-x86_64.pkg.tar.zst there and adds it to
# SHA256SUMS-linux.
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
packages=$(cd "$1" && pwd)
deb=$(ls "$packages"/piri_*_amd64.deb)
version=$(basename "$deb" _amd64.deb)
# pacman's versions have no hyphen, which only a trial's (0.0.0-dev.7) does.
version=$(printf %s "${version#piri_}" | tr - _)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# makepkg takes the source that lies beside the PKGBUILD, and checks its sum.
cp "$deb" "$work/piri_${version}_amd64.deb"
sed -e "s/^pkgver=.*/pkgver=$version/" -e "s/^sha256sums=.*/sha256sums=('$(sha256sum "$deb" | cut -d' ' -f1)')/" \
  "$root/contrib/linux/arch/PKGBUILD" > "$work/PKGBUILD"
chmod -R a+rwX "$work"
# --nodeps: it is only packed here, so GTK and WebKitGTK aren't needed. The
# build stays in the container: this user couldn't delete the builder's files.
docker run --rm -v "$work:/work" -w /work ghcr.io/archlinux/archlinux:base-devel sh -ec '
  useradd -m builder
  su builder -c "BUILDDIR=/tmp/build PKGDEST=/tmp makepkg --nodeps --noconfirm"
  install -m 666 /tmp/*.pkg.tar.zst .'
cp "$work/piri-bin-$version-1-x86_64.pkg.tar.zst" "$packages/"
cd "$packages"
sha256sum "piri-bin-$version-1-x86_64.pkg.tar.zst" | tee -a SHA256SUMS-linux
