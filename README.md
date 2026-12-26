<div align="center">

<img src="assets/icon_64.png" width="64" height="64" alt="BravoCtl Icon" />

# BravoCtl

**MSI Bravo 17 A4DDR (`MS-17FK`) için Hafif, Yerel `Rust + Slint` Fan Eğrisi, EC Donanım Kontrol, HUD OSD ve MCP Sunucusu**

*Lightweight native Rust + Slint fan curve studio, Embedded Controller (EC) hardware manager, concentric smoked-glass HUD OSD, and 17-tool MCP server replacing MSI Dragon Center.*

[![CI](https://github.com/furkan-izgi/bravo-ctl/actions/workflows/ci.yml/badge.svg)](https://github.com/furkan-izgi/bravo-ctl/actions/workflows/ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/furkan-izgi/bravo-ctl?label=Setup%20%26%20Release&color=111214)](https://github.com/furkan-izgi/bravo-ctl/releases/latest)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20x64-0078D4)](https://github.com/furkan-izgi/bravo-ctl/releases/latest)
[![EC Firmware](https://img.shields.io/badge/EC-17FKEMS1%20(MS--17FK%20G1)-3A7B5E)](https://github.com/furkan-izgi/bravo-ctl#uyumluluk-ve-4-katmanl%C4%B1-ec-g%C3%BCvenlik-mimarisi)
[![License: MIT](https://img.shields.io/badge/License-MIT-ECEBE6?labelColor=141518)](LICENSE)

### [**⬇ Windows Kurulum Sihirbazını İndir (`BravoCtl-Setup-x64.exe`)**](https://github.com/furkan-izgi/bravo-ctl/releases/latest)
<sub>Türkçe & İngilizce Inno Setup 6 kurucusu · Bağımsız WHQL <code>WINIO</code> + <code>WmiAcpi</code> sürücü yapılandırması · Sistem tepsisinde otomatik başlatma · Taşınabilir <code>.zip</code> seçeneği</sub>

</div>

---

## Genel Bakış

**BravoCtl**, MSI Bravo 17 A4DDR (`MS-17FK`, Ryzen 7 4800H + Radeon RX 5500M, EC `17FKEMS1.*`) dizüstü bilgisayarlarda **1.08 GB** büyüklüğündeki 6 süreçli **MSI Dragon Center** yığınını tek bir **~17 MB** yerel Windows GUI ikilisiyle değiştirmek için sıfırdan geliştirilmiştir.

WebView2, Electron, arka plan telemetri servisi, OpenGL/GPU sürücü yükü veya açılışta beliren konsol penceresi yoktur. Saf CPU yazılım rasterleştiricisi (`Slint renderer-software`), gömülü **`IBM Plex Sans` + `JetBrains Mono`** tabular tipografisi, **Editorial Pearl (`#F3F2EE`) + Deep Obsidian (`#0D0E10`)** tasarım dili ve odak çalmayan **eşmerkezli dumanlı-obsidyen Win32 HUD OSD** katmanlarıyla çalışır.

![BravoCtl Genel Bakış](docs/screenshots/tab_0_genel.png)

---

## Ayrık Minimalist HUD OSD Katmanları

Fiziksel **`Fn+F7`**, **`Fn+Cooler Boost`**, genel kısayollar veya sistem tepsisi üzerinden yapılan mod geçişleri; tam ekran oyunların veya aktif pencerelerin odağını çalmayan (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`), tamamen **ayrık (dış kutusuz, araları saf saydam)** ve tek bakışta aktif modu gösteren minimalist mat karolarla ekranda belirir:

| 5 Ayrık Mod Karosu (`Fn+F7` — Aktif Mod Warm Pearl Kontrastı) |
| :---: |
| ![Senaryo OSD](docs/screenshots/osd_scenario.png) |

| Cooler Boost (`Açık`) | Cooler Boost (`Kapalı`) | Donanım Bildirimi |
| :---: | :---: | :---: |
| ![Cooler Boost Açık OSD](docs/screenshots/osd_cooler_boost.png) | ![Cooler Boost Kapalı OSD](docs/screenshots/osd_cooler_boost_off.png) | ![Bilgi OSD](docs/screenshots/osd_info.png) |

- **Sıfır Kalabalık, Anlık Algı:** Gereksiz telemetri metinleri, ilerleme çubukları veya dış çerçeve kutuları yoktur; pasif modlar sakin koyu mat (`#131519`), aktif mod ise yüksek kontrastlı **Warm Pearl (`#F5F4F0`)** yüzeye geçerek göz ucuyla anında okunur.
- **Akıcı Yay Geçişi & `%0 CPU` Bekleme:** `Fn+F7` basışlarında aktif mod kritik sönümlü yay denklemiyle (`60 Hz`) pürüzsüzce kayar, `3×` süper-örneklemeli glif alfa önbelleğiyle sıfır GDI titremesi üretir ve yerleştikten sonra `%0 CPU` tüketir.
- **`Özel` Mod Otomatik Cooler Boost:** `Özel` senaryosuna geçildiğinde maksimum soğutma tavanı için Cooler Boost otomatik olarak devreye girer.

---

## MSI Dragon Center ile Kaynak Karşılaştırması

| Metrik | MSI Dragon Center (6 Süreç, Arayüz Kapalı) | `BravoCtl` (Pencere Açık) | `BravoCtl` (Sistem Tepsisi `--minimized`) |
| --- | ---: | ---: | ---: |
| Disk / Kurulum Boyutu | `1,082.63 MB` | **`~17.1 MB`** *(7 gömülü TTF font dahil)* | **`~17.1 MB`** |
| Private RAM Tüketimi | `312.28 MB` | **`~25.5 MB`** *(~12× daha düşük)* | **`~19.8 MB`** *(~15.8× daha düşük)* |
| Gizli Tepsi CPU Tüketimi | Sürekli arka plan WMI/HTTP yoklaması | `1 Hz` hafif EC okuması | **`~%0.0 CPU`** *(grafik ve fan çizimi uyutulur)* |
| PE Alt Sistemi | Çoklu servis + UWP kabuğu | `WINDOWS_GUI` *(konsol penceresi yok)* | `WINDOWS_GUI` + CLI `AttachConsole` |

---

## Ekran Görüntüleri ve Modüller

### 1. Fan Eğrileri Stüdyosu (`Fan Eğrileri`)
7 noktalı bağımsız CPU ve GPU fan eğrisi düzenleyicisi, gerçek zamanlı sıcaklık/devir çalışma noktası, `[prev+1, next-1]` monotonik sürükleme kilidi, klavye ok tuşlarıyla ince ayar (`FocusScope`), `P7` termal tavan göstergesi ve sınırsız özel profil kaydı (`Kaydet` + anında EC uygulama).

![Fan Eğrileri](docs/screenshots/tab_1_egriler.png)

### 2. Pil, Ekran ve Sistem Denetimi (`Donanım`)
`%50–%100` pil şarj tavanı (`%60` / `%80` / `%100` hızlı önayarlar + özel sınır hafızası, canlı `mV`, `mA`, `W`, pil sağlığı ve sıcaklık), bırakıldığında uygulanan (commit-on-release) WMI ekran parlaklığı, 4 kademeli klavye arka ışığı, `Düşük Gecikme` (AC'de CPU C-State/Idle kontrolü), `Win ↔ Fn` tuş takası, donanımsal kamera kilidi (`0x2E` bit 1), `Panel OverDrive` ve çok oturumlu başlangıç yönetimi.

![Donanım](docs/screenshots/tab_2_donanim.png)

### 3. Telemetri, Termal Analiz ve Yerel AI / MCP Köprüsü (`Telemetri & AI`)
3600 örnekli (`1 saat`) zaman damgalı halka bellek, `30 sn / 2 dk / 5 dk / 15 dk` JSONL oturum kaydedicisi, deterministik OLS ısınma eğimi + fan salınımı (hunting) + termal sağlık skoru (`/100`) motoru ve **17 araç + 3 kaynaklı JSON-RPC 2.0 MCP sunucusu** (tek tıkla geri alma ve yazma izni anahtarıyla).

![Telemetri ve AI](docs/screenshots/tab_3_ai.png)

### 4. Canlı EC RAM Matrisi ve Yazma Denetimi (`Tanılama`)
`0x00..0xFF` (256 bayt) renk kodlu canlı EC RAM dökümü, üzerine gelindiğinde veya tıklandığında adresi açıklayan etkileşimli **EC Yazmaç Çözümleyici**, tek tıkla EC dökümü / işlem günlüğü panoya kopyalama ve yükseltilmemiş oturumlarda UAC kurtarma aksiyonu.

![Tanılama](docs/screenshots/tab_4_tani.png)

---

## Kurulum

### Seçenek 1 — Önerilen: Windows Kurulum Sihirbazı (`Setup.exe`)

1. [**Releases**](https://github.com/furkan-izgi/bravo-ctl/releases/latest) sayfasından en güncel **`BravoCtl-Setup-vX.Y.Z-x64.exe`** dosyasını indirin.
2. Kurulum sihirbazını çalıştırın (Türkçe ve İngilizce dil desteklidir):
   - Uygulamayı `C:\Program Files\BravoCtl` dizinine kurar.
   - Seçiliyse bağımsız **`WINIO`** (`KernCoreLib64.Sys`) EC sürücüsünü ve **`WmiAcpi`** (`msiapcfg.dll`) donanım tuşu desteğini Dragon Center gerektirmeden yapılandırır.
   - Seçiliyse Windows açılışında tüm yerel oturumlarda sistem tepsisinde sessiz başlayan (`\BravoCtl`, `HighestAvailable`, `Parallel`, `StopOnIdleEnd=false`) Görev Zamanlayıcı kaydını oluşturur.

### Seçenek 2 — Taşınabilir Paket (`Portable.zip`)

1. [**Releases**](https://github.com/furkan-izgi/bravo-ctl/releases/latest) sayfasından **`BravoCtl-Portable-vX.Y.Z-x64.zip`** arşivini indirip bir klasöre çıkarın.
2. İlk kullanımda bağımsız EC sürücüsünü yönetici PowerShell üzerinden bir kez yükleyin:
   ```powershell
   .\bravo-ctl.exe driver-install
   ```
3. İsteğe bağlı olarak sistem geneli başlangıç görevini kurmak için:
   ```powershell
   Start-Process powershell -Verb RunAs -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PWD\scripts\install-autostart.ps1`""
   ```

> **Dragon Center'dan Geçiş:** Sisteminizde MSI Dragon Center / MSI NBFoundation kuruluysa, yalnızca imzalı 2 sürücü dosyasını (`37.1 KB`) koruyup MSI arka plan şişkinliğini güvenle temizlemek için `scripts\migrate-from-dragon-center.ps1` betiğini (`-DryRun` ile önizleyerek) kullanabilirsiniz.

---

## Uyumluluk ve 4 Katmanlı EC Güvenlik Mimarisi

- **Doğrulanan Donanım:** MSI Bravo 17 A4DDR (`MS-17FK`, BIOS `E17FKAMS.*`, EC Firmware `17FKEMS1.*`, MSI `G1` EC haritası).
- **Hibrit Donanım Erişimi:**
  - **Birincil (`WINIO` MMIO):** Microsoft WHCP imzalı `KernCoreLib64.Sys` (`21,368 B`, SHA-256 `a3c71d0d687f41ebf3970e7e799cd8c4784557ac50d9728b62f4273f9627cffc`) üzerinden `0xFC000800..0xFC0008FF` 256 bayt EC RAM erişimi.
  - **Donanım Tuşları (`WmiAcpi` MOF):** MSI imzalı `msiapcfg.dll` (`16,624 B`, SHA-256 `d02e23490f28d7636b13d8b2a8a830c00afdc2ba8747cece9ad9a6dd95fe301f`) üzerinden `MSI_Event` (`Fn+F7`, `Fn+Cooler Boost`) dinleyicisi.
  - **Otomatik Yedek (`WMI v1`):** `WINIO` erişilemediğinde `root\WMI` (`MSI_CPU`, `MSI_VGA`, `MSI_System`) üzerinden güvenli geri dönüş.
- **Sert Güvenlik Korumaları (`src/ec/safety.rs`):**
  1. **Firmware İmza Kilidi:** `0xA0..0xAB` aralığında `17FKEMS1` imzası doğrulanmazsa hiçbir fiziksel EC yazmasına izin verilmez (farklı laptop modellerinde yanlış yazmayı sıfırlar).
  2. **G2 Yasaklı Adres Kilidi:** G2 sınıfı (`0xD2`, `0xD4`, `0xD7`) yazmaçlar donanımsal olarak engellenir.
  3. **Sıkı Beyaz Liste (Allowlist) ve Geri Okuma Doğrulaması:** Yalnızca doğrulanmış kontrol ve fan eğrisi adreslerine yazılır; her yazım işlem günlüğüne (`AuditEntry`) kaydedilir.
  4. **Termal Tavan Koruması & Çoklu Oturum İzolasyonu:** CPU `≥ 92°C` veya GPU `≥ 86°C` iken soğutma düşürücü işlemler reddedilir; hızlı kullanıcı değiştirmede (`Fast User Switching`) yalnızca aktif konsol oturumu (`WTSGetActiveConsoleSessionId`) EC/WMI sorgusu yürütür.

---

## Klavye Kısayolları ve Fiziksel Tuşlar

| Kısayol / Fiziksel Tuş | Kapsam | İşlev |
| --- | --- | --- |
| `Fn + F7` | Donanım (`MSI_Event`) | Senaryo döngüsü (`Sessiz → Dengeli → Performans → Özel → Süper Pil`) + HUD OSD |
| `Fn + Cooler Boost` | Donanım (`MSI_Event`) | Donanım Cooler Boost durumunu yakalayıp çift-tetiklemesiz HUD OSD gösterimi |
| `Ctrl + Alt + F7` | Genel (Windows) | Sonraki soğutma senaryosuna geç + HUD OSD |
| `Ctrl + Alt + F8` | Genel (Windows) | Cooler Boost Aç / Kapat + HUD OSD |
| `Ctrl + 1..5` | Uygulama İçi | Sekmeler arasında anında geçiş (`Genel Bakış` .. `Tanılama`) |
| `Ctrl + R` / `F5` | Uygulama İçi | Anlık EC telemetri, sürücü ve termal analiz yenilemesi |
| `Ok Tuşları` / `Shift + Ok` | Fan Eğrisi Grafiği | Seçili eğri noktasını `±%1` / `±%5` (kilitsizse `±1°C` / `±5°C`) hassas kaydırma |
| `Esc` | Uygulama İçi | Aktif onay adımlarını, seçim odaklarını veya açık bildirimi kapat |

---

## CLI ve MCP Sunucusu Referansı

`BravoCtl`, GUI ikilisi içinde tam özellikli bir komut satırı arayüzü ve **Model Context Protocol (MCP)** JSON-RPC 2.0 stdio sunucusu barındırır (`--dry-run` ve `--json` destekli):

```powershell
bravo-ctl [--dry-run] [--json] <KOMUT>
```

| Komut | Örnek Kullanım | Açıklama |
| --- | --- | --- |
| `status` | `bravo-ctl status --json` | Canlı CPU/GPU sıcaklıkları, RPM, 7 noktalı eğriler, pil ve anahtar durumları |
| `dump` | `bravo-ctl dump` | 256 bayt (`0x00..0xFF`) EC RAM hex + ASCII matrisi |
| `scenario` | `bravo-ctl scenario balanced` | `extreme`, `balanced`, `silent`, `super-battery`, `user` |
| `fan-mode` | `bravo-ctl fan-mode advanced` | `auto`, `silent`, `advanced`, `cooler-boost` |
| `cooler-boost` | `bravo-ctl cooler-boost on` | Cooler Boost aç / kapat (`on` / `off`) |
| `battery-limit` | `bravo-ctl battery-limit 80` | Pil şarj tavanını `%50–%100` arasında ayarla |
| `low-latency` | `bravo-ctl low-latency on` | AC gücünde CPU Idle / C-State düşük gecikme kipi (`on` / `off`) |
| `kb-backlight` | `bravo-ctl kb-backlight 2` | Klavye arka ışık seviyesi (`0`–`3`) |
| `win-fn` | `bravo-ctl win-fn on` | Sol `Windows` ve `Fn` tuşlarını takasla (`on` / `off`) |
| `webcam` | `bravo-ctl webcam off` | Dahili kamerayı EC üzerinden aç / kilitle (`on` / `off`) |
| `touchpad` | `bravo-ctl touchpad` | Dokunmatik yüzeyi aç / kapat |
| `brightness` | `bravo-ctl brightness 75` | WMI üzerinden ekran parlaklığı (`0`–`100`) |
| `profile` | `bravo-ctl profile sessiz-gece` | Kayıtlı özel fan profilini ad veya kimlikle uygula |
| `watch` | `bravo-ctl watch --duration 30 --json` | Belirtilen süre boyunca örnek toplayıp termal analiz raporu üret |
| `analyze` | `bravo-ctl analyze --json` | Aktif halka belleği veya kayıtlı JSONL oturumunu analiz et |
| `driver-status` | `bravo-ctl driver-status --json` | `WINIO`, `WmiAcpi` MOF ve MSI servis durumlarını denetle |
| `driver-install` | `bravo-ctl driver-install` | SHA-256 doğrulamalı bağımsız `WINIO` + `msiapcfg.dll` kurulumu |
| `mcp` | `bravo-ctl mcp` | `TokenUser` SID korumalı Named Pipe üzerinden 17 araçlı MCP stdio sunucusu |
| `mcp-install` | `bravo-ctl mcp-install` | Yerel MCP istemci yapılandırmasına otomatik kayıt (`.bak` yedekli) |
| `osd-preview` | `bravo-ctl osd-preview --kind scenario` | HUD OSD katmanını (`scenario`, `cooler_boost`, `info`) canlı önizle |

---

## Kaynaktan Derleme ve Kurulum Paketi Üretimi

### Gereksinimler
- **Rust** (`stable`, `x86_64-pc-windows-msvc`)
- **Visual Studio 2022 Build Tools** (Desktop development with C++ + Windows 10/11 SDK)
- *(İsteğe bağlı — `Setup.exe` derlemek için)* **Inno Setup 6** (`ISCC.exe`)

### Test ve Derleme

```powershell
# Tüm birim testlerini çalıştır (96 test)
cargo test --locked

# Optimize edilmiş konsolsuz Release ikilisini derle (target\release\bravo-ctl.exe)
cargo build --release --locked

# Inno Setup 6 ile kurulum sihirbazını üret (installer\Output\BravoCtl-Setup-v0.1.0-x64.exe)
& "C:\Program Files (x86)\Inno Setup 6\ISCC.exe" /DMyAppVersion=0.1.0 "/DBinaryPath=..\target\release\bravo-ctl.exe" installer\BravoCtl.iss
```

> Not: Sisteminizde Git'in `link.exe` aracı `PATH` üzerinde MSVC `link.exe` önüne geçiyorsa `.\scripts\cargo-msvc.ps1 build --release` sarmalayıcısını kullanabilirsiniz (`vswhere.exe` ile MSVC ortamını otomatik algılar).

---

## Proje Yapısı

```text
bravo-ctl/
├── .github/workflows/        # GitHub Actions CI (test + derleme + ISCC doğrulama) ve otomatik Release
├── assets/                   # Uygulama ikonları ve gömülü IBM Plex Sans + JetBrains Mono TTF fontları
├── docs/screenshots/         # 5 sekme ve 4 HUD OSD ekran görüntüsü
├── driver/                   # SHA-256 doğrulamalı imzalı KernCoreLib64.Sys, msiapcfg.dll ve MANIFEST.json
├── installer/BravoCtl.iss    # Türkçe + İngilizce Inno Setup 6 kurulum sihirbazı betiği
├── scripts/                  # MSVC sarmalayıcı, çoklu oturum başlangıç kurulumu ve Dragon Center geçiş betiği
├── src/
│   ├── ec/                   # MS-17FK G1 yazmaç haritası, 4 katmanlı güvenlik, WINIO MMIO ve WMI arka uçları
│   ├── analytics.rs          # OLS sıcaklık eğimi, fan salınımı ve termal sağlık skoru motoru
│   ├── cli.rs                # clap tabanlı komut satırı arayüzü
│   ├── controller.rs         # Fan eğrisi, senaryo, pil sınırı ve düşük gecikme orkestrasyonu
│   ├── driver.rs             # Saf Rust SHA-256 doğrulamalı bağımsız sürücü yöneticisi
│   ├── fan_art.rs            # Retina 7 kanatlı çift fan animatörü ve zaman damgalı spline grafik çizici
│   ├── ipc.rs                # TokenUser SID DACL korumalı yerel Named Pipe RPC sunucusu/istemcisi
│   ├── main.rs               # Tek-örnek senkronizasyonu, GUI/CLI yaşam döngüsü ve ekran görüntüsü otomasyonu
│   ├── mcp.rs                # 17 araç + 3 kaynaklı JSON-RPC 2.0 MCP sunucusu
│   ├── osd_vfx.rs            # Eşmerkezli dumanlı-obsidyen SDF + 3× glif önbellekli HUD OSD rasterleştiricisi
│   ├── osd_win.rs            # Odak çalmayan Win32 layered pencere ve 60 Hz kritik sönümlü yay döngüsü
│   ├── profiles.rs           # %APPDATA%\BravoCtl\config.json profil ve tercih deposu
│   ├── system_win.rs         # Güç planı, WMI parlaklık, MSI_Event, kısayol, DWM başlık ve pano entegrasyonu
│   ├── telemetry_store.rs    # 3600 örnekli halka bellek, JSONL oturum kaydı ve AI değişiklik geri alma deposu
│   ├── tray.rs               # Durum işaretli (CheckMenuItem) sistem tepsisi menüsü
│   └── ui_bridge.rs          # Slint ↔ Rust reaktif veri bağlayıcısı
└── ui/                       # Editorial Pearl & Deep Obsidian Slint bileşenleri (app, overview, curves, hardware, ai, diagnostics)
```

---

## Lisans

Bu proje [MIT Lisansı](LICENSE) altında lisanslanmıştır — Copyright © 2026 [Furkan İzgi](https://github.com/furkan-izgi).
