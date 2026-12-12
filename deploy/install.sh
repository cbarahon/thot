#!/usr/bin/env bash
# Purpose: Downloads a verified Thot release and installs its binaries and systemd service.
set -Eeuo pipefail

readonly REPOSITORY="cbarahon/thot"
readonly ASSET="thot-linux-x86_64-unknown-linux-gnu.tar.gz"
readonly INSTALL_ROOT="/usr/local"
readonly DATA_ROOT="/var/lib/thot"
readonly VERSION="${THOT_VERSION:-latest}"
UNINSTALL=false
CLEAN_UNINSTALL=false

fail() {
    echo "thot installer: $*" >&2
    exit 1
}

if [[ "${1:-}" == "--uninstall" ]]; then
    [[ "$#" -le 2 && ( "$#" -eq 1 || "${2:-}" == "--clean" ) ]] || fail "usage: $0 --uninstall [--clean]"
    [[ "$#" -eq 1 ]] || CLEAN_UNINSTALL=true
    [[ "$(id -u)" -eq 0 ]] || fail "run as root, for example: sudo bash thot-install.sh --uninstall"
    [[ -d /run/systemd/system ]] || fail "systemd is required"
    systemctl disable --now thotd.socket thotd.service thot-virtualbox-agent.socket thot-virtualbox-agent.service 2>/dev/null || true
    systemctl stop thotd.socket thotd.service thot-virtualbox-agent.socket thot-virtualbox-agent.service 2>/dev/null || true
    rm -f /etc/systemd/system/thotd.socket /etc/systemd/system/thotd.service \
        /etc/systemd/system/thot-virtualbox-agent.socket \
        /etc/systemd/system/thot-virtualbox-agent.service
    systemctl daemon-reload
    systemctl reset-failed
    rm -f "${INSTALL_ROOT}/bin/thot-engine" /etc/systemd/user/thot-local-agent.service "${INSTALL_ROOT}/bin/thot" "${INSTALL_ROOT}/bin/thot-alpine-agent" \
        "${INSTALL_ROOT}/sbin/thotd" "${INSTALL_ROOT}/sbin/thot-virtualbox-agent"
    rm -f /etc/thot/thotd.env /etc/thot/thot-virtualbox-agent.config.yaml \
        /etc/thot/sandbox-defaults.yaml
    rm -rf "${INSTALL_ROOT}/share/thot"
    if [[ "${CLEAN_UNINSTALL}" == true ]]; then
        rm -rf -- "${DATA_ROOT}" /var/lib/libvirt/images/thot-alpine-poc \
            /var/lib/libvirt/images/thot-kvm-debian /etc/thot/projects/vms
        if getent passwd thotd >/dev/null; then
            userdel thotd || fail "could not remove thotd account; inspect its remaining processes or files"
        fi
        if getent group thotd >/dev/null; then
            groupdel thotd || fail "could not remove thotd group; it may still be in use"
        fi
        rmdir /etc/thot/virtualbox-agent /etc/thot 2>/dev/null || true
        echo "Thot binaries, service state, daemon account, and default KVM VM storage removed."
        echo "Project directories were preserved."
    else
        rmdir /etc/thot/virtualbox-agent /etc/thot/projects/vms /etc/thot/projects /etc/thot 2>/dev/null || true
        echo "Thot binaries and service configuration removed."
        echo "Project data, VM images, and the thotd service account were preserved."
        echo "Remove those manually only if you intend to delete their data."
    fi
    exit 0
fi

[[ "$#" -eq 0 ]] || fail "usage: $0 [--uninstall]"

[[ "$(id -u)" -eq 0 ]] || fail "run as root, for example: sudo bash thot-install.sh"
[[ "$(uname -s)" == "Linux" ]] || fail "this release supports Linux hosts only"
[[ "$(uname -m)" == "x86_64" ]] || fail "this release supports x86_64 hosts only"

for command_name in curl sha256sum tar install systemctl useradd groupadd getent awk sed grep ldd cat ssh-keygen; do
    command -v "${command_name}" >/dev/null 2>&1 || fail "required command is missing: ${command_name}"
