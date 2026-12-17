#!/usr/bin/env bash
# Verifies `donk update` against a local release fixture (no network, no Docker).
set -euo pipefail

binary=
while (($#)); do
    case $1 in
        --binary) (($# >= 2)) || exit 2; binary=$2; shift 2 ;;
        *) echo "Opsi tidak dikenal: $1" >&2; exit 2 ;;
    esac
done
[[ -n $binary && -x $binary ]] || { echo 'Usage: test-updater.sh --binary PATH' >&2; exit 2; }
current=$("$binary" --version)
current=${current#donk }

tmp=$(mktemp -d)
server_pid=
cleanup() {
    if [[ -n $server_pid ]]; then kill "$server_pid" 2>/dev/null || true; wait "$server_pid" 2>/dev/null || true; fi
    rm -rf -- "$tmp"
}
trap cleanup EXIT

serve=$tmp/serve
mkdir -p "$serve/good" "$serve/bad"
printf 'replacement-binary-content\n' > "$serve/good/donk-linux-x86_64"
(cd "$serve/good" && sha256sum donk-linux-x86_64 > donk-linux-x86_64.sha256)
printf 'tampered-payload\n' > "$serve/bad/donk-linux-x86_64"
cp "$serve/good/donk-linux-x86_64.sha256" "$serve/bad/donk-linux-x86_64.sha256"

python3 - "$serve" "$tmp/port" "$current" <<'PY' &
import http.server, json, os, sys

os.chdir(sys.argv[1])
port_file = sys.argv[2]
current = sys.argv[3]

class Handler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        release = {
            "/up-to-date.json": (f"v{current}", "good"),
            "/update.json": ("v9.9.9", "good"),
            "/bad.json": ("v9.9.9", "bad"),
        }.get(self.path)
        if release:
            tag, directory = release
            host, port = self.server.server_address
            root = f"http://{host}:{port}"
            base = f"{root}/{directory}"
            payload = {
                "tag_name": tag,
                "assets": [
                    {
                        "name": "donk-linux-x86_64",
                        "url": f"{root}/asset/{directory}/donk-linux-x86_64",
                        "browser_download_url": f"{base}/donk-linux-x86_64",
                    },
                    {
                        "name": "donk-linux-x86_64.sha256",
                        "url": f"{root}/asset/{directory}/donk-linux-x86_64.sha256",
                        "browser_download_url": f"{base}/donk-linux-x86_64.sha256",
                    },
                ],
            }
            body = json.dumps(payload).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if self.path.startswith("/asset/"):
            target = "/" + self.path[len("/asset/"):]
            self.send_response(302)
            self.send_header("Location", target)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.headers.get("Authorization"):
            self.send_error(403, "token bocor ke URL unduhan")
            return
        super().do_GET()

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
with open(port_file, "w", encoding="ascii") as handle:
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

cp "$binary" "$tmp/donk"
chmod 755 "$tmp/donk"
original=$(sha256sum "$tmp/donk" | cut -d' ' -f1)

up_to_date=$(DOCKENK_UPDATE_API=$base/up-to-date.json "$tmp/donk" update --check 2>&1)
grep -q 'sudah versi terbaru' <<<"$up_to_date" || { echo "Check up-to-date gagal: $up_to_date" >&2; exit 1; }
[[ $(sha256sum "$tmp/donk" | cut -d' ' -f1) == "$original" ]] || { echo 'Binary berubah saat up-to-date' >&2; exit 1; }

available=$(DOCKENK_UPDATE_API=$base/update.json "$tmp/donk" update --check 2>&1)
grep -q "Update tersedia: $current -> 9.9.9" <<<"$available" || { echo "Check update gagal: $available" >&2; exit 1; }
[[ $(sha256sum "$tmp/donk" | cut -d' ' -f1) == "$original" ]] || { echo 'Binary berubah saat --check' >&2; exit 1; }

cp "$binary" "$tmp/donk-bad"
chmod 755 "$tmp/donk-bad"
bad_original=$(sha256sum "$tmp/donk-bad" | cut -d' ' -f1)
set +e
bad_output=$(DOCKENK_UPDATE_API=$base/bad.json "$tmp/donk-bad" update 2>&1)
bad_status=$?
set -e
[[ $bad_status -ne 0 ]] || { echo 'Checksum salah diterima' >&2; exit 1; }
grep -q 'checksum tidak cocok' <<<"$bad_output" || { echo "Pesan checksum tak terduga: $bad_output" >&2; exit 1; }
[[ $(sha256sum "$tmp/donk-bad" | cut -d' ' -f1) == "$bad_original" ]] || { echo 'Binary berubah saat checksum gagal' >&2; exit 1; }

updated=$(DOCKENK_UPDATE_API=$base/update.json "$tmp/donk" update 2>&1)
grep -q 'diperbarui ke 9.9.9' <<<"$updated" || { echo "Update gagal: $updated" >&2; exit 1; }
cmp -s "$tmp/donk" "$serve/good/donk-linux-x86_64" || { echo 'Payload tidak menggantikan binary' >&2; exit 1; }
[[ $(stat -c '%a' "$tmp/donk") == '755' ]] || { echo 'Mode binary baru bukan 755' >&2; exit 1; }

echo 'PASS updater: up-to-date, --check, checksum rejection, dan penggantian atomik 0755'
