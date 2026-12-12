#!/bin/sh
set -eu

fail() {
  echo "Debian nested libvirt setup: $*" >&2
  exit 1
}

command -v systemctl >/dev/null 2>&1 || fail 'systemd is required in the Debian guest'
getent group libvirt >/dev/null 2>&1 || groupadd --system libvirt || fail 'cannot create libvirt group'
getent group kvm >/dev/null 2>&1 || groupadd --system kvm || fail 'cannot create kvm group'

if grep -qw vmx /proc/cpuinfo; then
  kvm_module=kvm_intel
elif grep -qw svm /proc/cpuinfo; then
  kvm_module=kvm_amd
else
  fail 'nested virtualization CPU support is unavailable in Debian'
fi
modprobe "$kvm_module" || fail "cannot load $kvm_module"
test -c /dev/kvm || fail 'nested KVM device is unavailable'
install -d -m 0755 /etc/modules-load.d
printf '%s\n' "$kvm_module" > /etc/modules-load.d/thot-kvm.conf
if id libvirt-qemu >/dev/null 2>&1; then
  usermod -aG kvm libvirt-qemu || fail 'cannot grant QEMU access to the KVM device'
fi

for config in /etc/libvirt/libvirtd.conf /etc/libvirt/virtqemud.conf; do
  test -f "$config" || continue
  sed -i -E \
    '/^[[:space:]]*unix_sock_group[[:space:]]*=/d; /^[[:space:]]*unix_sock_rw_perms[[:space:]]*=/d' \
    "$config"
  cat >>"$config" <<'EOF'
unix_sock_group = "libvirt"
unix_sock_rw_perms = "0770"
EOF
done

install -d -m 0755 /etc/polkit-1/rules.d
cat >/etc/polkit-1/rules.d/50-thot-libvirt.rules <<'EOF'
polkit.addRule(function(action, subject) {
    if (action.id == "org.libvirt.unix.manage" && subject.isInGroup("libvirt")) {
        return polkit.Result.YES;
    }
});
EOF

install -d -m 0755 /etc/systemd/system/libvirtd.socket.d
cat >/etc/systemd/system/libvirtd.socket.d/thot.conf <<'EOF'
[Socket]
SocketGroup=libvirt
SocketMode=0660
EOF
systemctl daemon-reload

systemctl start polkit.service || fail 'cannot start PolicyKit'
systemctl enable --now virtlogd.socket || fail 'cannot start virtlogd socket'
if systemctl cat virtlockd.socket >/dev/null 2>&1; then
  systemctl enable --now virtlockd.socket || fail 'cannot start virtlockd socket'
elif systemctl cat virtlockd.service >/dev/null 2>&1; then
  systemctl start virtlockd.service || fail 'cannot start virtlockd service'
fi
systemctl enable --now libvirtd.socket || fail 'cannot start libvirtd socket'
systemctl enable --now libvirtd.service || fail 'cannot start libvirtd'

mkdir -p /work
chmod 0755 /work
network_xml=/usr/share/libvirt/networks/default.xml
test -r "$network_xml" || fail 'libvirt default network XML is missing'
third_octet=124
while [ "$third_octet" -lt 255 ]; do
  subnet="192.168.$third_octet.0/24"
  if ! ip -4 route show exact "$subnet" | grep -q . \
    && ! ip -4 address show | grep -q "192.168.$third_octet."; then
    break
  fi
  third_octet=$((third_octet + 1))
done
[ "$third_octet" -lt 255 ] || fail 'cannot find a non-overlapping subnet for nested libvirt'
network_prefix="192.168.$third_octet"
if virsh -c qemu:///system net-info default >/dev/null 2>&1; then
  if virsh -c qemu:///system net-info default | grep -Eq '^[[:space:]]*Active:[[:space:]]+yes'; then
    virsh -c qemu:///system net-destroy default || fail 'cannot stop overlapping default network'
  fi
  virsh -c qemu:///system net-undefine default || fail 'cannot replace packaged default network'
fi
private_network_xml=/run/thot-libvirt-default.xml
sed "s/192\\.168\\.122/$network_prefix/g" "$network_xml" > "$private_network_xml"
virsh -c qemu:///system net-define "$private_network_xml" || fail 'cannot define isolated nested libvirt network'
rm -f "$private_network_xml"
virsh -c qemu:///system net-autostart default || fail 'cannot enable libvirt default network at boot'
if ! virsh -c qemu:///system net-info default | grep -Eq '^[[:space:]]*Active:[[:space:]]+yes'; then
  virsh -c qemu:///system net-start default || fail 'cannot start libvirt default network'
fi

socket=/run/libvirt/libvirt-sock
test -S "$socket" || fail "libvirt socket is missing at $socket"
socket_group=$(stat -c %G "$socket")
mode=$(stat -c %a "$socket")
if [ "$socket_group" = libvirt ]; then
  case "$mode" in
    660|770) ;;
    *) fail "libvirt socket group permissions are too restrictive or broad (mode=$mode)" ;;
  esac
elif [ "$socket_group" = root ] && [ "$mode" = 666 ] \
  && grep -q 'subject.isInGroup("libvirt")' /etc/polkit-1/rules.d/50-thot-libvirt.rules; then
  : # Debian's socket-activated default delegates management authorization to PolicyKit.
else
  fail "libvirt socket access is not restricted to the libvirt group (group=$socket_group mode=$mode)"
fi
virsh -c qemu:///system uri || fail 'system libvirt connection failed'
virsh -c qemu:///system capabilities >/dev/null || fail 'cannot query libvirt capabilities'
command -v qemu-img >/dev/null 2>&1 || fail 'qemu-img is unavailable'
command -v qemu-system-x86_64 >/dev/null 2>&1 || fail 'qemu-system-x86_64 is unavailable'
qemu-system-x86_64 -accel help 2>&1 | grep -q kvm || fail 'QEMU does not expose KVM acceleration'
test -r /usr/share/OVMF/OVMF_CODE_4M.fd || fail 'Debian OVMF code firmware is missing'
test -r /usr/share/OVMF/OVMF_VARS_4M.fd || fail 'Debian OVMF variables template is missing'
printf 'libvirt-ready socket=%s group=%s mode=%s accel=kvm\n' \
  "$socket" "$socket_group" "$mode"
