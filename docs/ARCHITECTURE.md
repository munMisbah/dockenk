# Arsitektur Dockenk

Status: spesifikasi arsitektur rancangan awal untuk antarmuka manajemen Docker & Docker Compose berbasis terminal (TUI). Dokumen ini menetapkan batas komponen, model state, orkestrasi async non-blocking, manajemen siklus hidup stream per container, geometri Bento 6-Kartu, serta isolasi layar virtual (`vt100`) untuk Floating PTY Bash Terminal sebelum implementasi kode dimulai.

Nama produk dan package Cargo adalah **Dockenk** / `dockenk`; satu-satunya target executable adalah **`donk`**, dideklarasikan melalui `[[bin]]` dengan entry point `src/main.rs`. Direktori konfigurasi pengguna tetap memakai namespace `dockenk` (`$XDG_CONFIG_HOME/dockenk/config.toml` atau `$HOME/.config/dockenk/config.toml`).

## 1. Prinsip Arsitektur

- **Pemisahan mutlak UI loop dan async I/O:** Thread utama memiliki state tampilan (`App`), pembacaan input terminal berbatas (`input`), perhitungan geometri (`chrome`), dan rendering (`ui`). Seluruh komunikasi jaringan/socket Docker (`bollard`), subprocess Compose (`compose`), dan stream PTY (`pty`) berjalan secara asinkron di worker `tokio` terpisah melalui kanal pesan berbatas (`tokio::sync::mpsc`).
- **Zero blocking calls di dalam `ui::draw`:** Fungsi render bersifat murni (*pure view*) terhadap snapshot `&App` dan `&Theme`. Rendering tidak pernah membuka socket, memanggil API Docker, menjalankan proses eksternal, membaca konfigurasi disk, atau mengalokasikan ulang struktur log penuh di setiap frame.
- **Satu container aktif, satu pasang stream telemetri:** Subscription `StatsStream` dan `LogsStream` hanya dibuka untuk container yang sedang dipilih di `Explorer`. Perpindahan fokus container secara otomatis membatalkan stream lama melalui `CancellationToken` / `AbortHandle` sebelum membuka stream baru, menjaga konsumsi CPU dan memori tetap 0% untuk container tidak terpilih.
- **Isolasi layar virtual untuk PTY:** Byte stream dari sesi interaktif `/bin/bash` atau `/bin/sh` (`exec -it`) tidak pernah ditulis langsung ke `stdout` terminal host. Seluruh output PTY diproses oleh mesin negara `vt100::Parser` dengan ukuran baris/kolom yang diikat pada viewport modal, lalu dirender sel demi sel ke dalam `ratatui::buffer::Buffer`.
- **Geometri deterministik & hit-testing bebas stale state:** Tata letak Bento 6-Kartu, mode Zoom panel tunggal, dan posisi scrollbar dihitung satu kali per frame oleh `chrome`. Setiap mutasi layout, scroll, resize, atau perpindahan modal menginvalidasi target hit mouse sampai frame berikutnya selesai digambar.

## 2. Tech Stack Rust dan Alasan Arsitektural

| Kebutuhan | Crate / Komponen | Alasan Pemilihan Arsitektural |
| --- | --- | --- |
| Rendering TUI | `ratatui` | Layout deklaratif berbasis `Rect`, double-buffered cell diffing yang hemat bandwidth terminal, serta kontrol penuh atas `Buffer` untuk merender sel `vt100` dan canvas `Color::Reset`. |
| Kontrol Terminal & Syscall Input | `crossterm` + `rustix` | `crossterm` menyediakan abstraksi setup/restore raw mode, alternate screen, mouse capture, dan bracketed paste; `rustix` digunakan untuk readiness `poll` dan pembacaan fd `stdin` berbatas tanpa thread pembaca liar yang sulit dihentikan saat shutdown. |
| Async Runtime | `tokio` | Orkestrasi non-blocking untuk stream HTTP/Unix socket Docker, multiplexing sinyal OS, timer tick metrik, manajemen subprocess Compose, dan kanal `mpsc` berbatas antara UI dan worker. |
| Docker Engine API Client | `bollard` | Klien async murni di atas Unix domain socket (`/var/run/docker.sock`) atau HTTP/TLS tanpa overhead spawn proses CLI `docker` berulang kali untuk polling daftar container, live stats, inspect JSON, image pull per-layer, dan streaming `exec`. |
| Virtual Terminal Parser | `vt100` | Emulasi matriks layar terminal in-memory untuk Floating PTY Bash Terminal (`[b]`). Mengisolasi urutan kursor, warna SGR, alternate screen internal (`htop`/`vim` di dalam container), dan scrollback tanpa merusak state terminal host. |
| Unicode & Lebar Sel | `unicode-segmentation` + `unicode-width` | Perhitungan batas *grapheme cluster* dan lebar kolom sel terminal yang konsisten dengan filosofi Notefart, mencegah pergeseran border kotak (`╭─ ... ─╮`) saat merender ikon Nerd Font v3, karakter CJK, atau emoji pada log dan nama container. |
| Serialisasi & Konfigurasi | `serde` + `serde_json` + `toml` | Deserialisasi payload inspect Docker, deteksi serta *pretty-printing* baris log berformat JSON (`serde_json`), dan pembacaan/penyimpanan preferensi pengguna `config.toml` (`toml`). |

