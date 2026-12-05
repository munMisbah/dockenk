# Keamanan dan Integritas Sistem Dockenk

Status: spesifikasi model ancaman dan kontrol keamanan rancangan awal untuk **Dockenk** (`dockenk`, executable **`donk`**). Dokumen ini menetapkan batas kepercayaan koneksi Docker daemon, aturan sanitasi output tidak tepercaya dari container, isolasi sandbox layar virtual (`vt100`) pada Floating PTY Bash Terminal, guard aksi destruktif, pencegahan injeksi argumen subprocess Compose, serta perlindungan terhadap *denial of service* (DoS) memori dan kerusakan state terminal pengguna.

## 1. Model Ancaman

Mengelola Docker dan Docker Compose melalui terminal menempatkan `donk` di persimpangan antara **otoritas sistem tinggi** (akses ke Docker socket) dan **data tidak tepercaya** (log, variabel lingkungan, metadata image, serta output PTY dari beban kerja di dalam container).

### Aset Utama yang Dilindungi

1. **Host System & Docker Daemon:** Akses ke `/var/run/docker.sock` secara efektif setara dengan hak akses `root` pada host. Konfigurasi, parameter CLI, dan interaksi TUI tidak boleh membuka celah eksekusi perintah host di luar aksi manajemen Docker yang diminta secara eksplisit oleh pengguna.
2. **Integritas Container, Image, Network, dan Volume Produksi:** Aksi berisiko tinggi (menghapus container/volume, mematikan stack Compose, atau `system prune`) tidak boleh terpicu secara tidak sengaja akibat salah tekan satu tombol, klik mouse stale, atau *race condition* ketika daftar inventaris berubah.
3. **Kondisi & Keamanan Terminal Host Pengguna:** Emulator terminal modern menginterpretasikan urutan karakter kontrol (ANSI/CSI/OSC/DCS). Log container atau output program di dalam container yang jahat tidak boleh membajak clipboard pengguna (OSC 52), memalsukan judul jendela, menyembunyikan teks melalui karakter kontrol *Bidirectional* (Bidi), atau merusak tata letak TUI.
4. **Ketersediaan Memori & Responsivitas Proses (`donk`):** Container yang mengalami *log flooding* (jutaan baris log per menit) atau payload inspect/paste berukuran ekstrem tidak boleh menyebabkan *Out-Of-Memory* (OOM) atau membekukan loop event TUI.

### Ringkasan Ancaman dan Kontrol Mitigasi

| Ancaman | Sumber Input / Vektor | Kontrol Mitigasi di Dockenk |
| --- | --- | --- |
| **Terminal Escape / OSC Injection** | Baris log container, nama container/image, label Compose, nilai `ENV`, error daemon | Sanitasi ketat seluruh karakter kontrol (`0x00`–`0x1F`, `0x7F`, `0x80`–`0x9F`) dan karakter Bidi pada `logs.rs` serta inspector sebelum menyentuh buffer `ratatui`. |
| **PTY Escape Breakout** | Proses interaktif di dalam Floating PTY Bash Terminal (`[b]`) mengirim urutan kursor/OSC mentah | Isolasi penuh melalui parser layar virtual `vt100::Parser`; hanya sel karakter tercetak dan atribut gaya SGR tervalidasi yang disalin ke dalam `Rect` modal. |
| **Penghapusan Data Tidak Sengaja** | Salah tekan `d`, `P`, atau klik mouse saat daftar container/volume bergeser | Dialog konfirmasi wajib dengan fokus awal pada `Cancel`, pengikatan `TargetId` stabil (bukan indeks baris), dan guard ukuran layar minimum. |
| **Command / Argument Injection** | Nama proyek Compose, path file, atau nama service yang mengandung karakter shell (`;`, `&&`, `$(...)`, `--Opt`) | Eksekusi `docker compose` wajib memakai array argumen eksplisit (`tokio::process::Command::args`) tanpa pernah melewati shell (`sh -c`), disertai pemisah `--` bila relevan. |
| **Kebocoran Credential / Token** | Variabel lingkungan container (`Inspect`/`Env`), header koneksi remote Docker, auth registry | Masking opsional pada tab `Env`, larangan mencatat payload `Env` atau token registry ke file log/layar status umum, dan konfigurasi lokal bermode `0600`. |
| **Log Bomb & Memory Exhaustion (DoS)** | Container memuntahkan output tanpa henti atau tanpa newline (`\n`) | Ring buffer `VecDeque` berbatas keras (maks 10.000 baris / 8 MiB per stream aktif), pemotongan panjang baris tunggal (maks 16 KiB/baris), dan pembatalan stream otomatis saat pindah container. |
| **Terminal Tertinggal dalam Raw Mode** | Panic, error koneksi fatal, atau sinyal terminasi (`SIGINT`, `SIGTERM`, `SIGHUP`) | RAII `TerminalGuard` terpusat di `terminal.rs`, panic hook khusus, dan signal handler yang memulihkan alternate screen, kursor, mouse capture, serta menutup sesi PTY aktif. |

