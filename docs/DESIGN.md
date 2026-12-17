# Desain, Visual, dan Interaksi Dockenk

Status: spesifikasi desain visual, sistem tema/warna, tipografi terminal, profil ikon Nerd Fonts v3, geometri Bento 6-Kartu, Floating PTY Bash Terminal (`[b]`), interaksi mouse/scrollbar, dan katalog shortcut runtime untuk **Dockenk** (`dockenk`, binary `donk`). Proporsi dan detail estetika dapat disesuaikan lebih lanjut melalui pengujian empiris pada emulator terminal nyata.

Dokumen ini menjadi acuan bersama bagi [PRODUCT.md](PRODUCT.md), [ARCHITECTURE.md](ARCHITECTURE.md), [SECURITY.md](SECURITY.md), dan [ROADMAP.md](ROADMAP.md).

---

## 1. Prinsip & Identitas Visual

Dockenk mewarisi DNA visual dan ergonomis dari **Notefart (`naf`)** serta filosofi komposisi panel **[superfile](https://superfile.dev/)**:

1. **Kartu Panel Berbingkai Penuh (`╭─ ... ─╮`):** Setiap area fungsional dalam grid Bento dibungkus oleh frame penuh membulat (`Rounded` pada mode Unicode/Nerd, `+`/`-`/`|` pada mode ASCII) dengan ikon dan judul terintegrasi pada garis border atas. Tidak ada garis pembatas rangkap yang saling bertabrakan; pemisahan antar-kolom menggunakan gap satu sel dengan indikator grip `⋮`, sementara kartu bertumpuk vertikal memakai border masing-masing secara utuh pada baris bertetangga.
2. **Transparansi Canvas Terminal (`Color::Reset`):** Seluruh area dasar aplikasi—termasuk header, kartu Bento, gutter log, tab nonaktif, gap antar-panel, status dock, helper bar, dan latar modal/dialog—menggunakan `Color::Reset`. Dockenk tidak pernah melukis blok background solid di atas canvas utama sehingga transparansi, blur, atau efek *terminal glass* milik pengguna tetap terlihat utuh.
3. **Hierarki Fokus Multi-Sinyal (Warna + Simbol + Weight):** Panel atau kartu yang sedang fokus tidak pernah dibedakan dengan warna semata. Kartu aktif selalu memiliki:
   - Border berwarna `accent` (`#8BC5FF` pada Dark, `#195CA8` pada Light).
   - Judul kartu dengan modifier **Bold**.
   - Penanda fokus eksplisit `●` (`*` pada profil ASCII) tepat di sebelah kiri ikon judul (contoh: `╭─ ● 󰙅 Explorer ─╮`).
   - Kartu nonaktif menggunakan border `border` (`#74829A` pada Dark, `#69778B` pada Light) tanpa simbol `●`.
4. **Kepadatan Informasi Terkendali ("Cockpit Tanpa Kekacauan"):** Informasi telemetri container, log live, image, network, dan antrean task disajikan serentak dalam **Layout Bento 6-Kartu**, namun tetap tenang secara visual: tidak ada dekorasi gradien, tidak ada banner ASCII raksasa, dan warna aksen/status dibatasi hanya pada elemen semantik yang membutuhkan perhatian segera.
5. **Degradasi Anggun & Aksesibilitas Terminal:** Seluruh komponen tetap berfungsi dan terbaca dari mode `truecolor` hingga `256`, `16`, dan `none` (monokrom), serta dari profil ikon `IconMode::Nerd` (default) hingga fallback `Unicode` dan `Ascii`.

---

## 2. Sistem Tema, Token Warna, dan Degradasi Kemampuan

Dockenk menggunakan sistem token semantik yang **100% identik dengan Notefart**. Tidak ada widget yang boleh melakukan hardcode nilai RGB atau ANSI di luar struktur `Theme`.

- **Tema Utama (Default Runtime):** `ThemeKind::Dark` (**Notefart Dark**) — dirancang untuk terminal berlatar gelap atau transparan gelap.
- **Tema Alternatif:** `ThemeKind::Light` (**Notefart Light**) — dirancang untuk terminal berlatar terang.
- **Mode Kompatibilitas:** `ThemeKind::Terminal` (**Terminal**) — mewarisi foreground/background default terminal dan slot ANSI semantik.

Pasangan foreground/background yang dikendalikan langsung oleh aplikasi (seperti baris terseleksi `selection` + `fg`, tab aktif, dan prefix field fokus) menjaga rasio kontras minimal **4.5:1** baik pada `Truecolor` maupun hasil kuantisasi `Ansi256`.

### 2.1 Tabel Token Semantik Utama & Degradasi (`Truecolor`, `256`, `16`, `Terminal`, `None`)

| Token | Notefart Dark (Truecolor) | Notefart Light (Truecolor) | Dark (`Ansi256`) | Light (`Ansi256`) | Dark (`Ansi16`) | Light (`Ansi16`) | `ThemeKind::Terminal` | `ColorMode::None` | Fungsi Utama di Dockenk |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `canvas` | `Color::Reset` | `Color::Reset` | `Color::Reset` | `Color::Reset` | `Color::Reset` | `Color::Reset` | `Color::Reset` | `Color::Reset` | Latar belakang seluruh kartu, header, log, dialog, gap, status, helper |
| `fg` | `#DCE3EE` | `#202A3A` | `Indexed(254)` | `Indexed(236)` | `Color::Reset` | `Color::Reset` | `Color::Reset` | `Color::Reset` | Teks utama, nama container/image aktif, isi log standar |
| `muted` | `#A4AFC0` | `#536176` | `Indexed(249)` | `Indexed(60)` | `DarkGray` | `DarkGray` | `DarkGray` | `Color::Reset` | ID pendek, timestamp sekunder, nomor baris gutter, tag/size sekunder, container exited non-error |
| `border` | `#74829A` | `#69778B` | `Indexed(103)` | `Indexed(66)` | `DarkGray` | `DarkGray` | `DarkGray` | `Color::Reset` | Garis bingkai kartu Bento nonaktif, grip `⋮` idle, rail scrollbar |
| `accent` | `#8BC5FF` | `#195CA8` | `Indexed(117)` | `Indexed(25)` | `LightBlue` | `Blue` | `Cyan` | `Color::Reset` | Border kartu fokus, simbol `●`, keycap helper, header modal, gauge normal |
| `selection` | `#344866` | `#C7DCF6` | `Indexed(24)` | `Indexed(153)` | `Color::Reset` + `REVERSED` | `Color::Reset` + `REVERSED` | `Color::Reset` + `REVERSED` | `Color::Reset` + `REVERSED` | Latar baris terpilih di Explorer/Images/Networks, tab aktif, seleksi teks log |
| `success` | `#91D5A5` | `#22623C` | `Indexed(115)` | `Indexed(22)` | `LightGreen` | `Green` | `Green` | `Color::Reset` | Container `Running` / `Healthy`, task selesai, pull layer `Complete` |
| `warning` | `#F2CC8F` | `#805300` | `Indexed(222)` | `Indexed(94)` | `LightYellow` | `Yellow` | `Yellow` | `Color::Reset` | Container `Starting` / `Restarting` / `Paused` / `Unhealthy`, CPU/MEM 70–89%, log `WARN` |
| `error` | `#FF9EAE` | `#A52840` | `Indexed(217)` | `Indexed(125)` | `LightRed` | `Red` | `Red` | `Color::Reset` | Container `Dead` / `Exited (non-zero)` / `OOMKilled`, CPU/MEM ≥90%, log `ERROR`/`FATAL`, aksi destruktif |
| `syntax.plain` | `#DCE3EE` | `#202A3A` | `Indexed(254)` | `Indexed(236)` | `Color::Reset` | `Color::Reset` | `Color::Reset` | `Color::Reset` | Teks log biasa, tanda baca JSON (`{`, `}`, `:`, `,`) |
| `syntax.comment` | `#A4AFC0` | `#536176` | `Indexed(249)` | `Indexed(60)` | `DarkGray` | `DarkGray` | `DarkGray` | `Color::Reset` | Timestamp log, metadata dim, log `DEBUG`/`TRACE` |
| `syntax.keyword` | `#C9A7F5` | `#6D3BA3` | `Indexed(183)` | `Indexed(91)` | `LightMagenta` | `Magenta` | `Magenta` | `Color::Reset` | Protocol network (`tcp`, `udp`), driver bridge/overlay, flag mount (`ro`, `rw`) |
| `syntax.string` | `#91D5A5` | `#22623C` | `Indexed(115)` | `Indexed(22)` | `LightGreen` | `Green` | `Green` | `Color::Reset` | Nilai string JSON di Inspector, nilai variabel Env, path mount host/container |
| `syntax.number` | `#F2CC8F` | `#8B4B12` | `Indexed(222)` | `Indexed(94)` | `LightYellow` | `Yellow` | `Yellow` | `Color::Reset` | Nilai numerik/boolean/`null` JSON, port angka (`5432:5432`), ukuran byte/layer |
| `syntax.function` | `#8BC5FF` | `#195CA8` | `Indexed(117)` | `Indexed(25)` | `LightBlue` | `Blue` | `Cyan` | `Color::Reset` | Key JSON di Inspector, nama variabel Env (`POSTGRES_PASSWORD`), nama service Compose |
| `syntax.type` | `#8BD5CA` | `#0A656B` | `Indexed(116)` | `Indexed(23)` | `LightCyan` | `Cyan` | `Blue` | `Color::Reset` | Nama network (`dockenk_net`), nama volume, tag image (`:16-alpine`), subnet IP |

> **Catatan Mode `Ansi16`, `Terminal`, dan `None`:** Pada ketiga mode ini (`uses_reverse_cues = true`), aplikasi selalu menyertakan `Modifier::REVERSED` pada `selection_style()` dan `Modifier::REVERSED | Modifier::BOLD` pada `focus_style()` agar baris aktif tetap terlihat tegas meskipun palet terminal pengguna tidak menyediakan warna background seleksi khusus.

### 2.2 Pemetaan Semantik Elemen Docker ke Token Warna

Untuk menjaga konsistensi visual di seluruh 6 kartu Bento, setiap state objek Docker dan telemetri dipetakan secara deterministik:

| Kategori Elemen | Kondisi / State | Token Warna | Penanda Non-Warna (Wajib untuk Aksesibilitas / `ColorMode::None`) |
| --- | --- | --- | --- |
| **Status Container** | `Running` (tanpa healthcheck) atau `Running (Healthy)` | `success` | Ikon status running (`󰄬` / `●` / `[+]`) + label `up` / `healthy` |
| **Status Container** | `Starting`, `Restarting`, `Paused`, `Running (Unhealthy)` | `warning` | Ikon warning/paused (`󰀦` / `◐` / `[!]`) + label `paused` / `unhealthy` / `restarting` |
| **Status Container** | `Exited (0)` / `Created` (berhenti normal) | `muted` | Ikon stopped (`󰅙` / `○` / `[-]`) + kode `exit(0)` |
| **Status Container** | `Exited (non-zero)`, `Dead`, `OOMKilled` | `error` | Ikon error (`󰅙` / `×` / `[X]`) + kode `exit(137)` / `OOM` |
| **Compose Project** | Seluruh service running (`N/N`) | `success` (badge rasio) | Rasio eksplisit `3/3` |
| **Compose Project** | Sebagian service running (`M/N`, `0 < M < N`) | `warning` (badge rasio) | Rasio eksplisit `2/3` |
| **Compose Project** | Seluruh service berhenti (`0/N`) | `muted` (atau `error` jika ada exit non-zero) | Rasio eksplisit `0/3` |
| **Gauge CPU & Memory** | Penggunaan `< 70.0%` | `accent` (CPU) / `success` (MEM) | Bar proporsional `━━━───` + angka persentase eksplisit (`14.2%`) |
| **Gauge CPU & Memory** | Penggunaan `70.0% – 89.9%` | `warning` | Bar proporsional + angka persentase + indikator `!` |
| **Gauge CPU & Memory** | Penggunaan `>= 90.0%` | `error` + `Modifier::BOLD` | Bar proporsional + angka persentase + indikator `!!` |
| **Severity Log** | `INFO` / stream stdout standar berlabel info | `accent` | Badge teks `INFO` |
| **Severity Log** | `WARN` / `WARNING` | `warning` | Badge teks `WARN` |
| **Severity Log** | `ERROR` / `ERR` / `FATAL` / `PANIC` / stream `stderr` kritis | `error` | Badge teks `ERR!` / `FATAL` |
| **Severity Log** | `DEBUG` / `TRACE` | `muted` (`syntax.comment`) | Badge teks `DBG` / `TRC` |
| **Highlight Log** | Key `key=` / `"key":` di dalam baris log | `syntax.function` | Token key diwarnai, nilainya mengikuti tipe |
| **Highlight Log** | String berkutip (`"..."`, `'...'`) | `syntax.string` | Kutip dan isi diwarnai hijau |
| **Highlight Log** | Angka/ukuran (`42`, `1.5GiB`, `12ms`, `10.0.4.1`) dan literal `true`/`false`/`null` | `syntax.number` | Satuan menempel pada angka agar terbaca satu nilai |
| **Highlight Log** | Level log (`ERROR`, `WARN`, `INFO`, `DEBUG`, `TRACE`) dan HTTP verb (`GET`, `POST`, …) di dalam teks | `syntax.keyword` | Badge severity tetap menjadi penanda utama |
| **Highlight Log** | URL (`https://…`) dan path (`/var/lib/…`, `~/…`) | `syntax.type` | URL berhenti pada spasi atau pemisah `,)]}"` |
| **Highlight Log** | Timestamp ISO-8601 di awal baris dan tanda baca `{}[],:=;` | `syntax.comment` | Baris tanpa token tetap memakai satu warna dasar |
| **Inspector & Env** | JSON Key / Env Variable Key | `syntax.function` | Struktur key sebelum `:` atau `=` |
| **Inspector & Env** | JSON String / Env Variable Value (atau `[MASKED]`) | `syntax.string` (`muted` untuk `[MASKED]`) | Tanda kutip `"..."` atau placeholder `••••••••` |
| **Inspector & Env** | JSON Number / Boolean / Null | `syntax.number` | Literal angka / `true` / `false` / `null` |

> **Aturan Kontras Baris Terseleksi:** Ketika sebuah baris di `Explorer`, `Images`, `Networks & Mounts`, atau `Logs` sedang berada dalam status terpilih (`selection_style()`), warna foreground elemen di dalam baris tersebut diseragamkan ke `fg` di atas `selection` (dengan mempertahankan **Bold** pada ikon/marker) agar tidak terjadi tabrakan warna semantik (seperti `warning` kuning atau `accent` biru muda di atas biru `selection`) yang merusak rasio kontras 4.5:1.

---

## 3. Tipografi Terminal & Profil Ikon Nerd Fonts v3

### 3.1 Rekomendasi Font & Tipografi Terminal

Dockenk tidak menginstal atau mengubah font emulator terminal pengguna; aplikasi menggambar sel karakter dan atribut `Style` Ratatui. Untuk pengalaman visual optimal sesuai desain cockpit:

| Parameter Tipografi | Spesifikasi & Rekomendasi |
| --- | --- |
| **Font Utama (Direkomendasikan)** | **JetBrainsMono Nerd Font Mono** (Nerd Fonts **v3.5+**) |
| **Font Alternatif** | **Iosevka Nerd Font Mono** atau **FiraCode Nerd Font Mono** (v3.5+) |
| **Varian Font Wajib** | Gunakan varian **`Nerd Font Mono`** (fixed-width glyph 1 sel), **bukan** `Nerd Font Propo`, untuk mencegah ikon Material Design (`md-*`) melebar ke sel sebelahnya |
| **Tanpa Patched Font** | Monospace standar terminal (JetBrains Mono, Iosevka, DejaVu Sans Mono) dengan mengganti profil ikon ke `--icons unicode` atau `--icons ascii` (atau via `Alt+P`) |
| **Ukuran & Line Height** | Ukuran `11–13 pt` dengan line-height `1.1–1.2` |
| **Penggunaan Weight** | `Regular` untuk isi tabel, log, dan JSON; `Modifier::BOLD` untuk seluruh ikon, judul kartu fokus, tab aktif, keycap shortcut, dan peringatan kritis |

### 3.2 Keputusan Default Runtime: `IconMode::Nerd`

Berbeda dari Notefart yang menjadikan `IconMode::Unicode` sebagai default karena fokus pada pengeditan teks umum, **Dockenk menetapkan `IconMode::Nerd` sebagai default runtime** (`Options::default().icons = IconMode::Nerd`).

- **Alasan Desain:** Sebagai Docker cockpit modern, pembedaan visual instan antara Compose stack, container status, jenis service image (Database, Cache, Proxy, Runtime bahasa), network, dan volume mount sangat terbantu oleh glif Material Design Solid (`md-*`) dan Codicons (`cod-*`) pada Nerd Fonts v3.
- **Fleksibilitas & Persistensi:** Pengguna pada terminal tanpa Nerd Font atau sesi SSH/TTY murni dapat beralih kapan saja secara live melalui dialog **Appearance (`Alt+P`)** atau flag CLI `--icons unicode` / `--icons ascii` (dengan `--save-config` untuk menyimpan permanen ke file konfigurasi).
- **Anggaran Lebar Slot Ikon (`icon_slot`):**
  - `IconMode::Nerd` dan `IconMode::Unicode`: **2 kolom sel** (1 sel glyph + padding penyeimbang), diikuti 1 sel spasi pemisah sebelum teks label.
  - `IconMode::Ascii`: **3 kolom sel** (contoh: `[E]`, `[+]`, `[D]`), diikuti 1 sel spasi pemisah sebelum teks label.
  - Seluruh perhitungan hit-testing mouse mengacu pada lebar kolom sel (`u16`), bukan panjang byte UTF-8.

### 3.3 Tabel Mapping `ChromeIcon` (Header, Kartu Bento, Modal, Dock)

Seluruh kode poin Nerd Fonts v3 diverifikasi terhadap `glyphnames.json` upstream Nerd Fonts v3.5.1 (Material Design Icons `U+F0001..U+F1AF0` dan Codicons `U+EA60..U+EC1E`):

| Varian `ChromeIcon` | Area Penggunaan | Nerd Font v3 (`IconMode::Nerd`) | Kode Unicode | Fallback `IconMode::Unicode` | Fallback `IconMode::Ascii` |
| --- | --- | --- | --- | --- | --- |
| `ChromeIcon::Dockenk` | Brand Header Kiri Atas (`Dockenk`) | `󰡨` (`md-docker`) | `\u{F0868}` | `◈` | `[D]` |
| `ChromeIcon::Explorer` | Kartu 1 — `Explorer` (Compose & Containers) | `󰙅` (`md-file_tree`) | `\u{F0645}` | `▤` | `[E]` |
| `ChromeIcon::LiveStats` | Kartu 2 — `Live Stats` (CPU/MEM/IO/PIDs) | `󰄨` (`md-chart_bar`) | `\u{F0128}` | `▥` | `[M]` |
| `ChromeIcon::LiveLogs` | Kartu 3 — `Live Logs & Inspector` + Tab `Logs` | `󰌱` (`md-text_box_outline` / log) | `\u{F0331}` | `≡` | `[L]` |
| `ChromeIcon::Images` | Kartu 4 — `Images` (Local Image Registry) | `󰋊` (`md-harddisk`) | `\u{F02CA}` | `▣` | `[I]` |
| `ChromeIcon::NetworksMounts` | Kartu 5 — `Networks & Mounts` | `󰛳` (`md-lan`) | `\u{F06F3}` | `⇄` | `[N]` |
| `ChromeIcon::TasksPulling` | Kartu 6 — `Tasks & Pulling` | `󱐋` (`md-lightning_bolt`) | `\u{F140B}` | `⚡` | `[T]` |
| `ChromeIcon::FloatingTerminal` | Modal Popup — `Floating PTY Bash Terminal` | `󰆍` (`md-console`) | `\u{F018D}` | `>_` | `[$]` |
| `ChromeIcon::Status` | Frame Dock `Status` & Tab `Env` | `󰋼` (`md-information`) | `\u{F02FC}` | `◎` | `[S]` |
| `ChromeIcon::InspectMounts` | Tab `Inspect/Mounts` pada Kartu 3 | `󰉋` (`md-folder_open`) | `\u{F024B}` | `⌘` | `[V]` |
| `ChromeIcon::Search` | Bar / Modal Filter & Search (`/`, `Ctrl+F`) | `󰍉` (`md-magnify`) | `\u{F0349}` | `⌕` | `[/]` |
| `ChromeIcon::Help` | Modal Bantuan (`F1`) | `󰋗` (`md-help_circle`) | `\u{F02D7}` | `?` | `[?]` |
| `ChromeIcon::Close` | Tombol tutup modal / tab | `󰅖` (`md-close`) | `\u{F0156}` | `×` | `x` |

### 3.4 Tabel Mapping `Status & Tree Icons` (Explorer, Compose, Container State)

| Elemen / State | Nerd Font v3 (`IconMode::Nerd`) | Kode Unicode | Fallback `IconMode::Unicode` | Fallback `IconMode::Ascii` | Token Warna Default |
| --- | --- | --- | --- | --- | --- |
| Fokus Kartu Aktif (di border judul) | `●` | `\u{25CF}` | `●` | `*` | `accent` + `BOLD` |
| Chevron Tree Tertutup (`expanded = false`) | `` (`cod-chevron_right`) | `\u{EAB6}` | `▸` | `>` | `muted` (`fg` saat seleksi) |
| Chevron Tree Terbuka (`expanded = true`) | `` (`cod-chevron_down`) | `\u{EAB4}` | `▾` | `v` | `muted` (`fg` saat seleksi) |
| Compose Stack Tertutup (`expanded = false`) | `󰏗` (`md-package_variant_closed`) | `\u{F03D7}` | `■` | `[C]` | `accent` |
| Compose Stack Terbuka (`expanded = true`) | `󰏖` (`md-package_variant`) | `\u{F03D6}` | `□` | `[C]` | `accent` |
| Standalone Group (Containers tanpa Compose) | `󰆧` (`md-cube_outline`) | `\u{F01A7}` | `▫` | `[G]` | `muted` |
| Container `Running` / `Healthy` | `󰄬` (`md-check`) | `\u{F012C}` | `●` | `[+]` | `success` |
| Container `Starting` / `Restarting` / `Paused` / `Unhealthy` | `󰀦` (`md-alert`) | `\u{F0026}` | `◐` | `[!]` | `warning` |
| Container `Exited (0)` / `Stopped` | `󰅙` (`md-close_circle`) | `\u{F0159}` | `○` | `[-]` | `muted` |
| Container `Exited (non-zero)` / `Dead` / `OOM` | `󰅙` (`md-close_circle`) | `\u{F0159}` | `×` | `[X]` | `error` |
| Indikator Sesi Bash PTY Aktif di Background | `󰆍` (`md-console`) | `\u{F018D}` | `$_` | `[$]` | `accent` + `BOLD` |
| Volume Mount (`rw` / `ro`) | `󰋊` (`md-harddisk`) | `\u{F02CA}` | `⛁` | `[V]` | `syntax.type` |
| Network Interface / Bridge | `󰛳` (`md-lan`) | `\u{F06F3}` | `⇄` | `[N]` | `syntax.function` |

### 3.5 Auto-Classification Ikon Image: `classify_image(image_name)`

Di dalam kartu `Explorer` (di samping ikon status container) dan kartu `Images`, fungsi murni `classify_image(image_name: &str) -> ImageCategory` memetakan nama repository/image Docker (setelah membuang prefix registry seperti `docker.io/library/` atau `ghcr.io/org/` dan sebelum `:tag` atau `@sha256:`) secara case-insensitive tanpa alokasi heap:

| Kategori (`ImageCategory`) | Pattern Substring / Nama Image yang Cocok | Nerd Font v3 (`IconMode::Nerd`) | Kode Unicode | Fallback `Unicode` | Fallback `Ascii` | Token Warna Semantik |
| --- | --- | --- | --- | --- | --- | --- |
| `Database` | `postgres`, `postgresql`, `postgis`, `mysql`, `mariadb`, `mongo`, `mongodb`, `cockroach`, `clickhouse`, `timescale`, `supabase`, `neo4j`, `meilisearch`, `qdrant` | `󰆼` (`md-database`) | `\u{F01BC}` | `⛁` | `[DB]` (3 sel) | `syntax.function` (`#8BC5FF`) |
| `CacheQueue` | `redis`, `valkey`, `dragonfly`, `memcached`, `rabbitmq`, `kafka`, `redpanda`, `nats` | `󰍛` (`md-memory`) | `\u{F035B}` | `◈` | `[MQ]` (3 sel) | `warning` (`#F2CC8F`) |
| `WebProxy` | `nginx`, `traefik`, `caddy`, `envoy`, `haproxy`, `httpd`, `apache`, `kong`, `apisix` | `󰖟` (`md-web`) | `\u{F059F}` | `⊕` | `[WB]` (3 sel) | `syntax.type` (`#8BD5CA`) |
| `NodeJs` | `node`, `bun`, `deno`, `nextjs`, `nuxt` | `󰎙` (`md-nodejs`) | `\u{F0399}` | `λ` | `[JS]` (3 sel) | `success` (`#91D5A5`) |
| `Rust` | `rust`, `cargo`, `dockenk` | `` (`dev-rust`) | `\u{E7A8}` | `⚙` | `[RS]` (3 sel) | `warning` (`#F2CC8F`) |
| `Python` | `python`, `pypy`, `fastapi`, `django`, `celery`, `pytorch`, `tensorflow` | `󰌠` (`md-language_python`) | `\u{F0320}` | `λ` | `[PY]` (3 sel) | `accent` (`#8BC5FF`) |
| `Go` | `golang`, `go` (exact atau prefix `go-`/`/go:`) | `󰟓` (`md-language_go`) | `\u{F07D3}` | `λ` | `[GO]` (3 sel) | `syntax.type` (`#8BD5CA`) |
| `LinuxBase` | `alpine`, `ubuntu`, `debian`, `busybox`, `fedora`, `rockylinux`, `almalinux`, `archlinux`, `distroless` | `󰌽` (`md-linux`) | `\u{F033D}` | `⌘` | `[OS]` (3 sel) | `muted` (`#A4AFC0`) |
| `GenericContainer` | Fallback untuk seluruh image lain / custom image | `󰡨` (`md-docker`) / `󰏗` (`md-package_variant_closed`) | `\u{F0868}` / `\u{F03D7}` | `▣` | `[IM]` (3 sel) | `fg` (`#DCE3EE`) |

---

## 4. Geometri Layout Bento 6-Kartu & Mockup Visual

Seluruh koordinat layout dihitung secara deterministik oleh modul `chrome` dalam satuan **kolom dan baris sel terminal (`u16`)**, sehingga renderer (`ui`) dan input controller (`input`/mouse hit-testing) selalu berbagi geometri `Rect` yang identik.

### 4.1 Diagram ASCII Layout Bento 6-Kartu (`IconMode::Nerd`)

```text
╭─ 󰡨 Dockenk v0.1.0 ────────────────────────────────────────────────────── ctx: unix:///var/run/docker.sock ─╮
│ 󰏖 Compose: 2 stacks   󰆧 Containers: 5 running · 1 paused · 1 exited   󰋊 Images: 14 (4.8 GiB)   󰆍 PTY: 1    │
╰────────────────────────────────────────────────────────────────────────────────────────────────────────────╯
╭─ ● 󰙅 Explorer (7) ───────────────╮   ╭─ 󰄨 Live Stats: api-gateway (c8f92a1b) ─────────────────────────────╮
│  󰏖dockenk-prod           [3/3] │   │ CPU  [━━━━━━━─────────────]  34.8% (4 cores)   NET RX   12.4 MiB/s │
│   > 󰄬 󰖟 api-gateway        :8080 │ █ │ MEM  [━━━━━━━━━━──────────]  512M / 1.0G 50%   NET TX    3.1 MiB/s │
│     󰄬 󰆼 postgres-main      :5432 │ █ │ BLK  R: 48.2 MiB  W: 19.0 MiB                  PIDs            28  │
│     󰄬 󰍛 redis-cache        :6379 │ ░ ╰─────────────────────────────────────────────────────────────────────╯
│  󰏗 monitoring-stack       [1/2] │ ░ ╭─ 󰌱 Live Logs & Inspector ────────────────────── [/] Filter: "err" ─╮
│  󰆧 standalone             [1/2] │ ░ │ [> 󰌱 Logs (1.2k) ]   󰋼 Env (18)   󰉋 Inspect/Mounts                  │
│     󰀦 󰌠 worker-ocr        paused │ ⋮ │  118 │ 23:41:02.110 INFO  [http] GET /v1/health 200 1.2ms          │
│     󰅙 󰌽 alpine-debug     exit(0) │   │  119 │ 23:41:04.892 WARN  [rate] burst threshold 82% ip=10.0.4.12  │
│                                  │   │  120 │ 23:41:05.004 ERR!  [upstream] timeout{"svc":"auth","ms":5000}│
│                                  │   │  121 │ 23:41:08.310 INFO  [http] POST /v1/session 201 8.4ms         │
│                                  │   │  122 │ 23:41:09.120 INFO  [http] stream tailing (follow=ON)        █│
│                                  │   │  ░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░ ░│
╰──────────────────────────────────╯   ╰─────────────────────────────────────────────────────────────────────╯
╭─ 󰋊 Images (14) ──────────────────╮   ╭─ 󰛳 Networks & Mounts (api-gateway) ─╮   ╭─ 󱐋 Tasks & Pulling (1) ──╮
│ > 󰖟 nginx:1.27-alpine    43.2 MB │ █ │ NET  dockenk_net (bridge)           │ █ │ 󰇚 Pull postgres:17-alpine│
│   󰆼 postgres:16-alpine  241.0 MB │ ░ │ IP   172.22.0.4/16 -> 0.0.0.0:8080  │ ░ │ [━━━━━━━━━━━━────]  74%  │
│   󰍛 redis:7.4-alpine     31.8 MB │ ░ │ MNT  /etc/nginx/conf.d         [ro] │ ░ │ Layer 4/6: Extracting... │
│   󰌠 worker-ocr:latest   812.4 MB │ ░ │ VOL  dockenk_certs -> /certs   [rw] │ ░ │ Disk reclaimable: 1.4 GiB│
╰──────────────────────────────────╯   ╰─────────────────────────────────────╯   ╰──────────────────────────╯
╭─ 󰋼 Status ─────────────────────────────────────────────────────────────────────────────────────────────────╮
│ READY  api-gateway (running · healthy · up 4h 12m) │ 󰆍 PTY active: api-gateway │ Follow: ON │ UTF-8        │
╰────────────────────────────────────────────────────────────────────────────────────────────────────────────╯
 [F1] All · [Ctrl+Q] Quit · [F10] Pane · [Enter] Start/Stop · [b] Bash · [c] Compose · [p] Pull · [Alt+P] Theme
```

### 4.2 Spesifikasi Ukuran & Ritme Layout (Kolom × Baris)

| Komponen Layout | Ukuran Normal (Kolom × Baris) | Batas Minimum / Resize | Perilaku & Aturan Geometri |
| --- | --- | --- | --- |
| **Header Global** | Tinggi **3 baris** × lebar penuh | Padat menjadi **1 baris** pada mode compact (`tinggi < 24` atau `lebar < 80`) | Menampilkan versi `Dockenk`, socket/context aktif (`unix:///var/run/docker.sock`), ringkasan jumlah stack/container/image, dan badge sesi PTY aktif. |
| **Kartu 1: `Explorer`** (Kiri Atas) | Lebar default **32 kolom** (termasuk frame); tinggi mengisi ruang antara Header dan Baris Bawah | Lebar min **22 kolom**, maks **50 kolom** (selama kolom kanan masih menyisakan ≥ 44 kolom) | Berisi hierarki expandable: Compose Projects (`[running/total]`) dan grup `standalone`. Memiliki scrollbar vertikal 1 sel di tepi kanan dalam frame. |
| **Gap Vertikal Utama (`⋮`)** | Lebar **1 kolom** di antara Kolom Kiri dan Kolom Kanan | Tetap **1 kolom** | Menampilkan karakter grip `⋮` (`|` pada ASCII) di tengah tinggi body atas. Dapat di-drag mouse ke kiri/kanan atau digeser dengan `Alt+Shift+Left/Right` (langkah 2 kolom). |
| **Kartu 2: `Live Stats`** (Kanan Atas) | Tinggi tetap **5 baris** (3 baris isi + 2 baris border) × lebar kolom kanan | Padat menjadi **4 baris** (2 baris isi) pada terminal pendek; disembunyikan jika tinggi body `< 12` baris | Menampilkan gauge horizontal real-time untuk container terpilih: `CPU %`, `MEM used/limit %`, `NET RX/TX`, `BLK R/W`, dan `PIDs`. |
| **Kartu 3: `Live Logs & Inspector`** (Kanan Tengah) | Mengisi sisa tinggi kolom kanan di bawah `Live Stats` (minimum **6 baris**) | Minimum `24 kolom × 6 baris` | Baris pertama di dalam frame adalah **Tab Bar Internal**: `[> 󰌱 Logs ]`, `󰋼 Env`, `󰉋 Inspect/Mounts`. Di bawahnya terdapat gutter nomor baris (min 3 digit + `│`), viewport log/JSON yang telah disanitasi, scrollbar vertikal 1 sel di kanan, dan scrollbar horizontal 1 sel di bawah. |
| **Baris Bawah Body (3 Kartu Bento)** | Tinggi default **7 baris** (5 baris isi + 2 border); dapat di-resize vertikal antara **5–14 baris** | Disembunyikan otomatis pada mode compact vertikal (`tinggi terminal < 24 baris`), tetap dapat diakses via `F10` atau shortcut fokus kartu (`4`/`5`/`6`) | Terdiri dari 3 kartu berdampingan yang dipisahkan gap 1 kolom: **Kartu 4 (`Images`)**, **Kartu 5 (`Networks & Mounts`)**, dan **Kartu 6 (`Tasks & Pulling`)**. Lebar Kartu 4 sejajar dengan lebar `Explorer` (`32 kolom`), sedangkan Kartu 5 dan Kartu 6 membagi rata lebar kolom kanan. |
| **Dock Bawah: `Status` + `Helper`** | Total **4 baris** (`Status` 3 baris berbingkai + `Helper` 1 baris tanpa bingkai) | Padat menjadi **2 baris** (1 baris status tanpa frame + 1 baris helper) pada mode compact | `Status` menampilkan state aksi terakhir, ringkasan container terpilih, status sesi PTY background, dan mode `Follow`. `Helper` menampilkan chip `[tombol] Aksi` yang dipisahkan `·` (`|` pada ASCII). |

### 4.3 Mode Zoom Kartu (`z`) dan Responsivitas Terminal Kecil (Compact Mode)

1. **Mode Zoom Kartu Tunggal (`z`):**
   - Menekan `z` saat fokus berada di salah satu dari 6 kartu Bento (`Explorer`, `Live Stats`, `Live Logs & Inspector`, `Images`, `Networks & Mounts`, atau `Tasks & Pulling`) memperbesar kartu tersebut untuk mengisi **100% area Body** di antara Header dan Dock Status.
   - Judul kartu yang sedang di-zoom menampilkan badge `[ZOOM]` berwarna `accent` di kanan atas frame (`╭─ ● 󰌱 Live Logs & Inspector ─── [ZOOM: z to restore] ─╮`).
   - Menekan `z` kembali atau `Esc` mengembalikan layout Bento 6-Kartu ke rasio proporsi semula tanpa kehilangan posisi scroll, filter, maupun seleksi.
2. **Adaptasi Bertahap pada Terminal Kecil (Progressive Compact Degradation):**
   - **Standar Penuh (`>= 100 kolom × >= 26 baris`):** Seluruh Header (3 baris), 6 Kartu Bento, Status frame (3 baris), dan Helper (1 baris) tampil utuh.
   - **Compact Tingkat 1 (`80–99 kolom` atau `18–25 baris`):** Header menyusut menjadi 1 baris tanpa border; Status menyusut menjadi 1 baris tanpa border; Baris Bawah (`Images`, `Networks & Mounts`, `Tasks & Pulling`) disembunyikan sementara dari tampilan grid normal namun langsung tampil otomatis (menggantikan ruang atau masuk mode Zoom sementara) ketika pengguna memfokuskan kartu 4/5/6 via `F10` atau tombol angka `4`/`5`/`6`.
   - **Compact Tingkat 2 (`< 80 kolom` atau `< 18 baris` hingga batas minimum `40 × 12`):** `Explorer` dan `Live Stats` disembunyikan sementara; area Body hanya merender **1 kartu yang sedang fokus** (setara auto-zoom), sehingga pengguna tetap bisa membaca log atau menavigasi tree container dengan leluasa.
   - **Guard Layar Ekstrem (`< 40 kolom` atau `< 10 baris`):** Aplikasi menampilkan layar guard minimal dengan petunjuk `Resize terminal or press Ctrl+Q to quit` tanpa panic atau korupsi buffer. Saat ukuran terminal dikembalikan, seluruh 6 kartu Bento pulih tanpa kehilangan state.

---

## 5. Desain Floating / Popup PTY Bash Terminal (`[b]`)

Fitur unggulan Dockenk adalah kemampuan membuka shell interaktif langsung ke dalam container yang sedang berjalan (`docker exec -it <container> /bin/bash` dengan fallback otomatis ke `/bin/sh`) di dalam modal mengambang (**Floating PTY Bash Terminal**) tanpa meninggalkan atau merusak state TUI utama.

### 5.1 Diagram ASCII Floating PTY Bash Terminal (`[b]`)

```text
╭─ 󰡨 Dockenk v0.1.0 ────────────────────────────────────────────────────── ctx: unix:///var/run/docker.sock ─╮
│ 󰏖 Compose: 2 stacks   󰆧 Containers: 5 running · 1 paused · 1 exited   󰋊 Images: 14 (4.8 GiB)   󰆍 PTY: 1    │
╰────────────────────────────────────────────────────────────────────────────────────────────────────────────╯
╭─ 󰙅 Explorer (7) ─────────────────╮   ╭─ 󰄨 Live Stats: api-gateway (c8f92a1b) ─────────────────────────────╮
│  󰏖 dockenk-prod           [3/3] │   │ CPU  [━━━━━━━─────────────]  34.8% (4 cores)   NET RX   12.4 MiB/s │
│   > 󰄬 󰖟 api-gateway        :8080 │   │ MEM  [━━━━━━━━━━──────────]  512M / 1.0G 50%   NET TX    3.1 MiB/s │
│     󰄬 󰆼 postgres-main      :5432 │   ╰─────────────────────────────────────────────────────────────────────╯
│     󰄬 󰍛 redis-cache        :6379 │   ╭─ 󰌱 Live Logs & Inspector ──────────────────────────────────────────╮
│  󰏗 monitoring-stack       [1/2] │   │ [> 󰌱 Logs (1.2k) ]   󰋼 Env (18)   󰉋 Inspect/Mounts                  │
│   ╭─ ● 󰆍 Floating Bash Terminal: api-gateway (/bin/bash · 84×16) ─────── [Ctrl+G] Hide · [exit] Close ─╮   │
│   │ root@c8f92a1b4e10:/app# ps aux                                                                     │   │
│   │ USER       PID %CPU %MEM    VSZ   RSS TTY      STAT START   TIME COMMAND                           │   │
│   │ root         1  0.4  2.1 724108 44120 ?        Ssl  19:28   0:09 /app/api-gateway --port 8080      │   │
│   │ root        42  0.0  0.2   4624  3840 pts/0    Ss   23:42   0:00 /bin/bash                         │   │
│   │ root        51  0.0  0.1   7060  1980 pts/0    R+   23:42   0:00 ps aux                            │   │
│   │ root@c8f92a1b4e10:/app# curl -s http://localhost:8080/v1/health | jq .                             │   │
│   │ {                                                                                                  │   │
│   │   "status": "ok",                                                                                  │   │
│   │   "db_pool": "connected",                                                                          │   │
│   │   "redis_latency_ms": 0.42                                                                         │   │
│   │ }                                                                                                  │   │
│   │ root@c8f92a1b4e10:/app# █                                                                          │   │
│   │                                                                                                    │   │
│   ╰────────────────────────────────────────────────────────────────────────────────────────────────────╯   │
╰──────────────────────────────────╯   ╰─────────────────────────────────────────────────────────────────────╯
╭─ 󰋼 Status ─────────────────────────────────────────────────────────────────────────────────────────────────╮
│ PTY FOCUS  api-gateway (/bin/bash · PID 42) — All keys sent to container PTY · Press [Ctrl+G] to hide      │
╰────────────────────────────────────────────────────────────────────────────────────────────────────────────╯
 [Ctrl+G] Hide Popup · [F1] Help · [Shift+PgUp/PgDn] Scrollback · (Type 'exit' or Ctrl+D to terminate shell)
```

### 5.2 Geometri, Header, dan Isolasi Layar Virtual (`vt100`)

1. **Geometri Modal:**
   - Berpusat di atas area Body Bento dengan ukuran **~80% lebar terminal × ~75% tinggi body** (dibatasi minimum **40 kolom × 12 baris**).
   - Saat terminal di-resize oleh pengguna (`SIGWINCH`), ukuran modal dihitung ulang secara proporsional dan aplikasi mengirim perintah **Docker Resize Exec PTY** (`cols = inner_width`, `rows = inner_height`) secara real-time agar aplikasi full-screen di dalam container (seperti `htop`, `less`, atau `vim`) menyesuaikan diri dengan tepat.
2. **Bingkai & Header Modal:**
   - Menggunakan `Clear` widget pada area `Rect` modal lalu melukis background `Color::Reset` dan border `Rounded` berwarna `accent` (`#8BC5FF`) + `Modifier::BOLD`.
   - Judul kiri atas menampilkan: `● 󰆍 Floating Bash Terminal: <container_name> (<detected_shell> · <cols>×<rows>)`.
   - Judul kanan atas menampilkan petunjuk keluar: `[Ctrl+G] Hide · [exit] Close`.
3. **Isolasi Penuh via `vt100::Parser`:**
   - Stream output byte mentah dari Docker exec PTY **tidak pernah ditulis langsung ke stdout host**. Seluruh byte diproses oleh state machine `vt100::Parser` yang ukurannya dikunci sama persis dengan viewport dalam modal (`inner_rows × inner_cols`, dengan buffer scrollback internal 2.000 baris).
   - Setiap frame render, sel-sel dari `vt100::Screen` dikonversi menjadi `ratatui::text::Line` / `Span` beserta atribut warna ANSI/RGB dan posisi cursor terminal virtual. Dengan demikian, urutan escape dari dalam container (seperti clear screen `\x1b[2J`, alternate screen, atau manipulasi title OSC) terkurung 100% di dalam kotak modal.

### 5.3 Perilaku Fokus Input, Hide/Minimize (`Ctrl+G`), dan Siklus Hidup Sesi

1. **Penangkapan Input (PTY Input Capture Mode):**
   - Selama popup Floating Terminal terlihat dan fokus, **seluruh input keyboard** (termasuk `Ctrl+C`, `Ctrl+D`, `Ctrl+Z`, `Ctrl+L`, `Tab`, `Esc`, dan tombol panah) diteruskan langsung sebagai byte urutan terminal ke stream stdin PTY container.
   - Hanya **dua chord escape aplikasi** yang dicegat oleh Dockenk dan tidak dikirim ke PTY:
     - **`Ctrl+G` (Hide / Minimize Popup):** Menyembunyikan modal Floating Terminal ke background dan mengembalikan fokus keyboard ke kartu Bento terakhir (`Explorer` atau `Live Logs`). Proses shell PTY di dalam container **tetap hidup di background**.
     - **`F1` (Help Overlay):** Membuka katalog bantuan di atas modal; menekan `Esc` atau `F1` kembali ke sesi Floating Terminal.
   - **`Shift+PageUp` / `Shift+PageDown` (atau Mouse Wheel di dalam modal):** Menggulung buffer scrollback `vt100` tanpa mengganggu proses shell aktif; mengetik tombol apa pun otomatis mengembalikan viewport ke baris prompt paling bawah.
2. **Indikator Sesi Background & Re-attach Cepat (`[b]`):**
   - Ketika sesi PTY disembunyikan dengan `Ctrl+G`, baris container terkait di `Explorer` menampilkan badge ikon `󰆍` (`[$]` pada ASCII) berwarna `accent`, dan Header serta `Status` dock menampilkan `󰆍 PTY active: <container_name>`.
   - Menekan `b` kembali pada container yang sudah memiliki sesi PTY aktif langsung membuka kembali popup dengan buffer layar `vt100` terakhir secara instan.
   - Jika pengguna menekan `b` pada container *lain*, Dockenk dapat membuka sesi baru (maksimum hingga 4 sesi PTY background simultan, atau menggantikan sesi yang sudah selesai).
3. **Terminasi Sesi:**
   - Ketika pengguna mengetik `exit` atau `Ctrl+D` di dalam shell (atau container berhenti), stream EOF terdeteksi, modal tertutup otomatis, fokus kembali ke kartu Bento sebelumnya, dan `Status` menampilkan `PTY session closed (api-gateway, exit 0)`.

---

## 6. Kontrak Interaksi Mouse, Scrollbar Internal, Dialog, dan Appearance (`Alt+P`)

### 6.1 Interaksi Mouse Setara Keyboard

Seluruh aksi mouse memiliki padanan keyboard penuh dan memanipulasi state melalui geometri `chrome` yang sama:

| Aksi Mouse | Perilaku di Dockenk |
| --- | --- |
| **Klik Kartu Bento / Border** | Memindahkan fokus aktif (`●` + border `accent`) ke kartu tersebut |
| **Klik Baris Compose Stack di `Explorer`** | Memfokuskan `Explorer`, memilih baris stack, dan men-toggle expand/collapse (``/``) |
| **Klik Baris Container di `Explorer`** | Memfokuskan `Explorer` dan menjadikan container tersebut target aktif untuk `Live Stats`, `Live Logs & Inspector`, dan `Networks & Mounts` |
| **Klik Tab Internal di Kartu 3** | Mengaktifkan tab `Logs`, `Env`, atau `Inspect/Mounts` |
| **Klik di Viewport `Logs` / `Inspector`** | Memfokuskan Kartu 3; klik baris log memilih baris tersebut (marker `▸` pada gutter) dan `Shift+Up/Down` menggeser seleksi |
| **Mouse Wheel (Scroll Up/Down)** | Menggulung viewport kartu yang berada **tepat di bawah pointer mouse** (`Explorer`, `Logs/Inspector`, `Images`, `Networks & Mounts`, `Tasks`, atau scrollback `Floating Terminal`) **tanpa mencuri fokus keyboard** dari kartu yang sedang aktif |
| **Shift + Mouse Wheel** | Menggulung viewport `Logs` / `Inspector` secara horizontal saat terminal mengirim event scroll horizontal |
| **Klik Track Scrollbar** | Melakukan `PageUp` / `PageDown` pada kartu terkait tanpa memindahkan fokus; scrollbar horizontal belum tersedia |
| **Drag Thumb Scrollbar** | Menggeser viewport kartu asal secara proporsional; capture drag tetap dipertahankan meskipun pointer keluar dari jalur track hingga tombol mouse dilepas |
| **Drag Grip Vertikal `⋮` / Border Atas Baris Bawah** | Mengubah lebar kolom kiri (`Explorer` + `Images`) dalam rentang `22..=50` kolom, atau mengubah tinggi baris kartu bawah dalam rentang `5..=14` baris |
| **Klik Header Kartu (baris judul)** | Memfokuskan kartu lalu men-toggle **Zoom** (`z`), termasuk membatalkan zoom saat judul `[ZOOM: z to restore]` diklik |
| **Klik Chip di Baris `Helper` / Tombol Dialog** | Menjalankan aksi shortcut terkait (hanya chip/tombol yang terlihat utuh yang mendaftarkan hit region) |

### 6.2 Kontrak Scrollbar Internal 1-Sel

Mewarisi presisi scrollbar Notefart:
- Scrollbar vertikal menempati **1 kolom paling kanan di dalam frame kartu** (bukan menimpa garis border kanan).
- Scrollbar horizontal pada `Live Logs & Inspector` **belum tersedia** (target); pergeseran horizontal saat ini hanya lewat `Shift+wheel`/event scroll horizontal.
- Jalur rail tetap dicadangkan ketika konten muat agar teks tidak melompat saat jumlah log bertambah; track yang tidak overflow tidak menerbitkan hit klik/drag.
- Representasi karakter:
  - **Thumb (bagian aktif):** `█` (`#` pada `IconMode::Ascii` atau `ColorMode::None`), berwarna `accent` saat di-drag atau kartu fokus, dan `muted` saat kartu nonaktif. Minimum panjang thumb adalah **1 sel**, dengan minimum panjang track interaktif **2 sel**.
  - **Rail (jalur kosong):** `░` (`:` pada `IconMode::Ascii`), berwarna `border`.

### 6.3 Dialog Konfirmasi Aksi Destruktif & Input Field

1. **Guard Aksi Destruktif (Default Fokus `Cancel`):**
   - Setiap aksi berisiko tinggi—meliputi **Remove Container (`d` / `Delete`)**, **Kill Container (`K`)**, **Remove Image (`d` di kartu Images)**, **Compose Down / Down `-v`**, dan **Targeted Prune (`P`)**—wajib membuka modal konfirmasi berbingkai `error` (`#FF9EAE`) atau `warning` (`#F2CC8F`). Menu `Prune` hanya memilih scope; eksekusi tetap berada di dialog konfirmasi terpisah.
   - Dialog wajib menyebutkan operasi, nama/ID target yang telah disanitasi (dengan elisi tengah pada batas grapheme jika panjang), serta dampak (misal: *"Remove container 'postgres-main' (c8f92a1b)? Associated anonymous volumes will not be removed unless checked."*).
   - **Fokus tombol awal selalu berada pada `[ Cancel ]`**, bukan pada tombol destruktif `[ Remove ]` / `[ Prune ]`.
   - Navigasi tombol mendukung `Tab` / `Shift+Tab`, `Left` / `Right`, mnemonic (`y`/`n` atau `r`/`c`), `Enter` / `Space` pada tombol fokus, dan `Esc` untuk batal.
   - **Guard Ukuran Layar Minimum:** Dialog konfirmasi hanya menerima eksekusi jika seluruh teks peringatan dan kedua tombol muat secara utuh di layar (minimum modal `36 × 8`). Jika terminal terlalu sempit, modal hanya menampilkan pesan `Resize terminal or press Esc to cancel` dan menonaktifkan hit tombol/mnemonic destruktif.
2. **Input Field (Filter Log `/`, Pull Image `p`):**
   - Mendukung navigasi cursor per grapheme cluster, seleksi `Shift+Left/Right`, `Ctrl+A` (select all), `Ctrl+U` (clear field), `Ctrl+Backspace`/`Ctrl+Delete` (hapus kata), dan `Ctrl+Z`/`Ctrl+Y` (undo/redo lokal di dalam field).
   - Menampilkan indikator overflow `‹` / `›` (`<` / `>` pada ASCII) pada gutter 1 sel di ujung kiri/kanan field ketika teks melampaui lebar window input.

### 6.4 Dialog Appearance (`Alt+P`)

Menekan `Alt+P` dari kartu Bento mana pun membuka modal **Appearance** (minimum `40 × 10`):
- Menyediakan 3 baris pengaturan yang diedit sebagai **draft** sebelum diterapkan:
  1. **Theme (`[T]heme`):** `Notefart Dark` (default) ⇄ `Notefart Light` ⇄ `Terminal`
  2. **Color Mode (`[C]olors`):** `Auto` (default) ⇄ `Truecolor` ⇄ `256` ⇄ `16` ⇄ `None`
  3. **Icon Profile (`[I]cons`):** **`Nerd`** (default Dockenk) ⇄ `Unicode` ⇄ `ASCII`
- Tombol aksi: **`[ Apply ]`** dan **`[ Cancel ]`**.
- Mengubah pilihan dengan `Left`/`Right`, `Space`, atau mnemonic `t`/`c`/`i` hanya memperbarui draft di dalam dialog. Tampilan aplikasi baru berubah dan disimpan ke konfigurasi (`~/.config/dockenk/config.toml`) ketika pengguna menekan `Apply` (atau `Enter`/`a`). Jika dijalankan dengan `--no-config`, `Apply` mengubah tampilan untuk sesi runtime saat ini tanpa menulis disk. Menekan `Esc` atau `Cancel` membuang draft.
- Mouse memakai geometri baris dan tombol yang sama dengan renderer: klik baris menggilir nilai berikutnya; klik `Apply` menerapkan draft, dan klik `Cancel` membuangnya. Setelah resize, hit target lama tidak berlaku sampai redraw. Pada mode persisten, kegagalan penyimpanan mempertahankan pengaturan aktif dan draft tetap terbuka dengan pesan error; pengguna dapat mencoba lagi atau membatalkan.

### 6.5 Klik Menu Compose dan Pull Image

- **Compose (minimum `40 × 10`):** klik baris hanya memilih aksi. Tombol `Run` menjalankan pilihan melalui jalur yang sama dengan `Enter`/`Space`; `Close`/`Esc` menutup tanpa eksekusi. `Down` selalu membuka konfirmasi terpisah dengan fokus `Cancel` dan volume `-v` tetap nonaktif.
- **Pull Image (minimum `40 × 7`):** klik input menempatkan kursor pada batas grapheme terdekat di window yang terlihat, termasuk gutter overflow dan representasi kontrol yang di-escape. `Shift+click` memperluas seleksi. `Pull` dan `Enter` memakai jalur submit yang sama; input kosong atau antrean backend penuh mempertahankan dialog dan teks tanpa task palsu. `Cancel`/`Esc` menutup tanpa request dan mempertahankan teks untuk pembukaan berikutnya.
- Tombol hanya aktif jika modal terlihat utuh. Resize membatalkan geometri mouse lama sampai redraw; menu tersembunyi tidak dapat dieksekusi melalui keyboard.


---

## 7. Katalog Lengkap Shortcut Runtime

Helper bar di bagian paling bawah (`1 baris`) selalu memprioritaskan chip inti yang muat pada lebar 80 kolom. Urutan chip sengaja menaruh aksi operasional lebih dulu agar tetap terlihat pada terminal sempit:
`[s] Start · [x] Stop · [r] Restart · [u] Pause · [K] Kill · [d] Remove · [b] Bash · [c] Compose · [p] Pull · [z] Zoom · [F1] All · [Ctrl+Q] Quit`
Chip yang tidak muat utuh tidak dirender dan tidak mendaftarkan hit region, sehingga klik hanya berlaku pada chip yang benar-benar terlihat.
Seluruh shortcut lengkap di bawah ini dikelompokkan secara identik pada modal **`F1` (Help)** dan output CLI `donk --help`:

### 7.1 Navigasi Global & Manajemen Panel Bento

| Shortcut | Aksi |
| --- | --- |
| `F1` / `?` | Buka modal bantuan lengkap (`Esc` atau `F1` kembali ke konteks/modal sebelumnya) |
| `q` / `Ctrl+Q` | Keluar dari dashboard melalui cleanup terpusat; `q` hanya aktif tanpa modifier dan di luar modal/editor teks |
| `F10` / `Tab` | Pindah fokus ke kartu Bento berikutnya secara melingkar (`1` → `2` → `3` → `4` → `5` → `6` → `1`) |
| `Shift+F10` / `Shift+Tab` | Pindah fokus ke kartu Bento sebelumnya secara melingkar |
| `1` .. `6` | Lompat fokus langsung ke Kartu `1` (`Explorer`), `2` (`Live Stats`), `3` (`Live Logs & Inspector`), `4` (`Images`), `5` (`Networks & Mounts`), atau `6` (`Tasks & Pulling`) |
| `z` | Toggle **Zoom** pada kartu yang sedang fokus (100% area Body ⇄ Bento 6-Kartu) |
| `Alt+Shift+Left` / `Right` | Geser divider vertikal `⋮` (ubah lebar kolom kiri `Explorer`/`Images` sebesar 2 kolom) |
| `Alt+Shift+Up` / `Down` | Geser batas tinggi baris kartu bawah (`Images`/`Networks`/`Tasks` sebesar 1 baris) |
| `Alt+P` | Buka dialog **Appearance** (Theme, Color Mode, Icon Profile `Nerd`/`Unicode`/`ASCII`) |
| `F5` | Paksa refresh state Docker snapshot segera |
| `Esc` | Tutup modal/dialog, keluar dari mode filter/search, atau keluar dari mode Zoom (`z`) |

`q` di PTY atau editor teks tetap menjadi input; di modal Help, `q` menutup bantuan tanpa keluar dari aplikasi. Layar guard kecil tetap memakai `Ctrl+Q`.

**Tersedia:** jika ada PTY hidup atau task Compose antre/berjalan, `q`/`Ctrl+Q` membuka dialog `Confirm Quit` dengan fokus awal `Cancel`. Membatalkan mempertahankan sesi, task, input, serta konteks Help/modal; tidak ada command penghentian sebelum persetujuan. `Quit` eksplisit menjalankan cleanup terpusat. Di bawah `36×8`, tombol dan mnemonic konfirmasi dinonaktifkan; `Esc` tetap tersedia. Tanpa PTY/Compose aktif, keluar tetap langsung.


### 7.2 Kartu 1 (`Explorer`) — Container & Compose Lifecycle

| Shortcut | Aksi |
| --- | --- |
| `Up` / `Down` atau `j` / `k` | Navigasi baris tree Compose stack dan container |
| `Right` / `Left` atau `Space` | Expand / collapse node Compose project atau grup `standalone` |
| `Enter` | Expand / collapse pada header grup Compose, atau fokuskan/tampilkan detail pada container terpilih |
| `/` atau klik chip `Filter` di header kartu | Filter daftar berdasarkan nama/image/state/project; `Enter` melompat ke container pertama yang cocok, `Esc` membersihkan filter |
| `s` | **Start** container atau seluruh stack Compose terpilih |
| `x` / `S` | **Stop** container atau seluruh stack Compose terpilih |
| `r` | **Restart** container atau stack Compose terpilih |
| `u` | **Pause / Unpause** container terpilih |
| `K` | **Kill (`SIGKILL`)** container terpilih (membuka dialog konfirmasi dengan fokus awal `Cancel`) |
| `d` / `Delete` | **Remove** container terpilih (membuka dialog konfirmasi dengan opsi hapus anonymous volume `-v` dan fokus awal `Cancel`) |
| `c` | Buka menu aksi cepat **Docker Compose** (`up -d`, `down`, `restart`, `pull`, `build`) untuk project terpilih |
| `b` | Buka / tampilkan kembali **Floating PTY Bash Terminal** (`exec -it`) untuk container `Running` terpilih |

### 7.3 Kartu 3 (`Live Logs & Inspector`)

| Shortcut | Aksi |
| --- | --- |
| `[` / `]` atau `Alt+Left` / `Right` | Pindah antar-tab internal: **`Logs`** ⇄ **`Env`** ⇄ **`Inspect/Mounts`** |
| `Up` / `Down`, `PgUp` / `PgDn`, `Home` / `End` | Scroll baris log atau struktur JSON Inspector; pada tab `Env` memindahkan seleksi baris (`Home`/`g` ke awal, `End`/`G` ke baris paling bawah) |
| `Left` / `Right` | Scroll horizontal pada baris log panjang atau JSON |
| `f` | Toggle **Follow / Tail Mode** (`ON`/`OFF`); scroll ke atas otomatis menjeda `Follow`, gulir kembali ke dasar atau menekan `End`/`G`/`f` mengaktifkannya kembali |
| `j` | Toggle **JSON Pretty-Print** otomatis pada baris log berformat JSON |
| — | **Highlight sintaks log selalu aktif** (tanpa toggle): token diwarnai pada baris teks biasa maupun JSON, dan otomatis pudar ke `Color::Reset` pada mode `none` |
| `w` | Toggle **Word Wrap** pada viewport log |
| `t` | Toggle penampilan **Timestamp** Docker pada baris log |
| `Shift+Up` / `Shift+Down` | Geser seleksi baris log; seleksi ditandai `▸` pada gutter dan ikut menggulung viewport |
| `/` atau `Ctrl+F` | Buka field **Filter / Search** log atau key JSON/Env (`Enter`/`F3` hasil berikutnya, `Shift+F3` hasil sebelumnya) |
| `m` | Toggle **Masking Nilai Sensitif** (`PASSWORD`, `SECRET`, `TOKEN`, `KEY`) pada tab `Env` (default: **Masked `••••••••`**) |
| `y` | Salin baris **Logs** terpilih (teks asli) atau baris `Env` terpilih (`KEY=VALUE`) ke clipboard terminal via **OSC 52** (best-effort) |
| `Ctrl+L` | Bersihkan marker visual viewport log lokal (menambahkan garis pembatas `─── Cleared at HH:MM:SS ───` tanpa menghapus log daemon Docker) |

### 7.4 Kartu 4, 5, 6 (`Images`, `Networks & Mounts`, `Tasks & Pulling`)

| Shortcut | Aksi |
| --- | --- |
| `p` | Buka dialog **Pull Image** (input `repository:tag`, misal `postgres:17-alpine`, yang dieksekusi async dengan progress per-layer di Kartu 6) |
| `d` / `Delete` (di Kartu 4) | **Remove Image** terpilih (dialog konfirmasi berfokus awal `Cancel`); hapus volume/network individual belum tersedia |
| `P` (di Kartu 4 `Images` / Global) | **Targeted Prune** (`Images`, stopped `Containers`, `Networks`, `System`): memilih scope dulu, lalu dialog konfirmasi dengan estimasi reclaimable dan fokus awal `Cancel` |
| `[` / `]` atau `Alt+Left/Right` (Kartu 5) | Ganti tab **Context** ⇄ **Networks** ⇄ **Volumes**; tab global read-only dan tidak bergantung pada container terpilih |
| `Enter` / klik baris (daftar global Kartu 5) | Buka modal detail berdasarkan ID network/nama volume; `Esc`, `q`, atau klik `[Esc] Close` kembali |
| `F5` / klik `[F5]` (inventori/detail) | Refresh data; cache tetap terlihat dengan penanda error/offline jika endpoint gagal |
| `Left` / `Right` (detail resource) | Gulir nilai panjang tanpa mengubah target; posisi dikoreksi bila data/viewport menyusut |
| `Enter` (tab Context Kartu 5) | Tampilkan detail network/mount container di bar Status |
| `x` (di Kartu 6 `Tasks & Pulling`) | Batalkan background task (seperti image pull atau compose build) yang sedang berjalan (dengan konfirmasi) |

**Inventori Kartu 5 (tersedia):** Tab memakai baris pertama di dalam frame; tab global memakai baris status/refresh berikutnya dan viewport daftar berscrollbar satu kolom. Panah, PageUp/PageDown, Home/End memilih resource; wheel/track/drag menggulir tanpa mencuri fokus kartu lain. Klik baris membuka detail. Modal detail memerlukan `40×10`; di bawahnya muncul notice dan Esc tetap menutup. `F1` kembali ke detail dengan target/posisi utuh, kecuali offset perlu dikoreksi setelah perubahan data/ukuran. Refresh yang menghapus target menampilkan resource tidak lagi tersedia, bukan berpindah ke item lain.

### 7.5 Di Dalam Modal Floating PTY Bash Terminal (`[b]`)

| Shortcut | Aksi |
| --- | --- |
| **Seluruh tombol standar & `Ctrl+*`** | Diteruskan langsung secara transparan ke sesi PTY container (`/bin/bash` atau `/bin/sh`) |
| `Ctrl+G` | **Hide / Minimize** popup Floating Terminal ke background (sesi shell tetap hidup; tekan `b` di TUI untuk membuka kembali) |
| `F1` | Buka bantuan shortcut di atas modal Floating Terminal |
| `Shift+PgUp` / `Shift+PgDn` | Scroll ke atas/bawah dalam buffer scrollback virtual `vt100` (2.000 baris) |
| `exit` atau `Ctrl+D` (di prompt shell) | Mengakhiri proses shell di dalam container dan menutup modal Floating Terminal |

---

## 8. Daftar Periksa Validasi Visual Sebelum Rilis

Sebelum implementasi UI dianggap selesai pada setiap tahapan [ROADMAP.md](ROADMAP.md):
1. **Verifikasi 3 Tema × 4 Mode Warna:** Uji tampilan Bento 6-Kartu dan Floating Terminal pada kombinasi `Notefart Dark`, `Notefart Light`, dan `Terminal` di atas `truecolor`, `256`, `16`, dan `none` (`NO_COLOR=1`), pastikan `Color::Reset` tidak pernah tertimpa blok background solid.
2. **Verifikasi 3 Profil Ikon:** Uji `IconMode::Nerd` (default), `IconMode::Unicode`, dan `IconMode::Ascii`; pastikan lebar slot (`2` sel vs `3` sel) tidak menggeser batas border kanan kartu atau merusak hit-testing mouse.
3. **Verifikasi Kontras Seleksi:** Pastikan baris terpilih di `Explorer`, `Images`, dan `Logs` serta tab aktif mempertahankan rasio kontras ≥ 4.5:1 pada `Truecolor` dan `Ansi256`.
4. **Verifikasi Isolasi Visual PTY & Sanitasi Log:** Buktikan bahwa urutan escape ANSI/OSC berbahaya di dalam stream `Live Logs` dilucuti dengan aman, dan program interaktif di dalam `Floating Bash Terminal` (`htop`, `clear`, `vim`) tidak pernah bocor keluar dari kotak modal `vt100`.
5. **Verifikasi Resize & Compact Mode:** Uji resize dinamis dari `120×36` turun ke `80×24` dan `40×12`, termasuk drag divider `⋮`, zoom kartu `z`, dan guard dialog konfirmasi.