## 3. Batas Modul (`src/`)

Nama modul di bawah ini menetapkan batas tanggung jawab arsitektural di dalam crate `dockenk`:

| Modul | Tanggung Jawab Utama |
| --- | --- |
| `main.rs` | Parser flag CLI (`--help`, `--version`, `--host`, `--theme`, `--colors` / `--color`, `--icons`, `--config`, `--no-config`, `--save-config`), pemuatan konfigurasi awal, inisialisasi runtime `tokio`, instalasi terminal guard, dan peluncuran loop utama. |
| `app.rs` | Pemilik state utama aplikasi (`App`), fokus kartu Bento (`PaneId`), state modal aktif (`Modal`), routing event keyboard/mouse ke aksi domain, manajemen `GenerationId` untuk menolak event async stale, dan pengiriman `BackendCommand` ke worker. |
| `chrome.rs` | Perhitungan geometri deterministik (`Regions`, `BentoAreas`, `PaneAreas`, `ModalArea`), aturan split rasio kolom/baris Bento, drag divider vertikal/horizontal (`⋮`), mode Zoom satu kartu, guard ukuran minimum terminal, dan tabel hit-testing mouse. |
| `theme.rs` | Palet semantik Notefart precomputed (`Notefart Dark`, `Notefart Light`, `Terminal`) dengan canvas `Color::Reset`, degradasi warna (`Truecolor`, `Ansi256`, `Ansi16`, `None`), profil ikon (`IconMode::Nerd` default, `Unicode`, `Ascii`), dan fungsi klasifikasi otomatis image `classify_image`. |
| `ui.rs` | Pure renderer Ratatui: menggambar Header, 6 kartu Bento (`Explorer`, `Live Stats`, `Live Logs & Inspector`, `Images`, `Networks & Mounts`, `Tasks & Pulling`), Floating Bash Terminal modal, dialog konfirmasi destruktif, Appearance (`Alt+P`), Help (`F1`), frame `Status` 3 baris, dan baris `Helper`. |
| `docker.rs` | Supervisor koneksi `bollard::Docker`, loop pemantau `docker events` real-time, pengambilan snapshot daftar container/image/network/volume, eksekusi lifecycle container (`start`, `stop`, `restart`, `pause`, `kill`, `remove`), pull image per-layer dengan agregasi progress, serta manajer task stream per container terpilih. Submodul `docker/endpoint.rs` memvalidasi URI dan TLS, serta memaksa API dan argv Compose memakai host, port, dan verifikasi TLS yang sama tanpa fallback ke daemon default. |
| `resources.rs` | Model snapshot read-only network/volume, pilihan daftar beridentitas stabil, serta field detail yang dipinjam tanpa menyalin seluruh snapshot. `docker/inventory.rs`, `app/resource_controls.rs`, dan `ui/resources.rs` memisahkan pembacaan API, kontrol input, dan renderingnya. |
| `compose.rs` | Pengelompokan container berdasarkan label `com.docker.compose.project` dan `com.docker.compose.service` menjadi hierarki pohon di `Explorer`, serta async runner untuk aksi stack (`docker compose up -d`, `down`, `restart`, `pull`, `build`) dengan streaming `stdout`/`stderr` terstruktur ke kartu `Tasks & Pulling`. |
| `logs.rs` | Struktur bounded ring buffer (`VecDeque`) untuk log container aktif (maksimum 10.000 baris atau 8 MiB payload), sanitasi karakter kontrol dan urutan escape berbahaya, pendeteksi/formatter JSON log opsional, serta indeks pencarian dan filter sub-string (`Ctrl+F`). |
| `stats.rs` | Kalkulator metrik real-time dari payload stream `bollard` (`CPU %` berbasis delta `cpu_Usage` dan `system_cpu_usage` antar-sampel, pemakaian `Memory` dan persentase limit, laju `Net I/O` RX/TX, `Block I/O` Read/Write, jumlah `PIDs`), beserta ring buffer riwayat pendek (60 titik) untuk gauge dan sparkline. |
| `pty.rs` | Manajer sesi interaktif `bollard::exec` (`CreateExecOptions` dengan `tty: true`, `attach_stdin: true`, `attach_stdout: true`, `attach_stderr: true`, `cmd: ["/bin/bash" || "/bin/sh"]`), sinkronisasi `resize_exec` saat ukuran modal berubah, serta pembungkus `vt100::Parser` yang mendukung state `Active` (terbuka di layar) dan `Minimized` (berjalan di latar belakang dengan badge indikator). |
| `input.rs` | Streaming decoder input terminal berbatas pada thread utama (`rustix::event::poll` + pembacaan maks 4096 byte per tick), memproses urutan tombol, mouse SGR, dan bracketed paste (maks 1 MiB) tanpa memblokir loop render. |
| `terminal.rs` | RAII lifecycle guard terpusat untuk mengaktifkan dan memulihkan raw mode, alternate screen, penyembunyian kursor, mouse capture, dan bracketed paste pada exit normal, error, panic hook, maupun sinyal terminasi (`SIGINT`, `SIGTERM`, `SIGHUP`). |
| `scrollbar.rs` | Perhitungan geometri track/thumb scrollbar internal 1 kolom, pemetaan klik page-up/down, dan state capture drag thumb yang konsisten di seluruh kartu Bento serta modal Help. |
| `field.rs` | Editor input teks satu baris berbasis *grapheme cluster* (maks 4096 byte) dengan dukungan caret, seleksi, undo/redo lokal, dan indikator overflow pasif `‹`/`›` untuk filter log (`Ctrl+F`), dialog pull image, dan parameter command. |
| `config.rs` | Pembaca dan penulis atomik konfigurasi pengguna `config.toml` (tema, mode warna, profil ikon, host socket default, batas baris log) mengikuti resolusi path absolut `XDG_CONFIG_HOME` / `HOME`. |
| `help.rs` | Katalog shortcut statis terkelompok dan renderer overlay bantuan `F1` dengan streaming line-wrapping serta dukungan `help_return` yang mempertahankan modal sebelumnya. |

