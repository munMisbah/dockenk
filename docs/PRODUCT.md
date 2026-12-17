# Produk Dockenk (`dockenk` / `donk`)

Status: spesifikasi produk & arsitektur disepakati. Arah produk utama tercatat di [README.md](README.md) dan [AGENTS.md](../AGENTS.md); rincian berikut adalah kontrak fungsional produk, batasan cakupan, serta kriteria penerimaan sebelum dan selama tahap implementasi runtime.

Kondisi implementasi saat ini: binary `donk` sudah mengimplementasikan cockpit Bento, PTY, telemetri, Compose, pull/prune, dan resource inventory; tahap 0–4 di [ROADMAP.md](ROADMAP.md) memiliki bukti CI dan PTY, sementara penerimaan produksi penuh menunggu profiling performa/soak di Tahap 5. Inventori global Networks/Volumes tetap read-only; penghapusan resource individual belum tersedia.

---

## 1. Tujuan & Latar Belakang Masalah

**Dockenk** (crate `dockenk`, binary utama **`donk`**) adalah *All-in-One Docker & Docker Compose Cockpit* berbasis terminal (TUI) yang dibangun menggunakan **Rust** dan **Ratatui**, dengan filosofi visual dan ergonomi interaksi yang mewarisi langsung DNA **Notefart (`naf`)** serta **superfile**.

Pengguna utama: *developer*, *DevOps/SRE*, dan *self-hoster* yang mengelola container serta stack Docker Compose dari terminal lokal maupun sesi SSH, tetapi menginginkan visibilitas sekelas dashboard grafis dan interaksi desktop modern (keyboard penuh + mouse first-class) tanpa keluar dari terminal.

### Mengapa Dockenk? (Perbandingan Pain Points `lazydocker` vs Solusi `dockenk`)

Selama bertahun-tahun, `lazydocker` menjadi TUI rujukan untuk Docker, namun memiliki sejumlah keterbatasan struktural dan UX dalam alur kerja harian modern. Dockenk dirancang secara spesifik untuk mengatasi kelemahan tersebut:

| Area Masalah | Kelemahan `lazydocker` | Solusi Arsitektural `dockenk` (`donk`) |
| --- | --- | --- |
| **Konsumsi CPU & Efisiensi Idle** | Polling agresif dan redraw berulang yang sering memakan CPU cukup tinggi meski container sedang idle. | Event-driven async engine berbasis `tokio` + `bollard` (`/events` stream & multiplexed stats/logs) dengan tick rate adaptif dan redraw hanya saat state/pty berubah. |
| **Log Viewer & Inspeksi Data** | Log viewer sangat mendasar; minim filter cepat, sulit membaca JSON log terstruktur, dan tab Config/Inspect menampilkan dump JSON mentah ratusan baris. | **Smart Log Viewer & Structured Inspector**: ring buffer hemat memori, live filter/search (`Ctrl+F`), toggle JSON pretty-print (`j`), follow lock (`f`), serta tab terstruktur `Logs`, `Env`, dan `Inspect/Mounts`. |
| **Akses Shell (`exec -it`)** | Membuka shell mengambil alih seluruh layar terminal atau memutus konteks monitoring dashboard; tidak bisa di-minimize sambil tetap memantau stats/logs. | **Floating / Popup PTY Bash Terminal (`[b]`)**: sesi interaktif (`bash` -> `sh` fallback) di dalam modal VT100 berbingkai yang dapat di-*hide/minimize* (`Ctrl+G`) ke background dan di-*resume* kapan saja. |
| **Layout & Kepadatan Informasi** | Layout kolom kiri-kanan kaku; sulit memantau container, metrik live, image, network/volume, dan background task secara simultan. | **Bento 6-Kartu Dashboard** bergaya Notefart/superfile dengan border membulat (`╭─ ... ─╮`), indikator fokus `●`, drag divider `⋮`, dan mode **Zoom (`z`)** untuk memperbesar kartu fokus ke seluruh area kerja. |
| **Pull Image & Background Tasks** | Tidak ada antarmuka pull image interaktif dengan pelacakan progress download/extract per-layer yang rapi di dalam dashboard. | **Image Registry & Multi-Layer Pull (`[p]`)**: dialog pull image langsung dari TUI dengan visualisasi progress bar per-layer (`Downloading`, `Extracting`, `Pull complete`) di kartu `Tasks & Pulling`. |
| **Estetika, Tema & Aksesibilitas** | Tampilan TUI klasik tanpa sistem tema semantik modern, tanpa degradasi warna terukur, dan dukungan mouse/scrollbar terbatas. | **DNA Visual Notefart**: canvas transparan (`Color::Reset`), tema `Notefart Dark`, `Notefart Light`, dan `Terminal`, degradasi warna (`truecolor`/`256`/`16`/`none`), profil ikon **Nerd Fonts v3** (`Nerd`/`Unicode`/`Ascii`), dan scrollbar 1 kolom di setiap kartu. |

