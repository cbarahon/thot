#!/usr/bin/env bash
# Install only the on-demand user-agent distribution. Project data is never removed.
# Author: Thot maintainers; created 2026-12-13; last edited 2026-12-13.
set -euo pipefail
# Print an installer error and terminate before changing installed files.
fail(){ echo "thot installer: $*" >&2; exit 1; }
# Warn when a run is active, because it reads the programs that are about to be replaced.
# The parameter is the folder with the state of the processes, which only the tests change.
warn_active_run(){
 if grep -qsx thot-engine "${1:-/proc}"/[0-9]*/comm; then
  echo "thot installer: warning: a Thot run is active on this computer. Its remaining tests can fail when its programs are replaced. Next time, let the run finish or stop it with 'thot cancel' first." >&2
 fi
}
[[ $(id -u) == 0 ]] || fail "run the installer as root; assessment itself runs as your ordinary account"
[[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] || fail "this distribution requires x86-64 Linux"
if [[ ${1:-} == --uninstall ]]; then
 [[ $# == 1 ]] || fail "usage: $0 --uninstall (project data and caches are preserved)"
 rm -f /usr/local/bin/thot /usr/local/bin/thot-engine /etc/systemd/user/thot-local-agent.service
 for item in thot thot-engine thot-alpine-agent thot-debian-agent thot-test-bash thot-test-disk thot-test-libvirt thot-test-output-fixture thot-test-stats thot-test-network thot-test-ssh thot-test-http thot-test-rest thot-test-bash.json thot-test-disk.json thot-test-libvirt.json thot-test-output-fixture.json thot-test-stats.json thot-test-network.json thot-test-ssh.json thot-test-http.json thot-test-rest.json catalogue.json tests.json platforms.json; do rm -f "/usr/local/share/thot/plan-catalog/$item"; done
 for item in catalogue.json thot-test-bash.json thot-test-disk.json thot-test-libvirt.json thot-test-output-fixture.json thot-test-stats.json thot-test-network.json thot-test-ssh.json thot-test-http.json thot-test-rest.json; do rm -f "/usr/local/share/thot/native/$item"; done
 rm -f /usr/local/share/thot/native/builtin/debian-libvirt.sh /usr/local/share/thot/builtin/debian-libvirt.sh /etc/thot/platforms/debian-libvirt.yaml /etc/thot/platforms/local.yaml
 echo "Removed on-demand binaries and user unit. Project files, settings and caches were preserved."
 exit 0
fi
for command_name in curl sha256sum python3 install systemctl ldd; do command -v "$command_name" >/dev/null || fail "missing prerequisite: $command_name"; done
[[ -d /run/systemd/system ]] || fail "a systemd user manager is required"
for retired_service in thotd thot-virtualbox-agent; do
 if systemctl is-active --quiet "$retired_service.service" || systemctl is-active --quiet "$retired_service.socket"; then
  fail "finish old work and stop $retired_service.service and .socket before installing the migrated product"
 fi
done
stage_dir=$(mktemp -d)
trap 'rm -rf "$stage_dir"' EXIT
asset=thot-linux-x86_64-unknown-linux-gnu.tar.gz
if [[ ${1:-} == --archive ]]; then
 [[ $# == 2 ]] || fail "usage: $0 --archive RELEASE_ARCHIVE (with sibling SHA256SUMS)"
 cp -- "$2" "$stage_dir/$asset"
 cp -- "$(dirname "$2")/SHA256SUMS" "$stage_dir/SHA256SUMS"
else
 [[ $# == 0 ]] || fail "usage: $0 [--archive RELEASE_ARCHIVE | --uninstall]"
 version=${THOT_VERSION:-latest}
 if [[ $version == latest ]]; then
  release_url=https://github.com/cbarahon/thot/releases/latest/download
  echo "thot installer: 'latest' leaves out test releases (v0.x). To install one: sudo THOT_VERSION=vX.Y.Z bash $0" >&2
 else [[ $version =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "invalid THOT_VERSION"; release_url="https://github.com/cbarahon/thot/releases/download/$version"; fi
 curl --fail --location --silent --show-error --retry 3 "$release_url/$asset" -o "$stage_dir/$asset"
 curl --fail --location --silent --show-error --retry 3 "$release_url/SHA256SUMS" -o "$stage_dir/SHA256SUMS"
fi
python3 - "$stage_dir" "$asset" <<'PY'
import sys,hashlib,tarfile,json,os,re,struct
from pathlib import Path
def digest_file(path):
 digest=hashlib.sha256()
 with path.open('rb') as source:
  for chunk in iter(lambda:source.read(1024*1024),b''):digest.update(chunk)
 return digest.hexdigest()
root=Path(sys.argv[1]);asset=sys.argv[2]
checks=[line.split() for line in (root/'SHA256SUMS').read_text().splitlines()]
checks=[p[0] for p in checks if len(p)==2 and p[1]==asset]
if len(checks)!=1 or digest_file(root/asset)!=checks[0]:raise SystemExit('archive checksum mismatch')
expected={'thot','thot-engine','thot-alpine-agent','thot-debian-agent','thot-test-bash','thot-test-disk','thot-test-libvirt','thot-test-output-fixture','thot-test-stats','thot-test-bash.json','thot-test-disk.json','thot-test-libvirt.json','thot-test-output-fixture.json','thot-test-stats.json','thot-test-network','thot-test-ssh','thot-test-http','thot-test-rest','thot-test-network.json','thot-test-ssh.json','thot-test-http.json','thot-test-rest.json','catalogue.json','tests.json','platforms.json','defaults.yaml','alpine.yaml','debian-libvirt.yaml','local.yaml','debian-libvirt.sh','thot-local-agent.service','VERSION'}
with tarfile.open(root/asset) as archive:
 members=archive.getmembers()
 if len(members)!=len(expected) or {m.name for m in members}!=expected or any(not m.isfile() or m.size>256*1024*1024 for m in members):raise SystemExit('unexpected, duplicate or unsafe release member')
 for m in members:
  path=root/m.name
  with archive.extractfile(m) as source,path.open('wb') as output:
   while chunk:=source.read(1024*1024):output.write(chunk)
  path.chmod(0o755 if m.name in {'thot','thot-engine','thot-alpine-agent','thot-debian-agent','thot-test-bash','thot-test-disk','thot-test-libvirt','thot-test-output-fixture','thot-test-stats','thot-test-network','thot-test-ssh','thot-test-http','thot-test-rest'} else 0o644)
version=(root/'VERSION').read_text().strip()
if not re.fullmatch(r'v\d+\.\d+\.\d+',version):raise SystemExit('invalid release version')
for file in ['tests.json','platforms.json']:
 value=json.loads((root/file).read_text())
 if value.get('schema_version')!=1:raise SystemExit('unsupported catalog')
 entries=value['entries']
 if len({e['id'] for e in entries})!=len(entries):raise SystemExit('duplicate catalog identity')
 if {e['id'] for e in entries}!=({'kvm-alpine','kvm-debian','local'} if file=='platforms.json' else {'delivery/acquire','delivery/transfer','delivery/release','bash/run','libvirt/import_ova','libvirt/boot_capture','libvirt/start_vm','libvirt/stop_vm','libvirt/destroy_vm','ova/inspect_disks','libguestfs/disk_info','libguestfs/linux_tinycore_info','libguestfs/linux_rootfs_info','libguestfs/windows_system_info','test/output_fixture','stats/regex_extract','stats/yaml_extract','aggr/select','aggr/join','import/csv','network/nmap','ssh/get_host_info','http/request','http/collect','rest/request','rest/collect','rest/request_from_result'}):raise SystemExit('unexpected catalog contracts')
 for e in entries:
  identities=[e[key] for key in ['binary','provider','agent','engine'] if key in e]
  identities.extend(impl['binary'] for impl in e.get('implementations',{}).values())
  for spec in identities:
   if spec['package'] not in {'thot','thot-engine','thot-alpine-agent','thot-debian-agent','thot-test-bash','thot-test-disk','thot-test-libvirt','thot-test-output-fixture','thot-test-stats','thot-test-network','thot-test-ssh','thot-test-http','thot-test-rest'} or spec['build']!=version[1:] or digest_file(root/spec['package'])!=spec['sha256']:raise SystemExit('catalog binary identity mismatch')
for name in ['thot-alpine-agent','thot-debian-agent','thot-test-bash','thot-test-disk','thot-test-libvirt','thot-test-output-fixture','thot-test-stats','thot-test-network','thot-test-ssh','thot-test-http','thot-test-rest']:
 data=(root/name).read_bytes()
 if data[:7]!=b'\x7fELF\x02\x01\x01' or struct.unpack_from('<H',data,18)[0]!=62:raise SystemExit('invalid native ELF target')
 offset=struct.unpack_from('<Q',data,32)[0];size,count=struct.unpack_from('<HH',data,54)
 if any(struct.unpack_from('<I',data,offset+i*size)[0]==3 for i in range(count)):raise SystemExit('guest binaries must be static')
PY
for binary in thot thot-engine; do
 dependency_report=$(ldd "$stage_dir/$binary" 2>&1) || fail "cannot inspect runtime libraries for $binary"
 [[ $dependency_report != *"not found"* ]] || fail "install missing runtime libraries for $binary: $dependency_report"
done
warn_active_run
install -d -m755 /usr/local/bin /usr/local/share/thot/plan-catalog /usr/local/share/thot/native/builtin /etc/systemd/user /etc/thot/platforms
for binary in thot thot-engine; do
 install -m755 "$stage_dir/$binary" "/usr/local/bin/$binary.new"
 mv -f "/usr/local/bin/$binary.new" "/usr/local/bin/$binary"
done
for item in thot thot-engine thot-alpine-agent thot-debian-agent thot-test-bash thot-test-disk thot-test-libvirt thot-test-output-fixture thot-test-stats thot-test-network thot-test-ssh thot-test-http thot-test-rest; do install -m755 "$stage_dir/$item" "/usr/local/share/thot/plan-catalog/$item"; done
for item in tests.json platforms.json catalogue.json thot-test-bash.json thot-test-disk.json thot-test-libvirt.json thot-test-output-fixture.json thot-test-stats.json thot-test-network.json thot-test-ssh.json thot-test-http.json thot-test-rest.json; do install -m644 "$stage_dir/$item" "/usr/local/share/thot/plan-catalog/$item"; done
for item in catalogue.json thot-test-bash.json thot-test-disk.json thot-test-libvirt.json thot-test-output-fixture.json thot-test-stats.json thot-test-network.json thot-test-ssh.json thot-test-http.json thot-test-rest.json; do install -m644 "$stage_dir/$item" "/usr/local/share/thot/native/$item"; done
install -m644 "$stage_dir/thot-local-agent.service" /etc/systemd/user/thot-local-agent.service
install -m644 "$stage_dir/defaults.yaml" /etc/thot/defaults.yaml
install -m644 "$stage_dir/alpine.yaml" /etc/thot/platforms/alpine.yaml
install -m644 "$stage_dir/debian-libvirt.yaml" /etc/thot/platforms/debian-libvirt.yaml
install -m644 "$stage_dir/local.yaml" /etc/thot/platforms/local.yaml
install -m644 "$stage_dir/debian-libvirt.sh" /usr/local/share/thot/native/builtin/debian-libvirt.sh
rm -f /usr/local/share/thot/builtin/debian-libvirt.sh
# Retire executable entry points only. Preserve every old project, VM and account.
rm -f /usr/local/sbin/thotd /usr/local/sbin/thot-virtualbox-agent /usr/local/bin/thot-alpine-agent
for retired_service in thotd thot-virtualbox-agent; do
 systemctl disable "$retired_service.service" "$retired_service.socket" 2>/dev/null || true
 rm -f "/etc/systemd/system/$retired_service.service" "/etc/systemd/system/$retired_service.socket"
done
systemctl daemon-reload
echo "Installed Thot $(cat "$stage_dir/VERSION"). Run thot validate and thot run as your ordinary account."
echo "No daemon or boot activation was started. Thot never changes systemd lingering."