## 4. Aliran Event dan Komunikasi Async

Dockenk memisahkan siklus event UI yang sinkron dan cepat dari operasi I/O Docker yang memiliki latensi variabel. Komunikasi antar-lapisan dihubungkan oleh dua kanal MPSC berbatas (`BackendCommand` dari UI ke worker, dan `BackendEvent` dari worker ke UI):

```mermaid
flowchart LR
    subgraph TerminalHost["Terminal Host (TTY)"]
        Stdin["stdin (Key / Mouse / Paste / Resize)"]
        Stdout["stdout (Alternate Screen Buffer)"]
    end

    subgraph MainThread["Main UI Loop (app.rs + ui.rs)"]
        InputDecoder["input.rs (Bounded Streaming Decoder)"]
        AppState["App State (Bento Focus, Models, Logs, Stats, vt100 Screen)"]
        ChromeLayout["chrome.rs (Deterministic Bento & Modal Geometry)"]
        UiRenderer["ui.rs (Pure Ratatui Draw)"]
    end

    subgraph AsyncWorkers["Tokio Async Workers"]
        CmdChan["mpsc::Sender<BackendCommand>"]
        EvtChan["mpsc::Sender<BackendEvent>"]
        DockerSup["docker.rs (Bollard Supervisor & Events)"]
        StreamTask["docker.rs (Active Container Stats/Logs Task)"]
        ComposeRun["compose.rs (Async Subprocess Stack Runner)"]
        PtyTask["pty.rs (Bollard Exec Stream & Resize)"]
    end

    subgraph ExternalSystems["Docker Daemon & OS"]
        DockerSock["/var/run/docker.sock (Engine API)"]
        ComposeCli["docker compose CLI (Argv Array)"]
    end

    Stdin -->|"Poll & Read <= 4096B"| InputDecoder
    InputDecoder -->|"TerminalEvent"| AppState
    AppState -->|"Compute Layout"| ChromeLayout
    ChromeLayout -->|"Regions & HitMap"| UiRenderer
    AppState -->|"Immutable Snapshot"| UiRenderer
    UiRenderer -->|"Cell Diff Flush"| Stdout

    AppState -->|"Non-blocking try_send"| CmdChan
    CmdChan --> DockerSup
    CmdChan --> StreamTask
    CmdChan --> ComposeRun
    CmdChan --> PtyTask

    DockerSup <-->|"Unix Socket / HTTP(S)"| DockerSock
    StreamTask <-->|"Streaming Stats & Logs"| DockerSock
    PtyTask <-->|"Duplex Exec TTY Stream"| DockerSock
    ComposeRun <-->|"Spawn No-Shell Process"| ComposeCli

    DockerSup -->|"Snapshot / Daemon Event"| EvtChan
    StreamTask -->|"Sanitized Log / Metric Delta"| EvtChan
    ComposeRun -->|"Task Progress / Output Line"| EvtChan
    PtyTask -->|"Raw PTY Output Chunk"| EvtChan
    EvtChan -->|"Coalesced Batch Drain"| AppState
```

### Urutan Pemrosesan Satu Tick Loop Utama

1. **Ingress Input & Sinyal:** Loop utama memeriksa flag sinyal (`SIGTERM`, `SIGINT`, `SIGHUP`, `SIGWINCH`) dan memanggil decoder `input.rs` untuk membaca byte `stdin` yang siap tanpa memblokir.
2. **Drain & Coalescing Event Async:** Kanal `BackendEvent` dikuras (*batch drain*) hingga batas waktu/kuota per tick (misal maksimum 256 pesan atau 4 ms) agar lonjakan output log atau progress pull layer tidak membuat UI membeku (*starvation*).
3. **Validasi Generation & State Mutation:** `App` memeriksa `ContainerId` dan `GenerationId` pada setiap `BackendEvent`. Hanya event yang cocok dengan target aktif yang memutasi model (`logs.rs`, `stats.rs`, `pty.rs`, atau daftar `Tasks & Pulling`).
4. **Redraw Coalescing:** Jika terjadi perubahan state, input pengguna, atau resize terminal (`dirty_frame == true`), `chrome::compute_layout` menghitung ulang seluruh `Rect` kartu Bento dan modal, memperbarui peta hit mouse, lalu `ui::draw` merender snapshot ke terminal.

