# Roadmap Implementasi Dockenk (`dockenk` / `donk`)

Status: **Runtime Pengembangan; tahap 0–4 terimplementasi dan terverifikasi, penerimaan produksi penuh belum dinyatakan**. Tahapan di bawah tetap merupakan target dan bukti penerimaan yang harus dipenuhi; status per tahap hanya mencerminkan bukti yang benar-benar dijalankan pada [bukti terbaru](#bukti-verifikasi-terbaru-2026-12-17).

Setiap tahap dirancang secara inkremental dengan pembagian tanggung jawab yang bersih sesuai [ARCHITECTURE.md](ARCHITECTURE.md), standar visual [DESIGN.md](DESIGN.md), serta batas keamanan [SECURITY.md](SECURITY.md). Suatu tahap hanya dinyatakan **Lulus** apabila seluruh kriteria bukti kelulusan (*evidence-based acceptance*) pada tahap tersebut telah diverifikasi melalui unit test dan pengujian PTY terisolasi.

---

## Ringkasan Tahapan Implementasi

| Tahap | Fokus Utama | Deliverable Inti | Status Saat Ini |
| --- | --- | --- | --- |
| **Tahap 0** | Spike & Fondasi Chrome/Terminal | Engine `theme`, `chrome`, `scrollbar`, `input`, `terminal` bergaya Notefart + koneksi awal `bollard` ke `/var/run/docker.sock` | Terimplementasi & terverifikasi (CI + PTY) |
| **Tahap 1** | Bento 6-Panel Layout & Explorer | Rendering 6 kartu Bento, mode Zoom (`z`), mouse hit-testing/drag divider `⋮`, Compose & Container tree, aksi lifecycle container + guard konfirmasi | Terimplementasi & terverifikasi (CI + PTY) |
| **Tahap 2** | Live Stats & Smart Log Viewer / Inspector | Stream stats CPU/MEM/NET/BLK/PIDs, streaming log ring buffer, filter `Ctrl+F`, JSON log formatter (`j`), tab `Env` & `Inspect/Mounts` | Terimplementasi & terverifikasi (CI + PTY) |
| **Tahap 3** | Floating PTY Bash Terminal (`[b]`) | Integrasi `bollard::exec` (PTY attach + resize) dengan layar virtual `vt100`, routing input penuh, fallback `bash`->`sh`, hide/resume (`Ctrl+G`) | Terimplementasi & terverifikasi (CI live Docker + PTY) |
| **Tahap 4** | Image Pulling Multi-Layer, Networks, Volumes & Compose Runner | Pull image (`[p]`), inspeksi/manajemen resource, Compose (`[c]`), targeted prune | Terimplementasi (CI); hapus network/volume individual tetap di luar cakupan |
| **Tahap 5** | Polish, Appearance Persisten (`Alt+P`), Hardening & Distribusi | Konfigurasi `config.toml`, switcher runtime `Alt+P`, matriks pengujian PTY/Linux lengkap, audit sanitasi/keamanan, dan paket rilis `donk` | Sebagian: appearance/help/distribusi lulus; profiling performa & soak belum terdokumentasi |

### Cakupan Pengujian Otomatis yang Tersedia

- Tes unit tetap dijalankan oleh Linux CI melalui `cargo test --locked --all-targets`.
- Quality gate memakai `cargo fmt --all -- --check` dan `cargo clippy --locked --all-targets --no-deps -- -D warnings` pada toolchain yang dipin. Warning kode proyek, termasuk target tes, menggagalkan CI; dependency eksternal tidak dilint.
- `tests/docker_live.rs` menggunakan daemon Docker nyata dengan `--ignored --test-threads=1`: lifecycle, stats/logs/inspect, sanitasi, Bash/sh, resize/hide/resume/exit PTY, serta inventori network/volume dengan referensi container non-running dan resource yang dihapus di luar aplikasi.
- `scripts/test-terminal.py` menjalankan binary di PTY Linux nyata untuk penolakan non-TTY dan pemulihan terminal setelah resize, `Ctrl+Q`, `SIGINT`, `SIGTERM`, dan `SIGHUP`.
- `scripts/test-resource-inventory.py` menjalankan binary di PTY nyata dengan API fixture lokal: daftar/detail global tanpa container, IPAM/path panjang, stabilitas target refresh, Help, error/partial/kosong, serta layar kecil. Tes ini berbeda dari pengujian daemon nyata.
- `scripts/test-appearance.py` memeriksa empat profil representatif pada PTY nyata, termasuk tidak adanya warna eksplisit pada mode `none` dan glyph chrome ASCII. Tes juga membuktikan draft/Apply/Cancel melalui keyboard dan mouse, restart/persistensi dengan izin privat, `--no-config`, batas minimum `40×10`, serta penolakan symlink/FIFO tanpa mengganti pengaturan aktif.
- `scripts/test-dialog-mouse.py` menguji Compose/Pull Image melalui klik PTY: pemilihan tanpa eksekusi, Run/Close, Down dengan default Cancel tanpa `-v`, edit UTF-8/Shift-click/overflow, refresh Images setelah pull, serta batas `40×10` dan `40×7`. Fixture API/CLI tidak menyentuh daemon atau stack pengguna.
- Fixture Docker memakai nama/label unik, container tanpa capabilities dan root filesystem read-only, serta jaringan none atau network internal milik fixture. Cleanup berbasis ID/nama hanya menghapus container, network, dan volume milik tes; CI `always()` membersihkan sisa fixture berlabel run tersebut.

Keberadaan pengujian ini bukan klaim seluruh milestone sudah lulus; kriteria penerimaan produk dan matriks verifikasi lain di bawah tetap berlaku.


---

## Tahap 0 — Spike & Fondasi Chrome/Terminal

Tujuan: membangun kerangka dasar aplikasi TUI yang stabil, bebas flicker, dan aman dalam mengelola lifecycle terminal serta koneksi asinkron pertama ke Docker Engine.

### Pekerjaan
- Menginisialisasi workspace Cargo untuk crate `dockenk` dengan target binary utama **`donk`**.
- Mengadaptasi dan mem-porting fondasi UI modular bergaya Notefart (`naf`):
  - **`terminal`**: pengaktifan raw mode, alternate screen, mouse capture, bracketed paste, serta *drop guard* dan signal/panic hook terpusat untuk pemulihan `termios` secara menyeluruh.
  - **`theme`**: palet semantik (`Notefart Dark`, `Notefart Light`, `Terminal`) dengan canvas transparan `Color::Reset`, degradasi warna (`truecolor`, `256`, `16`, `none`), serta profil ikon **Nerd Fonts v3** (`IconMode::Nerd` sebagai default, `IconMode::Unicode`, `IconMode::Ascii`) dan fungsi klasifikasi ikon image `classify_image`.
  - **`chrome` & `scrollbar`**: primitif kartu berbingkai membulat (`╭─ ... ─╮`), indikator fokus `●` berwarna `accent` (`#8BC5FF`), scrollbar internal 1 kolom, frame `Status` 3 baris, dan baris `Helper` `[tombol] Aksi`.
  - **`input`**: decoder event keyboard dan mouse (klik, drag, scroll wheel, double-click) yang bersih dan bebas deadlock pada paste parsial.
- Mengintegrasikan runtime `tokio` dan klien `bollard` untuk menghubungkan `donk` ke `/var/run/docker.sock` (atau `DOCKER_HOST`), membaca info versi daemon (`/version`, `/info`), serta menampilkan status koneksi secara live di frame `Status`.
- Menyediakan flag CLI dasar (`--help`, `--version`, `--host`, `--theme`, `--colors` / `--color`, `--icons`, `--config`, `--no-config`, `--save-config`) dengan penolakan awal yang bersih apabila dijalankan tanpa TTY.

### Risiko yang Diuji
- Kebocoran state terminal (`termios` rusak atau mouse capture tertinggal) saat proses dihentikan paksa oleh signal (`SIGTERM`, `SIGINT`, `SIGHUP`) atau ketika koneksi ke `/var/run/docker.sock` gagal (misalnya daemon mati atau *permission denied*).
- Lebar tampilan glyph Nerd Font v3 vs Unicode vs ASCII pada perhitungan kolom header kartu dan alignment sudut border.
- Koeksistensi event loop `crossterm` (terminal input) dengan channel event async `tokio` (`mpsc`) tanpa menyebabkan kelaparan thread (*starvation*) atau pemakaian CPU tinggi saat idle.

### Kriteria Bukti Kelulusan
- `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets --no-deps -- -D warnings`, tes terkait, dan `cargo build --bin donk` lolos tanpa warning.
- Menjalankan `donk` tanpa TTY atau dengan argumen tidak valid keluar dengan kode nonzero tanpa mencetak escape sequence kontrol terminal.
- Pada sesi PTY `120×36`, `donk` berhasil terhubung ke Docker daemon (atau menampilkan kartu/status error yang jelas dan tetap responsif jika socket tidak dapat diakses), merender frame `Status` dan `Helper`, serta keluar bersih dengan `q` / `Ctrl+Q` sambil memulihkan `termios`, alternate screen, mouse capture, dan bracketed paste.
- Unit test membuktikan pemetaan warna `Notefart Dark`/`Light`/`Terminal`, mode `none` tanpa SGR warna eksplisit, serta klasifikasi `classify_image` pada ketiga `IconMode` (`Nerd`, `Unicode`, `Ascii`).

---

## Tahap 1 — Bento 6-Panel Layout & Explorer (Containers + Compose Grouping)

Tujuan: mewujudkan tata letak **Bento 6-Kartu** yang responsif terhadap keyboard maupun mouse, serta menghadirkan pengelolaan container dan pengelompokan proyek Docker Compose di kartu `[1] Explorer`.

### Pekerjaan
- Membangun engine layout **Bento 6-Kartu**:
  1. `[1] Explorer` (Kiri Atas)
  2. `[2] Live Stats` (Kanan Atas)
  3. `[3] Live Logs & Inspector` (Kanan Tengah)
  4. `[4] Images` (Kiri Bawah)
  5. `[5] Networks & Mounts` (Tengah Bawah)
  6. `[6] Tasks & Pulling` (Kanan Bawah)
- Mengimplementasikan navigasi fokus kartu (`1`–`6`, `Tab`/`Shift+Tab`, klik mouse), mode **Zoom (`z`)** untuk memperbesar kartu aktif ke seluruh ruang body, serta resize proporsi panel lewat keyboard (`Alt+Shift+Arrow`) dan drag divider `⋮` dengan mouse.
- Mengimplementasikan scrollbar vertikal 1 kolom beserta hit-testing klik track, drag thumb, dan scroll wheel per kartu (scroll wheel pada kartu nonaktif menggulir isi kartu tersebut tanpa mencuri fokus kartu aktif).
- Mengimplementasikan daftar container real-time melalui `/containers/json?all=true` dan langganan stream `/events` Docker untuk pembaruan state otomatis.
- Menyusun pohon hierarki di `[1] Explorer`: mengelompokkan container berdasarkan label `com.docker.compose.project` (lengkap dengan expand/collapse tree) dan memisahkan `Standalone Containers`.
- Mengimplementasikan aksi lifecycle container: Start (`s`), Stop (`x`), Restart (`r`), Pause/Unpause (`u`), Kill (`K`), dan Remove (`d` / `Delete`).
- Membangun modal konfirmasi untuk aksi destruktif (`Remove`, `Kill`) dengan fokus awal wajib pada **`Cancel`** dan guard ukuran terminal minimum.

### Risiko yang Diuji
- *Stale mouse hit-testing* setelah resize jendela terminal, drag divider `⋮`, atau toggle mode Zoom (`z`).
- Race condition antara aksi container yang baru dipicu pengguna (misal `Restart` atau `Remove`) dan event asinkron dari stream `/events` Docker.
- Perilaku layout pada terminal berukuran sempit/pendek (misalnya `80×24` atau `40×12`) agar border, scrollbar, dan modal konfirmasi tidak saling menimpa atau menyebabkan panic out-of-bounds.

### Kriteria Bukti Kelulusan
- Seluruh 6 kartu Bento tampil proporsional dengan border membulat dan indikator fokus `●` (`#8BC5FF`) yang berpindah tepat saat menekan `1`–`6`, `Tab`, atau mengklik kartu.
- Drag divider `⋮` dan `Alt+Shift+Arrow` mengubah ukuran kolom/baris dengan batas minimum aman; mode Zoom (`z`) memperbesar kartu aktif dan mengembalikan rasio semula saat di-toggle kembali.
- Container dengan label `com.docker.compose.project` otomatis dikelompokkan di bawah node project Compose yang dapat di-expand/collapse lewat keyboard dan mouse.
- Aksi `Start`, `Stop`, `Restart`, dan `Pause` bekerja secara asinkron tanpa membekukan UI; aksi `Remove` dan `Kill` menampilkan modal konfirmasi dengan default `Cancel`, menolak eksekusi buta pada layar yang terlalu kecil, dan hanya menghapus container saat dikonfirmasi secara eksplisit.

---

## Tahap 2 — Live Stats & Smart Log Viewer / Structured Inspector

Tujuan: menghadirkan observabilitas mendalam untuk container terpilih melalui telemetri performa real-time di kartu `[2] Live Stats` serta pemantauan log dan pemeriksaan metadata terstruktur di kartu `[3] Live Logs & Inspector`.

### Pekerjaan
- **Kartu `[2] Live Stats`:**
  - Mengelola task streaming `/containers/{id}/stats?stream=true` yang otomatis berpindah mengikuti container terpilih di `Explorer` (dan berhenti bersih saat container berstatus non-running).
  - Menghitung dan merender gauge/sparkline untuk CPU `%`, Memory Usage/Limit (`MiB`/`GiB` & `%`), Network I/O (`RX`/`TX`), Block I/O (`Read`/`Write`), serta jumlah `PIDs`.
- **Kartu `[3] Live Logs & Inspector`:**
  - Membangun navigasi 3 tab (`[Logs]`, `[Env]`, `[Inspect/Mounts]`) yang dapat diakses melalui `[` / `]` maupun klik mouse pada judul tab.
  - **Tab `Logs`**: streaming `/containers/{id}/logs` (`stdout` & `stderr` multiplexed) ke dalam struktur *ring buffer* berkapasitas tetap; fitur toggle follow lock (`f`), toggle timestamp (`t`), live filter/search (`Ctrl+F` / `/`) dengan highlight & penghitung kecocokan, serta toggle JSON pretty-print (`j`) untuk baris log berformat JSON.
  - **Tab `Env`**: parsing dan pengurutan environment variables dari hasil `/containers/{id}/json` ke dalam tabel `KEY = VALUE` dengan pencarian cepat dan penyalinan nilai (`y`).
  - **Tab `Inspect/Mounts`**: ekstraksi terstruktur metadata container (ID, Image, Command, Entrypoint, WorkingDir, RestartPolicy, Ports, Healthcheck, dan tabel Mounts `Bind`/`Volume`/`tmpfs` beserta mode `RW`/`RO`).
- Menerapkan pipeline sanitasi teks ketat sesuai [SECURITY.md](SECURITY.md) pada seluruh baris log, variabel `Env`, dan field `Inspect` sebelum masuk ke buffer render `ratatui`.

### Risiko yang Diuji
- Pembengkakan memori (RAM/RSS) atau lag rendering ketika container memuntahkan ribuan baris log per detik (*log flood*) atau baris log tunggal yang sangat panjang.
- Kebocoran task async (*dangling tokio tasks*) apabila pengguna berpindah-pindah container dengan cepat di `Explorer` menggunakan tombol panah atau scroll wheel.
- Injeksi escape sequence berbahaya (ANSI CSI/OSC/title spoofing/bidi control) di dalam payload log container atau nilai environment variable.

### Kriteria Bukti Kelulusan
- Berpindah container sebanyak puluhan kali secara cepat membatalkan stream stats/log container lama dengan bersih tanpa kebocoran descriptor atau task background.
- Simulasi *log flood* (misalnya >50.000 baris log) tetap menjaga ukuran ring buffer sesuai batas kuota, RAM tetap stabil, dan latensi input keyboard/mouse tetap responsif.
- Filter `Ctrl+F`, follow lock `f` (termasuk auto-pause saat scroll wheel ke atas), dan JSON pretty-print `j` terbukti berfungsi akurat pada fixture log multibyte UTF-8 dan JSON log bersarang.
- Payload log dan `Env` yang disuntikkan karakter kontrol (`\x1b]0;...`, `\x1b[2J`, `\r`, null bytes) terbukti disanitasi menjadi representasi aman tanpa merusak frame kartu Bento.

---

## Tahap 3 — Floating PTY Bash Terminal (`[b]`)

Tujuan: mengimplementasikan fitur unggulan **Floating / Popup PTY Bash Terminal** yang memungkinkan sesi `exec -it` interaktif langsung di dalam modal TUI dengan kemampuan *hide/minimize* ke background.

### Pekerjaan
- Mengimplementasikan pembuatan dan pengaitan sesi exec Docker melalui `bollard::exec` (`CreateExecOptions` dengan `AttachStdin: true`, `AttachStdout: true`, `AttachStderr: true`, `Tty: true`).
- Menerapkan mekanisme **fallback shell otomatis**: mencoba `/bin/bash` terlebih dahulu, dan jika gagal karena binary tidak ditemukan di dalam container, otomatis mencoba `/bin/sh` (serta menampilkan pesan error yang informatif pada container `distroless`/`scratch` yang tidak memiliki shell).
- Mengintegrasikan parser layar virtual **`vt100`** (`vt100::Parser`) sebagai backend buffer untuk modal Floating Terminal:
  - Merender sel karakter, atribut bold/italic/underline, warna ANSI (16/256/RGB), dan posisi kursor shell ke dalam kotak modal berbingkai (`╭─ ● 🐚 Bash PTY: <container> ... ─╮`).
  - Mengisolasi penuh seluruh escape sequence layar penuh (seperti `top`, `htop`, `vi`, `clear`, `less`) agar hanya memengaruhi grid `vt100` di dalam modal.
- Mengimplementasikan sinkronisasi dimensi PTY (`/exec/{id}/resize`) saat sesi pertama dibuka maupun setiap kali event resize terminal host diterima.
- Mengimplementasikan **Routing Input & Siklus Hidup Sesi Background**:
  - Saat modal PTY aktif, seluruh input keyboard diteruskan ke stream stdin PTY, kecuali **`Ctrl+G`** yang ditangkap oleh Dockenk untuk menyembunyikan (*hide/minimize*) modal ke background.
  - Menampilkan jumlah sesi PTY aktif/background (`🐚 PTY: N bg`) pada frame `Status`.
  - Menekan `b` kembali pada container yang memiliki sesi PTY background langsung menampilkan kembali (*resume*) buffer `vt100` sesi tersebut tanpa kehilangan state atau riwayat layar.
  - Mendeteksi berakhirnya proses shell (`exit` atau `Ctrl+D`) untuk menutup modal secara otomatis dan membebaskan resource sesi.

### Risiko yang Diuji
- Escape sequence dari aplikasi TUI di dalam container (misalnya menjalankan `htop` atau `vim` di dalam Floating PTY) bocor ke terminal host atau mengacaukan state alternate screen `donk`.
- Ketidakcocokan ukuran kolom/baris (`COLUMNS`/`LINES`) saat pengguna me-resize jendela terminal ketika modal PTY sedang tampil maupun ketika sedang disembunyikan di background (`Ctrl+G`).
- Proses PTY menggantung ketika container dihentikan (`Stop`/`Kill`) dari dashboard saat sesi PTY masih berada di background.

### Kriteria Bukti Kelulusan
- Menekan `b` pada container berbasis Debian/Ubuntu membuka `/bin/bash`, dan pada container berbasis Alpine/BusyBox otomatis jatuh ke `/bin/sh` tanpa kegagalan.
- Menjalankan perintah interaktif berwarna (`ls --color`, `ps aux`, `top -n 1`) serta mengubah ukuran terminal host (`120×36` -> `80×24` -> `120×36`) merender grid modal secara presisi tanpa artefak visual di luar border modal.
- Menekan `Ctrl+G` menyembunyikan modal PTY, mengembalikan kontrol navigasi ke 6 kartu Bento, memperbarui indikator `🐚 PTY: 1 bg` di `Status`, dan menekan `b` kembali memulihkan sesi shell dengan state yang utuh.
- Mengetik `exit` atau `Ctrl+D` di dalam shell menutup modal secara otomatis; menghentikan container yang memiliki PTY background membersihkan sesi PTY terkait tanpa panic atau zombie task.

---

## Tahap 4 — Image Pulling Multi-Layer, Networks, Volumes & Compose Runner

Tujuan: melengkapi kapabilitas manajemen ekosistem Docker pada kartu `[4] Images`, `[5] Networks & Mounts`, dan `[6] Tasks & Pulling`, termasuk eksekusi siklus hidup stack Docker Compose (`[c]`).

### Pekerjaan
- **Kartu `[4] Images` & Multi-Layer Pull (`[p]`):**
  - Merender daftar image lokal (`/images/json`) dengan ikon klasifikasi `classify_image`, repository:tag, short ID, ukuran, dan penanda *in-use* vs *dangling*.
  - Membangun modal input **Pull Image (`[p]`)** dengan editor field satu baris yang ergonomis (mendukung undo/redo lokal, paste aman, dan indikator overflow teks `‹`/`›` seperti Notefart).
  - Mengimplementasikan streaming `/images/create` (`fromImage`) yang memetakan progres tiap layer (`id`, `status`, `progressDetail.current` / `total`) ke dalam state kartu `[6] Tasks & Pulling` secara real-time.
  - Mengimplementasikan aksi `Remove Image` (`d`) dan `Image Prune` (`P`) dengan dialog konfirmasi berpelindung.
- **Kartu `[5] Networks & Mounts`:**
  - Merender detail network container terpilih (nama network, driver, IPv4/IPv6, gateway, MAC, port mapping) serta daftar volume & bind mounts (`Source -> Destination`, `RW`/`RO`).
  - Menyediakan mode daftar global Networks (`/networks`) dan Volumes (`/volumes`) saat pengguna menavigasi kartu `[5]`, lengkap dengan aksi hapus network/volume yatim (*unused*) yang dilindungi konfirmasi `Cancel`-default.
- **Kartu `[6] Tasks & Pulling` & Docker Compose Runner (`[c]`):**
  - Membangun menu aksi **Docker Compose (`[c]`)** untuk proyek Compose terpilih (`up -d`, `down`, `restart`, `pull`, `build`).
  - Mengeksekusi subprocess `docker compose` secara asinkron tanpa melibatkan shell (`Command::new("docker").arg("compose")...` dengan validasi direktori kerja dan file konfigurasi sesuai [SECURITY.md](SECURITY.md)), serta mengalirkan output baris demi baris ke kartu `[6] Tasks & Pulling`.
  - Mengintegrasikan pembacaan `/system/df` untuk menampilkan metrik pemakaian disk dan estimasi **Reclaimable Space**, beserta aksi `System Prune` yang aman.

### Risiko yang Diuji
- Parsing event stream JSON `/images/create` ketika menarik image multi-layer besar dengan update paralel cepat dari banyak layer sekaligus, termasuk penanganan error autentikasi registry, tag tidak ditemukan (`404`), atau koneksi terputus di tengah unduhan.
- Keamanan pemanggilan subprocess `docker compose` terhadap path working directory atau nama project yang berasal dari label container yang tidak tepercaya.
- Penghapusan tidak sengaja atas named volume penting: memastikan `compose down` standar **tidak** menyertakan flag `-v` (`--volumes`) kecuali melalui opsi terpisah dengan peringatan destruktif berlapis.

### Kriteria Bukti Kelulusan
- Menarik image multi-layer melalui `[p]` menampilkan bar progres per-layer yang bergerak mulus di `[6] Tasks & Pulling` tanpa menghalangi pengguna berpindah kartu atau membaca log container lain; setelah selesai, daftar di `[4] Images` otomatis bertambah.
- Kegagalan pull (misalnya nama image/tag tidak valid) melaporkan pesan error yang jelas di kartu `Tasks & Pulling` dan bar `Status` tanpa membuat aplikasi crash.
- Kartu `[5] Networks & Mounts` menampilkan IP, port forwarding, dan volume mount yang akurat sesuai hasil inspeksi container, serta menolak penghapusan volume/network yang masih aktif digunakan.
- Aksi Compose (`up -d`, `restart`, `down`) berjalan asinkron dengan streaming status ke `[6] Tasks & Pulling` dan otomatis menyegarkan pohon container di `[1] Explorer`.

---

## Tahap 5 — Polish, Appearance Persisten (`Alt+P`), Hardening & Distribusi

Tujuan: mematangkan pengalaman penggunaan harian, menyediakan kustomisasi tampilan runtime yang persisten (`Alt+P`), membuktikan ketahanan pada matriks terminal Linux, dan menyiapkan distribusi rilis `donk`.

### Pekerjaan
- **Switcher Tampilan Runtime (`Alt+P`) & Konfigurasi Persisten (`config.toml`):**
  - Mengimplementasikan modal **Appearance (`Alt+P`)** bergaya Notefart untuk memilih Tema (`Notefart Dark`, `Notefart Light`, `Terminal`), Mode Warna (`Auto`, `Truecolor`, `256`, `16`, `None`), dan Profil Ikon (`Nerd`, `Unicode`, `Ascii`).
  - Menerapkan semantik draft-sampai-`Apply`: perubahan disimpan secara atomik ke `$XDG_CONFIG_HOME/dockenk/config.toml` (mode permission ketat `0600` untuk file, `0700` untuk direktori, menolak symlink/FIFO) atau hanya berlaku selama sesi berjalan apabila diluncurkan dengan `--no-config`.
- **Modal Bantuan Kontekstual (`F1` / `?`):**
  - Menyusun halaman bantuan interaktif dengan scrollbar 1 kolom yang merangkum seluruh shortcut keyboard, interaksi mouse, dan legenda ikon status tanpa memutus stream background atau sesi PTY yang sedang berjalan.
- **Hardening Keamanan, Performa & Edge Cases:**
  - Mengaudit seluruh titik masuk data eksternal (log, inspect, nama image/network, stream progress pull, output compose) terhadap uji fuzzing karakter kontrol/Unicode ekstrem.
  - Mengukur konsumsi CPU idle, latensi input, dan jejak memori (RSS/VmHWM) pada skenario puluhan container aktif dan beberapa sesi PTY background.
- **Dokumentasi Akhir & Paket Distribusi:**
  - Menyelaraskan seluruh dokumentasi (`README.md`, `docs/*.md`) dengan perilaku binary akhir yang telah terbukti, serta menyiapkan profil build rilis (`cargo build --release --bin donk`).

### Risiko yang Diuji
- Konsistensi kontras warna (rasio teks >= 4.5:1, border >= 3.0:1 pada palet Dark/Light RGB dan xterm-256) serta keutuhan struktur ASCII murni saat dijalankan dengan profil `--colors none --icons ascii`.
- Penanganan kegagalan baca/tulis `config.toml` (file korup, direktori read-only, atau symlink berbahaya) agar tidak menimpa file konfigurasi pengguna secara diam-diam dan tidak meninggalkan terminal dalam kondisi raw mode jika gagal saat startup.
- Ketahanan aplikasi terhadap disconnect/reconnect mendadak dari Docker daemon ketika `donk` sedang berjalan.

### Kriteria Bukti Kelulusan
- Matriks pengujian PTY Linux lolos pada kombinasi profil representatif:
  - `Notefart Dark` / `truecolor` / `Nerd` (default)
  - `Notefart Light` / `256` / `Unicode`
  - `Terminal` / `16` / `Nerd`
  - `Terminal` / `none` / `Ascii` (terbukti tidak mengirim escape sequence warna SGR eksplisit dan hanya menggunakan karakter border/ikon ASCII).
- Perubahan melalui `Alt+P` -> `Apply` menulis `config.toml` dengan permission `0600` dan dipulihkan secara akurat pada peluncuran `donk` berikutnya; `Cancel` mempertahankan tampilan dan file lama.
- Pengukuran saat idle membuktikan tidak ada spin-loop CPU, seluruh sesi pengujian PTY keluar dengan status `0`, serta `termios`, alternate screen, mouse capture, dan bracketed paste selalu pulih 100%.
- Seluruh kriteria penerimaan di [PRODUCT.md](PRODUCT.md#5-kriteria-penerimaan-produk-acceptance-criteria) dan invariant keamanan di [SECURITY.md](SECURITY.md) terpenuhi dengan bukti pengujian yang terdokumentasi.