## 2. Keamanan Koneksi Docker Socket dan Remote Host

- **Implikasi Hak Akses `/var/run/docker.sock`:** Dockenk berkomunikasi langsung dengan Docker Engine API menggunakan `bollard`. Pengguna yang dapat mengakses socket Docker memiliki kemampuan setara `root` di mesin host. `donk` tidak pernah meminta atau menjalankan `sudo` secara otomatis; jika izin socket ditolak (`EACCES`), aplikasi menampilkan pesan diagnostik yang jelas tanpa mengubah izin filesystem host.
- **Validasi Endpoint Socket & URI:**
  - Urutan resolusi host: flag CLI `--host` > variabel lingkungan `DOCKER_HOST` > nilai `host` di `config.toml` > default `/var/run/docker.sock`. API dan subprocess Compose dipin ke endpoint yang sama; `DOCKER_CONTEXT` tidak mengalihkan Compose.
  - Skema yang tersedia: `unix://`, `http://`, `https://`, serta alias `tcp://`. HTTPS selalu memverifikasi CA, masa berlaku sertifikat, dan nama host; tidak ada mode TLS tanpa verifikasi. TCP memakai TLS terverifikasi bila `DOCKER_TLS_VERIFY` atau `DOCKER_TLS` nonkosong, sedangkan HTTP eksplisit tetap tidak terenkripsi. SSH belum didukung.
  - File `ca.pem`, `cert.pem`, dan `key.pem` diambil dari `DOCKER_CERT_PATH` > `DOCKER_CONFIG` > `$HOME/.docker`. Semua harus berupa file reguler dan berisi PEM valid; pasangan sertifikat/client key harus cocok. Path relatif diselesaikan sebelum subprocess Compose berpindah direktori. Error konfigurasi/handshake tidak pernah beralih ke endpoint default atau koneksi tanpa TLS.
  - URI network hanya menerima host dan port (HTTP/HTTPS default `80`/`443`; TCP `2375` atau `2376` saat TLS). Userinfo/credential, path non-root, query, fragment, port tidak valid, dan control character ditolak; URI tidak valid tidak ditampilkan mentah di TUI.
  - Path socket Unix divalidasi sebagai path absolut dan diperiksa bertipe socket (`S_IFSOCK`), bukan file reguler atau FIFO yang dapat memblokir proses.
  - Apabila terhubung ke endpoint remote non-TLS (`http://` di luar `127.0.0.1` / `localhost`), Header menampilkan indikator peringatan bahwa trafik tidak terenkripsi.