## 5. Manajemen Siklus Hidup Stream (`StatsStream` & `LogsStream`)

Membiarkan stream log dan metrik terbuka untuk puluhan container sekaligus akan menghabiskan deskriptor socket, bandwidth CPU, dan memori proses. Dockenk menerapkan kebijakan **Single Active Telemetry Subscription**:

```mermaid
sequenceDiagram
    participant User as Pengguna
    participant App as App State (app.rs)
    participant Sup as DockerWorker (docker.rs)
    participant OldTask as Task Stream (Container A)
    participant NewTask as Task Stream (Container B)
    participant Daemon as Docker Engine (/var/run/docker.sock)

    User->>App: Tekan Panah Bawah di Explorer (Pilih Container B)
    App->>App: Increment selection_gen (gen = 42), Reset view buffer Stats & Logs
    App->>Sup: BackendCommand::SelectContainer { id: "B", gen: 42 }
    Sup->>OldTask: cancel_token_A.cancel() & abort_handle_A.abort()
    OldTask-->>Daemon: Tutup koneksi HTTP chunked stream Container A
    Note over OldTask: Task A berhenti seketika (0% CPU/RAM bocor)
    Sup->>NewTask: Spawn stream_container_telemetry(id: "B", gen: 42, cancel_token_B)
    NewTask->>Daemon: GET /containers/B/stats?stream=true
    NewTask->>Daemon: GET /containers/B/logs?follow=true&tail=500
    NewTask->>Daemon: GET /containers/B/json (Inspect)
    Daemon-->>NewTask: Chunk Stats & Baris Log Container B
    NewTask-->>App: BackendEvent::ContainerTelemetry { id: "B", gen: 42, payload }
    App->>App: Verifikasi gen == 42 (Valid) -> Update stats.rs & logs.rs
```

### Invariant Siklus Hidup Stream

1. **Pembatalan Deterministik (`CancellationToken`):** `DockerWorker` memegang paling banyak satu `ActiveSubscription { container_id, generation, cancel_token }` untuk telemetri detail. Saat menerima `SelectContainer` baru (atau saat pengguna memilih node Compose Project yang bukan container individual), `cancel_token.cancel()` dipanggil terlebih dahulu sebelum task baru dibuat.
2. **Debounce Navigasi Cepat:** Ketika pengguna menahan tombol panah `Up`/`Down` di `Explorer`, `App` memperbarui highlight baris secara instan (0 ms lag visual), tetapi pengiriman perintah pembukaan stream `bollard` ke daemon dapat di-*debounce* singkat (misal 60 ms) atau langsung dibatalkan oleh `selection_gen` berikutnya sehingga navigasi cepat melintasi 50 container tidak memicu 50 handshake socket penuh.
3. **Penolakan Pesan In-Flight yang Stale:** Setiap `BackendEvent::StatsUpdated`, `BackendEvent::LogBatch`, dan `BackendEvent::InspectLoaded` membawa pasangan `(ContainerId, u64)` (`selection_gen`). Jika pesan dari Container A sudah terlanjur berada di antrean `mpsc` tepat saat pengguna pindah ke Container B, `App` membuang pesan tersebut dalam waktu $O(1)$ karena `event.gen != app.selection_gen`.
4. **Pause Stream Saat Tidak Diperlukan:** Jika pengguna menutup koneksi atau container berstatus `exited`/`dead`, stream `stats` tidak di-polling berulang kali; hanya snapshot `inspect` dan log historis terakhir (`follow: false`) yang dimuat.

### Pemulihan Koneksi Docker — Implementasi Saat Ini

- Supervisor koneksi berjalan di task terpisah dari penerima `BackendCommand`; shutdown tidak menunggu daemon atau timer retry. Status klien aktif dibagikan melalui kanal `watch`, sedangkan input dan rendering tetap di thread UI.
- Kegagalan koneksi, kegagalan snapshot, serta error/EOF pada stream event memicu status terputus dan percobaan ulang setiap 2 detik. Request versi dibatasi 5 detik dan pembaruan inventaris 10 detik.
- Saat pulih, supervisor mengambil snapshot baru dan `App` membuka ulang telemetri target yang masih dipilih dengan generasi baru. Event telemetri dari sebelum disconnect ditolak; aksi mutasi dan shell tidak diputar ulang.
- Event lifecycle Docker membuka ulang stats/logs/inspect untuk container terpilih dengan generasi baru, termasuk saat perubahan terjadi di luar Dockenk atau restart berakhir dengan status `running` yang sama. Event container lain tidak mereset telemetri aktif.
- Refresh inventaris diserialkan dan event yang datang dalam jendela 300 ms tetap menjadwalkan refresh berikutnya, bukan dibuang. Ini menjaga perubahan terakhir dalam burst tetap terlihat.

### Konfirmasi Keluar — Implementasi Saat Ini

