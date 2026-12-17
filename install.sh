#!/usr/bin/env bash
set -euo pipefail

usage() {
    cat <<'EOF'
Pemakaian: install.sh [--check | --update] [--version vX.Y.Z] [--repo OWNER/REPO]
                  [--prefix ABS] [--replace] [--skip-config]
                  [--theme dark|light|terminal] [--colors auto|truecolor|256|16|none]
                  [--icons nerd|unicode|ascii] [--host URI]
                  [--help]
Mengunduh bundle Release terbaru (atau --version tertentu), memverifikasi
checksum, lalu menjalankan installer bundle. Konfigurasi lama tidak ditimpa.

  --check    Tampilkan versi terpasang vs versi terbaru tanpa memasang.
  --update   Pasang versi terbaru bila berbeda dari yang terpasang.

Environment:
  DONK_REPO         Default munMisbah/dockenk
  DONK_BASE_URL     Override direktori aset release (uji lokal)
  DONK_RELEASES_API Override endpoint API release terbaru
  DONK_ALLOW_HTTP   Set 1 hanya untuk fixture lokal (default wajib HTTPS)
  GITHUB_TOKEN      Token opsional untuk repo privat (Actions/Contents read)
EOF
}
fail() { printf 'Error: %s\n' "$1" >&2; exit 1; }

repo=${DONK_REPO:-munMisbah/dockenk}
base_override=${DONK_BASE_URL:-}
api_override=${DONK_RELEASES_API:-}
allow_http=${DONK_ALLOW_HTTP:-0}
token=${GITHUB_TOKEN:-${GH_TOKEN:-}}
mode=install
version_tag=
prefix= explicit_prefix=0 replace=0 skip_config=0
theme=dark colors=auto icons=nerd host=

while (($#)); do
    case $1 in
        --help) usage; exit 0 ;;
        --check) mode=check; shift ;;
        --update) mode=update; replace=1; shift ;;
        --version)
            (($# >= 2)) || fail 'Nilai --version diperlukan'
            version_tag=$2
            shift 2 ;;
        --repo)
            (($# >= 2)) || fail 'Nilai --repo diperlukan'
            repo=$2
            shift 2 ;;
        --replace) replace=1; shift ;;
        --skip-config) skip_config=1; shift ;;
        --prefix|--theme|--colors|--color|--icons|--host)
            option=$1
            (($# >= 2)) || fail "Nilai $option diperlukan"
            case $option in
                --prefix) prefix=$2; explicit_prefix=1 ;;
                --theme) theme=$2 ;;
                --colors|--color) colors=$2 ;;
                --icons) icons=$2 ;;
                --host) host=$2 ;;
            esac
            shift 2 ;;
        *) fail 'Opsi tidak dikenal; gunakan --help' ;;
    esac
done

case $theme in dark|light|terminal) ;; *) fail 'Nilai --theme tidak valid' ;; esac
case $colors in auto|truecolor|256|16|none) ;; *) fail 'Nilai --colors tidak valid' ;; esac
case $icons in nerd|unicode|ascii) ;; *) fail 'Nilai --icons tidak valid' ;; esac
if [[ -n $host ]] && [[ $host =~ [[:cntrl:]] ]]; then
    fail 'Nilai --host tidak boleh mengandung karakter kontrol'