- **Perlindungan Rahasia & Credential:**
  - Nilai variabel lingkungan container yang ditampilkan di tab `Env` pada kartu `Live Logs & Inspector` diperlakukan sebagai data sensitif. Secara default, kunci yang cocok dengan pola rahasia umum (`*PASSWORD*`, `*SECRET*`, `*TOKEN*`, `*KEY*`, `*CREDENTIAL*`) dapat ditampilkan dalam keadaan disamarkan (`••••••••`) dengan shortcut toggle eksplisit untuk melihat nilai aslinya.
  - Dockenk tidak mengirim telemetri eksternal, tidak menyalin isi `Env` atau log ke clipboard sistem tanpa perintah copy eksplisit dari pengguna, dan tidak pernah menulis payload `Inspect`/`Env` ke disk.

## 3. Sanitasi Output Tidak Tepercaya (Pencegahan Terminal Escape Injection)

Semua string yang berasal dari Docker daemon — meliputi stream `stdout`/`stderr` container, nama container, repository/tag image, label Docker Compose, nama network, path volume mount, dan nilai `Env` — diklasifikasikan sebagai **input tidak tepercaya**.

### Aturan Netralisasi Karakter di `logs.rs` dan Inspector

1. **Larangan Pass-Through Escape Mentah:** Tidak ada byte mentah dari log container atau metadata objek yang boleh diteruskan langsung ke emulator terminal host.
2. **Penanganan SGR Warna vs Urutan Kontrol Berbahaya:**
   - Pada kartu `Live Logs & Inspector`, parser log hanya mengizinkan subset kode warna/gaya SGR standar (`CSI ... m` untuk foreground, background, bold, dim, italic, underline, reset) yang dikonversi menjadi struktur `ratatui::style::Style` di dalam memori.
   - Seluruh urutan kontrol lainnya — termasuk pergerakan kursor (`CSI H`, `CSI A`–`G`, `CSI J`, `CSI K`), manipulasi layar/mode (`CSI ? ... h/l`), **Operating System Commands (`OSC`, `\x1b]`)** seperti OSC 52 (akses clipboard), OSC 0/2 (penggantian judul window), OSC 8 (hyperlink spoofing), **Device Control Strings (`DCS`, `\x1bP`)**, serta Application Program Commands (`APC`) — **dipotong dan dibuang sepenuhnya** sebelum teks disimpan ke dalam `SanitizedLogLine`.
3. **Netralisasi Karakter Kontrol C0, DEL, C1, dan Bidi:**
   - Karakter `\t` (Tab) diekspansi menjadi spasi sesuai perataan kolom tampilan; `\r\n` dan `\n` menjadi batas baris log.
   - Karakter `\r` tunggal (*carriage return* yang biasa dipakai progress bar di dalam log container) dinormalisasi agar tidak menimpa prefix timestamp atau merusak bingkai kartu Bento.
   - Karakter kontrol C0 lainnya (`0x00`–`0x08`, `0x0B`–`0x0C`, `0x0E`–`0x1F`), `DEL` (`0x7F`), dan kontrol C1 (`0x80`–`0x9F`) diganti dengan simbol representasi visual yang aman (seperti Unicode Control Pictures `␀`–`␟`, `␡` atau hex escape) agar tidak dieksekusi oleh terminal.
   - Karakter kontrol *Unicode Bidirectional* (Bidi override/isolate: `U+202A`–`U+202E`, `U+2066`–`U+2069`, `U+061C`, `U+200E`, `U+200F`) yang dapat membalik urutan tampilan teks untuk menyembunyikan argumen berbahaya pada `Env` atau `Cmd` dinetralkan dan diganti dengan marker terlihat.

## 4. Isolasi Floating PTY Bash Terminal (`vt100` Sandbox)

Berbeda dengan log pasif, sesi interaktif **Floating PTY Bash Terminal** (`[b]`) menjalankan aplikasi terminal penuh di dalam container (seperti `/bin/bash`, `htop`, `vim`, atau `less`) yang secara sah membutuhkan urutan kursor, penghapusan layar, dan alternate screen. Untuk mendukung interaktivitas penuh tanpa menyerahkan kendali terminal host kepada container, Dockenk menerapkan arsitektur **Virtual Screen Sandbox**:

```
[Container /bin/bash PTY]
       │  (Raw Byte Stream: ANSI, CSI Cursor Move, Alternate Screen, OSC)
       ▼
┌──────────────────────────────────────────────────────────┐
│  vt100::Parser (In-Memory Virtual Screen: rows × cols)   │
│  - Menginterpretasikan kursor & scroll di matriks lokal  │
│  - Membuang urutan OSC/DCS berbahaya (misal OSC 52)      │
│  - Membatasi koordinat mutlak pada (0..rows, 0..cols)    │
└──────────────────────────────────────────────────────────┘
       │  (Hanya Membaca Matriks Sel: Grapheme + Style RGB/ANSI)
       ▼
┌──────────────────────────────────────────────────────────┐
│  ui.rs -> ratatui::buffer::Buffer (Clipped to ModalRect) │
│  - Menyalin sel demi sel hanya di dalam kotak modal      │
│  - Tidak pernah menulis escape sequence mentah ke stdout │
└──────────────────────────────────────────────────────────┘
```

### Jaminan Keamanan Sandbox `vt100`

1. **Penahanan Geometri Mutlak (*Spatial Containment*):** Jika sebuah proses di dalam container mengirim urutan `CSI 1;1H` (pindah ke baris 1 kolom 1) diikuti `CSI 2J` (hapus seluruh layar), `vt100::Parser` hanya memindahkan kursor ke sudut kiri atas **layar virtual modal** dan menghapus isi **kotak modal tersebut**. Bingkai Header, ke-6 kartu Bento di latar belakang, dan Status bar Dockenk tidak tersentuh sama sekali.
2. **Pemblokiran Eksfiltrasi & Manipulasi Host (Zero Raw Output):** Karena `ui.rs` hanya membaca `cell.contents()` (string grapheme tercetak) serta atribut warna/gaya (`fgcolor`, `bgcolor`, `bold`, `italic`, `underline`, `inverse`) dari setiap `vt100::Cell` lalu menuliskannya ke struktur `ratatui::buffer::Cell`, urutan non-visual seperti **OSC 52 (baca/tulis clipboard host)**, perubahan judul terminal host, perubahan palet warna global terminal, atau escape sequence eksploitasi spesifik emulator terminal **tidak pernah diteruskan ke `stdout` host**.
3. **Pencegahan Karakter Kontrol Bocor dari Sel Virtual:** Saat menyalin isi `vt100::Cell::contents()` ke `ratatui::buffer::Cell`, renderer memverifikasi bahwa string sel tidak mengandung karakter kontrol C0/C1 dan lebar tampilannya (`UnicodeWidthStr::width`) tidak melebihi sisa kolom di dalam `inner_rect` modal.
4. **Isolasi Input & Pencegahan Keystroke Hijacking:** Selama modal PTY aktif, input keyboard dienkode dan dikirim ke fd `stdin` sesi `exec` container. Apabila proses di dalam container mati atau modal ditutup/di-minimize, rute input segera dikembalikan ke `App` utama sehingga container tidak dapat menyadap ketikan pengguna di luar sesi aktif.

## 5. Guard Aksi Destruktif dan Keamanan Eksekusi Compose

### Kebijakan Konfirmasi Aksi Destruktif

Seluruh operasi yang dapat menghentikan layanan atau menghapus data secara permanen wajib melewati dialog konfirmasi modal (`ModalState::ConfirmDestructive`):