- `App` mencatat task Compose sejak command berhasil diantrekan, memakai ID yang sama sampai hasil terminal dari worker. Jenis task eksplisit membedakan Compose dari image pull; progress terlambat tidak menghidupkan kembali task yang sudah selesai.
- Permintaan keluar dengan PTY hidup atau Compose antre/berjalan hanya membuka modal konfirmasi. Cancel memulihkan konteks modal/Help tanpa mengirim command; persetujuan eksplisit baru menutup PTY dan mengirim `Shutdown`. Event PTY yang datang terlambat tidak mengambil alih modal konfirmasi atau menghidupkan sesi yang telah berakhir.

### Inventori Global Networks & Volumes — Kontrak Implementasi

- Kartu 5 menyediakan tab `Context`, `Networks`, dan `Volumes`. Context tetap mengikuti container terpilih; dua tab global tidak bergantung pada seleksi container dan hanya membaca API.
- Snapshot network/volume diambil paralel dengan inventori inti, dengan timeout per endpoint. Kegagalan salah satu endpoint tidak memutus koneksi daemon atau menghapus daftar terakhir yang berhasil dibaca; UI membedakan loading, kosong, error, partial warning, dan data cache saat offline.
- Referensi pemakaian dihitung dari seluruh container, termasuk container stopped, berdasarkan ID network dan nama volume. Angka referensi bukan izin untuk menghapus resource.
- Pilihan daftar mengikuti identitas stabil (ID network / nama volume). Modal detail mengikat identitas tersebut, bukan indeks; resource yang hilang saat refresh tidak diganti diam-diam dengan baris lain.
- `[` / `]` atau `Alt+Left/Right` mengganti tab; panah, PageUp/PageDown, Home/End menavigasi daftar; Enter membuka detail; F5 memperbarui inventori. Klik tab/baris, tombol refresh/close, wheel, klik track, dan drag scrollbar memakai geometri yang sama dengan renderer. Resize dan pergantian data membatalkan hit target lama.
- Detail menampilkan driver/scope, konfigurasi IPAM dan flag network, mountpoint/waktu pembuatan volume, serta container yang mereferensikannya. Nilai panjang dapat digulir horizontal. Semua teks eksternal disanitasi ketika dirender; inventori tidak menulis metadata ke disk.
- Penghapusan network/volume individual belum tersedia. Aksi mutasi aplikasi yang sudah ada di kartu lain tetap terpisah dari fitur inventori read-only ini.


## 6. Model State Produksi dan Invariant

State aplikasi di dalam `App` dibagi menjadi empat domain yang memiliki batas mutasi tegas:

- **Domain Inventaris & Topologi (`InventoryState`):**
  - `containers: Vec<ContainerSummary>` dan `compose_tree: Vec<ExplorerNode>` yang dibangun secara deterministik oleh `compose.rs`.
  - Baris `ExplorerItem::Container` menyimpan indeks ke `containers`, bukan salinan DTO. Tree dibangun ulang ketika snapshot container diganti, sebelum input/render berikutnya; seleksi aktif dan target aksi tetap memakai ID container yang stabil.
  - `images: Vec<ImageEntry>` yang telah diperkaya dengan hasil `theme::classify_image(&repo_tag)`.
  - `networks: Vec<NetworkTopology>` dan `volumes: Vec<VolumeMountInfo>`.
  - Daftar ini diperbarui secara reaktif melalui stream `docker events` (misal container `start`, `die`, `destroy`, image `pull`, `delete`) ditambah rekonsiliasi snapshot periodik ringan.
- **Domain Telemetri Container Aktif (`ActiveTelemetryState`):**
  - `selected_container: Option<ContainerId>` dan `selection_gen: u64` monotonik.
  - `stats: ContainerStatsModel` (`stats.rs`) yang menyimpan nilai delta terakhir dan ring buffer riwayat 60 sampel.
  - `logs: LogBufferModel` (`logs.rs`) yang memegang `VecDeque<SanitizedLogLine>`, state filter `Field`, daftar indeks baris yang cocok, mode `follow_tail: bool`, dan toggle format JSON (`[j]`).
  - `inspect: Option<ParsedInspectModel>` untuk tab `Env`, `Inspect/Mounts`, dan kartu `Networks & Mounts`.
- **Domain Antrean Tugas Latar Belakang (`TaskQueueState`):**
  - `tasks: VecDeque<BackgroundTask>` untuk kartu `Tasks & Pulling` (Panel 6).
  - Melacak operasi berdurasi panjang seperti `Image Pull` (dengan peta progress per-layer `HashMap<LayerId, LayerProgress>`), `Compose Up/Down/Build/Restart`, dan `System Prune`, lengkap dengan estimasi *reclaimable disk space*.
- **Domain UI, Geometri & Modal (`UiChromeState`):**
  - `focused_pane: PaneId` (`Explorer`, `LiveStats`, `LogsInspector`, `Images`, `NetworksMounts`, `TasksPulling`).
  - `zoomed_pane: Option<PaneId>` (diaktifkan lewat `[z]` atau `[Enter]` untuk memperbesar kartu fokus ke seluruh area body).
  - `active_tab_logs: InspectorTab` (`Logs`, `Env`, `InspectMounts`).
  - `bento_ratios: BentoSplitRatios` (rasio pembagian kolom dan baris yang dapat digeser melalui drag divider `⋮`).
  - `modal: ModalState` (`None`, `PtyBash`, `ConfirmDestructive`, `PullImageInput`, `LogSearch`, `Appearance`, `Help`) beserta `pty_session: Option<PtySessionHandle>`.
  - `geometry: GeometrySnapshot` dan `geometry_valid: bool` untuk menjaga konsistensi hit-testing mouse.

