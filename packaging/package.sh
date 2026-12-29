#!/usr/bin/env bash
# Stage one complete on-demand distribution. No legacy binaries or credentials.
set -euo pipefail
[[ $# == 3 ]] || { echo "usage: $0 HOST_BINARY_DIR STATIC_BINARY_DIR DIST_DIR" >&2; exit 1; }
host_bins=$(realpath "$1")
static_bins=$(realpath "$2")
dist_dir=$(realpath -m "$3")
repository_root=$(cd "$(dirname "$0")/.." && pwd)
package_dir=$(mktemp -d)
trap 'rm -rf "$package_dir"' EXIT
mkdir -p "$dist_dir"
for binary in thot thot-engine; do install -m755 "$host_bins/$binary" "$package_dir/$binary"; done
for binary in thot-alpine-agent thot-debian-agent thot-test-bash thot-test-disk thot-test-libvirt thot-test-output-fixture thot-test-stats thot-test-network thot-test-ssh thot-test-http thot-test-rest; do
    install -m755 "$static_bins/$binary" "$package_dir/$binary"
done
install -m644 "$repository_root/deploy/thot-local-agent.service" "$package_dir/"
install -m644 "$repository_root/deploy/defaults.yaml" "$package_dir/defaults.yaml"
install -m644 "$repository_root/deploy/platforms/alpine.yaml" "$package_dir/alpine.yaml"
install -m644 "$repository_root/deploy/platforms/debian-libvirt.yaml" "$package_dir/debian-libvirt.yaml"
install -m644 "$repository_root/deploy/platforms/local.yaml" "$package_dir/local.yaml"
install -m644 "$repository_root/deploy/native/debian-libvirt.sh" "$package_dir/debian-libvirt.sh"
version=$(awk '/^\[workspace.package\]/{active=1;next} /^\[/{active=0} active && /^version = /{gsub(/"/,"",$3);print $3;exit}' "$repository_root/Cargo.toml")
printf 'v%s\n' "$version" > "$package_dir/VERSION"
python3 "$repository_root/packaging/native-tests/catalogue.py" "$package_dir" "$version"
python3 "$repository_root/packaging/native-tests/catalogue.py" "$package_dir" "$version" --verify
install -m755 "$repository_root/deploy/install.sh" "$dist_dir/thot-install.sh"
tar -C "$package_dir" -czf "$dist_dir/thot-linux-x86_64-unknown-linux-gnu.tar.gz" \
 thot thot-engine thot-alpine-agent thot-debian-agent thot-test-bash thot-test-disk thot-test-libvirt thot-test-output-fixture thot-test-stats thot-test-network thot-test-ssh thot-test-http thot-test-rest \
 thot-test-bash.json thot-test-disk.json thot-test-libvirt.json thot-test-output-fixture.json thot-test-stats.json thot-test-network.json thot-test-ssh.json thot-test-http.json thot-test-rest.json catalogue.json tests.json platforms.json \
 defaults.yaml alpine.yaml debian-libvirt.yaml local.yaml debian-libvirt.sh thot-local-agent.service VERSION
(cd "$dist_dir" && sha256sum thot-linux-x86_64-unknown-linux-gnu.tar.gz thot-install.sh > SHA256SUMS)
