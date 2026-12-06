#!/bin/sh
set -eu

# Run after libvirt preparation, in the Alpine baseline. The configured
# repositories must provide the CLI tools, English OCR data, and a bootable
# libguestfs appliance.
apk add 'cmd:guestfish' 'cmd:virt-filesystems' 'cmd:virt-inspector' \
  tesseract-ocr tesseract-ocr-data-eng
command -v qemu-img >/dev/null
command -v tesseract >/dev/null
test "$(id -u thot)" = 1001
test "$(id -g thot)" = 1001

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
chown thot:thot "$scratch"
chmod 0700 "$scratch"
su -s /bin/sh thot -c '
    set -eu
    cd "$1"
    export LC_ALL=C
    timeout -k 5 120 guestfish -N fixture.raw=fs:ext4:128M exit
    qemu-img convert -f raw -O vdi fixture.raw fixture.vdi
    timeout -k 5 120 virt-filesystems --format=vdi --all --long --uuid --csv -a fixture.vdi >storage.csv
    grep -q ",filesystem,ext4," storage.csv
    timeout -k 5 120 guestfish --ro --format=vdi -a fixture.vdi -- run : part-list /dev/sda
    timeout -k 5 120 virt-inspector --format=vdi -a fixture.vdi >roots.xml
    tesseract --list-langs | grep -qx eng
' thot "$scratch"
