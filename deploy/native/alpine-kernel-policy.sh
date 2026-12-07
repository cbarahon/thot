# Keep Thot's nested-KVM workaround in Alpine's source configuration so
# update-extlinux preserves it when kernel packages are upgraded.
if [ ! -f /etc/update-extlinux.conf ] || ! grep -q '^default_kernel_opts="' /etc/update-extlinux.conf; then
  echo 'Alpine extlinux kernel options are unavailable' >&2
  exit 1
fi
if ! grep -Eq '^default_kernel_opts="([^\"]* )?no-kvmapf([[:space:]]|\")' /etc/update-extlinux.conf; then
  if ! sed -i '/^default_kernel_opts="/ s/"$/ no-kvmapf"/' /etc/update-extlinux.conf; then
    echo 'cannot persist no-kvmapf in update-extlinux.conf' >&2
    exit 1
  fi
fi
if ! update-extlinux; then
  echo 'cannot regenerate Alpine extlinux configuration' >&2
  exit 1
fi
if ! grep -Eq '^[[:space:]]*APPEND[[:space:]].*[[:space:]]no-kvmapf([[:space:]]|$)' /boot/extlinux.conf; then
  echo 'no-kvmapf is missing from generated Alpine kernel command line' >&2
  exit 1
fi
grep -E '^[[:space:]]*APPEND[[:space:]]' /boot/extlinux.conf > /var/lib/thot-preparation/kernel-command-line.txt || exit 1