---

## 2. Kapabilitas Utama: Bento 6-Kartu & Floating PTY Terminal

Ruang kerja utama Dockenk disusun dalam **Layout Bento 6-Kartu** ditambah frame `Status` 3 baris dan baris `Helper` `[tombol] Aksi` di bagian bawah, serta lapisan modal untuk **Floating PTY Bash Terminal** dan dialog aksi. Detail visual, geometri, dan palet warna diatur di [DESIGN.md](DESIGN.md).

```
╭─ ● [1] Explorer ──────────╮╭─ [2] Live Stats ────────────────────────────────────────────╮
│ ▼ 🐳Compose: web-stack    ││ CPU  [████████░░░░░░░░] 42.1%   MEM [██████░░░░░░░░░░] 1.2G │
│   🟢 api-gateway (Up 2h)  ││ NET  ▼ 14.2 MB/s ▲ 3.1 MB/s     BLK ▼ 120 KB/s ▲ 4.5 MB/s   │
│   🟢 postgres-db (Up 2h)  │╰─────────────────────────────────────────────────────────────╯
│   🟡 redis-cache (Restart)│╭─ [3] Live Logs & Inspector  [Logs] [Env] [Inspect/Mounts] ──╮
│ ▼ 📦 Standalone           ││ 16:40:01 INFO  Server listening on 0.0.0.0:8080             │
│   🔴 old-worker (Exited)  ││ 16:40:05 WARN  Slow query detected (241ms)                  │
╰───────────────────────────╯╰─────────────────────────────────────────────────────────────╯
╭─ [4] Images ──────────────╮╭─ [5] Networks & Mounts ─────╮╭─ [6] Tasks & Pulling ────────╮
│ 🐍 python:3.12-slim  128M ││ 🌐 web_default (172.18.0.4) ││ ⬇ pull postgres:16-alpine    │
│ 🐘 postgres:16       432M ││ 🔌 0.0.0.0:8080 -> 8080/tcp ││   a2abf6c4 [██████░░] 74%    │
│ 🌐 nginx:alpine       41M ││ 💾 pgdata -> /var/lib/psql  ││ ♻ Reclaimable: 2.4 GB        │
╰───────────────────────────╯╰─────────────────────────────╯╰──────────────────────────────╯
╭─ Status ─────────────────────────────────────────────────────────────────────────────────╮
│ 🟢 Docker 27.x (/var/run/docker.sock) │ Container: api-gateway (running) │ 🐚 PTY: 1 bg  │
╰──────────────────────────────────────────────────────────────────────────────────────────╯
 [1-6] Panel  [s] Start  [x] Stop  [r] Restart  [d] Remove  [b] Bash  [c] Compose  [p] Pull  [z] Zoom  [F1] Help
```

### 2.1 Kartu `[1]` Explorer (Compose Projects & Containers Tree)