| Aksi | Shortcut Pemicu | Risiko | Guard & Perilaku Default |
| --- | --- | --- | --- |
| **Remove Container** | `[d]` pada `Explorer` | Menghapus instance container beserta layer writable-nya | Dialog menampilkan nama & ID container; jika container sedang `running`, memperingatkan perlunya stop/force; fokus awal wajib pada **`[ Cancel ]`**. |
| **Kill Container** | `[K]` pada `Explorer` | Mengirim `SIGKILL` tanpa graceful shutdown | Dialog konfirmasi eksplisit dengan fokus awal pada **`[ Cancel ]`**. |
| **Compose Down** | Menu `[c]` -> `Down` pada `Explorer` | Menghentikan dan menghapus seluruh container & network stack | Dialog merinci nama project Compose; opsi penghapusan volume (`-v`) **tidak pernah aktif secara default** dan memerlukan toggle eksplisit dengan peringatan merah. |
| **Remove Image** | `[d]` pada `Images` | Menghapus image lokal dari cache host | Dialog menampilkan repository, tag, ID, dan ukuran; fokus awal pada **`[ Cancel ]`**. |
| **Remove Volume (target; belum tersedia)** | `[d]` pada `Networks & Mounts` | **Kehilangan data persisten permanen** | Inventori sekarang read-only. Aksi penghapusan mendatang wajib menampilkan peringatan `CAUTION`, nama volume, dan fokus awal **`[ Cancel ]`**. |
| **System / Image / Volume Prune** | `[P]` | Menghapus banyak resource tidak terpakai sekaligus | Dialog merinci kategori yang akan dibersihkan dan estimasi ruang disk; fokus awal wajib pada **`[ Cancel ]`**. |
| **Keluar saat PTY/Compose aktif** | `q` / `Ctrl+Q` di dashboard | Menutup sesi interaktif dan menghentikan child Compose yang mungkin masih memproses stack | Fokus awal **`[ Cancel ]`**; task antre juga dihitung; tidak ada command penghentian sebelum Quit eksplisit. |

- **Guard Ukuran Layar Minimum pada Dialog:** Mengikuti standar keamanan Notefart, apabila ukuran terminal menyusut di bawah `36x8` saat dialog konfirmasi terbuka sehingga teks peringatan atau tombol `Confirm`/`Cancel` terpotong, controller **menolak** penekanan tombol `Enter` maupun klik konfirmasi; pengguna hanya dapat menekan `Esc` untuk membatalkan atau memperbesar terminal terlebih dahulu.
- **Target Berbasis Identitas Stabil (`TargetId`):** Dialog menyimpan ID unik objek (`ContainerId`, `ImageId`, `VolumeName`, `ComposeProjectName`) pada saat dialog dipicu. Perubahan daftar di latar belakang tidak dapat menggeser target penghapusan ke objek lain.
- **Konfirmasi Keluar:** Cancel mempertahankan pekerjaan dan konteks modal/Help. Guard minimum `36×8` berlaku pada keyboard maupun mouse; hit target lama tidak dapat diaktifkan setelah resize sebelum redraw. Shutdown karena sinyal OS tetap memakai jalur cleanup darurat terpusat.
- **Klik Dialog Compose/Pull:** Pemilihan baris Compose tidak mengeksekusi perintah; `Run` eksplisit tetap melewati guard Down yang sama dengan keyboard. Menu Compose di bawah `40×10` dan Pull Image di bawah `40×7` menolak submit, dan resize membatalkan hit target lama. Referensi pull berasal dari editor aktual, bukan teks label yang terpotong.
- **Inventori read-only:** Pembacaan global network/volume memakai GET tanpa aksi create/delete dari daftar/detail. Metadata tetap dianggap tidak tepercaya dan disanitasi saat dirender. Cache yang gagal diperbarui ditandai; referensi dari seluruh container (termasuk stopped) tidak boleh ditafsirkan sebagai otorisasi penghapusan. Aksi mutasi di kartu lain tetap memiliki kontrak terpisah.

### Pencegahan Argument & Shell Injection pada Subprocess Compose

Untuk operasi tingkat stack (`docker compose up -d`, `down`, `restart`, `pull`, `build`), `compose.rs` memanggil binary `docker` secara asinkron dengan aturan ketat:

1. **Tanpa Interpolasi Shell:** Pemanggilan subprocess wajib menggunakan `tokio::process::Command::new("docker")` dengan daftar argumen terpisah (`.args([...])`), serta `stdin(Stdio::null())`. Penggunaan `sh -c`, `bash -c`, atau ekspansi string command **dilarang keras**.
2. **Validasi Label Project & Working Directory:** Nilai label `com.docker.compose.project`, `com.docker.compose.project.working_dir`, dan `com.docker.compose.project.config_files` yang dibaca dari metadata container berasal dari daemon dan tetap divalidasi:
   - Nama project tidak boleh kosong, tidak boleh diawali karakter `-` (mencegah *option injection* pada CLI), dan hanya boleh memuat karakter yang diizinkan spesifikasi Compose.
   - Path file konfigurasi dan direktori kerja harus berupa path absolut yang menunjuk ke file/direktori reguler yang ada di host.
3. **Isolasi Output Subprocess:** Stream `stdout` dan `stderr` dari proses `docker compose` dibaca bersamaan secara incremental, dengan prefix mentah maksimum **16 KiB per baris** sebelum decoding UTF-8 dan sanitasi. Satu byte tambahan dicadangkan untuk membedakan terminator CRLF dari payload tepat pada batas. Sisa baris yang melebihi kuota di-*drain* hingga newline/EOF tanpa disimpan, ditandai `[… truncated]`, lalu pembacaan berlanjut ke baris berikutnya. Teks disanitasi melalui fungsi netralisasi karakter kontrol yang sama dengan `logs.rs` sebelum dikirim ke kartu `Tasks & Pulling` (Panel 6), tanpa pernah membocorkan raw byte ke terminal utama.

## 6. Batas Memori (DoS Prevention), Input Berbatas, dan Restorasi Terminal

### Perlindungan terhadap Log Flooding dan Payload Ekstrem

- **Bounded Ring Buffer (`logs.rs`):** Setiap stream log aktif menggunakan `VecDeque<SanitizedLogLine>` dengan batas keras **10.000 baris** dan total memori teks **8 MiB**. Ketika batas tercapai, baris paling lama (`pop_front`) langsung dibuang secara $O(1)$ sebelum baris baru dimasukkan, serta indeks pencarian diperbarui secara inkremental.
- **Batas Panjang Satu Baris Log:** Container yang mencetak jutaan karakter tanpa newline (`\n`) (misal minified JSON raksasa atau binary dump) dipotong pada batas **16 KiB per baris** dengan penanda `[… truncated]` agar parser JSON dan renderer baris tidak mengalami lonjakan alokasi atau *catastrophic backtracking*.
- **Pencarian Literal & Aman:** Fitur filter/pencarian log (`Ctrl+F`) dan filter daftar menggunakan pencocokan sub-string literal/case-insensitive berbatas (input `Field` maksimum **4.096 byte** UTF-8), bukan ekspresi reguler tidak tepercaya yang rentan terhadap *Regular Expression Denial of Service* (ReDoS).
- **Bounded Ingress Input (`input.rs`):** Pembacaan `stdin` pada thread utama dibatasi maksimum **4.096 byte per poll**. Payload *bracketed paste* dibatasi maksimum **1 MiB** UTF-8 valid; paste yang melampaui batas atau mengandung UTF-8 rusak ditolak secara atomik dan sisa stream di-*drain* sampai terminator paste tanpa dieksekusi sebagai shortcut TUI.
- **Konfigurasi Pengguna (`config.rs`):** Hanya membaca file konfigurasi preferensi milik pengguna (`$XDG_CONFIG_HOME/dockenk/config.toml` atau `$HOME/.config/dockenk/config.toml`) dengan ukuran maksimum **64 KiB**, tanpa mengeksekusi script atau membaca konfigurasi dari direktori kerja saat ini (CWD). Penyimpanan preferensi (`--save-config` atau tombol `Apply` pada menu Appearance `Alt+P`) menggunakan penulisan file sementara satu direktori, mode `0600`, penolakan target symlink/non-reguler, dan penggantian atomik (`persist`).
- **Gagal Menyimpan Appearance:** Pengaturan aktif baru diganti setelah penyimpanan berhasil, atau langsung untuk `--no-config`. Kegagalan menulis target berbahaya ditampilkan dalam dialog yang tetap menyimpan draft; `Cancel` tidak menerapkan draft tersebut.

