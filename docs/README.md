# Panduan Teknis & Indeks Dokumentasi Dockenk

Referensi arsitektur, kontrak visual, batas keamanan, dan rencana pengembangan bertahap untuk **Dockenk** (`dockenk`, executable **`donk`**). Untuk gambaran cepat produk, mockup antarmuka Bento 6-Kartu, dan daftar shortcut harian, mulai dari [README utama](../README.md).

**Status saat ini: `v0.2.0`, Tahap 0–4 terimplementasi dan terverifikasi.** Dokumen-dokumen di dalam direktori `docs/` menetapkan kontrak tunggal untuk implementasi TUI manajemen Docker & Docker Compose berbasis Rust. Suatu fitur hanya dinaikkan statusnya menjadi *terimplementasi* setelah kode, tes otomatis, dan verifikasi sesi PTY nyata memenuhi bukti kelulusan di [ROADMAP.md](ROADMAP.md); Tahap 5 (profiling performa dan soak) masih terbuka.

## Arah Produk yang Disepakati

Keputusan inti berikut menjadi fondasi tetap lintas seluruh dokumen dan modul kode:

- **Identitas & Penamaan:** Nama produk **Dockenk**, nama crate Cargo `dockenk`, nama binary utama **`donk`**, dan lokasi konfigurasi pengguna di `$XDG_CONFIG_HOME/dockenk/config.toml` (atau `~/.config/dockenk/config.toml`).
- **Positioning *"Swiss Army Knife"* Docker Cockpit:** Menggabungkan manajemen siklus hidup Docker Compose & container standalone, pemantauan telemetri real-time, pembacaan log cerdas & inspeksi terstruktur, manajemen katalog image dengan progress pull per-layer, pemetaan jaringan/volume, serta **Floating / Popup PTY Bash Terminal (`[b]`)** tanpa perlu keluar dari TUI.
- **Tumpukan Teknologi Rust Modern:**
  - Rendering TUI deklaratif berbasis **`ratatui`** dan backend terminal **`crossterm`**.
  - Runtime asinkron **`tokio`** yang memisahkan thread UI dari I/O jaringan dan proses anak.
  - Klien Docker Engine API asinkron **`bollard`** (untuk stream event, stats, logs, inspect, pull image, dan exec PTY) yang dikombinasikan dengan eksekusi terkelola CLI `docker compose` untuk orkestrasi level project.
  - Emulasi layar virtual **`vt100`** untuk mengisolasi penuh stream ANSI/PTY di dalam modal Floating Bash Terminal.
- **DNA Visual Notefart (`naf`) & superfile:**
  - Canvas transparan penuh mengikuti latar terminal pengguna (`Color::Reset`) pada semua tema (`Notefart Dark` sebagai default, `Notefart Light`, dan `Terminal`), dengan degradasi warna `auto`/`truecolor`/`256`/`16`/`none`.
  - Kartu panel berbingkai penuh membulat (`╭─ ... ─╮`) dengan indikator fokus `●` dan warna border aktif `accent` (`#8BC5FF` pada Dark / `#1F6FEB` pada Light).
  - Profil ikon **Nerd Fonts v3** (`IconMode::Nerd` / `--icons nerd` sebagai default) yang dilengkapi fungsi klasifikasi ikon image otomatis (`classify_image`), serta fallback `Unicode` (`--icons unicode`) dan `Ascii` (`--icons ascii`).
  - Scrollbar internal 1-kolom di tepi kanan dalam kartu, kartu `Status` 3 baris di bagian bawah, dan baris `Helper` (`[tombol] Aksi`) di baris terakhir layar.
- **Interaksi Setara Keyboard & Mouse:** Dukungan penuh untuk navigasi satu tombol, klik kartu/tab, scroll wheel per kartu tanpa mencuri fokus aktif, drag thumb scrollbar, serta drag divider vertikal `⋮` untuk mengatur ulang lebar kolom Bento.

## Ringkasan Arsitektur Bento 6-Kartu & Floating Terminal