- **Pengelompokan Otomatis Docker Compose:** Membaca label `com.docker.compose.project`, `com.docker.compose.service`, dan `com.docker.compose.project.working_dir` untuk menyusun hierarki tree `Compose Project -> Services/Containers` secara otomatis, terpisah dari kelompok `Standalone Containers`.
- **Indikator Status Real-Time:** Menampilkan ikon status semantik (`running` / `healthy`, `restarting` / `starting`, `paused`, `exited` / `dead`), nama container/service, image badge dengan klasifikasi ikon (`classify_image`), dan uptime/exit code ringkas.
- **Siklus Hidup Container & Compose (`[c]`):**
  - Aksi per-container: Start (`s`), Stop (`x`), Restart (`r`), Pause/Unpause (`u`), Kill (`K` dengan konfirmasi), dan Remove (`d` / `Delete` dengan konfirmasi dan opsi hapus anonymous volume). Start/Stop/Pause menolak state yang tidak sesuai dengan pesan status, tanpa mengirim perintah ke Docker.
  - Aksi per-stack Compose (`c` membuka menu aksi Compose pada project terpilih): `up -d`, `down`, `restart`, `pull`, dan `build`, dengan output proses yang dialirkan langsung ke kartu `Tasks & Pulling`.
- **Navigasi Cepat:** Mendukung expand/collapse node tree (`Enter` / `Space` / `Left` / `Right` atau klik mouse) serta pencarian/jump cepat pada daftar container.

### 2.2 Kartu `[2]` Live Stats (Telemetry & Sparklines)

- **Streaming Metrik Real-Time:** Memanfaatkan stream async `/containers/{id}/stats` untuk container yang sedang dipilih di `Explorer`.
- **Indikator Kinerja Utama:**
  - **CPU Usage (%)**: Persentase penggunaan CPU terhitung terhadap jumlah core beserta gauge/bar visual dan warna peringatan (`ok` -> `warning` -> `error`).
  - **Memory Usage & Limit**: Pemakaian RSS/Cache aktual dibandingkan limit container (`MiB` / `GiB`) dan persentasenya.
  - **Network I/O & Block I/O**: Laju trafik jaringan (`RX` / `TX`) serta baca/tulis disk (`Read` / `Write`) secara live.
  - **PIDs & Health Status**: Jumlah proses aktif di dalam container dan status healthcheck Docker jika dikonfigurasi.
- **Hemat Sumber Daya:** Stream stats hanya aktif untuk container fokus yang berstatus `running` dan otomatis dihentikan/diganti dengan bersih saat pengguna berpindah target.

### 2.3 Kartu `[3]` Live Logs & Structured Inspector

Menggabungkan pemantauan log dan pemeriksaan konfigurasi mendalam dalam tiga tab terstruktur yang dapat diganti lewat keyboard (`[` / `]` atau `Tab`) maupun klik mouse pada header tab:

1. **Tab `Logs` (Smart Log Viewer):**
   - Streaming `stdout` dan `stderr` real-time dengan pembeda visual dan timestamp opsional (`t`).
   - **Ring Buffer Terbatas:** Menyimpan hingga batas baris terkonfigurasi di memori (default 10.000 baris) agar penggunaan RAM tetap datar pada container yang berjalan berhari-hari.
   - **Live Filter & Search (`Ctrl+F` / `/`):** Menyaring atau menyorot baris log yang cocok secara instan dengan penghitung kecocokan (`match counter`).
   - **Highlight Sintaks Log:** Setiap baris log (teks biasa maupun JSON) diwarnai per token — key `key=`/`"key":`, string, angka/satuan, level log, HTTP verb, URL/path, timestamp, dan tanda baca — memakai token semantik tema yang sama dengan Inspector. Pada `--colors none` atau tema `Terminal`, highlight otomatis kehilangan warna dan menyisakan atribut teks tanpa mengubah isi baris.
   - **JSON Pretty-Print Toggle (`j`):** Mendeteksi baris log berformat JSON (structured logging) dan merapikannya dengan pewarnaan key/value semantik tanpa merusak baris teks biasa.
   - **Follow Lock (`f`):** Mengunci auto-scroll ke baris terbaru (`tail -f`); otomatis tertahan (*paused*) saat pengguna menggulir ke atas via keyboard atau mouse wheel, dan aktif kembali saat kembali ke dasar buffer atau menekan `f`.
   - **Seleksi & Copy Baris:** Klik baris log atau `Shift+Up/Down` memilih baris (marker `▸`), lalu `y` menyalin teks asli baris tersebut via OSC 52.
