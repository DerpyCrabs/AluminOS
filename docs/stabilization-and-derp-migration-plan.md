# Технический аудит AluminOS и план для ИИ: стабилизация ОС + миграция UI/браузера на DerpEcosystem и DerpBird

> **Срез аудита:**
> - `AluminOS`: `218e5e56`
> - `DerpEcosystem` (`~/Projects/DerpEcosystem`): `7d87718`
> - `DerpBird` (`~/Projects/DerpBird`): Ladybird fork `032f4b1c8cc` (upstream `cd2bb5e5e1f`)

---

## 0. Неприкосновенные архитектурные инварианты (Contract for AI)

Любой ИИ-агент, выполняющий этот план, обязан жёстко соблюдать следующие ограничения:

1. **Единое адресное пространство, без разделения на процессы.** Ядро, драйверы, сервисы, композитор, Mesa/Vulkan, Skia, mlibc, Ladybird/DerpBird и DerpEcosystem UI работают в одном адресном пространстве (`Ring 0` / `EL1`). Никаких `fork`/`exec`, Unix-сокетов, `SCM_RIGHTS`, sidecar-демонов и межпроцессного IPC.
2. **Никакой Linux-совместимости.** Не портировать Smithay, Wayland, X11/XWayland, DRM/KMS/libseat/udev, D-Bus (`zbus`), PipeWire, systemd, polkit, `xdg-desktop-portal`, Qt или `freedesktop-desktop-entry`. Единственный слой POSIX-подобной совместимости — минимальный in-process `personality/libc` (mlibc) для C++-движка (Ladybird/Skia/Mesa/SDL).
3. **Никакого пакетного менеджера и установки программ.** Все встроенные приложения, shell и браузер компилируются в единый образ; динамический загрузчик пользовательских бинарей не добавляется.
4. **Строго один бинарник на платформу (`x86_64` и `aarch64`).** Никаких новых Cargo-фич под отдельные функции, драйверы, UI-режимы или тесты. Выбор доступного GPU/аудио/сети и выбор приложения/диагностики — исключительно runtime-операция. Различия между `x86_64` и `aarch64` допустимы только в `arch/` и `board/`.
5. **Единый JS-движок и прямой обмен владением.** Никаких дополнительных JS-рантаймов (QuickJS/V8/Bun в госте). Весь EffectWeb UI (`DerpEcosystem` + `DerpBird`) исполняется во встроенном Ladybird (`LibJS`), а общение с нативным Rust-ядром идёт через прямые in-process вызовы без сокетов и промежуточной сериализации между Rust-подсистемами.
6. **Обязательная кросс-архитектурная верификация и роли машин.**
   - **Spark 3 (`spark-3`)** используется для основной разработки (сборки, юнит-тесты, быстрые итерации) и всех `aarch64` / ARM-проверок.
   - **Khadas Mind (`mind`)** используется для `x86_64` и проверок на реальном железе (физические GPU Intel/NVIDIA, HDA/аудио, NVMe, USB, bare metal / VFIO).
   - Каждая фаза принимается только после сборки и сквозной проверки **одной и той же ревизии** через `scripts/remote.sh` на **Khadas Mind (`mind`, `x86_64`)** и **Spark 3 (`spark-3`, `aarch64`)**, с зелёным `scripts/arch-check.py`, проверенным `outcome.json`, `serial-events.jsonl` и штатным `Ctrl+Alt+Delete` shutdown.

---

## 1. Аудит текущей AluminOS

### 1.1. Сборка, политики и нарушение принципа «1 бинарник на платформу»