### Restorasi Terminal dan Pembersihan Sesi PTY

- **Penolakan Non-TTY:** Saat startup, `donk` memeriksa apakah `stdin` dan `stdout` adalah perangkat TTY valid sebelum mengaktifkan raw mode.
- **RAII `TerminalGuard` Terpusat (`terminal.rs`):** Mengelola masuk dan keluarnya raw mode, alternate screen, penyembunyian kursor, mouse capture, dan bracketed paste. Urutan restorasi pada saat keluar selalu memulihkan mode yang benar-benar berhasil diaktifkan dan menangani `ErrorKind::Interrupted` (`EINTR`).
- **Penanganan Panic dan Sinyal OS:**
  - Panic hook khusus memulihkan state terminal melalui `terminal.rs` terlebih dahulu sebelum mencetak pesan panic ke `stderr` di layar normal.
  - Sinyal `SIGINT`, `SIGTERM`, dan `SIGHUP` ditangkap secara bersih oleh loop utama untuk membatalkan seluruh `CancellationToken` stream Docker, menutup channel `stdin` pada sesi PTY `bollard::exec` yang masih terbuka, mematikan child process `docker compose` yang sedang berjalan, memulihkan terminal, lalu keluar dengan kode status yang sesuai.
  - Sinyal yang tidak dapat ditangkap aplikasi (seperti `SIGKILL`, kehilangan daya listrik, atau terputusnya koneksi SSH secara tiba-tiba) berada di luar kendali proses user-space dan dinyatakan secara transparan sebagai batas platform.

## 7. Bukti Verifikasi Keamanan Minimum Sebelum Rilis

Sebelum setiap rilis dinyatakan lulus di [ROADMAP.md](ROADMAP.md), pengujian keamanan terisolasi wajib memverifikasi:

1. **Uji Injeksi Log & Metadata:** Container uji yang memancarkan urutan ANSI kursor, OSC 52 clipboard hijack, OSC title spoofing, karakter kontrol NUL/BEL/BS, dan karakter Bidi override di dalam log, nama container, serta variabel `ENV` harus tampil sebagai teks tersanitasi tanpa mengubah judul terminal host, clipboard, atau bingkai kartu Bento.
2. **Uji Isolasi Sandbox `vt100` PTY:** Menjalankan perintah penghapus layar (`clear`, `reset`), aplikasi full-screen (`htop`, `vi`), serta urutan escape liar di dalam Floating PTY Bash Terminal (`[b]`) terbukti hanya memodifikasi sel di dalam `Rect` modal dan tidak merusak UI Dockenk di sekelilingnya.
3. **Uji Ketahanan Log Bomb:** Container yang melakukan flood `yes` atau baris >16 KiB tanpa henti tidak boleh meningkatkan penggunaan RSS `donk` melewati plafon ring buffer 8 MiB dan UI harus tetap merespons navigasi keyboard dalam waktu singkat.
4. **Uji Guard Aksi Destruktif & Argument Compose:** Memastikan semua dialog penghapusan memiliki fokus awal pada `Cancel`, menolak konfirmasi ketika terminal diperkecil di bawah batas minimum, serta membuktikan eksekusi Compose tetap aman terhadap nama objek yang mengandung metakarakter shell.
5. **Uji Restorasi Terminal:** Mengirim `SIGTERM` dan `SIGINT` saat stream log aktif maupun saat modal PTY terbuka memastikan terminal pengguna kembali ke mode normal dengan kursor terlihat dan mouse capture mati.
