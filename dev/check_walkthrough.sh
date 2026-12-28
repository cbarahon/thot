#!/usr/bin/env bash
# Run the commands of the professor guide, so that the guide cannot describe something else.
#
#   dev/check_walkthrough.sh          commands that need no virtual machine
#   dev/check_walkthrough.sh --kvm    all of them; it starts real runs and takes several minutes
#
# Thot must be installed. The commands run in a new temporary folder, with the examples of this
# repository. In the guide, a comment before a block says when to run it:
#
#   <!-- walkthrough: check -->        always
#   <!-- walkthrough: kvm -->          only with --kvm
#   <!-- walkthrough edit: kvm         a change that the text asks the reader to make; its
#   COMMANDS                           commands are written in the comment itself
#   -->
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
guide=$root/docs/guides/professor.md
mode=check
case "${1:-}" in
    "") ;;
    --kvm) mode=kvm ;;
    *) echo "usage: $0 [--kvm]" >&2; exit 2 ;;
esac
command -v thot >/dev/null && [[ -r /etc/thot/defaults.yaml ]] || {
    echo "Thot is not installed; see docs/development-and-operations.md" >&2
    exit 1
}

# Thot does not save runs in a folder kept in memory, as /tmp is in Debian 13.
parent=/tmp
[[ $mode == check ]] || parent=$HOME
folder=$(mktemp -d "${TMPDIR:-$parent}/thot-walkthrough.XXXXXX")
trap 'status=$?; if [[ $status == 0 ]]; then rm -rf "$folder"; else echo "FAILED; files kept in $folder" >&2; fi' EXIT
mkdir "$folder/thot-source"
cp -r "$root/examples" "$folder/thot-source/"

# RUN_ID is written in the guide where the reader puts the ID of the latest run.
awk -v mode="$mode" '
    function wanted(kind) { return kind == "check" || mode == "kvm" }
    /^<!-- walkthrough edit: / { copy = wanted($4); edit = 1; next }
    edit && /^-->/ { copy = 0; edit = 0; next }
    /^<!-- walkthrough: / { ready = wanted($3); next }
    /^```sh$/ && ready { copy = 1; ready = 0; print "RUN_ID=$(ls runs 2>/dev/null | tail -n 1 || true)"; next }
    /^```/ { copy = 0; next }
    copy { gsub(/RUN_ID/, "${RUN_ID}"); print }
' "$guide" > "$folder/commands.sh"
[[ $(wc -l < "$folder/commands.sh") -gt 10 ]] || { echo "no commands found in $guide" >&2; exit 1; }

cd "$folder"
# Without virtual machines nothing needs the settings and caches of this account.
[[ $mode == kvm ]] || export HOME=$folder
bash -euo pipefail -x "$folder/commands.sh"
echo "The commands of the guide work ($mode)."