| Проблема | Факты и ссылки | Критичность |
|---|---|---|
| **95 Cargo-фич в ядре** | [kernel/Cargo.toml](../kernel/Cargo.toml#L12-L108) содержит 95 флагов (`test-memory-*`, `test-smp-*`, `test-browser-*`, `test-nvidia*`, `test-mesa*`, `test-vkquake`, `native-*`, `system` и т.д.). | **Критично** |
| **Разные графы фич для `x86_64` и `aarch64`** | [xtask/src/main.rs](../xtask/src/main.rs#L188-L194): `x86_64` собирается с `system,test-browser-skia,native-x86-kvm-wall-clock` (подтягивая Mesa/NVK/ANV, `desktop_window`, `vkQuake`), а `aarch64` — только с `system` (без GPU-композиции, без `desktop_window`, без demand heap growth). | **Критично** |
| **`scripts/arch-check.py` сломан (96 ошибок на HEAD)** | Запуск `python3 scripts/arch-check.py` падает с **96 нарушениями**: 19 утечек `target_arch` в `kernel/src/*.rs`, 2 inline `asm!` вне `arch/` ([browser_guest.rs:426](../kernel/src/browser_guest.rs#L426), [dma.rs:573](../kernel/src/dma.rs#L573)), 2 незарегистрированные зависимости (`hmac`, `sha2`) в `kernel/Cargo.toml`, 22 превышения [unsafe_budget.toml](../unsafe_budget.toml), **48 новых `.rs` файлов без бюджета** (+291 `unsafe`, лидер `kernel/src/intel_owner.rs` — 125). | **Критично** |
| **404 предупреждения компилятора** | Последняя сборка `mind/run.Fx9U7UiY` выдаёт 404 warning в `aluminos-kernel`; на `spark-2` сломан кэш SDK (`Conflicting SDK at .../current-sdk`). | **Высокая** |
| **Монолитный крейт `kernel`** | `kernel/src/` разросся до **53 596 строк** (204 файла), включая `acpi_host.rs` (3232 LoC), `nvidia_probe.rs` (3074 LoC), `intel_memory.rs` (1704 LoC), `browser_owner.rs` (1597 LoC). [arch/layers.toml](../arch/layers.toml#L22) разрешает `kernel` напрямую зависеть от всех `personality/*` и `apps/derp` (нарушение инварианта I10). | **Высокая** |

### 1.2. Критические дефекты стабильности ядра и рантайма

1. **Отсутствие panic recovery и изоляции сбоев в продакшене.**
   - Несмотря на `panic = "unwind"` и вендоринг `unwinding-0.2.10`, единственная граница `component_runtime::BOUNDARY` используется только в `component_runtime::smoke()`, который **вырезается** под `--features system` ([kernel/src/main.rs:747](../kernel/src/main.rs#L747)).
   - В `kernel/src/` насчитывается **527 `.unwrap()`, 580 `.expect()`, 28 `panic!`, 846 `assert*!`**, а `#[alloc_error_handler]` ([main.rs:1484-1487](../kernel/src/main.rs#L1484-L1487)) и любые CPU-исключения (`#PF`, `#GP`, `#UD`, `#DF`) безусловно уходят в `fatal()` / TCO-reset без сохранения postmortem crash-дампа на диск.
2. **Опасность deadlock и priority inversion: 5 ms preemption против немаскируемых `spin::Mutex`.**
   - Вытесняющий планировщик ([thread_preemption.rs:8](../kernel/src/thread_preemption.rs#L8)) прерывает задачи каждые **5 ms**.
   - В то время как `BootstrapHeap`, `Frames`, `LocalLock` и `completion_event::EVENTS` маскируют локальные IRQ перед захватом, десятки продакшен-локов используют обычный `spin::Mutex` **без маскировки прерываний**: [personality_backend.rs](../kernel/src/personality_backend.rs#L508), [ext4_channel.rs](../kernel/src/ext4_channel.rs#L270-L272), [browser_owner.rs](../kernel/src/browser_owner.rs#L48), [native_surfaces.rs](../kernel/src/native_surfaces.rs#L137), [desktop_window.rs](../kernel/src/desktop_window.rs#L22), `usb_service.rs`, `usb_device.rs`, `usb_network.rs`, `native_usb_audio.rs`, `wifi_network.rs`, `nvme_storage.rs`, `smp_runtime.rs`.
   - Вытеснение задачи, удерживающей такой `spin::Mutex`, ведёт к холостому прокручиванию всего 5 ms кванта или к жёсткому **deadlock**, если претендент вошёл с отложенной преемпцией (`native_operation::active()`) или выключенными IRQ.
3. **Глобальный spinlocked bitmap-heap без возврата памяти и без runtime-роста на ARM.**
   - [kernel/src/heap.rs](../kernel/src/heap.rs#L204): единый глобальный `AtomicBool`-спинлок с маскировкой IRQ на **все** CPU для каждого `alloc`/`dealloc`.
   - [kernel/src/heap_growth.rs:67](../kernel/src/heap_growth.rs#L67): регионы роста утекают навсегда (`core::mem::forget`) и никогда не возвращаются в `Frames`.
   - Размер роста при старте фиксирован (`32 MiB` по умолчанию, [main.rs:778](../kernel/src/main.rs#L778)); динамический `ensure_heap()` существует только на одном браузерном пути и **отключён на `aarch64`** ([browser_owner.rs:387-405](../kernel/src/browser_owner.rs#L387-L405)).
4. **Жёсткие статические потолки, несовместимые с полноценным браузером + desktop:**
   - **IRQ completion events**: жёсткий лимит **8** на всю систему ([completion_event.rs:30](../kernel/src/completion_event.rs#L30)) — при >8 IRQ-устройствах регистрация молча возвращает `None`.
   - **Сеть и HTTP**: `MAX_CONNECTIONS = 4`, `MAX_DNS_QUERIES = 4` ([services/network/src/lib.rs:19-24](../services/network/src/lib.rs#L19-L24)), `MAX_SESSIONS = 4`, `MAX_QUEUED_REQUESTS = 32` ([services/http/src/client.rs:18-20](../services/http/src/client.rs#L18-L20)). Реальные сайты + апплеты DerpEcosystem мгновенно упрутся в 4 TCP-соединения.
   - **TLS**: [services/tls/src/crypto/mod.rs:37,108-118](../services/tls/src/crypto/mod.rs#L37) поддерживает **единственный cipher suite** `TLS13_CHACHA20_POLY1305_SHA256` (нет AES-GCM, нет TLS 1.2) — часть реального веба не сможет установить HTTPS.
   - **SMP и CPU0-узкое горлышко**: 64 задачи/CPU, 256 wait-объектов, нет миграции задач ([smp_runtime.rs:54,83](../kernel/src/smp_runtime.rs#L54)). На CPU0 одновременно прибиты `BrowserOwner`, `WebContent` (LibJS/LibWeb), HDA audio, USB audio и ввод.
   - **x86_64 SIMD**: [arch/x86_64/preemption.rs:38-41](../arch/x86_64/preemption.rs#L38-L41) жёстко требует `CR4.OSXSAVE == 0` (только `fxsave64`, нет AVX/AVX2).
   - **Часы реального времени**: нет CMOS/ACPI RTC, PL031 и NTP; на ARM требуется KVM SMCCC PTP (`hvc #0`), на x86 bare-metal используется только Limine `BOOT_DATE` + TSC.
   - **Жёсткие allowlist-таблицы PCI и частичный VT-d**: `board/qemu-q35/dma.rs` / `board/qemu-virt/dma.rs` хардкодят конкретные PCI IDs (`10de:2531`, `8086:7d51`, `1af4:*`); `vtd.rs` поддерживает только один непрерывный DMA-буфер на requester.

### 1.3. Матрица зрелости драйверов и подсистем

| Подсистема | Архитектуры | Состояние | Ключевые ограничения и незакрытые баги |
|---|---|---|---|
| **NVIDIA A2000 (NVK + GSP)** | `x86_64` | Рабочий (VFIO) | Хардкод GA106 `10de:2531` + прошивка R615.78.08. HDMI 720p120 (~119.42 fps); USB-C 2560×1600@120 нестабилен. H.264 проверен лишь на 4-сек немом ролике; длительное видео и A/V sync не закрыты ([GOAL.md](../GOAL.md)). |
| **Intel iGPU (ANV + GuC)** | `x86_64` | Рабочий (1 SKU) | Хардкод Core Ultra 7 255H (`8086:7d51`) + GuC 70.53.0. HDMI + VCS0 H.264 + vkQuake работают, DP не тестирован; отмечены необъяснённые сбросы на физическом SSD ([intel-igpu-qualification.md:880](intel-igpu-qualification.md#L880)). |
| **VirtIO (GPU/Net/Blk/In/Snd)** | `x86_64`, `aarch64` | Зрелый (QEMU) | Основной стек для Spark и виртуального x86; для `virtio-net` требуется патченный QEMU 11.1.3. |
| **HDA Audio & USB Audio** | HDA: `x86_64`, USB: обе | Частичный | `hda_device::start` прибит к `#[cfg(feature="test-nvidia")]` и A2000 HDMI (`10de:228e`), нет Intel/Realtek HDA. Две дублирующие аудио-ветки (`browser_audio.rs` vs `NativePlaybackStream.cpp`). **Нет ОС-микшера** (`audio_session::Session` выдаёт 1 эксклюзивный токен). Зафиксированы плавающие зависания join аудио-воркера при shutdown ([usb-development.md:134](usb-development.md#L134)). |
| **NVMe** | `x86_64`, `aarch64` | Зрелый (QEMU) | Только 8 KiB прямые PRP (нет PRP-листов/SGL), 1 I/O-очередь, не проверен на физических SSD ([nvme-development.md:215](nvme-development.md#L215)). |
| **ext4** | `x86_64`, `aarch64` | Зрелый | Гибрид Rust + C11 JBD2; фиксированный блок 4 KiB, до 4 параллельных чтений, макс. 1 MiB за чтение, сериализованные записи. |
| **USB (xHCI/HID/Net/Aud/UVC)** | `x86_64`, `aarch64` | Зрелый (QEMU) | Нет HS Hub Transaction Translator (TT), нет EHCI/OHCI/UHCI. |
| **Intel Wi-Fi (`iwlwifi`)** | `x86_64` | Ранний (1 SKU) | Хардкод AX211 (`8086:7740`), только WPA2-Personal, polling-старт, нет WPA3/roaming. |
| **ACPI (`uACPI`)** | `x86_64`, `aarch64` | Базовый | Только PCI/DMA/таблицы; нет батареи, крышки, термодатчиков, кнопки питания, S3/S4. |

### 1.4. Аудит текущего UI (`ui/*`, `apps/derp`) и браузера (`Ladybird 51ef0d74`)

1. **Сильная сторона — единый UI-стек уже совпадает.**
   - `ui/shell-web`, `~/Projects/DerpEcosystem/panel` и `~/Projects/DerpBird/src` уже используют **один стек**: `EffectWeb 0.16.1` + `Effect 4.1.0` + `Vite 8.3.5` + рендер в **Ladybird LibJS**. Никакого второго JS-движка не требуется.
2. **Текущий UI (`ui/shell-web` + `apps/derp`) устарел и фрагментирован:**
   - `ui/shell-web` рисует лишь базовую верхнюю панель 40px и плодит отдельный WebView на каждый 36px заголовок окна.
   - **IME и системный ввод разорваны**: `services/interaction::Interaction` инстанцируется в `BrowserOwner`, но [KernelBrowserEntry.cpp:750](../toolchains/cxx/current/services/KernelBrowserEntry.cpp#L750) безусловно возвращает `ALUMINOS_INTERACTION_PASSTHROUGH`. `ui/text`, `ui/font` и `kernel/src/browser_chrome.rs` стали полумёртвым легаси.
   - `apps/derp` зависит от внешнего репозитория `derp-media-server` (`68ce81bb` + 4 exact-hash патча) и до сих пор недоступен в штатном `ui/shell-web`.
3. **4 расходящихся пути презентации:**
   - CPU Skia → `Gfx::Bitmap` → `CpuRenderer` → `virtio-gpu`/`ramfb` (`aarch64`, двойное копирование).
   - NVIDIA NVK Skia → `NativeGpuPresentation` → `mesa_scene.rs` (`x86_64`).
   - Intel ANV Skia → `intel_scene.rs` (`x86_64`).
   - SDL3 WSI расходится ещё раз: на NVIDIA — эксклюзивный захват scanout (`SCANOUT` state machine в [desktop_window.rs](../kernel/src/desktop_window.rs#L71-L128) с заморозкой десктопа), на Intel — публикация кадров в композитор.
4. **Тяжёлый патч-груз движков:**
   - **62 патча** поверх Ladybird `51ef0d74` ([toolchains/cxx/current/prepare.py](../toolchains/cxx/current/prepare.py#L75-L79)) + хирургическая перепаковка `.o` внутри `libc.a` + **63 файла** и хрупкие Python-подстановки (`replace_once`) поверх Mesa 27.0.
   - Все веб-вкладки, shell-оверлей и заголовки окон сидят в **одном синглтоне `WebContent` VM/GC** (`State::web_active`): любая GC-пауза или сбой веб-страницы тормозит/роняет всю оболочку.

---

## 2. Аудит целевых проектов: что переносим, что отбрасываем

### 2.1. `DerpEcosystem` (`7d87718`) → замена `ui/shell-web` и расширение `ui/desktop`

`DerpEcosystem` (`~/Projects/DerpEcosystem/docs/compositor-architecture.md`) изначально проектировался с расчётом на перенос в `AluminOS` (там прямо упоминаются `drivers/display::present_image` и разделение доменной логики и Linux-адаптеров).

| Слой `DerpEcosystem` | Решение для AluminOS | Детали интеграции |
|---|---|---|
| **EffectWeb UI** (`panel/*.tsx`, `src/*.tsx`, CSS, шрифты Inter, иконки Lucide) | **БЕРЁМ ПОЛНОСТЬЮ** | Собираем `panel` (`index.html`) и `group` (`group.html`) через Vite в `resources.tar`. Вся связь UI↔ОС уже сведена к минимальному контракту в `~/Projects/DerpEcosystem/panel/session.ts`: `window.derpShellSend(payload)` + события `derp-shell-ready` / `derp-shell-state`. |
| **Доменная модель WM/композитора** (`desktop.rs`, `tiling.rs`, `launch_rules.rs`, `window_state.rs`, `navigation_keys.rs`, `group_frame.rs`, `group_move.rs`, `group_strip.rs`, `preferences.rs`, `workspace_hover.rs` — ~4 338 LoC) | **БЕРЁМ И АДАПТИРУЕМ В `no_std`** | Переносим в `ui/desktop` (или новый `#![forbid(unsafe_code)]` крейт `ui/workspace`). Заменяем `smithay::utils::{Rectangle, Point}` и Wayland `Window`/`Output` на нативные `ui/scene` типы и ID. Сохраняем: мульти-мониторы, воркспейсы, режимы открытия (`floating`/`full`/`thirds`), оконные группы с таббаром, snap-зоны, MRU-фокус, клавиатурную навигацию, транзакционную целостность кадра по поколениям. |
| **Системные апплеты** (`audio`, `network`, `resources`, `notifications`, `clipboard`, `power`, `clock`, `launcher`, `files`) | **ПЕРЕКЛЮЧАЕМ НА НАТИВНЫЕ СЕРВИСЫ** | Вызовы `sessionRequest(...)` напрямую вызывают Rust-сервисы AluminOS (`audio_mixer`, `services/network` + `iwlwifi`, телеметрия ядра, `services/interaction`, ACPI/RTC, локальный `ext4` + встроенный реестр приложений + удалённый сетевой `derp-media-server`). Недоступные пока функции (Bluetooth, VPN, Backup, Agents, Tray) честно маркируются как unavailable через capabilities в snapshot. |
| **Linux-инфраструктура** (`smithay`, Wayland, XWayland, `libseat`/DRM/KMS/udev, `panel/host` с `SCM_RIGHTS`, `tokio`, `zbus`/D-Bus, `pipewire-rs`, `hyper`/`reqwest` локальный IPC, sidecar-процессы, `.desktop`/portals/polkit) | **ВЫКИДЫВАЕМ ПОЛНОСТЬЮ** | Заменяется прямым in-process рендерингом поверх `ui/scene` + `mesa_scene`/`intel_scene`/`CpuRenderer` и прямыми `NativeShellDocuments` вызовами без сокетов и процессов. |

### 2.2. `DerpBird` (`032f4b1c8cc`) → замена текущего Ladybird-браузера

| Слой `DerpBird` | Решение для AluminOS | Детали интеграции |
|---|---|---|
| **Форк Ladybird** (`vendor/ladybird` @ `032f4b1c8cc`, upstream `cd2bb5e5e1f`, Hub-архитектура) | **БЕРЁМ КАК ЕДИНЫЙ ДВИЖОК ОС** | Заменяет Ladybird `51ef0d74` в `toolchains/cxx/current/`. Вся ОС использует один движок и один набор статических архивов (для браузера и для EffectWeb UI `DerpEcosystem`). |
| **Движковые расширения** (`native/WebContent/*`, `native/WebUI/*`, `native/HTTP/*`, `native/Resources/*`, `native/patches/*`) | **БЕРЁМ** | Контент-блокер, scriptlets, userscripts/isolated worlds, userstyles/UserCSS, `DerpBirdUI.cpp`, `DerpBirdValueStore.h` & `DerpBirdCredentialStore.h` (SQLite на `ext4`), `Proxy.cpp`/`OmegaProxy.h`. |
| **Adblock Rust** (`third_party/adblock` + `third_party/ublock-resources`) | **БЕРЁМ В ЕДИНЫЙ БИНАРНИК** | Компилируется внутрь `aluminos_native_runtime.a` вместе с `libweb_content_blocker_rust`; ресурсы пакуются в `resources.tar`. |
| **EffectWeb UI браузера** (`src/` → `about:derpbird` + `derpbird-assets/`) | **БЕРЁМ ПОЛНОСТЬЮ** | Вертикальные/горизонтальные/древовидные вкладки, split views, воркспейсы, адресная строка, DevTools, загрузки, закладки, коллекции, менеджеры скриптов/стилей/прокси/паролей. Вся связь с движком идёт через чистый контракт `~/Projects/DerpBird/src/browser/webui-port.ts` (`derpbird.request` / `derpbird.response` / `derpbird.snapshot` / `derpbird.devtools`) и `~/Projects/DerpBird/native/WebUI/DerpBirdUI.cpp`. |
| **Qt-контроллер** (`native/Qt/DerpBirdChrome.cpp` [150 KB] + ~45 `DerpBird*.h`) | **ПЕРЕПИСЫВАЕМ НА RUST (БЕЗ Qt)** | **Зафиксированное решение:** выносим всю бизнес-логику контроллера (таб-дерево, воркспейсы, split-view, загрузки, DevTools-сессии, закладки, коллекции, скрипты/стили, прокси, менеджер паролей) в чистый `#![no_std]` + `alloc`, `#![forbid(unsafe_code)]` Rust-крейт (`derpbird-core` / `apps/derpbird`) с платформенно-независимыми трейтами (хранилище, виды, диалоги), чтобы его можно было переиспользовать и в Linux-версии `DerpBird` при отказе от Qt. В AluminOS он подключается через тонкий C-bridge к `DerpBirdUI.cpp`, `NativeBrowserViews` и `ext4`. |
| **Linux-обвязка** (WaylandPointerLock, D-Bus SecretService, Qt Network/curl proxy, внешние MCP/Bun-скрипты, PKGBUILD, multi-process WebContent) | **ВЫКИДЫВАЕМ** | Pointer lock → `browser_input.rs`; хранилище секретов → локальное шифрованное хранилище на `ext4`; сеть/прокси → `RequestService` + `services/http`; всё в одном процессе через `IPC::TransportNative`. |

---

## 3. Целевая архитектура после миграции (единый бинарник)

```mermaid
flowchart TD
    subgraph UI["EffectWeb UI (встроен в resources.tar, рендер в in-process Ladybird LibJS)"]
        DE_UI["DerpEcosystem UI<br/>panel + group-strip + launcher + applets + OSD<br/>(window.derpShellSend / derp-shell-state)"]
        DB_UI["DerpBird UI<br/>about:derpbird: tabs, splits, workspaces, DevTools<br/>(WebUIMessage: derpbird.request / snapshot)"]
        WEB["Web Content Tabs<br/>(обычные веб-страницы, без shell-прав)"]
    end

    subgraph Engine["Единый in-process движок DerpBird/Ladybird (cd2bb5e5e1f + Hub)"]
        WC["WebContent + DerpBird WebContent/Adblock"]
        DBC["Rust derpbird-core Controller<br/>(TabTree, Splits, Workspaces, Downloads, DevTools, Stores)"]
        SVC["In-process Services (IPC::TransportNative)<br/>RequestService + ImageDecoder + MediaServer(NVDEC/VCS0) + AudioServer"]
    end

    subgraph Desktop["Нативный Rust Compositor & WM (#![no_std], #![forbid(unsafe_code)])"]
        WM["DerpEcosystem Domain WM<br/>(Workspaces, Groups, Tiling, Rules, Focus MRU, Frame Generations)"]
        SCENE["ui/scene Retained Scene<br/>(GpuImage / CPU Image, Damage Tracking, Zero-Copy)"]
        INPUT["browser_input + services/interaction<br/>(Seat, Shortcuts, Real IME, Clipboard, Pointer Lock)"]
    end

    subgraph Core["Стабилизированное ядро AluminOS (1 бинарник на arch)"]
        KMEM["Per-CPU Slab + Growable Frames + IrqSpinLock + Panic Boundaries"]
        KSVC["Native Services<br/>(ext4, NVMe, Network 64+ conn, TLS AES-GCM+ChaCha20, Audio Mixer, Telemetry)"]
        KGPU["Runtime-Detected Graphics & Display<br/>(NVIDIA NVK | Intel ANV | VirtIO/CPU Fallback)"]
    end

    DE_UI <-->|"прямой in-process bridge"| WM
    DB_UI <-->|"DerpBirdUI (in-process)"| DBC
    DBC <--> WC
    WEB <--> WC
    WC <--> SVC
    WC -->|"GpuImage / CPU Image + gen + damage"| SCENE
    WM --> SCENE
    INPUT --> WM
    INPUT --> DBC
    WM <--> KSVC
    SVC <--> KSVC
    SCENE --> KGPU
    KSVC --> KMEM
    KGPU --> KMEM
```

---

## 4. Пошаговый план исполнения для ИИ-агента

```mermaid
flowchart LR
    P0["Фаза 0<br/>Единый бинарник и<br/>зелёный arch-check"] --> P1["Фаза 1<br/>Стабилизация ядра,<br/>локов, памяти и TLS"]
    P1 --> P2["Фаза 2<br/>Драйверы, Audio Mixer,<br/>единая презентация"]
    P2 --> P3["Фаза 3<br/>Апгрейд Ladybird до<br/>форка DerpBird"]
    P3 --> P4["Фаза 4<br/>Rust-контроллер и<br/>DerpBird браузер"]
    P3 --> P5["Фаза 5<br/>DerpEcosystem UI и<br/>WM (без Smithay)"]
    P4 --> P6["Фаза 6<br/>Сквозная приёмка<br/>Mind + Spark"]
    P5 --> P6
```

> **Принцип декомпозиции:** Фазы 0–3 строго последовательны. Фазы 4 и 5 опираются на общий обновлённый движок из Фазы 3 и могут идти последовательно (рекомендуется сначала Фаза 4 — DerpBird, затем Фаза 5 — DerpEcosystem, чтобы не менять одновременно и браузер, и оболочку).

---

### Фаза 0. Гигиена сборки, ликвидация feature-вариантов и зелёный `arch-check.py`

**Цель:** Вернуть архитектурную дисциплину, устранить расхождение между `x86_64` и `aarch64` и свести сборку к **одному бинарнику на платформу без Cargo-фич**.

**Конкретные шаги для ИИ:**
1. **Починить все 96 нарушений `scripts/arch-check.py`:**
   - Вынести все 19 использований `cfg(target_arch)` из `kernel/src/*.rs` за платформенные трейты в `arch/x86_64` и `arch/aarch64`.
   - Вынести 2 inline `asm!` из [kernel/src/browser_guest.rs:426](../kernel/src/browser_guest.rs#L426) и [kernel/src/dma.rs:573](../kernel/src/dma.rs#L573) в `arch/`.
   - В [arch/layers.toml](../arch/layers.toml): либо вынести крипто-хелперы (`hmac`, `sha2`) в `services/network` / `services/tls`, либо явно зарегистрировать зависимость с обоснованием.
   - Провести аудит и внести точные записи в [unsafe_budget.toml](../unsafe_budget.toml) для всех 48 незабюджетированных файлов (отдельно проверить `intel_owner.rs` на 125 `unsafe` и снизить там, где `unsafe` избыточен) и привести 22 превышения в соответствие.
2. **Ликвидировать 95 Cargo-фич в [kernel/Cargo.toml](../kernel/Cargo.toml):**
   - Удалить все `test-*` билд-варианты ядра. Хостовые тесты должны жить в `#[cfg(test)]` / `tests/*`, гостевые сценарии и диагностики — выбираться исключительно в рантайме (через аргументы запуска / `launch-contract`).
   - В [xtask/src/main.rs](../xtask/src/main.rs#L188-L194) убрать разные списки `--features` для `Arch::X86_64` и `Arch::Aarch64`. Обе платформы собирают один и тот же состав ОС; аппаратные драйверы (NVIDIA/Intel/VirtIO/HDA/USB/NVMe) обнаруживаются в рантайме, а недоступные для текущей архитектуры/платы возвращают `None` при probe (реализация бэкенда для архитектуры — за `arch/`/`board/`).
   - Разорвать жёсткую привязку `hda_device::start` к `#[cfg(feature="test-nvidia")]`.
3. **Разгрести сборку и раннеры:**
   - Устранить 404 предупреждения компилятора в `aluminos-kernel` и зафиксировать регрессию (`-D warnings` на чистых крейтах).
   - Починить конфликт SDK-пути на `spark-2` (`Conflicting SDK at .../current-sdk`).
   - Вынести разросшиеся модули из `kernel/src/` (53.5k LoC) — хотя бы чётко отделить драйверные интеграции (`nvidia_*`, `intel_*`) в подмодули/крейты согласно `arch/layers.toml`.

**Gate приёмки Фазы 0:**
- `python3 scripts/arch-check.py` и `python3 scripts/test-arch-check.py` → exit 0 (0 ошибок).
- В `kernel/Cargo.toml` нет feature-вариантов под конкретные фичи/тесты.
- `scripts/remote.sh build --machine mind` и `scripts/remote.sh build --machine spark-3` собираются с 0 warnings, и `scripts/remote.sh run --machine <both> --case browser` проходят штатно с `Ctrl+Alt+Delete`.

---

### Фаза 1. Стабилизация ядра, синхронизации, памяти и сети

**Цель:** Устранить структурные причины зависаний, deadlock, OOM-крашей и сетевых отказов до того, как в ОС придёт тяжёлый UI (`DerpEcosystem`) и полноценный браузер (`DerpBird`).

**Конкретные шаги для ИИ:**
1. **Исключить deadlock между 5 ms preemption и `spin::Mutex`:**
   - Аудировать каждый `spin::Mutex` в `kernel/src/`.
   - Для коротких критических секций, доступных из прерываний или в преемптивных путях (`personality_backend.rs`, `ext4_channel.rs`, `browser_owner.rs`, `native_surfaces.rs`, `desktop_window.rs`, `usb_*`, `nvme_storage.rs`, `wifi_network.rs`, `smp_runtime.rs`), перевести на `IrqSpinLock` (маскирующий локальные IRQ) или sleepable/yield-based `Mutex` (паркующий задачу в планировщике вместо спина).
   - Добавить в debug/test-сборке детектор нарушений: захват немаскируемого `spin::Mutex` при активной преемпции или вложенный захват `State` → немедленная диагностика в тестах.
2. **Устранить узкое горлышко глобального heap и OOM-краши:**
   - В [kernel/src/heap.rs](../kernel/src/heap.rs) добавить per-CPU slab/magazine кэш для мелких аллокаций (≤4 KiB), чтобы потоки разных ядер (GPU, HTTP, ext4, Audio, WebContent) не блокировали друг друга на одном глобальном IRQ-masked спинлоке.
   - В [kernel/src/heap_growth.rs](../kernel/src/heap_growth.rs):
     - Включить безопасный on-demand рост кучи **на обеих архитектурах (`x86_64` и `aarch64`)** с заданным лимитом памяти.
     - Заменить `core::mem::forget(retained)` на отслеживаемый список регионов с возможностью возврата пустых регионов обратно в `Frames`.
     - Внедрить `try_reserve` / fallible-аллокации на буферах сети, декодеров, изображений и IPC, чтобы пиковое потребление возвращало ошибку/сбрасывало кэш, а не вызывало `#[alloc_error_handler]` → `fatal()`.
3. **Снять жёсткие статические потолки:**
   - [kernel/src/completion_event.rs:30](../kernel/src/completion_event.rs#L30): поднять лимит `EVENTS` с 8 до минимум 64 (или сделать расширяемым пулом).
   - [services/network/src/lib.rs](../services/network/src/lib.rs#L19-L24) и [services/http/src/client.rs](../services/http/src/client.rs#L18-L20): поднять `MAX_CONNECTIONS` (4 → 64), `MAX_DNS_QUERIES` (4 → 32), `MAX_SESSIONS` (4 → 32), `MAX_QUEUED_REQUESTS` (32 → 256), добавить корректную эвикцию idle-соединений.
   - [kernel/src/smp_runtime.rs](../kernel/src/smp_runtime.rs#L54): поднять лимиты задач/CPU (64 → 256) и wait-объектов (256 → 2048), добавить балансировку при создании новых потоков (не сваливать всё на CPU0).
   - Проверить лимиты PCI/ACPI (`pci_guest.rs`: 128 функций) для сложных bare-metal систем.
4. **TLS и часы реального времени:**
   - В [services/tls/src/crypto/mod.rs](../services/tls/src/crypto/mod.rs#L37) добавить `TLS13_AES_128_GCM_SHA256`, `TLS13_AES_256_GCM_SHA384` (и при необходимости TLS 1.2 `ECDHE_ECDSA`/`ECDHE_RSA` + `AES_128_GCM` / `CHACHA20_POLY1305`) через `rustls` + pure-Rust/audited crypto provider. Проверить регрессионным тестом против реальных серверов с разными cipher suites.
   - В `arch/x86_64/wall_clock.rs` и `arch/aarch64/wall_clock.rs` добавить fallback на аппаратный RTC (CMOS/ACPI FADT RTC на x86, PL031 на ARM) + лёгкий клиент SNTP в `services/network`, чтобы TLS-сертификаты не ломались на bare-metal без KVM.
5. **Управляемое восстановление при паниках и postmortem-логирование:**
   - Массово вычистить `.unwrap()`/`.expect()` на внешних входах (сеть, USB, NVMe, ext4, IPC, парсинг кадров/конфигов) в пользу `Result`.
   - Включить реальные `catch_unwind`-границы (`component_runtime`) в продакшен-образе вокруг перезапускаемых подсистем (HTTP-воркер, сетевой стек, аудио-воркер, UI-сессия) с гарантированной очисткой их owned-ресурсов.
   - Добавить запись последнего panic/fault-лога (регистры, backtrace, последние события `boot_journal`) в выделенный кольцевой блок/файл на `ext4` (или выделенную область диска), чтобы bare-metal сбросы на Mind перестали быть «чёрным ящиком».

**Gate приёмки Фазы 1:**
- Стресс-тест планировщика + преемпции под конкурентной нагрузкой (CPU + ext4 + HTTP + allocator) на 4+ vCPU (Mind + Spark) — 0 deadlock, 0 паник, возврат памяти после пика.
- Нагрузочный тест сети/TLS: 32+ параллельных HTTPS-запросов с `AES-128-GCM`, `AES-256-GCM` и `ChaCha20-Poly1305`.
- Негативный тест: контролируемая паника внутри изолированной службы не роняет ядро и чисто восстанавливает ресурс.

---

### Фаза 2. Стабилизация драйверов, аудио-микшера и унификация презентации

**Цель:** Закрыть незавершённые драйверные контракты из `GOAL.md`/`ROADMAP.md`, убрать дубликаты аудио/презентации и подготовить платформу к мультиоконному DerpEcosystem + DerpBird.

**Конкретные шаги для ИИ:**
1. **Единый аудио-стек и нативный software PCM-микшер:**
   - Удалить легаси `kernel/src/browser_audio.rs` (`aluminos_audio_v1_*`) и `personality/browser-audio/`.
   - В `services/` (или `drivers/audio`) реализовать лёгкий lock-free/ring-buffer **OS PCM Mixer** (48 kHz stereo, per-channel gain + mute + master volume — сразу совпадает с моделью микшера `DerpEcosystem`!), который смешивает потоки от Ladybird `AudioServer`, системных звуков и SDL-приложений и отдаёт один поток в активный вывод (`drivers/hda`, `native_usb_audio`, `virtio-snd`).
   - Расширить `drivers/hda` для работы не только с NVIDIA A2000 HDMI, но и со стандартными Intel/Azalia HDA контроллерами; завершить A/V sync и многоминутный 720p60 fullscreen H.264 тест без роста задержки/памяти ([GOAL.md](../GOAL.md)).
   - Вынести аудио-воркер с CPU0 и закрыть плавающее зависание join аудио-воркера при shutdown ([usb-development.md:134](usb-development.md#L134)).
2. **Унификация пути презентации окон и GPU/CPU-паритет:**
   - Перевести SDL3/Vulkan-приложения (`camera`, `vkQuake`) на единый контракт публикации кадров в `ui/scene::Desktop` (как сейчас на Intel: `aluminos_desktop_frame_publish`), оставив `nvidia_direct_scanout.rs` исключительно как прозрачный **fullscreen direct-scanout fast-path**, когда активное окно не перекрыто панелью/попапом и не имеет прозрачности (в точности по правилам `DerpEcosystem/docs/compositor-architecture.md:50`).
   - Обеспечить консистентную передачу `damage`-регионов от продюсеров (`Ladybird` / `SDL`) через `ui/scene` до `mesa_scene` / `intel_scene` / `CpuRenderer` → `Display::present_image`.
   - Реализовать zero-idle wakeup: если экран статичен, 0 GPU-submit и 0 пустых page-flip (проверка на 60-секундном покое).
3. **Точечные драйверные доработки для стабильности и апплетов:**
   - **NVMe**: добавить поддержку PRP-листов для трансферов >8 KiB (ускорит чтение больших ассетов браузера и кешей) и прогнать квалификацию на физическом SSD.
   - **ACPI / Telemetry**: добавить базовое чтение состояния батареи/AC (если есть), температуры/кнопки питания и экспорт системных метрик (CPU%, RAM, GPU/VRAM, Disks) из ядра через типизированный Rust API `services/native` — это напрямую запитает апплеты `Resources` и `Power` в `DerpEcosystem`.
   - **x86_64 XSAVE (опционально, но желательно):** если Skia/dav1d/FFmpeg в DerpBird выигрывают от AVX2, добавить опциональную поддержку `XSAVE`/`XRSTOR` в `arch/x86_64/preemption.rs` и `context.rs` вместо `assert!(OSXSAVE == 0)`.

**Gate приёмки Фазы 2:**
- Одновременное воспроизведение звука из браузера и тестового/SDL-канала с регулировкой громкости без глитчей и с чистым shutdown.
- 5-минутный тест H.264 720p60 с аудио на Mind (NVIDIA + Intel) — 0 CPU-копий декодированного видео, стабильный A/V drift, 0 утечек VRAM.
- 60-секундный тест статичного рабочего стола — 0 лишних GPU-submit / page-flip.

---

### Фаза 3. Апгрейд встроенного движка Ladybird до форка `DerpBird` (`cd2bb5e5e1f`)

**Цель:** Заменить Ladybird `51ef0d74` на форк `DerpBird/vendor/ladybird` (`032f4b1c8cc`) внутри `toolchains/cxx/current/` и включить движковые подсистемы DerpBird (`WebContent`, `WebUI`, `HTTP`, `adblock-rust`), сохранив 100% работоспособность существующего UI до его замены.

**Конкретные шаги для ИИ:**
1. **Зафиксировать единый источник движка:**
   - Обновить `toolchains/cxx/current/source.lock` на ревизию форка `DerpBird/vendor/ladybird` (`032f4b1c8cc` + применённые `DerpBird/native/patches/*.patch` или зафиксированный единый git commit).
   - Перебазировать и **минимизировать** 62 патча из `toolchains/cxx/current/prepare.py` на новую базу `cd2bb5e5e1f` (в частности, адаптировать `NativeBrowserViews` / `NativeComponent` / `BrowserServices.cpp` к Hub-архитектуре DerpBird, где часть патчей может быть упрощена).
2. **Влить платформенно-независимый нативный слой DerpBird в сборку движка:**
   - `DerpBird/third_party/adblock` → включить в `toolchains/cxx/current/native-runtime/Cargo.toml` (`aluminos_native_runtime.a`) с проверкой `no_std`/patched-`std` совместимости; упаковать `third_party/ublock-resources` и `native/Resources/*` в `resources.tar`.
   - `DerpBird/native/WebContent/*` → подключить в `LibWeb/Page` внутри `libAluminOSCurrentWebContent.a`.
   - `DerpBird/native/WebUI/*` (`DerpBirdUI.cpp`, `DerpBirdValueStore.h`, `DerpBirdCredentialStore.h`, `DerpBirdValueEvents.h`) → подключить в `LibWebView/WebUI` (используют `LibDatabase`/SQLite, которая уже есть в SDK и работает на `ext4`).
   - `DerpBird/native/HTTP/*` (`Proxy.cpp`, `OmegaProxy.h`) → подключить в `RequestService.cpp` поверх `KernelHttpBackend` / `services/http`.
3. **Восстановить IME, clipboard и damage-трекинг в движке:**
   - Заменить заглушку `ALUMINOS_INTERACTION_PASSTHROUGH` в [KernelBrowserEntry.cpp:750](../toolchains/cxx/current/services/KernelBrowserEntry.cpp#L750) на полноценную проводку `services/interaction` (preedit, commit, clipboard copy/paste) в LibWeb.
   - Пробросить прямоугольники `damage` + `(generation, paint_revision)` из `CompositorService` / `NativeGpuPresentation` / `CpuPresentation` в `ui/scene` (требуется и для DerpBird, и для DerpEcosystem).
4. **Стратегия стабильности и производительности `WebContent` (без второго процесса и без ломки синглтонов Ladybird):**
   - В `Ladybird` ([WebContentService.cpp:33-45](../toolchains/cxx/current/services/WebContentService.cpp#L33-L45), [BrowserServices.cpp:88-92](../toolchains/cxx/current/services/BrowserServices.cpp#L88-L92)) `main_thread_vm()`, `ResourceLoader`, `EventLoopPlugin`, `FontPlugin` и HTTP memory cache — глобальные синглтоны. Пытаться поднять 2 независимых `WebContent` VM в одном адресном пространстве сейчас означает тянуть огромный слой патчей поверх C++ Ladybird прямо перед его портом на Rust.
   - **Оптимальная гибридная стратегия (максимум скорости сейчас + реальная стабильность):**
     1. Оставляем **один in-process `WebContent` VM** (нулевые накладные расходы на память, общий кэш шрифтов/Skia, минимальный diff к upstream `DerpBird`/Ladybird).
     2. **Развязываем критический путь ОС от `WebContent`:** `BrowserOwner` / ввод (`browser_input.rs`) / Rust WM (`DerpEcosystem` domain: drag, resize, snap, workspace switch, `Alt+Tab`, `Ctrl+Alt+Delete`, закрытие вкладок) и GPU-композитор **никогда не блокируются на `WebContent`**; сам `WebContent` выносится с CPU0 на выделенное SMP-ядро (при ≥2 CPU), а доверенные shell-сообщения идут через неблокирующий канал/очередь на owner.
     3. **Watchdog и квоты для недоверенных веб-вкладок:** для обычных веб-документов включается прерыватель JS по лимиту времени (напр., >100 ms непрерывного исполнения) и лимит памяти на вкладку; при срабатывании вкладка прерывается или сбрасывается (discard/reload), не замораживая `DerpEcosystem` и `about:derpbird`. Доверенные UI-документы (`panel`, `group`, `about:derpbird`) получают приоритет и проверяются строгой валидацией document ID + URL.
     4. **Перезапускаемость `WebContent`:** обеспечить чистый цикл `WebContentService::shutdown()` → повторный старт с сохранением состояния `ui/desktop` и `derpbird-core` в Rust (если движок всё же упал, ОС пересоздаёт `WebContent` и восстанавливает открытые окна/вкладки вместо `fatal()`).
     5. В будущем (когда upstream Ladybird завершит миграцию на Rust и уберёт глобальные синглтоны) разделение на 2 VM (`TrustedUI` + `Web`) станет тривиальным без переделки архитектуры.

**Gate приёмки Фазы 3:**
- Успешная кросс-сборка движка и единого ядра на `mind` (`x86_64`) и `spark-3` (`aarch64`).
- `serial-events.jsonl` подтверждает запуск ревизии Ladybird `032f4b1c8cc` (не старой `51ef0d74`).
- Проходят нативные тесты контент-блокера, userscripts/userstyles, IME ввода и существующий browser/video/shutdown smoke на обеих архитектурах.

---

### Фаза 4. Замена браузера на `DerpBird` (Rust-контроллер без Qt и без процессов)

**Цель:** Заменить минимальный встроенный браузер AluminOS на полноценный `DerpBird` (UI `about:derpbird` + весь функционал вкладок, сплитов, воркспейсов, DevTools, adblock, скриптов/стилей/прокси/паролей), работающий полностью нативно без Qt.

**Конкретные шаги для ИИ:**
1. **Спроектировать и реализовать платформенно-независимый Rust-контроллер `DerpBird` (без Qt):**
   - Создать `#![no_std]` + `alloc`, `#![forbid(unsafe_code)]` крейт (`apps/derpbird` с чистым ядром `derpbird-core`), отделив бизнес-логику контроллера от платформенных адаптеров через трейты (`BrowserHost`, `ProfileStorage`, `SecretStore`, `DownloadSink`, `DialogHost`). Это позволит позже переиспользовать **этот же Rust-крейт** в Linux-сборке `DerpBird` при отказе от Qt.
   - Перенести в `derpbird-core` всю логику из `~/Projects/DerpBird/native/Qt/DerpBirdChrome.cpp` и `DerpBird*.h` по контракту `~/Projects/DerpBird/src/browser/webui-port.ts`:
     - **Ядро навигации и UI-состояния**: `snapshot`, `command` (вкладки, дерево вкладок `tab-tree`, закреплённые вкладки, `workspaces`, `splits`, переоткрытие закрытых вкладок, поиск/автодополнение, настройки раскладки, закладки, коллекции).
     - **Подсистемы**: `downloads` (сохранение на `ext4`), `devtoolsRequest` / `onDevTools`, `styles.*` & `scripts.*` & `sources.*` (UserCSS/Userscripts + `DerpBirdValueStore`), `proxy.*` (`OmegaProxy`), `credentials.*` (шифрованный файл/SQLite на `ext4` с ключом сессии вместо D-Bus SecretService), `pageSources.*`.
     - **Диалоги и файловые операции**: file picker / downloads open / reveal → вызов нативных диалогов `DerpEcosystem` вместо Qt/xdg-portal.
   - Написать тонкий C-FFI адаптер, соединяющий `DerpBirdUI::on_derpbird_request` (`DerpBirdUI.cpp`) и `NativeBrowserViews` с `derpbird-core`.
2. **Мульти-поверхностная композиция окна браузера:**
   - Каждое окно DerpBird состоит из:
     - 1 chrome-документа (`about:derpbird` — боковая/верхняя панель, вкладки, адресная строка, оверлеи/меню) +
     - 1..N content-документов (активная вкладка, дополнительные панели в режиме `split view`, докнутый `DevTools`).
   - Вместо Qt-виджетов размещение content-поверхностей внутри прямоугольника окна DerpBird выполняется через **дочерние узлы `ui/scene`** (управляемые геометрией из `DerpBird` layout snapshot с привязкой к `generation` кадра — 0 лишних копий пикселей, единая композиция на GPU/CPU).
3. **Встраивание EffectWeb-фронтенда `DerpBird`:**
   - В билд-пайплайн ресурсов добавить сборку `DerpBird` (`vite build`) → упаковка `derpbird.html` + `derpbird-assets/*` в `resources.tar` (`resource://ladybird/about-pages/derpbird*`).
   - Добавить `DerpBird` как встроенное приложение по умолчанию в реестре приложений AluminOS.
4. **Удалить старый browser chrome:**
   - Удалить `kernel/src/browser_chrome.rs`, старую логику одиночной вкладки и неиспользуемые legacy-пути.

**Gate приёмки Фазы 4:**
- На `mind` (`x86_64`) и `spark-3` (`aarch64`) открывается `about:derpbird` с реальным интерфейсом DerpBird.
- Автоматизированный сценарий проверяет: открытие 5+ вкладок, дерево вкладок, split view (2 живых сайта рядом), переключение воркспейсов браузера, блокировку рекламы (`adblock-rust`), загрузку файла на `ext4`, открытие DevTools, ввод с клавиатуры/IME, воспроизведение H.264 видео со звуком, закрытие вкладок и штатный shutdown.

---

### Фаза 5. Замена Desktop UI и оконного менеджера на `DerpEcosystem` (без Smithay/Wayland/D-Bus)

**Цель:** Полностью заменить `ui/shell-web` и примитивную оконную политику `ui/desktop` на полноценную оболочку и модель управления окнами `DerpEcosystem` (taskbar, multi-workspace, оконные группы с таббаром, тайлинг/snap-зоны, лаунчер, апплеты, OSD, уведомления, диалоги), сохранив нативную однопроцессную архитектуру.

**Конкретные шаги для ИИ:**
1. **Перенос доменной модели `DerpEcosystem` в `#![no_std]` + `#![forbid(unsafe_code)]` Rust:**
   - Перенести и очистить от `smithay`/`std::os::unix` доменные модули из `~/Projects/DerpEcosystem/native/src/`:
     - `desktop.rs` (воркспейсы, группы, активная вкладка, MRU-фокус, правила открытия `floating`/`full`/`thirds`, обои, конфигурация панелей и модулей, пакетные команды `Batch` с ревизиями и откатом).
     - `tiling.rs`, `launch_rules.rs`, `window_state.rs`, `navigation_keys.rs`, `group_frame.rs`, `group_move.rs`, `group_strip.rs`, `preferences.rs`, `workspace_hover.rs`.
   - Разместить это в `ui/desktop` (или новом крейте `ui/ecosystem`, зарегистрированном в [arch/layers.toml](../arch/layers.toml) и [unsafe_budget.toml](../unsafe_budget.toml) с бюджетом `0`).
   - Связать события ввода (`browser_input.rs`) с новым WM: перетаскивание окон/вкладок за заголовок **полностью в Rust** (изменение `transform` группы в `ui/scene` без пробуждения JS на каждый пиксель мыши — ровно как требует `DerpEcosystem/docs/compositor-architecture.md:30`), snap-зоны, перенос между мониторами и воркспейсами, горячие клавиши (`Alt+Tab`, `Super+стрелки`, `Super+цифра`, `Super+Shift+цифра`, `Super+Alt+Tab`, `Esc` отмены жеста).
2. **Покадровая транзакционная целостность композиции в `ui/scene`:**
   - Реализовать в `ui/scene` + `mesa_scene.rs` / `intel_scene.rs` / `CpuRenderer`:
     - Единый контейнер оконной группы (внешнее скругление, тень, `opacity` группы за один проход через промежуточный слой только при перетаскивании/полупрозрачности).
     - Сшивка поколения кадра: заголовок группы (`group.html`) + активная вкладка/клиент + hit-regions публикуются атомарно по `generation` (никаких смешанных поколений при resize или смене вкладки).
     - Выходной damage-трекинг и zero-copy sub-rect композиция.
3. **Прямой in-process мост `DerpEcosystem` EffectWeb UI ↔ Ядро:**
   - Собрать `~/Projects/DerpEcosystem/panel` (`index.html` для панелей/попапов/OSD/уведомлений/лаунчера/диалогов и `group.html` для заголовков/таббаров групп) в `resources.tar`.
   - Заменить `personality/browser-shell` (`window.aluminosShell`) на нативный in-process биндинг контракта `~/Projects/DerpEcosystem/panel/session.ts`:
     - `window.derpShellSend(payload)` → прямой вызов нативного обработчика действий (аналог `DerpEcosystem/native/src/shell/actions.rs`, но без `tokio`/`calloop`/сокетов).
     - Обратные обновления состояния → `derp-shell-state` DOM-событие в активный trusted-документ панели/группы.
     - Конфигурация рабочего стола хранится в JSON на `ext4` (`/etc/aluminos/desktop.json` или `/home/desktop.json` — без `XDG_CONFIG_HOME` / Linux-путей, но в совместимой схеме `desktop.json`).
4. **Подключение системных апплетов к нативным сервисам AluminOS:**

| Апплет `DerpEcosystem` | Нативный источник в AluminOS |
|---|---|
| `Workspaces`, `Windows`, `Blackout` | Прямое состояние `ui/desktop` / `ui/ecosystem` WM |
| `Launcher` / `Files` | Встроенный реестр приложений (`DerpBird`, `Camera`, `vkQuake`) + удалённый `derp-media-server` по сети через `services/http` (URL задаётся в `desktop.json`, напр. `:8000` на хосте; **автотесты обязаны поднимать собственный изолированный фикстурный сервер и никогда не обращаться к личному серверу пользователя**) + локальный `ext4` для загрузок и профилей |
| `Sound` / `Audio OSD` | Нативный OS PCM Mixer (`HDA` / `USB Audio` / `virtio-snd`) |
| `Network` / `Wireless` | `services/network` + `iwlwifi` (сканирование, выбор сети, WPA2, Ethernet/DHCP статус) |
| `Resources` | Нативная телеметрия ядра (CPU load per-core, `Frames`/`Heap` RAM, NVIDIA/Intel GPU & VRAM, NVMe/ext4 I/O) |
| `Clock` / `Calendar` | Нативный `wall_clock` + RTC/SNTP + часовые пояса |
| `Keyboard` | `services/interaction` (раскладки и состояние IME) |
| `Notifications` / `Toast` / `Clipboard` | Нативный сервис уведомлений и истории буфера обмена в `services/interaction` |
| `Power` | ACPI shutdown/reboot (`Ctrl+Alt+Delete` путь) + батарея при наличии ACPI-датчика |
| `Bluetooth`, `VPN`, `Backups`, `Agents`, `Tray`, `Updates` | Скрываются по capability-флагам (или отображают статус «не поддерживается в текущей системе») без Linux-заглушек и внешних CLI |

5. **Очистка наследия:**
   - Полностью удалить `ui/shell-web`, старые `aluminosShell` биндинги, `apps/derp` (при сохранении веб-просмотрщика/редактора, подключённого к удалённому `derp-media-server` через фронтенд `DerpEcosystem`), неиспользуемые `ui/text`/`ui/font` (если не требуются аварийной текстовой консоли) и удалить их устаревшие записи из `arch/layers.toml` и `unsafe_budget.toml`.

**Gate приёмки Фазы 5:**
- На `mind` (`x86_64`) и `spark-3` (`aarch64`) загружается рабочий стол `DerpEcosystem` с нижней панелью, лаунчером, воркспейсами и открытым `DerpBird`.
- Сквозные интерактивные тесты (через инъекцию событий ввода и проверку снимков/геометрии):
  - Переключение воркспейсов, режимы `floating`/`full`/`thirds`, перетаскивание окна и snap к краям, объединение 2 окон (`DerpBird` + `Camera`/документ) в оконную группу с таббаром, отделение вкладки, `Esc` отмены жеста.
  - Открытие лаунчера, поиск/открытие документа через изолированный тестовый `derp-media-server`, изменение громкости в `Sound` апплете, просмотр живых метрик в `Resources`, корректное закрытие окна с проверкой retirement barrier.
  - Попиксельная проверка отсутствия смешанных поколений и чёрных углов скругления.

---

### Фаза 6. Сквозная квалификация стабильности и производительности

**Цель:** Доказать, что вся система (ядро + драйверы + `DerpEcosystem` + `DerpBird`) стабильна при реальной работе, не течёт по памяти и соответствует архитектуре.

**Конкретные проверки (обязательно на Khadas Mind `mind` x86_64/железо и Spark 3 `spark-3` aarch64 из одной ревизии):**
1. **Политики и чистота:**
   - `python3 scripts/arch-check.py` → 0 ошибок.
   - `git diff --stat` и `git ls-files --others --exclude-standard` → 0 сгенерированных артефактов в дереве исходников.
   - 0 предупреждений компилятора, ровно 1 бинарник на архитектуру.
2. **Функциональный E2E-набор:**
   - `DerpEcosystem` + `DerpBird` + `Camera` + удалённый тестовый `derp-media-server` + `ext4` persistence (создание настроек/закладок/загрузок → штатный shutdown → повторная загрузка → состояние сохранилось).
   - Реальный HTTPS (разные сайты/TLS cipher suites), adblock, userscripts/userstyles, DevTools, split views, IME, clipboard, видео H.264 + HDMI/USB звук.
3. **Стабильность и ресурсы (Soak-тесты):**
   - 60 секунд покоя на рабочем столе: 0 GPU-submit / 0 пустых page-flip.
   - 5–10 минут комбинированной нагрузки (10+ вкладок, переключения воркспейсов, видео, загрузка файлов на ext4): отсутствие роста RSS/RAM/VRAM, отсутствие пропущенных освобождений `GpuImage` и утечек `Frames`.
   - 3 последовательных цикла boot → workload → `Ctrl+Alt+Delete` shutdown: 100% чистый join всех потоков, корректный GPU teardown и чистый `fsck`/журнал `ext4`.

---

## 5. Операционные правила для ИИ-исполнителя (Playbook)

1. **Никогда не собирать и не запускать VM на десктопе.** Все сборки, тесты и VM — только через `scripts/remote.sh`: **Spark 3 (`spark-3`)** для разработки и ARM (`aarch64`) проверок, **Khadas Mind (`mind`)** для `x86_64` и проверок на реальном железе. Перед повторным запуском VM обязательно читать `target/remote-evidence/<runner>/latest.json` и связанный `summary.md`/`serial-events.jsonl`.
2. **Не трогать личные сервисы пользователя в тестах.** Любые проверки `derp-media-server` обязаны запускать изолированный тестовый экземпляр со своей временной библиотекой и никогда не обращаться к личному медиасерверу на десктопе.
3. **Не дублировать код из `DerpEcosystem` и `DerpBird` бесконтрольно.** Зафиксировать чёткий `source.lock` / скрипт синхронизации для EffectWeb-ассетов (`panel/`, `DerpBird/src/`) и форка Ladybird, чтобы обновления upstream переносились детерминированно.
4. **Малые проверяемые инкременты.** Не смешивать рефакторинг ядра с апгрейдом Ladybird или заменой UI в одном коммите. Каждая подзадача должна заканчиваться зелёным `arch-check.py` + хостовыми тестами + целевой проверкой на раннерах.
5. **Не обходить политики.** Запрещено молча повышать `unsafe_budget.toml`, добавлять обходные `#[cfg(feature = ...)]` или самоостанавливающиеся тестовые варианты образа. Если требуется новый `unsafe` в платформенном слое — оформлять ADR и минимальный безопасный wrapper.
6. **Разделять производительность и корректность.** Сначала добиваться побитовой корректности композиции, поколений кадров и синхронизации; затем оптимизировать damage-регионы, per-CPU heap и CPU0 offload, фиксируя метрики до/после в `target/remote-evidence/`.
