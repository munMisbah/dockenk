#!/usr/bin/env bash
# Verifies the remote installer and updater against a local HTTP fixture.
set -euo pipefail

binary=
while (($#)); do
    case $1 in
        --binary) (($# >= 2)) || exit 2; binary=$2; shift 2 ;;
        *) echo "Opsi tidak dikenal: $1" >&2; exit 2 ;;
    esac
done
[[ -n $binary && -x $binary ]] || { echo 'Usage: test-installer.sh --binary PATH' >&2; exit 2; }
current=$("$binary" --version)
current=${current#donk }

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
tmp=$(mktemp -d)
server_pid=
cleanup() {
    if [[ -n $server_pid ]]; then kill "$server_pid" 2>/dev/null || true; wait "$server_pid" 2>/dev/null || true; fi
    rm -rf -- "$tmp"
}
trap cleanup EXIT

serve=$tmp/serve
prefix=$tmp/prefix
mkdir -p "$serve" "$tmp/config" "$tmp/home"
scripts/package.sh --binary "$binary" --output "$serve" >/dev/null
install -m 644 -- "$repo/install.sh" "$tmp/installer.sh"
printf '{"tag_name":"v%s"}\n' "$current" > "$serve/latest.json"

python3 - "$serve" "$tmp/port" <<'PY' &
import http.server, os, sys
os.chdir(sys.argv[1])
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), http.server.SimpleHTTPRequestHandler)
with open(sys.argv[2], "w", encoding="ascii") as handle:
    handle.write(str(server.server_address[1]))
server.serve_forever()
PY
server_pid=$!
for _ in $(seq 1 100); do
    [[ -s $tmp/port ]] && break
    sleep 0.05
done
[[ -s $tmp/port ]] || { echo 'Fixture server gagal start' >&2; exit 1; }
port=$(<"$tmp/port")
base="http://127.0.0.1:$port"

export DONK_BASE_URL=$base DONK_ALLOW_HTTP=1
export HOME=$tmp/home XDG_CONFIG_HOME=$tmp/config

bash "$tmp/installer.sh" --prefix "$prefix" --skip-config --theme dark --icons ascii >/dev/null
version=$("$prefix/bin/donk" --version)
[[ $version == "donk $current" ]] || { echo "Versi tak terduga: $version" >&2; exit 1; }
[[ ! -e $tmp/config/dockenk/config.toml ]] || { echo 'Installer menulis config saat --skip-config' >&2; exit 1; }

check=$(DONK_RELEASES_API=$base/latest.json bash "$tmp/installer.sh" --check --prefix "$prefix")
grep -q 'sudah versi terbaru' <<<"$check" || { echo "Check gagal: $check" >&2; exit 1; }

printf '{"tag_name":"v9.9.9"}\n' > "$serve/latest.json"
update=$(DONK_RELEASES_API=$base/latest.json bash "$tmp/installer.sh" --check --prefix "$prefix")
grep -q "Update tersedia: $current -> 9.9.9" <<<"$update" || { echo "Check update gagal: $update" >&2; exit 1; }

updated=$(DONK_RELEASES_API=$base/latest.json bash "$tmp/installer.sh" --update --prefix "$prefix")
grep -q "Update tersedia: $current -> 9.9.9" <<<"$updated" || { echo "Update gagal: $updated" >&2; exit 1; }
[[ $("$prefix/bin/donk" --version) == "donk $current" ]]

printf '{"tag_name":"v0.0.1"}\n' > "$serve/latest.json"
older=$(DONK_RELEASES_API=$base/latest.json bash "$tmp/installer.sh" --check --prefix "$prefix")
grep -q 'lebih baru dari Release 0.0.1' <<<"$older" || { echo "Guard downgrade gagal: $older" >&2; exit 1; }

echo 'PASS installer: remote bundle install, --skip-config, --check, --update, guard downgrade'