fi
if (( explicit_prefix )); then [[ $prefix == /* ]] || fail 'Prefix harus absolut'; fi
[[ $repo =~ ^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$ ]] || fail 'Nilai --repo tidak valid'

for command in uname curl tar sha256sum mktemp mkdir chmod rm; do
    command -v "$command" >/dev/null 2>&1 || fail "Perintah diperlukan: $command"
done
[[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] || fail 'Hanya GNU/Linux x86_64 yang didukung'
if (( EUID == 0 )) && (( ! explicit_prefix || ! skip_config )); then
    fail 'Root wajib menggunakan --prefix eksplisit dan --skip-config'
fi

curl_opts=(-fsSL)
if [[ $allow_http != 1 ]]; then
    curl_opts+=(--proto '=https' --proto-redir '=https')
fi
auth=()
if [[ -n $token ]]; then
    auth=(-H "Authorization: Bearer $token")
fi

if [[ -n $version_tag ]]; then
    [[ $version_tag == v* ]] || version_tag="v$version_tag"
    [[ $version_tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.-]+)?$ ]] \
        || fail 'Nilai --version harus vSemVer'
    base="https://github.com/$repo/releases/download/$version_tag"
else
    base=${base_override:-https://github.com/$repo/releases/latest/download}
fi
api=${api_override:-https://api.github.com/repos/$repo/releases/latest}

latest_tag() {
    if [[ -n $version_tag ]]; then
        printf '%s\n' "$version_tag"
        return 0
    fi
    curl "${curl_opts[@]}" "${auth[@]}" "$api" \
        | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' \
        | head -n 1
}

installed_version() {
    local binary=
    if (( explicit_prefix )); then
        binary=$prefix/bin/donk
    else
        binary=$(command -v donk 2>/dev/null || true)
    fi
    [[ -n $binary && -x $binary ]] || return 1
    "$binary" --version 2>/dev/null | sed -n 's/^donk //p'
}

if [[ $mode != install ]]; then
    latest=$(latest_tag) || true
    [[ -n $latest ]] || fail 'Tidak dapat membaca versi Release terbaru'
    latest_num=${latest#v}
    current=$(installed_version || true)
    if [[ -z $current ]]; then
        printf 'donk belum terpasang; versi terbaru %s\n' "$latest_num"
        exit 0
    fi
    if [[ $current == "$latest_num" ]]; then
        printf 'donk %s sudah versi terbaru\n' "$current"
        exit 0
    fi
    newest=$(printf '%s\n%s\n' "$current" "$latest_num" | sort -V | tail -n 1)
    if [[ $newest == "$current" ]]; then
        printf 'donk %s lebih baru dari Release %s; tidak ada update\n' "$current" "$latest_num"
        exit 0
    fi
    printf 'Update tersedia: %s -> %s\n' "$current" "$latest_num"
    [[ $mode == check ]] && exit 0
    replace=1
fi

bundle_args=()
(( explicit_prefix )) && bundle_args+=(--prefix "$prefix")
(( replace )) && bundle_args+=(--replace)
(( skip_config )) && bundle_args+=(--skip-config)
bundle_args+=(--theme "$theme" --colors "$colors" --icons "$icons")
[[ -n $host ]] && bundle_args+=(--host "$host")

umask 077
stage=$(mktemp -d) || fail 'Direktori sementara tidak dapat dibuat'
cleanup() { rm -rf -- "$stage"; }
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
archive=donk-linux-x86_64.tar.gz
curl "${curl_opts[@]}" "${auth[@]}" "$base/$archive" -o "$stage/$archive" \
    || fail 'Download archive gagal'
curl "${curl_opts[@]}" "${auth[@]}" "$base/$archive.sha256" -o "$stage/$archive.sha256" \
    || fail 'Download checksum gagal'
checksum=$(<"$stage/$archive.sha256")
[[ $checksum =~ ^([[:xdigit:]]{64})[[:space:]][\ \*]donk-linux-x86_64\.tar\.gz$ ]] || fail 'Format checksum tidak valid'
(cd -- "$stage" && printf '%s  %s\n' "${BASH_REMATCH[1]}" "$archive" | sha256sum -c --status) || fail 'Checksum archive tidak cocok'

# Periksa nama dan jenis setiap entri sebelum membaca payload; tidak ada path
# atau metadata archive yang diterapkan ke filesystem.
tar -tzf "$stage/$archive" --quoting-style=escape > "$stage/names" || fail 'Archive tidak dapat dibaca'
tar -tvzf "$stage/$archive" --quoting-style=escape > "$stage/types" || fail 'Metadata archive tidak dapat dibaca'
mapfile -t names < "$stage/names"
mapfile -t types < "$stage/types"
((${#names[@]} == ${#types[@]})) || fail 'Metadata archive tidak konsisten'
files=(donk install.sh VERSION config.toml.example)
declare -A seen=()
for i in "${!names[@]}"; do
    name=${names[i]}
    [[ ! ${seen[$name]+present} ]] || fail 'Entri archive duplikat'
    seen[$name]=1
    case $name in
        donk-linux-x86_64/)
            [[ ${types[i]:0:1} == d ]] || fail 'Direktori archive tidak valid' ;;
        donk-linux-x86_64/donk|donk-linux-x86_64/install.sh|donk-linux-x86_64/VERSION|donk-linux-x86_64/config.toml.example)
            [[ ${types[i]:0:1} == - ]] || fail 'Payload archive bukan file reguler' ;;
        *) fail 'Entri archive tidak diharapkan' ;;
    esac
done
bundle=$stage/bundle
mkdir -p -- "$bundle" || fail 'Stage payload tidak dapat dibuat'
for file in "${files[@]}"; do
    name=donk-linux-x86_64/$file
    [[ ${seen[$name]+present} ]] || fail 'Payload archive tidak lengkap'
    tar -xOzf "$stage/$archive" -- "$name" > "$bundle/$file" || fail 'Ekstraksi payload gagal'
    [[ -s $bundle/$file ]] || fail 'Payload archive kosong'
done
chmod 755 -- "$bundle/donk" || fail 'Binary tidak dapat disiapkan'
status=0
bash "$bundle/install.sh" "${bundle_args[@]}" || status=$?
exit "$status"