Antarmuka utama dibagi ke dalam struktur grid **Bento 6-Kartu** ditambah dock `Status` dan baris `Helper`, serta lapisan modal mengambang untuk interaksi mendalam:

| Komponen / Kartu | Posisi Default | Tanggung Jawab Utama |
| --- | --- | --- |
| **1. `Explorer`** | Kiri Atas | Pohon hierarki Docker Compose Projects (dengan indikator rasio `running/total` yang dapat di-expand/collapse) dan grup Standalone Containers beserta status dan port singkat. |
| **2. `Live Stats`** | Kanan Atas | Visualisasi gauge dan angka real-time untuk container aktif: persentase CPU, pemakaian & limit Memory, laju Network I/O (`↓`/`↑`), Block I/O (`R`/`W`), jumlah PIDs, serta uptime/healthcheck. |
| **3. `Live Logs & Inspector`** | Kanan Tengah | Panel multi-tab (`[Logs]`, `Env`, `Inspect/Mounts`) dengan streaming log terformat (termasuk toggle JSON pretty-print `j`), live filter/search (`/` atau `Ctrl+F`), toggle follow (`f`), masking variabel sensitif (`m`), dan detail mount/konfigurasi. |
| **4. `Images`** | Kiri Bawah | Katalog image lokal lengkap dengan ikon klasifikasi distro/service (`classify_image`), tag, ukuran, status pemakaian, pemicu pull image baru (`p`), serta penghapusan/prune (`d`/`P`). |
| **5. `Networks & Mounts`** | Tengah Bawah | Ringkasan topologi jaringan container terpilih (nama network, alamat IPv4/IPv6, gateway, port forwarding `host->container`) serta daftar bind mount dan named volume. |
| **6. `Tasks & Pulling`** | Kanan Bawah | Monitor tugas asinkron yang sedang berjalan (progress bar download & ekstraksi pull image per-layer, progres `compose up/down/build`) serta ringkasan ruang disk `Reclaimable`. |
| **Floating PTY Bash Terminal (`[b]`)** | Modal Tengah (Overlay) | Popup terminal interaktif (`docker exec -it` ke `/bin/bash` atau `/bin/sh`) yang di-render melalui parser `vt100` di atas dashboard; dapat disembunyikan ke background dan dipanggil kembali dengan `Ctrl+G`. |

## Matriks Indeks Dokumentasi

Gunakan matriks di bawah ini untuk menavigasi spesifikasi sesuai peran dan kebutuhan implementasi:

| Dokumen | Fokus & Cakupan | Pertanyaan Utama yang Dijawab |
| --- | --- | --- |
| [AGENTS.md](../AGENTS.md) | Tata kelola agen, pembagian peran Orchestrator/Worker/Reviewer, dan batas engineering. | *Bagaimana aturan kontribusi, kepemilikan file, dan standar kualitas proyek ini?* |
| [PRODUCT.md](PRODUCT.md) | Kebutuhan produk, persona pengguna, spesifikasi fungsional Bento 6-panel & Floating Bash Terminal, non-goals, dan acceptance criteria. | *Fitur apa saja yang wajib ada di `donk`, apa yang sengaja tidak dibuat, dan kapan produk dinyatakan memenuhi kebutuhan pengguna?* |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Struktur modul crate `dockenk`, model `AppState`, event loop MPSC non-blocking, integrasi `bollard` + CLI `compose`, manajemen sesi PTY `vt100`, dan invariant sistem. | *Bagaimana kode Rust diorganisasikan agar rendering bebas I/O pemblokir dan sesi Docker/PTY tetap sinkron serta aman?* |
| [DESIGN.md](DESIGN.md) | Geometri layout Bento 6-Kartu, ukuran minimum & responsivitas, token warna Notefart Dark/Light/Terminal, katalog ikon Nerd Font v3 & `classify_image`, desain modal (`[b]`, `Alt+P`, `F1`), serta peta keyboard/mouse. | *Bagaimana tampilan piksel/sel setiap kartu, aturan warna `Color::Reset`, ikon apa yang dipakai, dan bagaimana interaksi keyboard/mouse bekerja?* |
| [SECURITY.md](SECURITY.md) | Model ancaman Docker socket, sanitasi log & metadata tidak tepercaya dari injeksi escape sequence ANSI, isolasi viewport `vt100`, masking rahasia `Env`, guard konfirmasi aksi destruktif, dan pemulihan lifecycle terminal. | *Bagaimana mencegah log berbahaya merusak terminal host, mengamankan sesi PTY, dan mencegah pengguna menghapus container/volume secara tidak sengaja?* |
| [ROADMAP.md](ROADMAP.md) | Tahapan pembangunan bertahap (Milestone M0–M6), urutan dependensi antar-komponen, strategi pengujian unit/integrasi/PTY, dan kriteria bukti kelulusan. | *Dalam urutan apa modul harus dibangun dan bukti pengujian apa yang wajib lulus sebelum tahap berikutnya dimulai?* |