done
[[ -d /run/systemd/system ]] || fail "systemd is required"

if [[ "${VERSION}" == "latest" ]]; then
    release_url="https://github.com/${REPOSITORY}/releases/latest/download"
else
    [[ "${VERSION}" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "THOT_VERSION must be latest or a version tag such as v0.1.0"
    release_url="https://github.com/${REPOSITORY}/releases/download/${VERSION}"
fi

temporary_dir="$(mktemp -d)"
trap 'rm -rf "${temporary_dir}"' EXIT
curl --fail --location --silent --show-error --retry 3 "${release_url}/${ASSET}" -o "${temporary_dir}/${ASSET}" || fail "could not download ${ASSET} from ${release_url}"
curl --fail --location --silent --show-error --retry 3 "${release_url}/SHA256SUMS" -o "${temporary_dir}/SHA256SUMS" || fail "could not download release checksums"
awk -v asset="${ASSET}" '$2 == asset { print; count++ } END { if (count != 1) exit 1 }' \
    "${temporary_dir}/SHA256SUMS" > "${temporary_dir}/asset-checksum" || fail "release checksum is missing or duplicated"
(cd "${temporary_dir}" && sha256sum --check --status asset-checksum) || fail "release archive checksum verification failed"

tar -tzf "${temporary_dir}/${ASSET}" | awk '
    $0 !~ /^(thot|thotd|thotd\.socket|thot-virtualbox-agent\.socket|sandbox-defaults.yaml|thotd\.service|thotd\.env\.example|thot-virtualbox-agent|thot-alpine-agent|thot-virtualbox-agent\.service|thot-virtualbox-agent\.config\.yaml\.example|thot-test-libvirt|thot-test-libvirt\.json|thot-test-stats|thot-test-stats\.json|thot-test-disk|thot-test-disk\.json|thot-test-network|thot-test-network\.json|thot-test-http|thot-test-http\.json|thot-test-rest|thot-test-rest\.json|thot-test-ssh|thot-test-ssh\.json|thot-test-virtualbox|thot-test-virtualbox\.json|thot-test-output-fixture|thot-test-output-fixture\.json|thot-engine|thot-local-agent\.service|catalogue\.json|tests\.json|platforms\.json|thot-test-bash|thot-test-bash\.json|defaults\.yaml|alpine\.yaml|VERSION)$/ { bad=1 }
    END { exit bad }
' || fail "release archive contains an unexpected path"
tar -xzf "${temporary_dir}/${ASSET}" -C "${temporary_dir}"
for file_name in thot thotd thotd.socket thot-virtualbox-agent.socket sandbox-defaults.yaml thotd.service thotd.env.example thot-virtualbox-agent thot-alpine-agent thot-virtualbox-agent.service thot-virtualbox-agent.config.yaml.example VERSION; do
    [[ -f "${temporary_dir}/${file_name}" ]] || fail "release archive is missing ${file_name}"
done
installed_version="$(cat "${temporary_dir}/VERSION")"
[[ "${installed_version}" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "release archive has an invalid version file"
for binary in thot thotd thot-virtualbox-agent; do
    dependency_report="$(ldd "${temporary_dir}/${binary}" 2>&1)" || fail "cannot inspect runtime libraries for ${binary}"
    if grep -Eq "not found|version .* not found" <<< "${dependency_report}"; then
        fail "${binary} needs runtime libraries unavailable on this host: ${dependency_report}"
    fi
done

if ! getent group thotd >/dev/null; then
    groupadd --system thotd
fi
if ! getent passwd thotd >/dev/null; then
    useradd --system --gid thotd --home-dir "${DATA_ROOT}" --create-home --shell /usr/sbin/nologin thotd
fi

install -d -o thotd -g thotd -m 0750 \
    "${DATA_ROOT}" "${DATA_ROOT}/artifacts" "${DATA_ROOT}/artifacts/sources" "${DATA_ROOT}/artifacts/projects" "${DATA_ROOT}/vms" "${DATA_ROOT}/vbox-profile" "${DATA_ROOT}/vbox-agent/ssh"
install -d -o root -g thotd -m 0750 /etc/thot /etc/thot/projects /etc/thot/virtualbox-agent
install -d -o root -g thotd -m 0770 /srv/thot-projects
install -d -o thotd -g thotd -m 0750 /etc/thot/projects/vms
[[ -d /srv ]] || install -d -o root -g root -m 0755 /srv
install -d -o root -g root -m 0755 "${INSTALL_ROOT}/share/thot"

if [[ ! -e /etc/thot/thotd.env ]]; then
    install -o root -g thotd -m 0640 "${temporary_dir}/thotd.env.example" /etc/thot/thotd.env
fi
if [[ ! -e /etc/thot/thot-virtualbox-agent.config.yaml ]]; then
    install -o root -g thotd -m 0640 "${temporary_dir}/thot-virtualbox-agent.config.yaml.example" /etc/thot/thot-virtualbox-agent.config.yaml
fi

install -m 0755 "${temporary_dir}/thot-engine" "${INSTALL_ROOT}/bin/thot-engine"
install -d -m 0755 /etc/systemd/user
install -m 0644 "${temporary_dir}/thot-local-agent.service" /etc/systemd/user/thot-local-agent.service
install -o root -g root -m 0755 "${temporary_dir}/thot" "${INSTALL_ROOT}/bin/thot.new"
install -o root -g root -m 0755 "${temporary_dir}/thot-alpine-agent" "${INSTALL_ROOT}/bin/thot-alpine-agent.new"
install -o root -g root -m 0755 "${temporary_dir}/thotd" "${INSTALL_ROOT}/sbin/thotd.new"
install -o root -g root -m 0755 "${temporary_dir}/thot-virtualbox-agent" "${INSTALL_ROOT}/sbin/thot-virtualbox-agent.new"
mv -f "${INSTALL_ROOT}/bin/thot.new" "${INSTALL_ROOT}/bin/thot"
mv -f "${INSTALL_ROOT}/bin/thot-alpine-agent.new" "${INSTALL_ROOT}/bin/thot-alpine-agent"
mv -f "${INSTALL_ROOT}/sbin/thotd.new" "${INSTALL_ROOT}/sbin/thotd"
mv -f "${INSTALL_ROOT}/sbin/thot-virtualbox-agent.new" "${INSTALL_ROOT}/sbin/thot-virtualbox-agent"
# Older verifiable releases have no native catalogue.
if [[ -f "${temporary_dir}/catalogue.json" ]]; then
    read -r module_version < "${temporary_dir}/VERSION"
    [[ "${module_version}" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "invalid module version"
    module_dir="${INSTALL_ROOT}/share/thot/modules/${module_version#v}"
    install -d -o root -g root -m 0755 "${module_dir}"
    install -o root -g root -m 0755 "${temporary_dir}/thot-test-libvirt" "${module_dir}/thot-test-libvirt"
    install -o root -g root -m 0644 "${temporary_dir}/thot-test-libvirt.json" "${module_dir}/thot-test-libvirt.json"
    install -o root -g root -m 0755 "${temporary_dir}/thot-test-stats" "${module_dir}/thot-test-stats"
    install -o root -g root -m 0644 "${temporary_dir}/thot-test-stats.json" "${module_dir}/thot-test-stats.json"
    install -o root -g root -m 0755 "${temporary_dir}/thot-test-disk" "${module_dir}/thot-test-disk"
    install -o root -g root -m 0755 "${temporary_dir}/thot-test-network" "${module_dir}/thot-test-network"
    install -o root -g root -m 0755 "${temporary_dir}/thot-test-http" "${module_dir}/thot-test-http"
    install -o root -g root -m 0755 "${temporary_dir}/thot-test-rest" "${module_dir}/thot-test-rest"
    install -o root -g root -m 0755 "${temporary_dir}/thot-test-ssh" "${module_dir}/thot-test-ssh"
    install -o root -g root -m 0755 "${temporary_dir}/thot-test-virtualbox" "${module_dir}/thot-test-virtualbox"
    install -o root -g root -m 0755 "${temporary_dir}/thot-test-output-fixture" "${module_dir}/thot-test-output-fixture"
    install -o root -g root -m 0644 "${temporary_dir}/thot-test-disk.json" "${module_dir}/thot-test-disk.json"
    install -o root -g root -m 0644 "${temporary_dir}/thot-test-network.json" "${module_dir}/thot-test-network.json"
    install -o root -g root -m 0644 "${temporary_dir}/thot-test-http.json" "${module_dir}/thot-test-http.json"
    install -o root -g root -m 0644 "${temporary_dir}/thot-test-rest.json" "${module_dir}/thot-test-rest.json"
    install -o root -g root -m 0644 "${temporary_dir}/thot-test-ssh.json" "${module_dir}/thot-test-ssh.json"
    install -o root -g root -m 0644 "${temporary_dir}/thot-test-virtualbox.json" "${module_dir}/thot-test-virtualbox.json"
    install -o root -g root -m 0644 "${temporary_dir}/thot-test-output-fixture.json" "${module_dir}/thot-test-output-fixture.json"
    install -o root -g root -m 0644 "${temporary_dir}/catalogue.json" "${module_dir}/catalogue.json"
fi
install -o root -g root -m 0644 "${temporary_dir}/VERSION" "${INSTALL_ROOT}/share/thot/VERSION"
install -o root -g root -m 0644 "${temporary_dir}/thotd.service" /etc/systemd/system/thotd.service
install -o root -g root -m 0644 "${temporary_dir}/thot-virtualbox-agent.service" /etc/systemd/system/thot-virtualbox-agent.service

install -o root -g root -m 0644 "${temporary_dir}"/*.socket /etc/systemd/system/
chmod 0751 /etc/thot
if [[ ! -e /etc/thot/sandbox-defaults.yaml ]]; then
    install -m 0644 "${temporary_dir}/sandbox-defaults.yaml" /etc/thot/sandbox-defaults.yaml
fi
install -d -m 0755 /etc/thot/platforms "${INSTALL_ROOT}/share/thot/plan-catalog"
install -m 0644 "${temporary_dir}/defaults.yaml" /etc/thot/defaults.yaml
install -m 0644 "${temporary_dir}/alpine.yaml" /etc/thot/platforms/alpine.yaml
for item in thot thot-engine thot-alpine-agent thot-test-bash; do
    install -m 0755 "${temporary_dir}/${item}" "${INSTALL_ROOT}/share/thot/plan-catalog/${item}"
done
for item in tests.json platforms.json; do
    install -m 0644 "${temporary_dir}/${item}" "${INSTALL_ROOT}/share/thot/plan-catalog/${item}"
done
systemctl daemon-reload
for service in thotd thot-virtualbox-agent; do
    if systemctl is-enabled --quiet "${service}.socket"; then
        systemctl start "${service}.socket"
    elif systemctl is-active --quiet "${service}.service" || systemctl is-enabled --quiet "${service}.service"; then
        echo "Existing ${service}.service retained. After active work finishes, switch with: sudo systemctl disable --now ${service}.service && sudo systemctl enable --now ${service}.socket"
    else
        systemctl enable --now "${service}.socket"
    fi
done

cat <<EOF

Thot ${installed_version} is installed.
CLI: /usr/local/bin/thot
Daemon: /usr/local/sbin/thotd
VirtualBox agent: /usr/local/sbin/thot-virtualbox-agent
Configuration: /etc/thot/thotd.env and /etc/thot/thot-virtualbox-agent.config.yaml
Project directory: /etc/thot/projects
Data directory: ${DATA_ROOT}

Set the SSH host, user, known_hosts entry, and shared-path mappings in
/etc/thot/thot-virtualbox-agent.config.yaml. The agent generates an Ed25519 key on
first start; add its logged public key to the configured VirtualBox host user's
~/.ssh/authorized_keys. Project folders and delivery paths must be visible to both
thotd and the agent account.
EOF