### Invariant State Aplikasi

1. **Stabilitas Target Modal Destruktif:** Dialog konfirmasi aksi destruktif (`Remove Container`, `Remove Image`, `Remove Volume`, `System Prune`, `Compose Down`) menyimpan ID objek dan nama tampilan secara eksplisit saat dialog dibuka (`TargetId`), bukan menunjuk ke indeks kursor `Explorer` atau `Images`. Jika event daemon mengubah urutan daftar di latar belakang saat dialog sedang terbuka, aksi yang dikonfirmasi tetap mengeksekusi `TargetId` yang sama atau batal dengan aman jika objek sudah hilang.
2. **Keamanan Fokus Default Konfirmasi:** Setiap pembuatan `ModalState::ConfirmDestructive` wajib menginisialisasi fokus tombol pada `ConfirmChoice::Cancel`.
3. **Suspend/Resume Bantuan `F1`:** Menekan `F1` dari dalam modal aktif (seperti `Appearance` atau `ConfirmDestructive`) menyimpan state modal tersebut di dalam slot `help_return: Option<Box<ModalState>>`. Menutup `F1` dengan `Esc` atau `F1` mengembalikan modal sebelumnya beserta fokus tombol dan isi draft field tanpa kehilangan data.
4. **Pemisahan Mode Keyboard Global vs PTY:** Ketika `ModalState::PtyBash` aktif dan fokus berada di dalam viewport terminal container, seluruh penekanan tombol standar diteruskan sebagai byte input ke stream `stdin` PTY container. Shortcut global TUI (`q`, `1`–`6`, `d`, `s`, `r`, `p`) **dinonaktifkan sepenuhnya**; hanya kombinasi tombol kontrol keluar modal yang didedikasikan (yaitu `Ctrl+G` untuk minimize/sembunyikan sesi ke background, `F1` untuk bantuan, klik tombol `[× Close]` / `[Ctrl+G Hide]` pada bingkai modal, atau keluar alami ketika shell container mengeksekusi `exit` / `Ctrl+D`) yang mengembalikan kendali ke Bento grid.

## 7. Kontrak Geometri Bento 6-Kartu, Mode Zoom, dan Hit-Testing Mouse

Modul `chrome.rs` adalah satu-satunya sumber kebenaran (*single source of truth*) untuk tata letak layar. Tidak ada perhitungan koordinat manual yang diduplikasi di dalam `ui.rs` atau `app.rs`.

### Struktur Vertikal Layar Penuh

Pada ukuran terminal normal (lebar $\ge 100$ kolom, tinggi $\ge 28$ baris), layar dibagi menjadi empat pita vertikal tanpa baris kosong di antaranya:

1. **Header (3 baris):** Bingkai membulat penuh (`╭─ ... ─╮`) yang menampilkan identitas `Dockenk`, status koneksi daemon (`/var/run/docker.sock` atau host remote), ringkasan jumlah container (`running` / `paused` / `stopped`), total image, penggunaan disk, dan indikator sesi PTY aktif/minimized.
2. **Bento Body (`tinggi_terminal - 7` baris):** Area kerja utama yang memuat 6 kartu Bento atau 1 kartu dalam mode Zoom.
3. **Status Frame (3 baris):** Bingkai membulat penuh yang merangkum konteks objek terpilih, pesan status operasi terakhir, latency/error daemon, dan mode filter aktif.
4. **Helper Bar (1 baris tanpa bingkai):** Daftar pasangan `[tombol] Aksi` kontekstual sesuai kartu atau modal yang sedang fokus, sekaligus berfungsi sebagai target klik mouse.

### Topologi Grid Bento 6-Kartu

Area Bento Body dibagi menjadi struktur dua pita utama (Atas: Workspace Operasional, Bawah: Infrastruktur & Antrean Tugas) dengan celah divider vertikal 1 kolom (`⋮`) yang dapat di-drag:

```
+---------------------------+---------------------------------------------------+
| 1. Explorer (Kiri Atas)   | 2. Live Stats (Kanan Atas - Tinggi Tetap/Prop)    |
|    Compose Projects &     |    CPU %, Memory, Net I/O, Block I/O, PIDs        |
|    Containers Tree        +---------------------------------------------------+
|                           | 3. Live Logs & Inspector (Kanan Tengah)           |
|                           |    Tab: [Logs] [Env] [Inspect/Mounts]             |
+------------------+--------+----------------+----------------------------------+
| 4. Images        | 5. Networks & Mounts    | 6. Tasks & Pulling               |
|    (Kiri Bawah)  |    (Tengah Bawah)       |    (Kanan Bawah)                 |
+------------------+-------------------------+----------------------------------+
```