2. **Tab `Env` (Environment Variables):**
   - Menampilkan tabel `KEY = VALUE` yang sudah diurutkan dan disanitasi, lengkap dengan pencarian cepat dan salin baris terpilih ke clipboard terminal via OSC 52 (`y`), tanpa perlu mencari di dalam JSON mentah.
3. **Tab `Inspect/Mounts` (Structured Container Metadata):**
   - Menyajikan ringkasan terstruktur dari metadata penting container: Container ID, Image, Command/Entrypoint, WorkingDir, RestartPolicy, User, added Capabilities/Privileged flag, Healthcheck command, daftar port, ringkasan network (IPv4/IPv6/DNS), serta detail Mounts (`Bind`, `Volume`, `tmpfs`) beserta mode `RW`/`RO`.

### 2.4 Kartu `[4]` Images (Local Image Registry)

- **Inventaris Image Lokal:** Menampilkan daftar image lokal lengkap dengan ikon klasifikasi distro/runtime (`classify_image` — misalnya Python, Node, Rust, Postgres, Redis, Nginx, Alpine, Ubuntu), repository:tag, short Image ID, ukuran disk, dan waktu pembuatan.
- **Deteksi Image In-Use vs Dangling:** Menandai image yang sedang dipakai oleh container aktif/stopped vs image `<none>:<none>` (*dangling*) yang siap dibersihkan.
- **Aksi Manajemen Image:**
  - **Pull Image Baru (`[p]`):** Membuka modal input nama image (`repository:tag`, default `:latest` jika tag dikosongkan) dan menjalankan pull asinkron per-layer di kartu `Tasks & Pulling`.
  - **Remove Image (`d` / `Delete`):** Menghapus image dengan dialog konfirmasi aman (menolak penghapusan paksa image yang sedang dipakai container berjalan tanpa konfirmasi eksplisit).
  - **Prune Terarah (`P`):** Membuka menu scope `Images`, `Containers` (stopped), `Networks`, atau `System`; setiap pilihan memakai dialog konfirmasi dengan estimasi ruang reclaimable dan laporan hasil prune.

### 2.5 Kartu `[5]` Networks & Mounts (Topology & Storage Context)

- **Konteks Kontainer & Global (tersedia):** Tab `Context` mengikuti container terpilih, sedangkan tab `Networks` dan `Volumes` memuat daftar global yang tetap bisa digunakan tanpa container terpilih. Pilihan/detail memakai ID network atau nama volume yang stabil; data cache diberi penanda jika refresh gagal atau koneksi terputus.
- **Inspeksi Network:** Nama network (`bridge`, `host`, `overlay`, custom compose network), driver, subnet/gateway, alamat IPv4/IPv6 container, MAC address, DNS aliases, serta pemetaan port host-ke-container (`0.0.0.0:8080 -> 8080/tcp`).
- **Inspeksi Volume & Bind Mounts:** Daftar named volumes dan host bind mounts, path sumber di host, path tujuan di dalam container, driver storage, serta status akses (`RW` / `RO`).
- **Manajemen Kebersihan (target, belum tersedia):** Penghapusan volume/network individual akan memakai guard konfirmasi ketat agar data persisten tidak terhapus tanpa sengaja. Angka referensi container pada inventori read-only bukan izin menghapus resource.

### 2.6 Kartu `[6]` Tasks & Pulling (Background Jobs & Disk Telemetry)

- **Multi-Layer Image Pull Tracker:** Saat pengguna menarik image melalui `[p]` atau `Compose Pull`, kartu ini menampilkan daftar layer image (`sha256 short id`) beserta progress bar individual (`Downloading`, `Verifying Checksum`, `Extracting`, `Pull complete`, `Already exists`) serta progres agregat dan kecepatan unduh per detik secara real-time.
- **Antrean & Log Aksi Background:** Menampilkan status pekerjaan asinkron yang sedang berjalan maupun yang baru selesai (seperti `compose up -d`, `compose build`, `system prune`, atau `image pull`), lengkap dengan indikator spinner/sukses/error.
- **Telemetri Disk Docker (`/system/df`):** Menampilkan ringkasan penggunaan ruang disk oleh Images, Containers, Local Volumes, dan Build Cache saat lebar kartu mencukupi (baris breakdown turun ke reclaimable saja pada kartu sempit), beserta estimasi **Reclaimable Space** dan shortcut menuju `System Prune` terarah.

