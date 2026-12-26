# BravoCtl

MSI Bravo 17 A4DDR (`MS-17FK`, BIOS `E17FKAMS.117`, EC `17FKEMS1.*`, `G1` ailesi) için **MSI Dragon Center**'ın yerine geçen hafif, yerel (native) **Rust + Slint** fan eğrisi, donanım kontrol ve tanılama uygulaması.

WebView2, OpenGL sürücü yükü, arka plan telemetri servisi veya açılışta beliren konsol penceresi yoktur. Saf yazılım render motoru (`renderer-software`), gömülü **`IBM Plex Sans` + `JetBrains Mono`** tipografisi, **Editorial Pearl (`#F3F2EE`) + Deep Obsidian (`#0D0E10`)** arayüz dili, **WCAG AA dumanlı cam** donanım OSD'leri ve bağımsız **`KernCoreLib64.Sys` + `msiapcfg.dll`** geçiş kitiyle çalışır.

---

## Dragon Center ile Kaynak Karşılaştırması

| Metrik | MSI Dragon Center Yığını (6 süreç, UI kapalı) | `BravoCtl` v9.0 (pencere açık) | `BravoCtl` v9.0 (tepsi `--minimized`) |
| --- | ---: | ---: | ---: |
| Disk / İkili Boyut | `1,082.63 MB` (`%97.66` bloat) | **`17.10 MB`** (`17,930,240 B`, 7 font + OSD fontları dahil) | `17.10 MB` |
| Private RAM (v6.3 ölçümü) | `312.28 MB` | `~25.50 MB` (**~12× daha az**) | `~19.8 MB` (**~15.8× daha az**) |
| Working Set (v6.3 ölçümü) | `201.72 MB` | `~39.2 MB` | `~31.5 MB` |
| PE Alt Sistemi | Çok süreçli | `IMAGE_SUBSYSTEM_WINDOWS_GUI` (`Subsystem=2`, konsol yok) | `Subsystem=2` |

---

## Uyumluluk ve Güvenlik Sınırları

- **Doğrulanan donanım:** MSI Bravo 17 A4DDR (`MS-17FK`), EC firmware `17FKEMS1.10A0916202013:55:22` (`G1` ailesi).
- **Hibrit EC arka ucu:**
  - **Birincil (`WINIO`):** `\\.\WINIO` (`KernCoreLib64.Sys`, `21,368 B`, WHCP `2024-11-04`, SHA-256 `a3c71d0d687f41ebf3970e7e799cd8c4784557ac50d9728b62f4273f9627cffc`, `0xFC000800..0xFC0008FF` 256 bayt MMIO) — tüm fan eğrileri, Cooler Boost (`0x98`), pil şarj sınırı (`0xEF`), klavye ışığı (`0xF3`), Win↔Fn (`0xBF`), donanımsal kamera kilidi (`0x2E` bit 1), panel overdrive (`0x2E` bit 4) ve canlı pil telemetrisi.
  - **WMI/MOF (`Fn+F7` & olaylar):** `C:\Windows\SysWOW64\msiapcfg.dll` (`16,624 B`, MSI imzalı, SHA-256 `d02e23490f28d7636b13d8b2a8a830c00afdc2ba8747cece9ad9a6dd95fe301f`) — `HKLM\SYSTEM\CurrentControlSet\Services\WmiAcpi\MofImagePath` tarafından kullanılır; `MSI_Event` donanım tuşları için korunur.
  - **Yedek (`WMI v1`):** `\\.\pipe\simple` / `root\WMI` — `WINIO` erişilemezse temel izleme ve `MSI_CPU`/`MSI_VGA`/`MSI_System` alanları için otomatik devreye girer (`0x98` Cooler Boost WMI üzerinde `%100` eğri öykünmesiyle uygulanır).
