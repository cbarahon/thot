# Start Alpine with no-kvmapf, which Thot's nested-KVM workaround needs.
# Images from Alpine 3.24.2 start with Limine, and earlier ones with extlinux.
record=/var/lib/thot-preparation/kernel-command-line.txt

fail() {
  echo "Alpine kernel options: $*" >&2
  exit 1
}

limine=/boot/limine/limine.conf
if [ -f "$limine" ]; then
  # Kernel updates keep this file, because the kernel has the same name in every version.
  sed -i '/^[[:space:]]*cmdline:/ { /[[:space:]]no-kvmapf\([[:space:]]\|$\)/! s/$/ no-kvmapf/; }' "$limine" \
    || fail 'cannot change limine.conf'
  # Nobody chooses an entry in a student VM, so do not wait at the menu.
  sed -i 's/^timeout:.*/timeout: 0/' "$limine" || fail 'cannot change limine.conf'
  grep -E '^[[:space:]]*cmdline:' "$limine" > "$record" || fail 'limine.conf has no kernel command line'
elif [ -f /etc/update-extlinux.conf ]; then
  # Change the source configuration, so that update-extlinux keeps it when the kernel is updated.
  grep -q '^default_kernel_opts="' /etc/update-extlinux.conf || fail 'default_kernel_opts is missing'
  if ! grep -Eq '^default_kernel_opts="([^\"]* )?no-kvmapf([[:space:]]|\")' /etc/update-extlinux.conf; then
    sed -i '/^default_kernel_opts="/ s/"$/ no-kvmapf"/' /etc/update-extlinux.conf \
      || fail 'cannot change update-extlinux.conf'
  fi
  update-extlinux || fail 'cannot generate the extlinux configuration'
  grep -E '^[[:space:]]*APPEND[[:space:]]' /boot/extlinux.conf > "$record" \
    || fail 'extlinux.conf has no kernel command line'
else
  fail 'the image starts with neither Limine nor extlinux'
fi
if grep -Ev '[[:space:]]no-kvmapf([[:space:]]|$)' "$record" >&2; then
  fail 'no-kvmapf is missing from a kernel command line'
fi