### 2.7 Floating / Popup PTY Bash Terminal (`[b]`)

Salah satu pembeda utama Dockenk adalah kemampuan membuka terminal interaktif langsung di atas dashboard tanpa kehilangan konteks monitoring:

```
   ╭─ ● 🐚 Bash PTY: api-gateway (/bin/bash) ──────────── [Ctrl+G] Hide  [exit] Close ─╮
   │ root@a1b2c3d4e5f6:/app# ps aux                                                    │
   │ USER       PID %CPU %MEM    VSZ   RSS TTY      STAT START   TIME COMMAND          │
   │ root         1  0.4  1.2 124512 28416 ?        Ssl  14:20   0:03 ./api-server     │
   │ root        42  0.0  0.1   4624  3456 pts/0    Ss   16:45   0:00 /bin/bash        │
   │ root@a1b2c3d4e5f6:/app# █                                                         │
   ╰───────────────────────────────────────────────────────────────────────────────────╯
```

- **Instansiasi Cepat & Fallback Shell Otomatis:** Menekan `b` pada container yang sedang `running` membuka sesi `exec` interaktif (`Tty: true`, `AttachStdin/Stdout/Stderr: true`). Sistem mencoba `/bin/bash` terlebih dahulu, lalu otomatis melakukan fallback ke `/bin/sh` jika `bash` tidak tersedia di dalam image minimal (seperti `alpine` atau `busybox`), atau melaporkan error yang jelas pada image `distroless`/`scratch`.
- **Emulasi Terminal VT100 Terisolasi:** Output PTY dirender melalui parser layar virtual (`vt100`) di dalam area viewport modal (sekitar 80%×80% layar), mendukung warna ANSI, pergerakan kursor (`top`, `htop`, `vi`, `less`), dan *scrollback buffer* internal tanpa merusak buffer terminal utama Dockenk.
- **Sinkronisasi Ukuran (`SIGWINCH` / Resize Exec):** Setiap kali jendela terminal pengguna atau ukuran modal berubah, Dockenk memanggil API resize exec Docker (`/exec/{id}/resize`) agar `COLUMNS` dan `LINES` di dalam shell container selalu akurat.
- **Routing Input Eksklusif & Hide/Minimize (`Ctrl+G`):**
  - Saat modal PTY aktif, seluruh input ketikan (termasuk `Ctrl+C`, `Ctrl+D`, `Tab`, `Arrow`) diteruskan langsung ke stdin PTY container.
  - Menekan **`Ctrl+G`** menyembunyikan (*minimize*) modal PTY ke background tanpa mematikan proses shell; indikator `🐚 PTY: N bg` tampil di bar `Status`.
  - Menekan `b` kembali pada container tersebut langsung memulihkan (*resume*) layar PTY yang sedang berjalan; jika container memiliki sesi PTY background atau pengguna ingin mengelola sesi, pengguna dapat melanjutkan sesi secara instan.
  - Saat proses shell di dalam container keluar (`exit` atau `Ctrl+D`), modal otomatis tertutup dan fokus kembali ke kartu sebelumnya.

---

## 3. Alur Interaksi Utama (Keyboard & Mouse First-Class)

Dockenk menjamin paritas interaksi: seluruh tugas operasional dapat diselesaikan 100% menggunakan keyboard saja, maupun melalui kombinasi keyboard dan mouse yang natural.

### 3.1 Alur Harian Utama