### Panduan Navigasi Pembaca

1. **Product Owner & Pengguna Baru:** Baca [README utama](../README.md) → [PRODUCT.md](PRODUCT.md) → [DESIGN.md](DESIGN.md).
2. **Engineer / Worker Implementasi UI (`chrome`, `theme`, `ui`):** Baca [AGENTS.md](../AGENTS.md) → [DESIGN.md](DESIGN.md) → [ARCHITECTURE.md](ARCHITECTURE.md).
3. **Engineer / Worker Backend Docker & PTY (`docker`, `pty`, `state`):** Baca [AGENTS.md](../AGENTS.md) → [ARCHITECTURE.md](ARCHITECTURE.md) → [SECURITY.md](SECURITY.md).
4. **Reviewer & QA Verifikasi:** Baca [AGENTS.md](../AGENTS.md) → [SECURITY.md](SECURITY.md) → [ROADMAP.md](ROADMAP.md).

## Prinsip Pengembangan & Verifikasi Bertahap

Untuk menjaga kualitas setara Notefart (`naf`), pengembangan `dockenk` mengikuti disiplin verifikasi berikut:

1. **Pemisahan Ketat Rendering dan I/O:** Fungsi render `ratatui` harus murni membaca snapshot `AppState` secara sinkron dalam waktu sub-milidetik. Seluruh komunikasi socket Docker (`bollard`), pemanggilan subprocess `docker compose`, dan pembacaan byte stream PTY wajib berjalan di task `tokio` terpisah yang mengirim pesan terstruktur melalui channel berbatas (bounded MPSC).
2. **Sanitasi Default untuk Semua String Eksternal:** Nama container, label Compose, baris log, variabel environment, dan pesan error daemon dianggap sebagai input tidak tepercaya. Semua karakter kontrol dan escape sequence berbahaya wajib dilucuti atau dinormalisasi sebelum masuk ke widget teks utama, kecuali stream PTY yang secara khusus dikurung di dalam parser `vt100::Parser`.
3. **Verifikasi Berbasis Bukti (Evidence-Driven Milestones):**
   - Setiap tahap di [ROADMAP.md](ROADMAP.md) mengharuskan pemeriksaan format (`cargo fmt --check`), analisis statis (`cargo clippy`), unit test logika state/layout/sanitasi (`cargo test`), serta uji smoke TUI nyata di dalam sesi PTY/tmux.
   - Mode degradasi visual (`--theme dark|light|terminal`, `--colors truecolor|256|16|none`, `--icons nerd|unicode|ascii`) dan batas ukuran layar minimum harus diuji untuk memastikan aplikasi tidak mengalami *panic* pada terminal sempit dan selalu memulihkan state terminal saat keluar.
4. **Kejujuran Status Dokumentasi:** Jangan mencampuradukkan rencana arsitektur dengan perilaku yang sudah rilis. Setiap perubahan kontrak selama implementasi wajib diperbarui secara sinkron pada dokumen acuan terkait di `docs/`.