- **Donanım güvenlik katmanı (`src/ec/safety.rs`):**
  - Yasaklı **G2** adreslerine (`0xD2`, `0xD4`, `0xD7`) yazma kesinlikle engellenir.
  - EC firmware imzası (`17FKEMS1`) doğrulanmazsa canlı yazmalar reddedilir.
  - Yalnız izin verilen (allowlist) register'lara yazılır; her yazım işlem günlüğünde (`AuditLog`) tutulur.
  - Termal koruma eşiği: CPU `92°C` / GPU `86°C` üzerinde tehlikeli soğutma düşürme engellenir.
  - **CLI `--dry-run`:** Otomatik test ve betik doğrulamaları için komut satırından kullanılabilir; normal GUI arayüzünde gereksiz simülasyon anahtarları/rozetleri yer almaz.

---

## Özellikler (v9.0 — Editorial Pearl & Deep Obsidian)

`1240×720` (`min 1080×680`) pencere düzeninde **Windows 11 DWM `#F3F2EE` eşleşen açık başlık çubuğu** (`DwmSetWindowAttribute`), üst barın hemen arkasından tüm üst tuvale **kesintisiz (`y=59→60 max_rgb_jump=0`)** yayılan sıcak kehribar + soğuk arduvaz ambiyans sis, logo çembersiz temiz **`BravoCtl`** başlığı, sağda piksel-kilitli (`0px` kayma) yarı saydam sekme hapları, gömülü **`IBM Plex Sans` + `JetBrains Mono`** fontları (tüm arayüzde **`>=10.5px`** keskin tipografi tabanı, tam Türkçe `ğüşiöçĞÜŞİÖÇ`), konsolsuz açılış (`#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` + `sc.exe` `CREATE_NO_WINDOW` + CLI için `AttachConsole`, borulu `mcp` stdio korunur), **altta yüzen kopyalanabilir obsidian toast bildirimi** (`Kopyala` → pano + `4s` bilgi / `10s` hata otomatik kapanma) ve sıfır sol `|` kenar vurgusu:

- **Genel Bakış (`tab_0_genel.png`):**
  - **Retina heykelsi ikiz fan (`1020×450`, `1.5×`):** Yüzen seramik gövdeler, derin eloksallı titanyum-arduvaz hazne (`#383C46→#606673`), `25 FPS` dönen 7 saten-inci airfoil bıçak ve döküm gölgeleri, torna halkalı kubbe göbek + koyu titanyum merkez kapak, her iki yanda milimetrik takometre yayları, `%` duty koridorları ve duyarlı ölçekli `34px` `CPU` / `GPU` `°C · 12.5px RPM` blokları.
  - **Tıkla-değiştir sağ 2×2 editoryal kart kümesi:** Buzlu cam **`Soğutma Modu`** kartı (tıklandığında 5 modu döner, `↗` ile `Fan Eğrileri`'ne gider; `Özel` modda **`Cooler Boost` otomatik açılır**, `≥92°C` termal korumada çıkış engellenmez), **`Pil Limiti`** (`%80`/`%100`), aç/kapa anahtarsız tıkla-kademeli **`Klavye Işığı`** (`0→1→2→3→0`, `Kapalı`/`Düşük`/`Orta`/`Yüksek` rozeti + 3 kademe çubuğu), **`Düşük Gecikme`** ve **`Kamera`**.
  - **Alt `#0D0E10` Deep Obsidian kontrol paneli:** Solda `1 dk / 5 dk / 15 dk / 1 sa` pencereli **2× eşleşen en-boy oranlı (`1240×280`) kesintisiz `Sıcaklık Geçmişi`** (yumuşak alt parlama fade, dinamik kaçınmalı `85°C` çizgisi, `Eğriler ↗`), sağda tekrarsız **2×2 canlı araç ızgarası**: **`Cooler Boost`** anahtarı, **`Termal Sağlık`** skoru (`/100` + kısa özet + `↗`), **`Pil & Güç`** (`%SOC`, `W`, `AC/Pil`, `Sağlık`, `↗`) ve **`Fan Kontrolü`** (`Oto / Sessiz / Eğri`, `#DCEB42` aktif nokta).
- **Fan Eğrileri (`tab_1_egriler.png`):** 7 noktalı CPU & GPU eğri stüdyosu (`HW PT 7: 85°C → %80`), canlı işletim noktası bağlayıcısı, `Artan` / `°C Kilidi`, `EC'ye Uygula` ve özel profil yönetimi.
- **Donanım (`tab_2_donanim.png`):** `Pil` (`%60/%80/%100` sınırı ve canlı telemetri), `Ekran ve Giriş` (WMI `VT_I4` `Timeout` düzeltmesiyle `0x80041005` hatasız çalışan parlaklık), `Donanım Anahtarları` (`Düşük Gecikme`, `Win ↔ Fn`, `Kamera`, `Panel OverDrive`) ve `Sistem` (`OSD Önizle`, `Fan Animasyonu`, başlangıç tercihleri).
- **Telemetri & AI (`tab_3_ai.png`):** `\\.\pipe\BravoCtlRpc_v1` IPC durumu, **`AI Yazma İzni`**, 1 tıkla `Geri Al`, **`JSON Kopyala`** / **`Antigravity'ye Ekle`**, `30 sn / 2 dk / 5 dk / 15 dk` JSONL oturum kaydı, `SAĞLIK` skoru, `BULGULAR` ve dengeli 2 satırlı `MCP & Denetim` günlüğü.
- **Tanılama (`tab_4_tani.png`):** `EC FW`, tekilleştirilmiş `WINIO · MSI Yolu`, `0xF2`/`0xF4`, `EC Doğrulandı`; solda kırpmasız **`>=10.5px` 16×16 (256 bayt)** EC RAM dökümü (`#B5C452` `Pil`, kırmızı çerçeveli `Yasak G2`), sağda `Canlı Register Özeti` (`Kamera/OD`, `WmiAcpi MOF`) ve `İşlem Günlüğü`.
- **Büyütülmüş Akıcı Ayrık Buzlu Cam OSD (`osd_scenario.png` `640×124`, `osd_cooler_boost.png` `336×94`, `osd_info` `424×94`):** Her biri `14px`/`12px` tamamen saydam (`alpha=0`) boşluklarla ayrılmış bağımsız buzlu cam karolar (`5` senaryo karosu + `3.5px` aktif yükselme + `#DCEB42` nokta; `2` `Cooler Boost` karosu + mercan kar tanesi & `• Açık`/`• Kapalı`; `2` bilgi karosu), **anlık OSD tetikleme** (`refresh_telemetry` öncesi), **glyph run alfa önbelleği** (animasyonda sıfır GDI çağrısı), **sabit kare RGBA önbelleği + `60 Hz` deadline pacing** ve sabit noktalı BGRA premultiply, `edge_max=(0,0,0,0)`.

---

## Genel Kısayollar & Fiziksel Tuşlar

| Kısayol / Tuş | İşlev |
| --- | --- |
| `Fn + F7` *(donanım `MSI_Event` `29`)* | Senaryo Döngüsü + Dumanlı Cam OSD |
| `Fn + Cooler Boost` *(`MSI_Event` `4`)* | Donanım durumunu gözlemleyip Boost OSD göster (çift-toggle yok) |
| `Ctrl + Alt + F8` | Cooler Boost Aç / Kapat + Boost OSD |
| `Ctrl + Alt + F7` | Sonraki Senaryoya Geç + OSD |

---

## Dragon Center'dan Bağımsız Geçiş (Yalnızca 2 İmzalı Dosya: `37.1 KB`)

`BravoCtl`, sürücüleri `.exe` içine gömmez (Defender false-positive önlemek için). Orijinal imzalı 2 dosya SHA-256 doğrulamalı olarak `bravo-ctl\driver\` altında hazır tutulur ([MANIFEST.json](driver/MANIFEST.json)):

- `KernCoreLib64.Sys` (`21,368 B`, Microsoft WHCP Valid) → `C:\ProgramData\BravoCtl\driver\KernCoreLib64.Sys` (`WINIO`, `Start = Auto`)
- `msiapcfg.dll` (`16,624 B`, MSI Valid) → `C:\Windows\SysWOW64\msiapcfg.dll` (`WmiAcpi\MofImagePath` korunur)

```powershell
# Önizleme (salt-okunur)
.\dist\bravo-ctl.exe driver-status
.\dist\bravo-ctl.exe --dry-run driver-install
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\migrate-from-dragon-center.ps1 -DryRun

# Tam geçiş ve MSI bloat temizliği (UAC gerekir; Microsoft MSI Development Tools korunur)
Start-Process powershell -Verb RunAs -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PWD\scripts\migrate-from-dragon-center.ps1`""
```

---

## Derleme ve Çalıştırma

### Gereksinimler
- Rust toolchain (`x86_64-pc-windows-msvc`)
- Visual Studio Build Tools (`vcvars64.bat`, MSVC `link.exe` ve Windows SDK)

### Derleme
`scripts\cargo-msvc.ps1`, Git `link.exe` çakışmasını önlemek için MSVC ortamını otomatik yükler ve çıktı dizinini `D:\CargoTarget\bravo-ctl` olarak ayarlar.

```powershell
# Birim testleri (78/78, 0 uyarı)
.\scripts\cargo-msvc.ps1 test

# Optimize edilmiş konsolsuz release derlemesi (PE Subsystem = 2 / GUI)
.\scripts\cargo-msvc.ps1 build --release
Copy-Item -Force D:\CargoTarget\bravo-ctl\release\bravo-ctl.exe .\dist\bravo-ctl.exe

# Sistem geneli kurulum (C:\Program Files\BravoCtl), çoklu oturum (\BravoCtl, Parallel + HighestAvailable) başlangıç görevi ve tepsi sabitleme
Start-Process powershell -Verb RunAs -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PWD\scripts\install-autostart.ps1`""

# Sistem geneli kurulumu ve \BravoCtl görevini kaldırma
Start-Process powershell -Verb RunAs -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PWD\scripts\install-autostart.ps1`" -Uninstall"
```

### GUI Başlatma
```powershell
# Canlı mod (terminal penceresi açılmaz)
.\dist\bravo-ctl.exe

# Sistem tepsisinde sessiz başlatma
.\dist\bravo-ctl.exe --minimized
```

---

## CLI Referansı

```powershell
bravo-ctl [--dry-run] [--json] <KOMUT>
```

| Komut | Örnek | Açıklama |
| --- | --- | --- |
| `status` | `bravo-ctl --dry-run status` | Tüm telemetri, 7 noktalı eğriler, pil ve anahtar durumları |
| `dump` | `bravo-ctl --dry-run dump` | 256 bayt EC RAM hex + ASCII dökümü |
| `scenario` | `bravo-ctl scenario balanced` | `extreme`, `balanced`, `silent`, `super-battery`, `user` |
| `fan-mode` | `bravo-ctl fan-mode advanced` | `auto`, `silent`, `advanced`, `cooler-boost` |
| `cooler-boost` | `bravo-ctl cooler-boost on` | `on`, `off` |
| `battery-limit` | `bravo-ctl battery-limit 80` | `50`–`100` arası şarj sınırı |
| `low-latency` | `bravo-ctl low-latency on` | `on`, `off` (AC üzerinde CPU Idle kapatır) |
| `kb-backlight` | `bravo-ctl kb-backlight 2` | Klavye arka ışığı (`0`–`3`) |
| `win-fn` | `bravo-ctl win-fn off` | `on`, `off` |
| `webcam` | `bravo-ctl webcam off` | `on`, `off` |
| `touchpad` | `bravo-ctl touchpad` | `Fn+F3` touchpad aç/kapat geçişi |
| `brightness` | `bravo-ctl brightness 75` | Ekran parlaklığı (`0`–`100`) |
| `profile` | `bravo-ctl profile <ad-veya-id>` | Kayıtlı özel fan profilini uygula |
| `driver-status` | `bravo-ctl driver-status --json` | `WINIO`, `msiapcfg.dll` MOF ve kalan MSI bloat servisleri |
| `driver-install` | `bravo-ctl --dry-run driver-install` | SHA-256 doğrulamalı bağımsız `WINIO` (`Start=Auto`) kurulumu |
| `driver-uninstall` | `bravo-ctl --dry-run driver-uninstall` | Bağımsız `WINIO` servisini kaldır (`msiapcfg.dll` korunur) |
| `mcp` | `bravo-ctl mcp` | Yerel JSON-RPC 2.0 MCP stdio sunucusu (**17 araç, 3 kaynak**) |
| `mcp-install` | `bravo-ctl mcp-install` | `mcp_config.json` yedeğini (`.bak`) alıp `bravo-ctl` MCP kaydını ekler |
| `watch` | `bravo-ctl --dry-run watch --duration 10 --json` | Süreli canlı telemetri toplayıp analiz raporu üretir |
| `analyze` | `bravo-ctl --dry-run analyze --json` | Halka bellek veya JSONL oturumunu analiz eder |
| `osd-preview` | `bravo-ctl osd-preview --kind scenario` | Dumanlı cam OSD katmanını (`scenario`/`cooler_boost`/`info`) önizler |
| `--screenshot-dir` | `bravo-ctl --dry-run --screenshot-dir .\qa-shots` | 5 sekme + 2 OSD PNG çıktısı alıp çıkar |

---

## Proje Yapısı

```text
bravo-ctl/
├── assets/
│   ├── fonts/                # Gömülü IBM Plex Sans (4) + JetBrains Mono (3) TTF
│   └── icon.ico, icon_64.png, tray_32.rgba
├── dist/bravo-ctl.exe        # Optimize edilmiş konsolsuz tek ikili (17.10 MB)
├── driver/                   # KernCoreLib64.Sys + msiapcfg.dll + MANIFEST.json
├── qa-shots/                 # tab_0..4 PNG + osd_scenario.png + osd_cooler_boost.png
├── scripts/
│   ├── cargo-msvc.ps1        # VS MSVC ortamı + D:\CargoTarget\bravo-ctl sarmalayıcı
│   ├── gen_icon.py           # 7 kanatlı türbin ikonu üretici
│   ├── install-autostart.ps1 # Program Files dağıtımı + \BravoCtl Görev Zamanlayıcı & tepsi sabitleme
│   └── migrate-from-dragon-center.ps1 # Güvenli Dragon Center bloat temizlik ve geçiş betiği
├── src/
│   ├── ec/                   # registers.rs, safety.rs, winio.rs, wmi.rs, mod.rs
│   ├── analytics.rs          # Deterministik termal, OLS eğim, fan salınımı & güç analizi
│   ├── cli.rs                # clap CLI alt komutları
│   ├── controller.rs         # EC / WMI / profil / Low-Latency orkestrasyonu
│   ├── driver.rs             # Pure-Rust SHA-256 + bağımsız WINIO / msiapcfg.dll (CREATE_NO_WINDOW)
│   ├── fan_art.rs            # Heykelsi saten-porselen ikiz fan (25 FPS) + kesintisiz sis + grafik
│   ├── ipc.rs                # Yerel Named Pipe RPC köprüsü (\\.\pipe\BravoCtlRpc_v1)
│   ├── main.rs               # GUI subsystem + AttachConsole CLI + tek-örnek mutex + screenshot
│   ├── mcp.rs                # 17 araç + 3 kaynaklı MCP JSON-RPC 2.0 stdio sunucusu
│   ├── model.rs              # Ortak veri ve analiz/kayıt/geri alma tipleri
│   ├── osd_vfx.rs            # Ayrık buzlu cam OSD motoru + glyph önbelleği (640×124 / 336×94 / 424×94)
│   ├── osd_win.rs            # Odak çalmayan Win32 layered overlay + 60 Hz pacing & RGBA önbelleği
│   ├── profiles.rs           # %APPDATA%\BravoCtl\config.json deposu
│   ├── system_win.rs         # powrprof, parlaklık, hotkey, MSI_Event WMI, pano, mcp-install
│   ├── telemetry_store.rs    # 3600 örnekli halka bellek, JSONL oturum kaydedici & geri alma
│   ├── tray.rs               # Sistem tepsisi ikonu & menü
│   └── ui_bridge.rs          # Slint ↔ Rust bağlayıcı, sürücü durumu, IPC, OSD & animasyon
└── ui/                       # theme, icons, bento_controls, curve_scope, overview_view, curves_view, hardware_view, ai_view, diagnostics_view, app.slint
```

## Lisans

MIT