- **Aturan Bingkai & Fokus:** Setiap kartu selalu digambar sebagai blok berbingkai penuh dengan sudut membulat (`BorderType::Rounded`, `╭`, `╮`, `╰`, `╯`). Kartu yang sedang memegang fokus (`focused_pane`) menggunakan warna border `theme.accent` (`#8BC5FF` pada Dark) dan menyematkan indikator `●` tebal di kiri judul kartu; kartu non-fokus memakai warna border `theme.border_muted`.
- **Scrollbar Internal 1 Kolom:** `chrome::pane_areas` mencadangkan 1 kolom di sisi kanan dalam bingkai (`inner_area`) untuk track scrollbar vertikal apabila tinggi konten $\ge 2$ baris. Track memakai token `muted` (`│` / `|`) dan thumb memakai `accent` + ` Bold` (`┃` / `#`), semuanya di atas latar `Color::Reset`.
- **Mode Zoom (`[z]`):** Menekan `z` pada kartu fokus menyembunyikan 5 kartu lainnya sementara waktu dan memperluas kartu fokus hingga mengisi 100% area Bento Body tanpa menghapus atau mereset `bento_ratios` yang tersimpan.
- **Degradasi Compact & Guard Ukuran Minimum:**
  - Pada ukuran penuh (`>= 100x26`), seluruh Header (3 baris), 6 Kartu Bento, Status (3 baris), dan Helper (1 baris) tampil utuh.
  - Pada mode Compact Tingkat 1 (`80..=99` kolom atau `18..=25` baris), `chrome` menurunkan Header dan Status menjadi mode compact 1 baris agar kartu Bento tetap memiliki ruang konten yang terbaca.
  - Pada mode Compact Tingkat 2 (`< 80x18` hingga batas `40x12`), area Body otomatis menampilkan 1 kartu yang sedang fokus (Auto-Zoom Compact).
  - Jika ukuran terminal berada di bawah batas minimum absolut (`40x10` untuk layar utama dan modal Appearance/Input, atau `36x8` untuk dialog konfirmasi destruktif), rendering menampilkan peringatan ukuran layar dan controller menahan aksi mutasi/konfirmasi tersembunyi (hanya `Esc`, `Ctrl+Q`, dan resize yang dilayani).

### Pencegahan Stale Geometry pada Mouse Hit-Testing

- `chrome` menghasilkan struktur `GeometrySnapshot` yang memetakan koordinat layar ke `HitTarget` (`PaneBorder(PaneId)`, `PaneContent { pane, row_index }`, `InspectorTab(InspectorTab)`, `Divider(DividerId)`, `ScrollbarTrack { target, ... }`, `ModalButton(ChoiceKind)`, `HelperAction(CommandHit)`).
- Setiap aksi yang mengubah posisi visual — seperti scroll keyboard/mouse wheel, ekspansi node tree `Explorer`, penambahan/penghapusan baris, pergantian tab, pembukaan modal, atau event resize terminal — segera menandai `geometry_valid = false`.
- Event klik atau drag mouse yang tiba sebelum frame baru selesai dirender (`!geometry_valid`) ditolak dengan aman agar klik cepat tidak salah mengeksekusi baris container atau tombol dialog pada koordinat lama.
- **Scroll Wheel Tanpa Mencuri Fokus:** Memutar roda mouse (`ScrollUp` / `ScrollDown`) di atas kartu mana pun langsung menggulir viewport kartu di bawah pointer (`PaneId` hasil hit-test) tanpa memindahkan `focused_pane` dari kartu yang sedang dikerjakan pengguna.

## 8. Arsitektur Floating PTY Bash Terminal (`[b]`)

Fitur unggulan Dockenk adalah kemampuan membuka shell interaktif (`/bin/bash` dengan fallback otomatis ke `/bin/sh`) langsung di dalam container berjalan sebagai jendela modal melayang (*Floating Popup*) di tengah TUI.

```mermaid
flowchart TD
    subgraph UserInput["Input Pengguna (Saat Modal PTY Aktif)"]
        KeyEvt["KeyEvent / Bracketed Paste"]
        ResizeEvt["Terminal Resize / Modal Zoom"]
        CtrlG["Ctrl+G (Hide/Minimize) / Exit Shell"]
    end

    subgraph PtyController["pty.rs (PTY Session Controller)"]
        Encoder["Xterm Byte Encoder (ANSI Key -> Bytes)"]
        VtParser["vt100::Parser (Virtual Screen Matrix rows x cols)"]
        BollardExec["bollard::exec (CreateExec + StartExec + ResizeExec)"]
    end

    subgraph ContainerNamespace["Container Target (PID Namespace)"]
        BashProc["/bin/bash atau /bin/sh (PTY Slave)"]
    end

    subgraph RatatuiRender["ui.rs (Modal Viewport Renderer)"]
        ModalRect["ModalArea Inner Rect (Misal 80% x 80% Layar)"]
        CellMapper["Safe Cell & Attribute Mapper (vt100::Cell -> ratatui::buffer::Cell)"]
    end

    KeyEvt -->|"Encode UTF-8 / Escape Seq"| Encoder
    Encoder -->|"Write Async Stdin"| BollardExec
    ResizeEvt -->|"Hitung Inner Rows x Cols"| ModalRect
    ModalRect -->|"resize_exec(rows, cols)"| BollardExec
    ModalRect -->|"set_size(rows, cols)"| VtParser

    BollardExec <-->|"Duplex Stream über /var/run/docker.sock"| BashProc
    BollardExec -->|"Raw Stdout/Stderr Bytes"| VtParser
    VtParser -->|"Read Virtual Grid & Cursor Pos"| CellMapper
    CellMapper -->|"Gambar Hanya di Dalam ModalRect"| ModalRect
    CtrlG -->|"Ubah State: Minimized / Closed"| PtyController
```

