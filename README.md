<div align="center">

# x86Sim

### Apple's simulators — and real retail iOS & macOS — on Linux. No Mac required.

Run Apple's iPhone, iPad, Apple TV, Apple Watch and Apple Vision Pro simulators — plus unmodified retail Apple
device firmware, including iOS, iPadOS, macOS on a MacBook Air (M1), watchOS, tvOS and HomeView — on an ordinary
x86-64 Linux PC. Build your app, run it, test it, debug it and ship it, without leaving Linux.

[![Latest release](https://img.shields.io/github/v/release/x86sim/x86sim?label=download&color=f59e0b)](https://github.com/x86sim/x86sim/releases/latest)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)
[![Platform: Linux x86-64](https://img.shields.io/badge/platform-Linux%20x86--64-informational)](#requirements)

[**Download**](https://github.com/x86sim/x86sim/releases/latest) · [Quick start](#quick-start) · [What you can do](#what-you-can-do) · [Retail devices & macOS](#retail-devices-and-macos) · [For AI agents](#for-ai-agents) · [Documentation](#documentation) · [vs Apple's Simulator](docs/PARITY.md)

<img src="docs/screens/hero.webp" alt="x86Sim on Linux: an iPhone 17 Pro running iOS 27.2 at its home screen, with its controls, memory, CPU and tools beside it" width="100%">

</div>

## What is x86Sim?

Apple ships its device simulators and operating systems for Macs and Apple hardware only. **x86Sim runs them,
unmodified, on x86-64 Linux.**

One download gives you x86Sim's hub, in a window of its own or any browser tab. It runs two kinds of devices side by
side:

- **Apple's Simulators** — iOS, iPadOS, tvOS, watchOS and visionOS (85 models: iPhone 11 to iPhone 18 Pro Max and the
  dual-screen iPhone Duo, every current iPad, Apple TV 4K, Apple Watch and Apple Vision Pro). Lightweight, fast to
  boot, with full `simctl`, XCTest/XCUITest, Xcode toolchain and agent parity.
- **Retail devices & macOS (experimental)** — Apple's real device firmware (27.3.1), not a Simulator runtime:
  **macOS on a MacBook Air (M1)**, **iOS on an iPhone 14**, **iPadOS on an iPad mini**, **watchOS on an Apple Watch
  Series 9**, **tvOS on an Apple TV 4K** and **Apple HomeView**. Powered by [iDroid](https://github.com/tiann/iDroid)'s
  clean-room XNU stand-in (`ikernel`), dynarmic and [reims-vgpu](https://github.com/steelbrain/reims-vgpu) on
  Vulkan, with hardware-accelerated video decoding and — on retail iPhones and iPads — x86Sim's app commands,
  accessibility/agent tools, network capture, Web Inspector and LLDB debugging.

And all of it works out of the box:

- **No Mac.** Everything runs on your Linux PC, including building and signing apps.
- **No Apple ID to get started.** Simulator runtimes and retail device firmwares download straight from Apple's
  public servers on your machine. Touches, mouse, keys and buttons work out of the box. Optional Apple simulator
  parts from Xcode (a free Apple ID, or an Xcode you already have) add Apple's SimulatorHID and CoreSimulatorBridge;
  without them, simulator input and `simctl` app commands run on x86Sim's own code.
- **Not a lookalike.** These are Apple's own simulator runtimes and real device firmwares. In our coverage suite,
  which checks the public frameworks of the SDK one by one, x86Sim gave the same results as Apple's Simulator on a Mac
  on all four simulator platforms ([how it compares](docs/PARITY.md)).
- **Free and open source**, GPL-3.0-or-later.

**Built on the work of others.** x86Sim stands on [Darling](https://github.com/darlinghq/darling), which runs macOS's
own userland (XNU, launchd, the Mach server) on Linux for simulator devices;
[iDroid](https://github.com/tiann/iDroid), the clean-room XNU stand-in (`ikernel`) that boots retail Apple firmware
including macOS and iOS; [dynarmic](https://github.com/azahar-emu/dynarmic), the ARM64 recompiler behind translation
of Apple's arm64 code to x86-64 in both; and [metal2vulkan](https://github.com/steelbrain/metal2vulkan) with
[reims-vgpu](https://github.com/steelbrain/reims-vgpu), which draw Metal through Vulkan. Without them there would be
no x86Sim. The rest are in [credits](#license-and-credits).

<div align="center">
<a href="docs/screens/demo.mp4"><picture>
<source srcset="docs/screens/demo.avif" type="image/avif">
<img src="docs/screens/demo.webp" alt="x86Sim in use: opening an iPhone and using Maps and Settings, unfolding the iPhone Duo in 3D, and moving through an Apple TV with its Siri Remote" width="100%">
</picture></a>
</div>

## Quick start

1. Download `x86sim-*-x86_64.AppImage` from the [latest release](https://github.com/x86sim/x86sim/releases/latest).
2. Make it executable and run it:
   ```sh
   chmod +x x86sim-*-x86_64.AppImage
   ./x86sim-*-x86_64.AppImage
   ```
3. Follow the **Setup** page. It checks your computer, downloads iOS 27.2 from Apple (about 8 GB), gets it ready
   and creates your first simulated iPhone.
4. Optional: Setup's **Apple's simulator parts** step takes Apple's SimulatorHID and CoreSimulatorBridge from Xcode:
   **Download Xcode** with a free Apple ID, or point it at an `Xcode.xip`, an `Xcode.app` or just its
   `Contents/Resources/Packages/XcodeSystemResources.pkg` (about 150 MB) copied from a Mac. Input and simctl's app
   commands (`x86sim install`, `launch`, `openurl`, ...) work without them, on x86Sim's own code; with them, phones use
   Apple's own at their next boot. From a terminal: `x86sim ctl xip applesim <file>`.

That's it. On most distributions nothing is installed outside your home directory and no root is needed. Where
unprivileged user namespaces are blocked (Ubuntu's default, for example), Setup asks for your password once.

- **More simulator platforms**: download tvOS, watchOS or visionOS on the **Versions** page, then choose **Add device**.
- **Retail devices & macOS**: choose **Add device** and pick the **Retail** family (MacBook Air M1, iPhone 14, iPad
  mini, Apple Watch Series 9, Apple TV 4K, or HomeView), or from a terminal:
  ```sh
  x86sim firmware fetch MacBookAir10,1                            # macOS 27.3.1 (13.7 GB download, ~30 GB on disk)
  x86sim device create --retail --model "MacBook Air (M1)" mac1
  x86sim start mac1

  x86sim firmware fetch iPhone14,7                                # retail iOS 27.3.1 (10.9 GB download, ~22 GB on disk)
  x86sim device create --retail phone1
  x86sim start phone1
  ```

## What you can do

<table>
<tr>
<td width="50%"><img src="docs/screens/iphone.webp" alt="An iPhone running Apple Maps in x86Sim, with its live memory and CPU use per process"></td>
<td width="50%"><img src="docs/screens/ipad.webp" alt="An iPad Pro in landscape running Apple Maps over Manhattan in x86Sim"></td>
</tr>
<tr>
<td valign="top"><b>Run real iOS.</b> Every device boots to its home screen with Apple's stock apps. Click to tap, drag to swipe, type on your keyboard, paste from your Linux clipboard.</td>
<td valign="top"><b>85 simulator models + 6 retail firmwares.</b> iPhone 11 to iPhone 18 Pro Max, every current iPad, Apple TV 4K, Apple Watch, Apple Vision Pro — plus retail iPhone, iPad, Watch, TV, HomeView and macOS on a MacBook Air (M1). Run several at once; each has its own apps and data.</td>
</tr>
<tr>
<td width="50%"><img src="docs/screens/duo.webp" alt="The dual-screen iPhone Duo in 3D, half open, its inner screen live, with the hinge controls beside it"></td>
<td width="50%"><img src="docs/screens/vision-pro.webp" alt="An Apple Vision Pro running in x86Sim, showing its Home View in a room"></td>
</tr>
<tr>
<td valign="top"><b>Fold the iPhone Duo.</b> The dual-screen iPhone opens and closes on a hinge slider, in 3D, with both screens live. Check your layouts in every pose.</td>
<td valign="top"><b>Apple Vision Pro on your desktop.</b> Look and pinch with the mouse, open the Home View with the Digital Crown, and run visionOS apps in a rendered room.</td>
</tr>
<tr>
<td width="50%"><img src="docs/screens/apple-tv.webp" alt="An Apple TV running tvOS Settings in x86Sim, with its Siri Remote beside it"></td>
<td width="50%"><img src="docs/screens/apple-watch.webp" alt="An Apple Watch Ultra showing its app grid in x86Sim"></td>
</tr>
<tr>
<td valign="top"><b>Apple TV</b>, with a Siri Remote on screen and your arrow keys.</td>
<td valign="top"><b>Apple Watch</b>, with a Digital Crown and side button.</td>
</tr>
</table>

## Retail devices and macOS

Alongside Apple's simulators, x86Sim can boot **Apple's unmodified retail device firmware (27.3.1)** directly on
x86-64 Linux, managed through the same hub, CLI and MCP server. This is experimental and heavier than simulators,
but lets you run real macOS and real device iOS without Apple hardware:

- **macOS on Linux (`MacBookAir10,1`, macOS 27.3.1)**: boots to the macOS desktop with GPU-accelerated Metal graphics
  and sound. Forty of Apple's stock apps open and run (Safari, Maps, Notes, Contacts, Reminders, Photos, Weather,
  Dictionary and more). Your mouse drives macOS's pointer directly — hover, left/right/middle click, double click,
  drag, scroll wheel and touchpad, with native macOS cursor shapes rendered locally without stream delay — and your
  keyboard sends macOS shortcuts (left Ctrl = Command, right Ctrl = Control). Hardware-accelerated video decoding
  handles H.264, HEVC, VP9 and AV1 on your host GPU (NVDEC on NVIDIA, VA-API on AMD/Intel via system FFmpeg).
- **Retail iPhone & iPad (`iPhone14,7`, `iPad14,1`, iOS / iPadOS 27.3.1)**: runs the real device OS with Metal on
  Vulkan, H.264/HEVC hardware video decode, sound, networking, unencrypted `.ipa` / `.app` installs through iDroid's
  guest installer, and saved translations for faster warm boots (~30 s) and jetsam memory reclaim. Because x86Sim
  builds its own guest helpers (`openurl`, `libsimshim`, `libsimax`, `libsimnet`) for real iOS too, retail iPhones
  and iPads support nearly the full simulator workflow:
  - **App commands**: `install`, `uninstall`, `launch`, `terminate`, `listapps`, `appinfo`, `get_app_container`,
    `openurl`, `spawn`, `logs BUNDLEID`, `app-state`, `ps`
  - **AI agent & UI automation**: `snapshot`, `find`, `tap`, `type`, `fill`, `set-value`, `drag`, `scroll`,
    `scroll-to`, `wait-for`, `expect`, `ax-inspect`, `ax-audit`, `ax-action`, `flow run|shrink|record`
  - **Settings & inspection**: `ui`, `status_bar`, `locale`, `timezone`, `pbcopy`/`pbpaste`, `location`, `push`,
    `privacy`, `addmedia`, `env`, `documents`, `rotate`, `orientation`, `appswitcher`, `keyboard`, `memwarn`,
    network capture & mocking (`net`), Web Inspector (`inspect`), and LLDB debugging (`debug`)
  - **Copies & pools**: `erase`, `clone`, `saved save|restore`, and `x86sim pool up --model "iPhone 14 (retail)"`
- **Retail Apple Watch, Apple TV & HomeView**: boot to their real home screens (`Carousel`, `PineBoard`,
  `BreadBoard`) with platform controls — Digital Crown and side button on Watch, Siri Remote on Apple TV, touchscreen
  on HomeView — plus GPU rendering, sound, screenshots, recordings, and erase/clone/saved states.

Each firmware downloads straight from Apple's CDN on your machine (only the IPSW members needed to boot) and is
prepared once into a shared root; every device uses an overlay for its own Data volume. See
[docs/RETAIL.md](docs/RETAIL.md) for the full architecture, benchmarks, macOS notes, and command-by-command parity
table.

### Build, run and ship apps from Linux

x86Sim includes a complete app toolchain, so the whole loop happens on one machine:

```sh
x86sim dev setup                      # install the toolchain into your home directory (no root)
x86sim dev new HelloApp               # a new SwiftUI app
x86sim dev run HelloApp               # build it, install it on a device and launch it
```

- **Your stack works.** Swift and SwiftUI, Objective-C, React Native and Expo, Flutter (including `flutter run` hot
  reload), Kotlin Multiplatform, .NET for iOS, Rust (Tauri, Dioxus, Bevy), Capacitor, Cordova, NativeScript, Godot
  and Unity projects, and existing Xcode projects.
- **Install what you already have.** Drop a simulator build, an `.ipa` or an `.xcarchive` on a device (on a simulator
  device builds are converted automatically; on a retail iPhone/iPad unencrypted `.ipa` / `.app` bundles install
  directly).
- **Build macOS apps too.** `x86sim dev ship-mac` builds, packages and signs SwiftPM macOS `.app` bundles on Linux.
- **Go to a real iPhone and the App Store.** Pair an iPhone, install and debug on it, then sign and upload to
  TestFlight and App Store Connect, all from Linux (for releases, see [Apple's software and terms](#apples-software-and-terms)).

See [Building and shipping apps](docs/BUILDING-APPS.md).

### Test and debug like you would in Xcode

- **XCTest and XCUITest** runs on simulators with per-test results, `.xcresult` bundles, coverage, parallel clones
  and JUnit XML for CI.
- **LLDB** with breakpoints, stepping and Swift values (simulators and retail iPhones/iPads). **A CPU profiler** in
  the style of Instruments' Time Profiler (simulators).
- **Web Inspector** for Safari and your app's web views, and **a network inspector** that records HTTPS requests and
  can mock responses (simulators and retail iPhones/iPads).
- **Accessibility Inspector**: click any element to see what VoiceOver sees, and run an audit that finds missing
  labels, small touch targets and low contrast, with a fix for each (simulators and retail iPhones/iPads).
- **Everything `simctl` does**: push notifications, location and routes, dark mode, Dynamic Type, status bar
  overrides for clean screenshots, Face ID, screen recording, audio recording, virtual sensors/camera/Bluetooth/NFC,
  and more.
- **In CI**: a GitHub Action boots devices on Linux runners ([CI](docs/CI.md)), with the same steps for GitLab CI and
  self-hosted machines. Set a device's environment in one command, compare screens with baselines, run recorded
  flows, and start from saved devices.

See [Testing](docs/TESTING.md) and [Debugging, profiling and Web Inspector](docs/DEBUGGING.md).

### Share any device by link

<img src="docs/screens/browser.webp" alt="An x86Sim iPhone shared by link and opened watch-only in another browser, showing Safari with live CPU and memory figures" width="100%">

The hub runs in your browser, so every device — simulator or retail, including a Mac — is a tab with live video,
sound, touch/mouse and keyboard. Send a link to a teammate, a designer or a client over Tailscale or a Cloudflare
tunnel: watch-only, or with full control. It works from a phone's browser too, with real multi-touch.

## For AI agents

x86Sim was built so a coding agent can do what a human tester does: run the app, look at the screen, tap through
it and check the result.

<img src="docs/screens/agent.webp" alt="An AI agent reading an iPhone's screen as text and tapping an element by its reference" width="100%">

- **The screen as text.** One call returns every element on screen with a stable reference. The agent taps, types
  and scrolls by reference and gets the next screen back, so it doesn't need a screenshot for every step. Text
  drawn as pixels, in games for example, is read by OCR. Works on simulators and on retail iPhones and iPads alike
  (retail Macs can be driven via `screenshot`, `sim_pointer` mouse control and `key`/`type`).
- **More than 120 tools over MCP.** Build, install, launch, read logs and crashes, run tests and flows, debug with
  LLDB, profile, inspect the network and web views, audit accessibility, set location, send a push.
- **Devices on demand.** A pool keeps devices booted (and frozen at zero CPU while idle). An agent takes one, uses it
  and hands it back clean, so several agents and CI jobs can work in parallel.
- **A human in the loop.** Open the agent's device in your browser and watch, or take over.

```sh
claude mcp add x86sim -- /path/to/x86sim-*.AppImage mcp
```

An agent on another machine reaches the same tools over HTTP through `x86sim serve` (Tailscale, cloudflared), with an
agent link or by signing in with OAuth (claude.ai, ChatGPT): [MCP over HTTP](docs/AGENT-TOOLS.md#from-another-machine-mcp-over-http).

Agents that work from a shell can use the skill file in [skills/x86sim/SKILL.md](skills/x86sim/SKILL.md). See
[x86Sim for AI agents](docs/AGENT-TOOLS.md).

## Requirements

| | |
|---|---|
| **OS** | x86-64 Linux with glibc 2.39 or newer: Ubuntu 24.04+, Debian 13, Fedora 40+, Arch and derivatives, NixOS (with `appimage-run`, see [NixOS and containers](docs/USAGE.md#nixos-and-containers)); also in podman / docker containers and Firecracker VMs |
| **Windows** | Through WSL 2: devices render on the CPU out of the box (or on the GPU with x86Sim's Mesa Dozen build), and the hub opens in a Windows browser (see [Windows](docs/USAGE.md#windows-wsl-2)) |
| **Kernel** | Linux 6.11 or newer recommended (older kernels run, slower; Ubuntu 24.04: `linux-generic-hwe-24.04`) |
| **CPU** | x86-64 with SSE4.1, POPCNT and CX16 (any PC from the last decade) |
| **GPU** | A Vulkan GPU and driver: NVIDIA (proprietary driver), AMD or Intel (Mesa). Optional: without one, or if you prefer, devices draw on the CPU |
| **Memory** | 8 GB minimum, 16 GB recommended (a running retail device or Mac takes ~5 GB at boot, ~3 GB after jetsam reclaim) |
| **Disk** | 45 GB free while an iOS simulator downloads and unpacks; retail firmwares take 12 to 30 GB prepared (iPhone: 33 GB free during prepare, ~22 GB after; MacBook Air macOS: 44 GB free during prepare, ~30 GB after) |

The AppImage brings x86Sim, Darling, iDroid's `ikernel` / `fwprep` / `reims-vgpu` retail stack, 7-Zip, ipsw and
rcodesign, and updates itself on a stable or a pre-release channel. Some features run programs of the host: curl,
openssl and ip (needed), and for single features ffmpeg (`libavcodec` for retail GPU video decoding; `ffmpeg` CLI for
screen recordings and the virtual camera), tesseract (`x86sim dismiss`), a clipboard tool, PipeWire's or PulseAudio's
player (sound), and librsvg, poppler and libheif's tools (asset catalogs in app builds). Setup's check lists what is
missing, and its Install (or `x86sim aot setup install-missing`) installs it with your package manager.

Apple's license allows its simulators, SDKs and operating systems only on Apple-branded computers. Read
[Apple's software and terms](#apples-software-and-terms) before you use x86Sim.

## Supported devices

### Simulators

| Device | System | Models | Input |
|---|---|---|---|
| **iPhone** | iOS 27 (and 26.x) | iPhone 11 to iPhone 18 Pro Max, and the dual-screen iPhone Duo | Touch and gestures, keyboard, Home, lock and volume |
| **iPad** | iPadOS 27 | iPad, iPad mini, iPad Air, iPad Pro | Touch and gestures, keyboard, pointer |
| **Apple TV** | tvOS 27 | Apple TV 4K | Siri Remote on screen; arrow keys, Return and Escape |
| **Apple Watch** | watchOS 27 | Series 9 to 12, SE 3, Ultra 2 to 4 | Touch, Digital Crown, side button |
| **Apple Vision Pro** | visionOS 27 | At 4K or at 1080p | Look and pinch with the mouse, Digital Crown |

<img src="docs/screens/versions.webp" alt="The Versions page in x86Sim: simulators installed on this computer and those available from Apple" width="100%">

Simulators come straight from Apple's own catalogue. Each copy is downloaded on your machine and is never
redistributed. iOS 27.2 is the default; the Versions page lists the other releases Apple offers.

### Retail devices (experimental)

| Device | Firmware | Download | On disk | Input |
|---|---|---|---|---|
| **MacBook Air (M1)** (`MacBookAir10,1`) | macOS 27.3.1 | 13.7 GB | ~30 GB | Mouse pointer with native macOS cursor shapes, scroll wheel/touchpad, keyboard |
| **iPhone 14** (`iPhone14,7`) | iOS 27.3.1 | 10.9 GB | ~22 GB | Touch and gestures, keyboard, Home, side and volume; full agent & app tools |
| **iPad mini, 6th gen** (`iPad14,1`) | iPadOS 27.3.1 | 10.6 GB | ~21 GB | Touch and gestures, keyboard, Home, side and volume; full agent & app tools |
| **Apple Watch Series 9** (`Watch7,1`) | watchOS 27.3.1 | 5.0 GB | ~12 GB | Touch, Digital Crown (press & turn), side button |
| **Apple TV 4K, 3rd gen** (`AppleTV14,1`) | tvOS 27.3.1 | 5.0 GB | ~13 GB | Siri Remote on screen; arrow keys, Return, Menu/Back, Play/Pause |
| **Apple HomeView** (`HomeAccessory17,1`) | HomeView Software 27.3.1 | 7.4 GB | ~14 GB | Touch and gestures |

Apple Vision Pro (`RealityDevice14,1`, visionOS 27.3.1) can be fetched via `x86sim firmware fetch` for development,
but is not offered in the hub because it does not reach its Home View yet (it waits for headset calibration motors
and cameras). See [RETAIL.md](docs/RETAIL.md) for details.

## How it works

x86Sim downloads Apple's runtimes or device firmwares directly on your machine and runs their arm64 binaries
unmodified, using two runtime stacks behind the same hub, frame ring, input socket and CLI:

**Simulator devices:**

- **A macOS-compatible system layer** ([Darling](https://github.com/darlinghq/darling)) loads Apple's simulator
  programs and answers their system calls. Each device runs in its own container.
- **A translator** (`libarm64jit`, built on [dynarmic](https://github.com/azahar-emu/dynarmic)) turns arm64 code into
  x86-64 code. Most system code is pre-translated ahead of time, once, so devices boot and apps launch quickly.
- **Metal on Vulkan** (`metalhostd` + `mtlvk`, on [metal2vulkan](https://github.com/steelbrain/metal2vulkan)) draws
  Apple's graphics on your GPU (or on the CPU via bundled lavapipe / vrooom).

**Retail devices and macOS:**

- **A clean-room XNU stand-in** ([iDroid](https://github.com/tiann/iDroid)'s `ikernel`) runs the real firmware's own
  `launchd` and daemons as Linux processes inside an isolated user, mount and PID namespace over a shared prepared
  firmware root.
- **ARM64 translation with saved caches** ([dynarmic](https://github.com/azahar-emu/dynarmic) inside `ikernel`)
  translates the firmware's arm64/arm64e code to x86-64 and saves shared-cache translations across boots.
- **Paravirtual Metal & hardware video decode** ([reims-vgpu](https://github.com/steelbrain/reims-vgpu) + `gpu-host`
  on x86Sim's `metal2vulkan`) handles GPU graphics, while host FFmpeg (`libavcodec` NVDEC / VA-API) decodes
  VideoToolbox H.264, HEVC, VP9 and AV1 streams on your GPU.

Small stand-ins replace what Apple hardware would provide around the device: display, input, audio, networking,
accessibility and file services. [ARCHITECTURE.md](docs/ARCHITECTURE.md) and [RETAIL.md](docs/RETAIL.md) have the
full picture.

x86Sim cannot run encrypted App Store apps (on simulators or retail devices). App Store downloads are encrypted with
FairPlay for the device they were bought on; x86Sim does not remove that encryption and refuses to install them. Use
a development, ad-hoc or enterprise build, or build from source.

## What doesn't work yet

x86Sim is young. Both simulator and retail devices boot, stock and third-party apps run, and the tools above work.
Known gaps:

- **Retail devices & macOS are experimental**:
  - No FairPlay / Mescal hardware attestation, so App Store downloads, Apple TV / Music DRM playback and the Weather
    widget's signed requests do not connect.
  - x86Sim's guest parts (accessibility snapshots, `launch`/`openurl`/`spawn`, `ui`/`status_bar`/`location`, network
    capture, Web Inspector and LLDB) are built for retail iPhones and iPads only so far — not yet for retail Mac,
    Apple Watch, Apple TV or HomeView.
  - XCTest, virtual hardware features (camera, motion, Bluetooth, NFC, ARKit, haptics, background tasks), CPU
    profiling, slowed clock, watch pairing, biometrics and shake are simulator-only.
  - Retail Apple Vision Pro firmware does not reach its Home View yet.
- **Some of Instruments is missing**: there is a CPU profiler (simulators), but no Allocations or Leaks, no memory
  graph and no view debugger.
- **Hardware the simulator doesn't have**: no Apple Pencil input, external displays or CarPlay (virtual camera,
  motion sensors, Bluetooth LE, NFC, ARKit, haptics and background tasks are available as opt-in simulator features).
- **Pairing an Apple Watch** with an iPhone (`x86sim pair`, simulators) applies when both devices restart, not at
  once.
- **Sound** plays in the hub, in its app window or a browser tab, once you turn it on. Playing it through PipeWire on
  Linux as well is opt-in (`X86SIM_AUDIO=1`).
- **Apple Intelligence** (FoundationModels) needs a Mac to answer, as it does in Apple's own simulator.

[PARITY.md](docs/PARITY.md) compares every simulator area with Apple's Simulator, and
[RETAIL.md](docs/RETAIL.md#parity) lists every command on a retail device.

## Documentation

| | |
|---|---|
| [Using x86Sim](docs/USAGE.md) | The hub (x86Sim's window, also in any browser), the `x86sim` command line, device builds, the device pool, sharing |
| [Retail devices & macOS](docs/RETAIL.md) | Real Apple device firmware (iOS, iPadOS, macOS, watchOS, tvOS, HomeView): setup, GPU, Mac mouse, video decode, jetsam, command parity |
| [Building and shipping apps](docs/BUILDING-APPS.md) | The app toolchain: every supported framework, macOS apps, real devices, TestFlight and the App Store |
| [Testing](docs/TESTING.md) | XCTest, XCUITest, test plans, baselines and the Accessibility Inspector |
| [Debugging, profiling and Web Inspector](docs/DEBUGGING.md) | LLDB, the CPU profiler, Web Inspector, per-device translator settings |
| [x86Sim for AI agents](docs/AGENT-TOOLS.md) | The screen as text, actions, flows, OCR, network capture, and every MCP tool |
| [x86Sim and Apple's Simulator](docs/PARITY.md) | A feature-by-feature comparison, and how it was verified |
| [Running in CI](docs/CI.md) | GitHub Actions, GitLab CI and self-hosted Linux runners |
| [Resource limits](docs/LIMITS.md) | Per-device cgroup caps, host limits, fair queues, zram and KSM |
| [Architecture](docs/ARCHITECTURE.md) | How it works, part by part; [Metal](docs/METAL.md); [JSON schemas](docs/JSON.md); [wire formats](docs/protocols) |
| [Developing x86Sim](docs/DEVELOPMENT.md) | Building from source, the repository layout, [Linux build audit](docs/LINUX-BUILD.md), [releases](docs/RELEASE.md) |

## Building from source

```sh
git lfs install                                  # Darling's ICU keeps its data in Git LFS
git config --global url.https://github.com/.insteadOf git@github.com:   # only without an SSH key on GitHub
git clone https://github.com/x86sim/x86sim.git
cd x86sim
make submodules                                  # the submodules the build uses (build/submodules.sh)
cp x86sim.env.example x86sim.env

make darling-install                             # the simulator system layer; asks for sudo
make mtlvk                                       # Metal on Vulkan (simulators)
(cd tools/launcher && cargo build --release)     # x86sim (cli/x86sim links to it): the commands and the hub
cli/x86sim build arm64jit                        # the arm64 translator (simulators)
make retail                                      # optional: ikernel, fwprep, reims-vgpu & helpers for retail devices / macOS
cli/x86sim open                                  # the hub in an app window
```

Everything builds on Linux. [DEVELOPMENT.md](docs/DEVELOPMENT.md) covers the dependencies and day-to-day use.

## Apple's software and terms

x86Sim contains no Apple software, and Apple's simulator runtimes, device firmware, SDKs and Xcode are never
redistributed. Simulator runtimes and device firmware download on your own machine from Apple's public servers, and
SDK pieces come from your own copy of Xcode. Apple's Xcode and Apple SDKs Agreement and Apple's OS software license
agreements allow Apple's SDKs, simulators and operating systems only on Apple-branded computers, so running them on
any other PC is outside Apple's terms. If you publish to the App Store or run a commercial service with x86Sim, read
the Apple Developer Program License Agreement too. To be completely safe, build and ship your releases on Apple
hardware, from a macOS CI or build service (Xcode Cloud, GitHub Actions macOS runners, Codemagic, Bitrise, ...), and
use x86Sim to develop and test; `x86sim dev ship` and the other publishing commands say this and ask you to accept the
risk before they go on.

*This is not legal advice.*

## License and credits

x86Sim is free software, licensed under the [GNU General Public License v3.0 or later](LICENSE). Bundled components
keep their own licenses; see [NOTICE](NOTICE). Using the x86Sim name, wrapping it, and crediting it in your own
project: [TRADEMARKS.md](TRADEMARKS.md).

x86Sim builds on these projects, and thanks their authors:

- [Darling](https://github.com/darlinghq/darling): macOS's userland on Linux (XNU, launchd, darlingserver), what every
  simulator device runs in; used through the [x86sim fork](https://github.com/x86sim/darling)
- [dynarmic](https://github.com/azahar-emu/dynarmic): the ARM64 recompiler behind x86Sim's translator (simulators and
  retail devices); used through the [x86sim fork](https://github.com/x86sim/dynarmic)
- [metal2vulkan](https://github.com/steelbrain/metal2vulkan): Metal on Vulkan, every device's graphics; used through
  the [x86sim fork](https://github.com/x86sim/metal2vulkan)
- [iDroid](https://github.com/tiann/iDroid): the stand-in for Apple's kernel that retail devices and macOS run on,
  with the tools that prepare their firmware; used in a changed version of x86Sim's own, which the iDroid project does
  not make, test or support
- [reims-vgpu](https://github.com/steelbrain/reims-vgpu): the paravirtual Metal device of retail devices and macOS, on
  metal2vulkan
- [omarchy-apple-dev](https://github.com/joshuaswarren/omarchy-apple-dev): the app toolchain `x86sim dev` derives from
- [AssetKit](https://github.com/joshuaswarren/AssetKit): the asset catalog compiler behind `x86sim dev`'s actool; used
  through the [x86sim fork](https://github.com/x86sim/AssetKit)
- [Mesa](https://mesa3d.org)'s lavapipe: Vulkan on the CPU, for machines without a usable GPU
- [vrooom](https://github.com/google/vrooom): another Vulkan driver for the CPU, a device's choice; used through the
  [x86sim fork](https://github.com/x86sim/vrooom)
- [WebKit](https://webkit.org)'s Web Inspector: the inspector for Safari and web views on a device
- [rcodesign](https://github.com/indygreg/apple-platform-rs): signing apps without a Mac
- [ipsw](https://github.com/blacktop/ipsw) and [7-Zip](https://www.7-zip.org): taking apart Apple's downloads (runtimes,
  dyld caches, Xcode)
- [astcenc](https://github.com/ARM-software/astc-encoder) and [lzfse](https://github.com/lzfse/lzfse): texture and
  compression formats Apple's code uses

Each fork carries its changes on a branch named `x86sim`, and much of that work has gone back upstream:

- Darling has merged x86Sim's fixes across its repositories, and now uses x86Sim's forks of dynarmic and AssetKit.
- metal2vulkan has merged x86Sim's fixes.

Apple, Mac, MacBook Air, iPhone, iPad, Apple TV, Apple Watch, Apple Vision Pro, HomeView, macOS, iOS, iPadOS, tvOS,
watchOS, visionOS, Xcode and Metal are trademarks of Apple Inc. x86Sim is not affiliated with or endorsed by Apple.
