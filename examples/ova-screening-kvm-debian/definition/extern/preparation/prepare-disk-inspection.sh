#!/bin/sh
# Purpose: Prepare the Debian screening guest for disk inspection in Thot.
# Author: Carlos; created 2026-12-07; last edited 2026-12-14.
set -eu

# Report a preparation error and terminate with a failure status.
# Parameters: one or more words describing the failure.
fail() {
  echo "Debian disk-inspection preparation: $*" >&2
  exit 1
}

[ "$(id -u)" = 0 ] || fail 'run this preparation script as root'
for command_name in guestfish virt-filesystems virt-inspector qemu-img tesseract python3 runuser useradd userdel usermod timeout bash; do
  command -v "$command_name" >/dev/null 2>&1 || fail "required command '$command_name' is missing; install the Debian guestfs and OCR preparation packages"
done
getent group libvirt >/dev/null 2>&1 || fail 'the Debian libvirt preparation did not create the libvirt group'
getent group kvm >/dev/null 2>&1 || fail 'the Debian libvirt preparation did not create the kvm group'
getent group libvirt-qemu >/dev/null 2>&1 || fail 'the Debian libvirt package did not create the libvirt-qemu group'
id -G thot-student | tr ' ' '\n' | grep -qx "$(getent group libvirt | cut -d: -f3)" \
  || fail 'the Thot student account cannot manage nested libvirt guests through PolicyKit'
id -G thot-student | tr ' ' '\n' | grep -qx "$(getent group libvirt-qemu | cut -d: -f3)" \
  || fail 'the Thot student account cannot grant nested QEMU access to sparse boot overlays'
test -r /usr/share/OVMF/OVMF_CODE_4M.fd || fail 'Debian OVMF code firmware is missing'
test -r /usr/share/OVMF/OVMF_VARS_4M.fd || fail 'Debian OVMF variables firmware is missing'
languages=$(tesseract --list-langs 2>/dev/null)
for language in eng spa cat; do
  printf '%s\n' "$languages" | grep -qx "$language" \
    || fail "Tesseract language data '$language' is missing; install tesseract-ocr-$language"
done

# Image customization has no outer guest KVM device. Validate installed tools here;
# run the disposable-image and OCR workload after boot on an accelerated Debian guest.
if [ "${THOT_IMAGE_CUSTOMIZATION:-0}" = 1 ]; then
  printf 'disk-inspection-tools-ready guestfish=%s virt-filesystems=%s virt-inspector=%s tesseract=%s\n' \
    "$(guestfish --version)" "$(virt-filesystems --version)" \
    "$(virt-inspector --version)" "$(tesseract --version | head -n 1)"
  exit 0
fi

scratch=$(mktemp -d)
test_user=thot-check-$$
# Remove the temporary smoke-test account and its private scratch directory.
# Parameters: none; uses the test_user and scratch variables from the caller.
cleanup() {
  userdel "$test_user" >/dev/null 2>&1 || true
  rm -rf "$scratch"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
useradd --system --no-create-home --home-dir "$scratch" --shell /usr/sbin/nologin \
  --groups libvirt,kvm "$test_user" || fail 'cannot create the unprivileged guestfs smoke-test account'
chown "$test_user" "$scratch"
chmod 0700 "$scratch"
if [ "${THOT_IMAGE_CUSTOMIZATION:-0}" != 1 ]; then
  runuser -u "$test_user" -- test -r /dev/kvm -a -w /dev/kvm \
    || fail 'the unprivileged inspection account cannot read and write /dev/kvm through its kvm group'
fi

runuser -u "$test_user" -- env HOME="$scratch" LC_ALL=C bash -s -- "$scratch" <<'EOF'
set -eu
cd "$1"

timeout -k 5 120 guestfish -N fixture.raw=fs:ext4:128M exit
qemu-img convert -f raw -O vdi fixture.raw fixture.vdi
qemu-img convert -f raw -O qcow2 fixture.raw fixture.qcow2

for format in vdi qcow2; do
  image="fixture.$format"
  timeout -k 5 120 virt-filesystems --format="$format" --all --long --uuid --csv -a "$image" >"$format-storage.csv"
  grep -q ',filesystem,ext4,' "$format-storage.csv" || {
    echo "virt-filesystems did not identify ext4 in $format" >&2
    exit 1
  }
  timeout -k 5 120 guestfish --ro --format="$format" -a "$image" -- run : list-filesystems >/dev/null
  timeout -k 5 120 virt-inspector --format="$format" -a "$image" >"$format-roots.xml"
done

python3 - <<'PY'
from PIL import Image, ImageDraw, ImageFont

image = Image.new("RGB", (900, 180), "white")
draw = ImageDraw.Draw(image)
font = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 72)
draw.text((24, 40), "THOT OCR CHECK", font=font, fill="black")
image.save("ocr-smoke.png")
PY
tesseract ocr-smoke.png stdout --psm 7 2>ocr-stderr.txt | tee ocr.txt
grep -qi 'THOT OCR CHECK' ocr.txt || {
  cat ocr-stderr.txt >&2
  echo 'Tesseract did not recognize the synthetic English OCR fixture' >&2
  exit 1
}
EOF

printf 'guestfs-ready guestfish=%s virt-filesystems=%s virt-inspector=%s tesseract=%s\n' \
  "$(guestfish --version)" "$(virt-filesystems --version)" \
  "$(virt-inspector --version)" "$(tesseract --version | head -n 1)"