### Siklus Hidup dan Mekanisme Sesi PTY

1. **Inisiasi & Fallback Shell (`CreateExec` + `StartExec`):**
   - Saat pengguna menekan `[b]` pada container berstatus `running`, `pty.rs` menghitung dimensi area dalam modal (`inner_cols`, `inner_rows` — default 80% lebar $\times$ 75% tinggi terminal).
   - Worker memanggil `bollard::Docker::create_exec` dengan `tty: true`, `attach_stdin: true`, `attach_stdout: true`, `attach_stderr: true`, dan `env: ["TERM=xterm-256color", "COLORTERM=truecolor"]`.
   - Command default mencoba `/bin/bash`; jika proses exec langsung keluar dengan kode kegagalan eksekusi binary (misal image berbasis Alpine/Distroless yang hanya memiliki `/bin/sh`), worker secara transparan melakukan fallback ke `/bin/sh` dan memperbarui judul modal menjadi `╭─ ● 󰆍 Floating Bash Terminal: <container_name> (/bin/sh) ─╮`.
2. **Sinkronisasi Ukuran (`ResizeExec` & `vt100::Parser::set_size`):**
   - Segera setelah `start_exec` menghasilkan stream `LogOutput` dan sink `AsyncWrite` (`stdin`), `pty.rs` memanggil `resize_exec` dengan `(inner_rows, inner_cols)` serta menginisialisasi `vt100::Parser::new(inner_rows, inner_cols, 2000)` (dengan 2.000 baris scrollback virtual).
   - Setiap kali terminal host mengalami `SIGWINCH` (resize), `chrome` menghitung ulang `ModalArea`, lalu mengirim `BackendCommand::ResizePty { rows, cols }` ke worker dan memanggil `parser.set_size(rows, cols)`. Aplikasi full-screen di dalam container (seperti `htop`, `top`, `less`, atau `nano`) akan langsung menyesuaikan tata letaknya secara presisi.
3. **Pemetaan Sel Layar Virtual ke Buffer Ratatui:**
   - Ketika byte output tiba dari stream exec, `App` memanggil `parser.process(&bytes)`.
   - Saat `ui::draw` dieksekusi, renderer membaca `screen = parser.screen()` dan mengiterasi setiap `(row, col)` di dalam `inner_rect` modal.
   - Setiap `vt100::Cell` dipetakan ke `ratatui::buffer::Cell`: teks karakter (`contents()`), warna foreground/background (dikonversi sesuai profil degradasi `theme.color_mode`), serta atribut (`bold`, `italic`, `underline`, `inverse`).
   - Posisi kursor virtual `screen.cursor_position()` digambar di dalam batas `inner_rect` jika `!screen.hide_cursor()`.
4. **Minimize ke Latar Belakang & Pembersihan:**
   - Pengguna dapat menekan `Ctrl+G` (atau klik tombol `[Ctrl+G] Hide` di sudut kanan atas bingkai modal) untuk menyembunyikan Floating Terminal tanpa mematikan proses shell. Header utama dan Status Dockenk akan menampilkan badge `󰆍 PTY Active [<container>]` dan menekan `[b]` kembali akan langsung memulihkan layar virtual tersebut.
   - Jika shell di dalam container keluar (`EOF` pada stream output) atau pengguna menutup sesi secara eksplisit / keluar dari `donk`, sink `stdin` ditutup dan task pembaca dihentikan hingga bersih.

## 9. Strategi Verifikasi Arsitektur

- **Unit Test Deterministik:** Pengujian kalkulasi delta CPU/Memory di `stats.rs`, sanitasi escape sequence dan ring buffer eviction di `logs.rs`, pengelompokan label project di `compose.rs`, klasifikasi ikon `classify_image` di `theme.rs`, serta perhitungan `Regions` dan hit-test mouse di `chrome.rs`.
- **Mock / Replay Stream Test:** Pengujian `DockerWorker` dan pembatalan `CancellationToken` menggunakan stream simulasi untuk membuktikan tidak ada kebocoran task atau masuknya data container lama (`stale generation`) saat kursor `Explorer` berpindah cepat.
- **Sandbox `vt100` PTY Test:** Pengujian injeksi urutan escape terminal berbahaya (manipulasi kursor di luar layar, OSC 52, alternate screen nested) ke dalam `pty.rs` untuk memastikan efeknya terkurung 100% di dalam matriks `Rect` modal.
- **Verifikasi Lifecycle Terminal Nyata:** Pengujian masuk/keluar raw mode, mouse capture, bracketed paste, dan restorasi layar pada exit normal maupun sinyal `SIGTERM`/`SIGINT`.

Tahapan implementasi bertahap dan kriteria bukti kelulusan didokumentasikan di [ROADMAP.md](ROADMAP.md).