1. **Peluncuran (`donk`):** Jalankan `donk` di terminal. Aplikasi memvalidasi TTY, membaca preferensi konfigurasi (`config.toml`), serta membuka koneksi asinkron ke Docker daemon (`/var/run/docker.sock` atau `DOCKER_HOST`).
2. **Pemantauan Stack & Container:** Kartu `[1] Explorer` menampilkan pohon Compose Projects dan Standalone Containers. Memilih sebuah container secara otomatis memperbarui `[2] Live Stats`, `[3] Live Logs & Inspector`, dan `[5] Networks & Mounts`.
3. **Investigasi Log & Konfigurasi:** Tekan `3` atau klik kartu `[3]`, saring log error dengan `Ctrl+F`, aktifkan JSON pretty-print dengan `j`, atau pindah ke tab `Env` dan `Inspect/Mounts` menggunakan `[` / `]` atau klik tab.
4. **Intervensi Langsung via Floating PTY (`[b]`):** Tekan `b` untuk masuk ke shell container, jalankan perintah diagnostik, tekan `Ctrl+G` untuk menyembunyikan terminal sambil mengamati lonjakan grafik di `[2] Live Stats` dan output di `[3] Live Logs`, lalu tekan `b` lagi untuk kembali ke sesi shell dan ketik `exit`.
5. **Manajemen Image & Pull Multi-Layer (`[p]`):** Tekan `p`, ketik nama image (misal `redis:7-alpine`), tekan `Enter`, dan pantau progress download/extract tiap layer secara live di kartu `[6] Tasks & Pulling` sembari tetap bebas bernavigasi di kartu lain.
6. **Pembersihan & Keluar Aman (`Ctrl+Q` / `q`):** Lakukan aksi stop/remove atau prune melalui dialog konfirmasi berpelindung (`Cancel` sebagai fokus awal), lalu keluar dari aplikasi dengan pemulihan state terminal dan pemutusan stream/PTY secara bersih.

### 3.2 Ringkasan Kontrak Input Keyboard & Mouse

| Aksi / Konteks | Shortcut Keyboard | Interaksi Mouse Setara |
| --- | --- | --- |
| Fokus Kartu Bento `1`–`6` | `1`, `2`, `3`, `4`, `5`, `6` atau `Tab` / `Shift+Tab` | Klik kiri pada area atau border kartu mana pun |
| Zoom / Unzoom Kartu Fokus | `z` | Klik header kartu (baris judul) |
| Navigasi Daftar & Scroll | `Up`/`Down` (`j`/`k`), `PageUp`/`PageDown`, `Home`/`End` | Scroll wheel pada kartu (tanpa mencuri fokus kartu aktif), klik track, atau drag thumb scrollbar 1 kolom |
| Resize Proporsi Panel | `Alt+Shift+Arrow` | Drag divider vertikal/horizontal `⋮` antar-kartu |
| Ganti Tab di Kartu `[3]` | `[` / `]` | Klik langsung pada label tab `[Logs]`, `[Env]`, `[Inspect/Mounts]` |
| Aksi Container | `s` (Start), `x` (Stop), `r` (Restart), `u` (Pause), `d` (Remove) | Klik chip `[s] Start`, `[x] Stop`, `[r] Restart`, atau `[d] Remove`; Pause/Kill tetap via keyboard |
| Floating PTY Bash Terminal | `b` (Buka/Resume), `Ctrl+G` (Hide ke background) | Klik chip `[b] Bash` atau tombol `[Ctrl+G] Hide` di header modal |
| Menu Docker Compose | `c` | Klik helper `[c] Compose` lalu pilih aksi |
| Pull Image Baru | `p` | Klik helper `[p] Pull` |
| Filter / Cari di Log & List | `Ctrl+F` atau `/` | Klik chip `⌕ Filter` di baris tab kartu `[3]`, atau chip `Filter` di header Explorer |
| Pengaturan Tampilan Runtime | `Alt+P` (Tema, Mode Warna, Profil Ikon) | Klik opsi di dalam modal Appearance (`Apply` / `Cancel`) |
| Bantuan & Keluar | `F1` atau `?` (Help), `q` atau `Ctrl+Q` (Quit) | Klik chip `[F1] All` atau `[Ctrl+Q] Quit` di Helper |

---

## 4. Non-Goals dan Batasan Produk

Agar produk tetap fokus, cepat, aman, dan memiliki kualitas rekayasa yang terukur, hal-hal berikut secara eksplisit berada **di luar cakupan (Non-Goals)** Dockenk:

