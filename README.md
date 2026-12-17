# Dockenk (`donk`)

Cockpit manajemen **Docker & Docker Compose** bergaya *"Swiss Army Knife"* di terminal (TUI). Dibangun dengan **Rust**, **Ratatui**, **Tokio**, dan **Bollard**, mewarisi DNA visual bersih dari **Notefart (`naf`)** dan **superfile**.

**v0.1.1** adalah runtime pengembangan untuk GNU/Linux x86_64. Mockup dan spesifikasi di bawah tetap merupakan target produk, bukan klaim semua fitur atau seluruh milestone rilis telah selesai. Inventori global Networks/Volumes tersedia dalam mode read-only; penghapusan resource individual belum tersedia.

[Mockup Antarmuka](#mockup-antarmuka) · [Keunggulan](#keunggulan) · [Mulai cepat](#mulai-cepat) · [Interaksi & Shortcut](#interaksi--shortcut) · [Konfigurasi](#konfigurasi) · [Pengujian](#pengujian) · [Batasan Desain](#batasan-desain) · [Dokumentasi](#dokumentasi)

## Mockup Antarmuka

Dockenk menyatukan seluruh siklus kerja container ke dalam **Layout Bento 6-Kartu** di atas canvas transparan terminal (`Color::Reset`), lengkap dengan **Floating PTY Bash Terminal (`[b]`)** berbasis layar virtual `vt100`:

```text
╭─ ● 󰡨 Explorer (Compose & Containers) ──╮⋮╭─ 󰓅 Live Stats: api-gateway (Running) ─────────────────────────────╮
│ ▾ 󰏗webapp-stack (3/3 running)         █│⋮│ CPU  [████████░░░░░░░░░░░░]  41.2%   MEM [██████████░░░░░░] 312MiB │
│   ├─ ● 󰒍 api-gateway      :8080->80   ░│⋮│ NET  ↓ 14.2 MB/s  ↑ 3.8 MB/s        BLK R: 1.2 MB/s  W: 420 KB/s  │
│   ├─ ● 󰆼 postgres-db      :5432       ░│⋮│ PIDs 28                             UP  04h 18m 12s  healthy      │
│   └─ ● 󰽘 redis-cache      :6379       ░│⋮╰────────────────────────────────────────────────────────────────────╯
│ ▸ 󰏗monitoring (1/2 running)           ░│⋮╭─ 󰌱 Live Logs & Inspector  [Logs]  Env   Inspect/Mounts ───────────╮
│ ▾ 󰡨 Standalone Containers             ░│⋮│ 16:40:11 INFO  {"req":"GET /v1/health","status":200,"ms":1.4}    █│
│   └─ ○ 󰡨nginx-test       Exited (0)  ░│⋮│ 16:40:12 WARN  {"msg":"rate limit near threshold","ip":"10.0.1.4"}░│
╰────────────────────────────────────────╯⋮│      ╭─ ● 󰆍 Terminal: api-gateway (/bin/sh) ── [Ctrl+G] Hide ─────╮│
╭─ 󰋩 Images (Local) ─────╮╭─ 󰛳 Networks & Mounts ─╮│ root@api-gateway:/app# ps aux                             ││
│ 󰣇 alpine:3.20    7.8MB █││ NET  webapp_default  ││ PID   USER     TIME  COMMAND                              ││
│ 󰆼 postgres:16    432MB ░││ IP   172.18.0.3/16   ││   1   root     0:04  ./api-gateway --port 80              ││
│ 󰽘 redis:7-alpine  41MB ░││ PORT 0.0.0.0:8080->80││  42   root     0:00  /bin/sh                              ││
│ 󰌠 python:3.12-s  128MB ░││ VOL  pgdata:/var/lib ││ root@api-gateway:/app# █                                  ││
╰────────────────────────╯╰───────────────────────╯╰───────────────────────────────────────────────────────────╯╯
                                           ╭─ 󰔟 Tasks & Pulling (1 active) ─────────────────────────────────────╮
                                           │ 󰇚 Pull ghcr.io/org/worker:latest  [████████████░░░░] 74% (4/6 lyr) │
                                           │ 󰃢 Reclaimable: 2.4 GiB (3 dangling images, 2 unused volumes)       │
                                           ╰────────────────────────────────────────────────────────────────────╯
╭─ 󰡨 Status ────────────────────────────────────────────────────────────────────────────────────────────────────╮
│ ● docker:///var/run/docker.sock  |  󰡨 4/6 running  |  󰋩 14 images  |  󰋊 Disk: 8.2 GiB (2.4 GiB reclaimable)   │
╰───────────────────────────────────────────────────────────────────────────────────────────────────────────────╯
 [b] Bash Term  [s/x] Start/Stop  [r] Restart  [c] Compose  [f] Follow  [j] JSON  [/] Filter  [p] Pull  [Alt+P] Theme  [F1] Help
```

*(Catatan: Pada terminal tinggi `>= 26` baris, frame **Header Global 3 baris** juga dirender di bagian paling atas layar seperti dirinci pada [docs/DESIGN.md](docs/DESIGN.md)).*

## Keunggulan

1. **Bento 6-Kartu Terpadu Tanpa Pindah Layar:** Memantau pohon Compose & Container (`Explorer`), telemetri real-time (`Live Stats`), log & inspeksi struktur (`Live Logs & Inspector`), katalog image (`Images`), topologi jaringan/volume (`Networks & Mounts`), serta antrean operasi background (`Tasks & Pulling`) dalam satu viewport utuh.
2. **Floating PTY Bash Terminal (`[b]`):** Membuka sesi interaktif `exec -it` (`/bin/bash` atau `/bin/sh`) langsung di dalam modal mengambang ber-parser layar virtual `vt100`. Sesi shell dapat disembunyikan ke latar belakang dan dilanjutkan kapan saja dengan `Ctrl+G`.
3. **Smart Log Viewer & Structured Inspector:** Streaming log non-blocking dengan auto-formatting JSON terstruktur (`j`), pencarian/filter cepat (`/` atau `Ctrl+F`), toggle follow (`f`), serta tab inspeksi khusus untuk variabel `Env` (dengan masking nilai sensitif `m`) dan `Inspect/Mounts`.
4. **Manajemen Image & Background Task Per-Layer:** Menarik image baru (`p`) dengan visualisasi progress bar ekstraksi per-layer secara asinkron di kartu `Tasks & Pulling`, disertai aksi `compose up/down/restart` dan kalkulasi ruang disk yang dapat dibersihkan (`Reclaimable`).
5. **DNA Visual Notefart & Ikon Nerd Fonts v3:** Mengadopsi canvas transparan mengikuti terminal (`Color::Reset`), palet semantik terukur (`Notefart Dark`, `Notefart Light`, `Terminal`), bingkai kartu membulat dengan indikator fokus `●` berwarna aksen `#8BC5FF`, serta profil ikon **Nerd Fonts v3** (`--icons nerd` sebagai bawaan) dengan klasifikasi ikon image otomatis (`classify_image`) dan fallback `unicode` / `ascii`.
6. **Interaksi Setara Keyboard & Mouse:** Seluruh kartu, tab, tombol aksi dialog, dan scrollbar internal 1-kolom dapat dioperasikan menggunakan shortcut satu tombol maupun klik mouse, scroll wheel per kartu tanpa mencuri fokus, serta drag divider `⋮` untuk menyesuaikan proporsi panel.

## Mulai cepat

Jalankan binary **`donk`** dari terminal yang memiliki akses ke daemon Docker, atau build dari source crate `dockenk`:

```sh
donk                                       # koneksi ke socket Docker default (/var/run/docker.sock)
donk --host unix:///run/user/1000/docker.sock  # gunakan rootless Docker socket
DOCKER_CERT_PATH="$HOME/.docker" donk --host https://docker.example:2376  # remote Docker dengan TLS terverifikasi
donk --theme light --colors 256            # gunakan palet Notefart Light pada terminal 256-warna
donk --icons unicode                       # fallback ikon Unicode standar tanpa Nerd Font
donk --theme dark --icons nerd --save-config   # simpan preferensi ke config.toml lalu keluar
donk --no-config                           # abaikan config.toml pengguna untuk sesi ini
```

| Flag CLI | Nilai yang Didukung | Deskripsi |
| --- | --- | --- |
| `--host <URI>` | `unix://...`, `http://...`, `https://...`, `tcp://...` | Override endpoint Docker daemon (`DOCKER_HOST`); SSH belum didukung |
| `--theme <MODE>` | `dark` (default), `light`, `terminal` | Pilih palet warna semantik Notefart |
| `--colors <MODE>` | `auto` (default), `truecolor`, `256`, `16`, `none` | Batasi kedalaman warna output terminal (alias: `--color`) |
| `--icons <MODE>` | `nerd` (default), `unicode`, `ascii` | Pilih profil glyph ikon dan dekorasi bingkai |
| `--config <PATH>` | Path file `.toml` | Gunakan file konfigurasi eksplisit |
| `--save-config` | Flag boolean | Tulis preferensi visual CLI ke file konfigurasi lalu keluar |
| `--no-config` | Flag boolean | Jalankan aplikasi dengan pengaturan bawaan tanpa membaca/menulis file konfigurasi |

### Instalasi & Update

Installer mengunduh aset Release terbaru, memverifikasi checksum `sha256`, lalu memasang `donk` beserta `config.toml.example` tanpa menimpa konfigurasi lama:

```sh
# public repo: pasang ke ~/.local
curl -fsSL https://github.com/munMisbah/dockenk/releases/latest/download/install.sh | bash

# prefix eksplisit / tanpa config
curl -fsSL https://github.com/munMisbah/dockenk/releases/latest/download/install.sh \
  | bash -s -- --prefix "$HOME/.local" --skip-config

# cek dan update
curl -fsSL https://github.com/munMisbah/dockenk/releases/latest/download/install.sh | bash -s -- --check
curl -fsSL https://github.com/munMisbah/dockenk/releases/latest/download/install.sh | bash -s -- --update

# pin versi tertentu
curl -fsSL https://github.com/munMisbah/dockenk/releases/latest/download/install.sh | bash -s -- --version v0.1.1

# self-update dari binary yang sudah terpasang (tanpa installer)
donk update --check   # tampilkan versi terpasang vs latest
donk update           # unduh binary, verifikasi sha256, ganti atomik bila lebih baru
```

`donk update` membaca `releases/latest` (`DOCKENK_UPDATE_REPO` untuk fork), memakai `GITHUB_TOKEN`/`GH_TOKEN` bila repo privat, dan menolak checksum yang tidak cocok. Updater tidak menurunkan versi dan tidak menyentuh `config.toml`.

`--check` hanya membandingkan versi terpasang dengan tag Release terbaru; `--update` memasang ulang hanya bila berbeda dan memakai `--replace` sehingga biner lama diganti. Untuk repo privat, set `GITHUB_TOKEN` (scope `Contents: read`) dan jalankan installer dengan token tersebut; satu-liner `curl` juga memerlukan header Authorization. Tanpa jaringan, paket `donk-linux-x86_64.tar.gz` dapat diunduh manual lalu diekstrak dan `install.sh` di dalamnya dijalankan.

## Interaksi & Shortcut

Shortcut satu karakter aktif saat kartu dashboard normal fokus; `q` tetap menjadi karakter biasa di filter, input teks, dan **Floating PTY Bash Terminal**. Saat PTY aktif, input keyboard (termasuk `Ctrl+Q`) diteruskan ke shell kecuali `Ctrl+G` untuk hide, `F1` untuk bantuan, serta `Shift+PageUp/PageDown` untuk scrollback; gunakan `exit` atau `Ctrl+D` untuk menutup shell. Di modal Help, `q` menutup bantuan dan kembali ke konteks sebelumnya. Layar guard kecil tetap memakai `Ctrl+Q` untuk keluar.

| Tombol / Aksi Mouse | Konteks | Fungsi |
| --- | --- | --- |
| `1` – `6` / `Tab` / `Shift+Tab` | Global Dashboard | Pindah fokus langsung ke kartu Bento `1..6` atau siklus antar-kartu (`z` untuk Zoom kartu) |
| `Panah` / `j k` / `PgUp` `PgDn` | Kartu Aktif | Navigasi daftar container, image, network, log, atau task |
| `Enter` / `Space` | `Explorer` / `Live Logs` | Expand/collapse grup Compose atau buka detail item terpilih |
| `b` | `Explorer` | Buka atau tampilkan kembali **Floating PTY Bash Terminal** (`exec -it`) pada container aktif |
| `Ctrl+G` | Floating Bash Terminal | Sembunyikan (hide) popup terminal ke background (tekan `b` di TUI untuk membuka kembali) |
| `s` / `x` (`S`) / `r` / `u` | `Explorer` | Start (`s`), Stop (`x` atau `S`), Restart (`r`), atau Pause/Unpause (`u`) container terpilih |
| `c` | `Explorer` (Compose) | Buka menu aksi cepat **Docker Compose** (`up -d`, `down`, `restart`, `pull`, `build`) |
| `f` / `j` / `/` (`Ctrl+F`) | `Live Logs & Inspector` | Toggle auto-follow stream log (`f`), JSON pretty-print (`j`), atau filter/search log (`/` / `Ctrl+F`) |
| `[` / `]` atau Klik Tab | `Live Logs & Inspector` | Pindah antar-tab `Logs`, `Env` (`m` untuk toggle masking rahasia), dan `Inspect/Mounts` |
| `[` / `]` atau `Alt+Left/Right` / Klik Tab | `Networks & Mounts` | Pilih `Context`, daftar global `Networks`, atau daftar global `Volumes` |
| `Enter` / Klik Baris | Daftar global Networks/Volumes | Buka detail resource; `Esc` / `q` / klik `[Esc] Close` kembali; `F1` mempertahankan posisi detail |
| `F5` / Klik `[F5]` | Inventori / Detail Resource | Refresh; panah kiri/kanan pada detail menggulir nilai/path panjang |
| `p` | `Images` / Global | Buka dialog Pull Image baru dengan pelacakan progress per-layer di kartu `Tasks` |
| `d` / `P` | `Explorer` / `Images` | Hapus item terpilih (`d`) atau buka menu prune terarah `Images`/`Containers`/`Networks`/`System` (`P`) dengan dialog konfirmasi |
| `Alt+P` | Global Dashboard | Buka dialog **Appearance** (tema `Dark`/`Light`/`Terminal`, mode warna, profil ikon) |
| `F1` | Global | Buka modal bantuan lengkap (menangguhkan dialog aktif tanpa membatalkan state) |
| `q` / `Ctrl+Q` | Global Dashboard | Keluar langsung tanpa PTY/Compose aktif; jika ada, dialog berfokus awal `Cancel` muncul sebelum cleanup |
| Klik Kiri / Klik Tab | Mouse | Memfokuskan kartu yang diklik, memilih baris, atau mengganti tab `Logs`/`Env`/`Inspect` |
| Scroll Wheel | Mouse | Menggulir isi kartu tepat di bawah kursor mouse **tanpa mencuri fokus** dari kartu aktif |
| Drag Divider `⋮` / Scrollbar | Mouse | Mengubah rasio lebar kolom kiri–kanan atau menggeser thumb scrollbar internal 1-kolom |

Konfirmasi keluar mencakup sesi PTY foreground/background dan seluruh task Compose yang masih antre atau berjalan. `Enter` awal, `Esc`, `c`, `n`, atau klik `Cancel` mempertahankan pekerjaan serta konteks sebelumnya. Pilih `Quit` lewat keyboard atau mouse untuk menutup sesi dan menghentikan worker; proses Compose dapat tertinggal dalam kondisi parsial. Di bawah `36×8`, konfirmasi diblokir sampai terminal diperbesar, tetapi `Esc` tetap membatalkan. Task yang selesai/gagal/dibatalkan tidak memicu guard.

### Inventori global Networks & Volumes

Tekan `5`, lalu `]` untuk Networks atau `[` untuk Volumes dari tab Context. Inventori global tetap tersedia tanpa container terpilih. Gunakan panah, PageUp/PageDown, Home/End, wheel, atau scrollbar untuk menavigasi; Enter atau klik baris membuka detail driver/scope, IPAM network, mountpoint volume, dan referensi container. `z` memperbesar kartu.

Referensi mencakup container running maupun stopped; jumlah nol bukan jaminan aman untuk menghapus data. Fitur ini hanya membaca API dan tidak menyediakan hapus network/volume individual. F5 memperbarui data; kegagalan endpoint mempertahankan cache dengan status error, warning partial dibedakan dari daftar kosong, dan koneksi terputus menandai data offline. Modal detail tetap terikat ID network/nama volume saat daftar berubah; resource yang hilang tidak diganti dengan baris lain. Detail memerlukan minimal `40×10`; Esc tetap menutup pada layar lebih kecil.

## Konfigurasi

Secara bawaan, Dockenk berjalan dengan tema `dark`, deteksi warna `auto`, dan profil ikon `nerd` (`IconMode::Nerd`). Preferensi pengguna dibaca dari `$XDG_CONFIG_HOME/dockenk/config.toml` (jika `XDG_CONFIG_HOME` bernilai path absolut) atau `$HOME/.config/dockenk/config.toml`.

Urutan prioritas konfigurasi: **Nilai Bawaan < File `config.toml` < Flag CLI**.

```toml
# ~/.config/dockenk/config.toml
theme = "dark"       # "dark" | "light" | "terminal"
colors = "auto"      # "auto" | "truecolor" | "256" | "16" | "none"
icons = "nerd"       # "nerd" | "unicode" | "ascii"
```

Prioritas endpoint: **`--host` > `DOCKER_HOST` > `host` di `config.toml` > `unix:///var/run/docker.sock`**. API Docker dan subprocess Compose selalu memakai endpoint yang sama; `DOCKER_CONTEXT` tidak boleh mengalihkan Compose ke daemon lain.

**Koneksi TLS:** `https://` selalu memverifikasi CA, masa berlaku sertifikat, dan nama host, sekalipun `DOCKER_TLS_VERIFY` tidak diisi. Sediakan `ca.pem`, `cert.pem`, dan `key.pem` untuk autentikasi TLS Docker di direktori `DOCKER_CERT_PATH`, atau `DOCKER_CONFIG`, atau `$HOME/.docker` (urutan prioritas tersebut). Path direktori relatif dihitung dari direktori saat aplikasi berjalan, bukan direktori project Compose. File hilang, PEM tidak valid, atau pasangan sertifikat/key yang tidak cocok menghasilkan error; tidak ada fallback ke daemon lain atau TLS tanpa verifikasi.

`tcp://` memakai TLS terverifikasi jika `DOCKER_TLS_VERIFY` atau `DOCKER_TLS` berisi nilai nonkosong (termasuk `0`); tanpa keduanya, koneksi TCP tidak terenkripsi. `http://` selalu tidak terenkripsi. Tanpa port eksplisit, HTTP/HTTPS memakai `80`/`443`, sedangkan TCP memakai `2375` atau `2376` saat TLS aktif. URI network hanya menerima host dan port, tanpa userinfo, path tambahan, query, atau fragment.

- **Penyimpanan Runtime (`Alt+P`):** Mengubah tema, mode warna, atau ikon melalui dialog **Appearance** lalu memilih **Apply** akan menyimpan TOML kanonik secara atomik ke lokasi konfigurasi aktif.
- **Kebutuhan Nerd Font:** Karena `icons = "nerd"` adalah default untuk menampilkan ikon distro/service (`classify_image`: Alpine, Postgres, Redis, Python, Rust, Nginx, dsb.), pastikan emulator terminal menggunakan **Nerd Font Mono v3+**. Jika font belum tersedia, jalankan `donk --icons unicode --save-config`.
- **Transparansi Canvas:** Seluruh latar kartu dan canvas menggunakan `Color::Reset` sehingga menyatu dengan background, blur, atau opacity terminal pengguna.

## Pengujian

Quality gate lokal dan Linux CI memakai toolchain yang dipin di `rust-toolchain.toml`, termasuk komponen rustfmt dan Clippy. Warning pada library, binary, dan kode tes menggagalkan CI; dependency eksternal tidak ikut dilint:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --no-deps -- -D warnings
```

Tes integrasi [Docker/exec PTY nyata](tests/docker_live.rs) bersifat opt-in saat dijalankan lokal karena memerlukan daemon dan image fixture. Workflow Linux CI menjalankannya secara eksplisit, bukan sekadar mengandalkan tes unit yang memakai fixture API.

```sh
docker pull alpine:3.23
docker pull debian:bookworm-slim
cargo test --locked --test docker_live -- --ignored --test-threads=1
```

Socket default adalah `unix:///var/run/docker.sock`; gunakan `DOCKENK_TEST_DOCKER_HOST=unix:///path/absolut/docker.sock` untuk socket Unix lain. Tes tidak menjalankan `sudo` atau mengubah izin socket. Container sementara memakai jaringan none atau network internal milik fixture, root filesystem read-only, dan tanpa Linux capabilities. Tes inventori membuat network/volume berlabel unik untuk membuktikan referensi container non-running, refresh, serta resource yang dihapus di luar aplikasi; cleanup hanya menghapus ID/nama milik tes. Image fixture tetap berada di cache Docker, dan tidak ada operasi prune.

[Pengujian lifecycle terminal](scripts/test-terminal.py) tidak memerlukan izin Docker: startup non-TTY, resize, keluar melalui `q` maupun `Ctrl+Q`, serta sinyal `SIGINT`/`SIGTERM`/`SIGHUP` harus memulihkan `termios`, alternate screen, mouse capture, bracketed paste, dan kursor.

```sh
cargo build --locked --release --bin donk
python3 scripts/test-terminal.py --binary target/release/donk
python3 scripts/test-exit-confirm.py --binary target/release/donk
python3 scripts/test-resource-inventory.py --binary target/release/donk
python3 scripts/test-appearance.py --binary target/release/donk
python3 scripts/test-dialog-mouse.py --binary target/release/donk
```

[Smoke konfirmasi keluar](scripts/test-exit-confirm.py) menjalankan binary pada PTY nyata dengan API Docker dan CLI Compose fixture lokal: heartbeat proses harus terus maju setelah Cancel, konfirmasi diblokir di layar kecil, dan hanya Quit eksplisit yang menghentikan child serta memulihkan terminal. Tidak memerlukan akses socket Docker; pengujian Docker/exec yang benar-benar memakai daemon tetap dijalankan terpisah di CI.

[Smoke inventori global](scripts/test-resource-inventory.py) mengamati layar binary dalam PTY nyata dengan API fixture lokal: resource tanpa container, detail IPAM/path panjang, identitas saat rename/remove, konteks Help, error endpoint, partial warning, daftar kosong, dan guard resize. Seluruh request fixture harus GET; tidak memerlukan daemon. Integrasi resource dengan daemon nyata dijalankan terpisah di CI.

[Smoke Appearance](scripts/test-appearance.py) memeriksa empat profil warna/ikon representatif melalui karakter dan SGR yang benar-benar dikirim ke PTY. Cakupan termasuk draft sebelum Apply, penyimpanan/restart, Cancel, klik mouse, `--no-config`, batas `40×10`, dan kegagalan simpan ke symlink/FIFO tanpa mengganti pengaturan aktif. Seluruh preferensi memakai direktori sementara; tidak memerlukan daemon Docker.

[Smoke klik dialog](scripts/test-dialog-mouse.py) membuktikan pemilihan/Run/Close Compose, konfirmasi Down tanpa `-v` otomatis, Pull/Cancel, kursor UTF-8 dan input overflow, seleksi Shift-click, serta guard ukuran minimum. API Docker dan executable Compose memakai fixture lokal terisolasi, bukan daemon atau stack pengguna.


Tes endpoint TLS memakai CA/client/server sementara serta API fixture lokal, tanpa memerlukan daemon Docker. Dua tes CLI tambahan membutuhkan binary `docker` dan plugin Compose, tetapi tidak mengakses socket Docker pengguna:

```sh
cargo test --locked --lib docker::endpoint::tests -- --include-ignored
```

## Batasan Desain

- **Runtime Pengembangan:** Binary sudah tersedia; mockup dan spesifikasi tetap target produk sampai bukti penerimaan di [ROADMAP.md](docs/ROADMAP.md) lengkap. Inventori Networks/Volumes saat ini read-only, bukan pengelolaan resource penuh.
- **Target Platform & Daemon:** Dirancang pertama kali untuk GNU/Linux x86_64 dengan akses ke Docker Engine API (socket Unix lokal, rootless socket, atau remote host) serta CLI `docker compose` v2 untuk orkestrasi project multi-container.
- **Bukan Orchestrator Kubernetes:** Dockenk berfokus penuh pada Docker Engine tunggal dan Docker Compose lokal/remote; manajemen cluster Kubernetes, Swarm multi-node, atau builder Dockerfile visual berada di luar cakupan (lihat [PRODUCT.md](docs/PRODUCT.md)).
- **Isolasi Terminal & Input Tidak Tepercaya:** Semua output log container, metadata inspect, dan variabel environment disanitasi dari karakter kontrol/escape sequence berbahaya sebelum dirender ke layar utama. Hanya sesi **Floating PTY Bash Terminal** yang memproses escape sequence ANSI melalui layar virtual `vt100` terisolasi di dalam batas viewport modalnya.
- **Pemulihan Koneksi (Tersedia di Kode):** Jika daemon belum tersedia atau stream event terputus, Dockenk mencoba menyambung kembali setiap 2 detik tanpa menghalangi navigasi/keluar. Setelah tersambung, inventaris diperbarui dan stats/logs container terpilih dibuka ulang. Aksi mutasi dan sesi shell **tidak** dijalankan ulang otomatis.
- **Output Compose Berbatas (Tersedia di Kode):** Stdout dan stderr Compose dibaca secara incremental dengan batas payload 16 KiB per baris. Baris lebih panjang ditandai `[… truncated]`, sisanya dibuang sampai batas baris/EOF, dan baris berikutnya tetap dapat ditampilkan di `Tasks & Pulling`.
- **Guard Aksi Destruktif:** Penghapusan container/image, `compose down -v`, `kill`, dan `system prune` melewati dialog konfirmasi berfokus awal `Cancel` serta guard viewport minimum. Hapus network/volume individual belum tersedia.

## Dokumentasi

- [Panduan Teknis & Indeks Dokumentasi](docs/README.md) — ringkasan arah yang disepakati, matriks dokumen, dan prinsip pengembangan bertahap.
- [Spesifikasi Produk](docs/PRODUCT.md) — kebutuhan pengguna, cakupan fitur Bento 6-panel, non-goals, dan kriteria penerimaan.
- [Arsitektur Sistem](docs/ARCHITECTURE.md) — pemisahan state, komunikasi async Tokio + Bollard, parser PTY `vt100`, dan invariant aplikasi.
- [Desain Visual & Interaksi](docs/DESIGN.md) — anatomi Bento 6-Kartu, Floating Bash Terminal, palet warna Notefart, ikon Nerd Font v3 (`classify_image`), serta interaksi keyboard/mouse.
- [Keamanan & Sanitasi](docs/SECURITY.md) — keamanan akses Docker socket, sanitasi log/escape sequence, isolasi PTY exec, dan guard aksi destruktif.
- [Roadmap Implementasi](docs/ROADMAP.md) — urutan tahapan pembangunan dari fondasi hingga rilis beserta syarat bukti kelulusan tiap tahap.
- [Aturan Kontribusi Agen](AGENTS.md) — pedoman kerja orchestrator, worker, dan reviewer pada repository ini.
