# AGENTS.md — Dockenk

Aturan kerja untuk agen yang berkontribusi pada repository ini. Berlaku dari root ke seluruh direktori, kecuali aturan yang lebih spesifik menetapkan batas tambahan. File ini tidak menjalankan worker secara otomatis dan tidak menggantikan instruksi sistem, developer, atau permintaan pengguna yang berlaku.

## 1. Bahasa dan arah produk

- Gunakan bahasa Indonesia untuk diskusi, rencana, dan dokumentasi; ikuti konvensi kode Rust untuk identifier dan komentar teknis.
- **Dockenk** (`dockenk`, binary utama `donk`) adalah antarmuka manajemen Docker & Docker Compose berbasis terminal (TUI) yang dibangun menggunakan **Rust** dan **Ratatui**.
- Arah produk utama:
  - **"Swiss Army Knife" Docker Cockpit:** Menggabungkan monitoring container/compose, live stats, smart log viewer & structured inspector, manajemen image (termasuk pull dengan progress per-layer), inspeksi network & volume, serta **Floating / Popup PTY Bash Terminal** (`exec -it`) tanpa meninggalkan TUI.
  - **DNA Visual Notefart & Superfile:** Mewarisi bahasa desain [Notefart](file:///home/wagydev/agyDir/First) — canvas transparan mengikuti terminal (`Color::Reset`), palet semantik (`Notefart Dark`, `Notefart Light`, `Terminal`), kartu panel berbingkai penuh membulat (`╭─ ... ─╮`) dengan indikator fokus `●` dan warna `accent` (`#8BC5FF`), profil ikon **Nerd Fonts v3** (`IconMode::Nerd` sebagai default, dengan fallback `Unicode` dan `Ascii` serta auto-classification ikon image `classify_image`), scrollbar internal 1 kolom, frame `Status` 3 baris, dan baris `Helper` `[tombol] Aksi` di bagian paling bawah.
  - **Layout Bento 6-Kartu:**
    1. `Explorer` (Kiri Atas — Compose Projects & Containers tree)
    2. `Live Stats` (Kanan Atas — CPU, Memory, Net I/O, Block I/O, PIDs)
    3. `Live Logs & Inspector` (Kanan Tengah — Tab `Logs`, `Env`, `Inspect/Mounts`, dengan filter/search dan JSON formatting)
    4. `Images` (Kiri Bawah — Daftar image lokal, ukuran, pull/remove/prune)
    5. `Networks & Mounts` (Tengah Bawah — Topologi network container, IP, port mapping, dan volume mounts)
    6. `Tasks & Pulling` (Kanan Bawah — Progress bar background task seperti pull image per-layer, compose up/down/build, dan info reclaimable disk)
  - **Interaksi Setara Keyboard & Mouse:** Navigasi penuh lewat shortcut keyboard maupun klik/drag/scroll mouse (termasuk drag divider `⋮`, klik tab, scroll wheel per kartu tanpa mencuri fokus, dan drag thumb scrollbar).
- Jangan menganggap isi mockup sebagai fitur yang sudah diimplementasikan atau kontrak dependency yang sudah teruji sebelum kode tersedia.

## 2. Acuan dan keputusan

Baca bagian yang relevan sebelum merancang atau mengubah perilaku:

| Acuan | Tanggung jawab |
| --- | --- |
| [docs/README.md](docs/README.md) | Arah yang disepakati dan indeks dokumentasi |
| [docs/PRODUCT.md](docs/PRODUCT.md) | Kebutuhan produk, cakupan fitur, non-goals, dan kriteria penerimaan |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Batas komponen, model state, arsitektur async Docker/PTY, dan invariant |
| [docs/DESIGN.md](docs/DESIGN.md) | Interaksi, tema, warna, font terminal, ikon Nerd Font v3, Bento 6-panel layout, dan Floating Bash Terminal |
| [docs/SECURITY.md](docs/SECURITY.md) | Keamanan Docker socket, sanitasi log/escape sequence, isolasi PTY exec, dan guard aksi destruktif |
| [docs/ROADMAP.md](docs/ROADMAP.md) | Urutan tahapan implementasi dan kriteria bukti kelulusan |

- Pisahkan keputusan yang disepakati, usulan draft, dan perilaku yang benar-benar tersedia. Jangan menaikkan status draft menjadi perilaku terimplementasi secara diam-diam.
- Orchestrator / delegator boleh memutuskan detail teknis yang berada dalam cakupan permintaan pengguna; catat alasan dan selaraskan dokumen terkait sebelum mengirim kontrak ke worker.
- Keputusan yang mengubah cakupan produk, berisiko merusak container/volume pengguna, atau menimbulkan tradeoff material harus dibawa kepada pengguna dengan rekomendasi konkret.
- Jangan menyalin spesifikasi teknis panjang ke file ini; perbarui dokumen acuan yang tepat di `docs/`.

## 3. Peran

### Orchestrator / Delegator / Integrator — agen utama

Agen utama memiliki tanggung jawab end-to-end:

1. Memahami kebutuhan, memeriksa kondisi repository, dan menetapkan acceptance criteria.
2. Menentukan struktur, batas modul, model state, serta kontrak antardokumen/antarkomponen sebelum membagi pekerjaan.
3. Memetakan dependensi dan kepemilikan file secara eksklusif; menyelesaikan prasyarat bersama secara inline.
4. Mengirim tugas mandiri yang lengkap kepada worker secara paralel, lalu mengoordinasikan integrasi.
5. Menugaskan reviewer untuk memeriksa konsistensi, kelengkapan, invariant, dan kualitas hasil worker.
6. Menyelesaikan konflik atau temuan review, memperbarui dokumen/kode terkait, serta memverifikasi hasil akhir sebelum melapor ke pengguna.

Delegasi tidak memindahkan tanggung jawab desain, kualitas, atau kelengkapan dari orchestrator.

### Worker implementasi

- Kerjakan target yang diberikan sesuai kontrak dan batas kepemilikan file.
- Baca pola referensi serta dokumentasi yang relevan; jangan mengandalkan konteks percakapan yang tidak diberikan.
- Jangan memperluas scope, mengganti kontrak bersama, menambah dependency di luar kesepakatan, atau mengubah file milik worker lain.
- Jika menemukan hambatan kontrak, laporkan fakta, lokasi, dampak, dan solusi yang disarankan kepada orchestrator.
- Jangan menjalankan build, lint, test, atau formatter paralel selama worker lain sedang aktif menulis kecuali diinstruksikan secara eksplisit.
- Laporkan file yang dibuat/diubah, ringkasan isi/perilaku, asumsi, risiko, serta pemeriksaan yang disarankan.

### Reviewer

- Tinjau secara **read-only**, kecuali secara eksplisit ditugaskan sebagai implementer untuk perbaikan tertentu.
- Fokus pada correctness, konsistensi lintas dokumen/modul, invariant arsitektur, keamanan (sanitasi terminal, guard aksi destruktif, isolasi PTY), dan kesesuaian dengan kebutuhan pengguna.
- Setiap temuan harus menyertakan lokasi file/bagian, penjelasan ketidakcocokan atau risiko, dampak, dan rekomendasi perbaikan yang konkret.
- Reviewer memberi temuan objektif kepada orchestrator, bukan mengambil alih keputusan produk.

## 4. Kapan dan bagaimana mendelegasikan

- Orchestrator melakukan scoping awal dan menulis kontrak bersama sebelum membagi pekerjaan ke worker.
- Kirim bagian-bagian independen dalam satu batch paralel dengan kepemilikan file yang **tidak bersinggungan** (satu file hanya dimiliki oleh satu penulis pada satu waktu).
- Setelah batch worker selesai, jalankan reviewer read-only untuk memvalidasi koherensi hasil sebelum integrasi dinyatakan selesai.
- **Alokasi Model Agen & Efisiensi Kuota (Wajib Dipatuhi):**
  - **Orchestrator / Integrator:** Tetap menggunakan **Gemini 4 Argon**.
  - **Reviewer / Verifier:** Tetap menggunakan **Gemini 4 Argon** (`inherit` / `pro` atau pin ke Gemini 4 Argon pada swarm) agar kualitas audit arsitektur, invariant, dan keamanan tetap ketat.
  - **Worker Implementasi:** Wajib dibagi ke model **Gemini 4 Hydrogen** dan **Gemini 4 Neon** (melalui parameter `model` pada `swarm` atau tier `flash` / `flash_lite` pada `invoke_subagent`) untuk menghemat kuota mingguan Argon.
    - Gunakan **Gemini 4 Neon** untuk worker implementasi modul kompleks (misalnya async Docker/PTY/log engine, layout geometry, state machine).
    - Gunakan **Gemini 4 Hydrogen** untuk worker implementasi modul yang lebih terstruktur/ringan (misalnya theme/icon mapping, config parser, help catalog, boilerplate/unit test).

## 5. Kontrak minimum setiap tugas worker

Orchestrator harus memberikan informasi berikut pada setiap penugasan worker:

| Bagian | Isi wajib |
| --- | --- |
| Tujuan | Hasil atau perilaku yang harus dicapai dan alasannya |
| Konteks | Acuan dokumen, keputusan desain yang disepakati, dan referensi proyek |
| Kepemilikan | Daftar file yang boleh dibuat/diedit dan file yang dilarang disentuh |
| Antarmuka & Kontrak | Terminologi, nama komponen, palet warna, shortcut, dan struktur yang harus selaras dengan worker lain |
| Acceptance | Kriteria kelengkapan, konsistensi tautan, dan invariant yang harus dipenuhi |
| Laporan | Daftar perubahan, asumsi, risiko, dan status penyelesaian |

## 6. Batas engineering

- Pisahkan state aplikasi, komunikasi async Docker (`bollard` / CLI compose / PTY exec), decoding input terminal, dan rendering (`ratatui`). Rendering tidak pernah melakukan panggilan jaringan/socket atau I/O pemblokir.
- Gunakan desain modular yang bersih: `chrome` dan `theme` berbagi fondasi geometri dan token semantik dengan filosofi Notefart (`Color::Reset` canvas, kontras terukur, degradasi warna `truecolor`/`256`/`16`/`none`, profil ikon `nerd`/`unicode`/`ascii`).
- Semua output eksternal (log container, environment variable, nama container/image/network, output compose) dianggap **input tidak tepercaya**: wajib disanitasi dari control characters / escape sequence berbahaya sebelum dirender ke buffer terminal utama, sedangkan stream PTY di dalam Floating Bash Terminal harus diisolasi penuh melalui parser layar virtual (`vt100`) yang dibatasi pada kotak viewport modal.
- Aksi destruktif (remove container/image/volume, system prune, compose down `-v`, kill) wajib memiliki dialog konfirmasi dengan fokus awal pada `Cancel` dan guard ukuran layar minimum.
- Lifecycle terminal (raw mode, alternate screen, mouse capture, bracketed paste) dan cleanup sesi PTY aktif harus dipulihkan secara terpusat pada normal exit, error, maupun panic/signal yang dapat ditangani.

## 7. Dokumentasi dan kriteria selesai

Pekerjaan selesai hanya jika:

- Seluruh acceptance criteria dan cakupan yang diminta pengguna terpenuhi.
- Hasil seluruh worker telah diperiksa oleh reviewer dan temuan yang relevan telah ditangani oleh orchestrator.
- Seluruh tautan antar-dokumen (`README.md`, `AGENTS.md`, `docs/*.md`) valid dan menggunakan terminologi serta kontrak yang konsisten.
- Laporan akhir menyajikan hasil kerja, ringkasan verifikasi reviewer, serta langkah berikutnya secara ringkas dan jelas.