1. **Bukan Orchestrator Cluster Kubernetes / Swarm Multi-Node:** Dockenk dirancang khusus untuk ekosistem **Docker Engine & Docker Compose** (baik daemon lokal maupun remote single-host via `DOCKER_HOST` / SSH socket). Manajemen Pod/Deployment Kubernetes berada di luar cakupan produk.
2. **Bukan IDE, Code Editor, atau Dockerfile Generator:** Dockenk tidak menyediakan editor teks untuk mengubah `Dockerfile`, `compose.yaml`, atau source code aplikasi. Untuk mengedit file konfigurasi, pengguna tetap menggunakan editor teks terminal seperti **Notefart (`naf`)**.
3. **Tidak Menginstal Daemon Docker, Helper CLI, atau Font Sistem Secara Otomatis:** Font terminal (termasuk Nerd Fonts v3), Docker Engine, dan plugin `docker compose` dikelola oleh lingkungan sistem pengguna. Dockenk mendeteksi ketersediaannya dan melakukan degradasi anggun (`Nerd` -> `Unicode` -> `Ascii`, serta pesan status yang jelas jika socket/CLI tidak tersedia).
4. **Tidak Melakukan Modifikasi Sistem Host di Luar Konteks Docker API/Compose:** Dockenk tidak mengubah konfigurasi jaringan host (`iptables`/`nftables`), tidak mengedit `/etc/docker/daemon.json`, dan tidak mengeksekusi shell host arbitrer di luar subcommand `docker compose` yang tervalidasi.
5. **Tidak Menyimpan Kredensial Registry dalam Plaintext Milik Sendiri:** Autentikasi pull image privat mengandalkan konfigurasi standar Docker (`~/.docker/config.json` / credential helpers) yang sudah ada di lingkungan pengguna.

---

## 5. Kriteria Penerimaan Produk (Acceptance Criteria)

Produk dinyatakan memenuhi standar kelulusan apabila seluruh kriteria terukur berikut terpenuhi pada lingkungan validasi yang didukung:

1. **Paritas Keyboard & Mouse Penuh:** Seluruh alur utama (navigasi 6 kartu Bento, start/stop/restart/remove container, aksi stack Compose, filter log, ganti tab inspector, pull image, buka/hide/resume Floating PTY Bash, serta Appearance switcher `Alt+P`) dapat diselesaikan dengan keyboard saja maupun kombinasi mouse (klik, wheel tanpa mencuri fokus, drag divider `⋮`, dan drag thumb scrollbar).
2. **Konsistensi Visual & Degradasi Tema/Ikon:**
   - Canvas utama menggunakan `Color::Reset` (mengikuti transparansi/background terminal pengguna) pada seluruh tema (`Notefart Dark`, `Notefart Light`, `Terminal`).
   - Mode warna mendukung `truecolor`, `256`, `16`, dan `none` (tanpa emisi SGR warna eksplisit pada mode `none`).
   - Profil ikon mendukung `IconMode::Nerd` (default Nerd Fonts v3), `IconMode::Unicode`, dan `IconMode::Ascii` tanpa merusak alignment border kartu atau memotong teks secara tidak valid pada batas karakter UTF-8.
3. **Kinerja Async Non-Blocking & Ramah Idle:**
   - Thread UI/rendering (`ratatui`) tidak pernah melakukan pemanggilan jaringan/socket pemblokir; seluruh komunikasi Docker dan subprocess Compose berjalan asinkron melalui `tokio`.
   - Saat container idle dan tidak ada perubahan stream log/stats/pty, proses `donk` tidak melakukan spin-loop CPU.
   - Ring buffer log membatasi jumlah baris di memori sehingga streaming log volume tinggi tidak menyebabkan kebocoran memori (unbounded RSS growth).
4. **Isolasi dan Keandalan Floating PTY Bash Terminal (`[b]`):**
   - Sesi PTY di dalam modal terisolasi melalui parser layar virtual `vt100`; urutan escape ANSI/cursor di dalam shell container tidak pernah bocor atau merusak border/layout Bento di luar modal.
   - Resize terminal memperbarui dimensi PTY container secara sinkron.
   - `Ctrl+G` menyembunyikan sesi ke background tanpa memutus proses, dan `exit` / `Ctrl+D` menutup sesi serta membersihkan descriptor/task dengan rapi.
5. **Keamanan Sanitasi & Guard Aksi Destruktif:**
   - Seluruh teks eksternal dari Docker (log container, nilai `Env`, nama container/image/network/volume, output `docker compose`) disanitasi dari control characters dan escape sequence berbahaya (OSC/CSI injection) sebelum dirender ke buffer TUI utama, sesuai [SECURITY.md](SECURITY.md).
   - Semua aksi destruktif (remove container/image/volume, kill, compose down dengan volume, system prune) wajib melewati modal konfirmasi dengan fokus default pada tombol **`Cancel`**.
6. **Ketahanan Ukuran Layar & Pemulihan Lifecycle Terminal:**
   - Pada ukuran terminal di bawah ambang minimum normal, aplikasi tidak panic dan tidak mengeksekusi aksi destruktif secara buta; mode **Zoom (`z`)** atau guard layar kecil tetap menjaga aplikasi dapat dipulihkan saat terminal diperbesar kembali.
   - Pada kondisi keluar normal (`q` / `Ctrl+Q`), error koneksi fatal, signal (`SIGINT`, `SIGTERM`, `SIGHUP`), maupun panic, aplikasi selalu memulihkan `termios` (raw mode), alternate screen, mouse capture, dan bracketed paste, serta menghentikan task background yang masih menggantung.

---

## 6. Keputusan yang Sudah Dikunci vs Keputusan Terbuka

### 6.1 Keputusan yang Sudah Dikunci

- **Identitas & Binary:** Nama proyek adalah **Dockenk**, nama crate Rust adalah `dockenk`, dan nama executable adalah **`donk`**.
- **Stack Teknologi Inti:** Rust (`edition = "2021"`/`"2024"`), `ratatui` + `crossterm` untuk rendering & decoding input terminal, `tokio` sebagai async runtime, `bollard` untuk komunikasi native dengan Docker Engine API (`/var/run/docker.sock`), dan `vt100` untuk emulasi layar virtual pada Floating PTY Bash Terminal.
- **Arsitektur Visual & Layout:** Layout Bento 6-Kartu (`Explorer`, `Live Stats`, `Live Logs & Inspector`, `Images`, `Networks & Mounts`, `Tasks & Pulling`) dengan frame `Status` 3 baris, baris `Helper` bawah, mode Zoom (`z`), palet warna semantik Notefart (`Color::Reset` canvas, `#8BC5FF` accent fokus `●`), serta `IconMode::Nerd` sebagai default.
- **Interaksi PTY & Compose:** Shortcut `[b]` untuk Floating PTY Bash Terminal dengan fallback otomatis `/bin/bash` -> `/bin/sh` dan hide/resume via `Ctrl+G`; pengelompokan Compose berbasis label standar `com.docker.compose.*`.
- **Keselamatan Default:** Fokus awal seluruh dialog konfirmasi aksi destruktif selalu berada pada `Cancel`.

### 6.2 Keputusan yang Masih Terbuka (Akan Divalidasi pada Tahap Implementasi)

- **Batas Kuota Default Ring Buffer & Concurrency:** Angka default jumlah baris maksimum ring buffer log per container (usulan awal: 10.000 baris) dan jumlah maksimum sesi PTY background simultan (usulan awal: 4 sesi aktif) yang akan dikalibrasi melalui profiling memori di [ROADMAP.md](ROADMAP.md).
- **Dukungan Koneksi Remote & Rootless Socket:** Prioritas urutan auto-discovery socket antara `DOCKER_HOST`, rootless Docker (`$XDG_RUNTIME_DIR/docker.sock`), Podman compatibility socket, dan `/var/run/docker.sock` standar.
- **Kustomisasi Keymap di `config.toml`:** Apakah tahap awal cukup menggunakan keymap standar yang sudah dikunci dengan konfigurasi visual (`theme`, `colors`, `icons`) seperti Notefart, atau perlu membuka remapping shortcut kustom pada rilis berikutnya.

Urutan tahapan implementasi, pengujian risiko, dan kriteria bukti kelulusan untuk seluruh kapabilitas di atas diatur di [ROADMAP.md](ROADMAP.md).
