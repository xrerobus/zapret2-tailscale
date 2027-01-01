<h1 align="center">zapret2-gui + Tailscale</h1>

<p align="center">
  <strong>Independent fork of <a href="https://github.com/mqclass/zapret2-gui">mqclass/zapret2-gui</a></strong><br />
  Adds official <strong>Tailscale</strong> integration, multi-protocol VPN, WARP/Zero Trust, advanced strategy selection and an optional smart browser fallback.<br />
  Not affiliated with or endorsed by mqclass or Tailscale Inc. Tailscale is a trademark of Tailscale Inc.
</p>

<p align="center">
  A free Windows app that helps you access YouTube, Discord, Telegram and other services<br />
  when your provider uses deep packet inspection (DPI) to restrict access. No config files to edit.
</p>

<p align="center">
  <a href="https://github.com/xrerobus/zapret2-tailscale/releases/latest"><img src="https://img.shields.io/github/v/release/xrerobus/zapret2-tailscale?style=flat-square&label=Windows%20x64&color=EA580C" alt="Stable Windows x64 release" /></a>
  <a href="https://github.com/xrerobus/zapret2-tailscale/releases"><img src="https://img.shields.io/github/downloads/xrerobus/zapret2-tailscale/total?style=flat-square&label=Downloads&color=475569" alt="GitHub downloads" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-475569?style=flat-square" alt="MIT license" /></a>
</p>

<p align="center">
  <strong><a href="https://github.com/xrerobus/zapret2-tailscale/releases/latest">Download for Windows</a></strong> ·
  <a href="#first-launch">First launch</a> ·
  <a href="docs/TAILSCALE.md">Tailscale</a> ·
  <a href="README.md">Русский</a>
</p>

<p align="center">
  <img src="assets/screenshot-en.png" width="900" alt="Home in the Dawn theme with a sun-shaped start button, service shortcuts and response times" />
  <br />
  <sub>Current release 1.7.5 · Windows x64 · UI illustration with simulated connection data</sub>
</p>

I wanted zapret2-gui to be easy to use from the first launch. Choose a service on the home screen and press the start button. The app loads a preset for that service.

The [zapret2](https://github.com/bol-van/zapret2) engine runs on your computer. The main mode works without a VPN and keeps your public IP address and location unchanged. Results depend on your provider and the type of restriction.

## Current release

[**1.7.5 for Windows x64**](https://github.com/xrerobus/zapret2-tailscale/releases/tag/v1.7.5) includes strategy combination and checks, configurable VPN auto-tuning, WARP Zero Trust enrollment, preset recovery and experimental smart browser fallback. Both [Windows QA jobs](https://github.com/xrerobus/zapret2-tailscale/actions/runs/53188873930) passed; real service accessibility depends on the network. The installer and SHA-256 checksum are in Assets.

## What it does

- **Built-in VPN.** TUN and local SOCKS5/HTTP using sing-box, Xray and tun2proxy; import HTTPS subscriptions, links and supported config files; auto-tune for speed and stability.
- **Per-app routing and Kill Switch.** sing-box app selection, exclusions and blocking; protect against direct connections on TUN failure.
- **WARP / Zero Trust.** Separate accounts, isolated SOCKS5 and TUN, connection verification and preset recovery. See [WARP and VPN](docs/WARP-VPN.md).
- **Smart browser fallback (experimental).** Selected HTTPS domains try direct, then WARP, then VPN. Manual browser PAC setup keeps all other sites direct; disabled by default, no TUN or system route changes. [Guide](docs/SMART-BROWSER.md).

- **Service presets.** Choose YouTube, Discord & games, or Everything at once on the home screen.
- **Automatic selection.** Compares presets and compatible pairs across multiple finalist checks; continues the search if a candidate crashes. Try a video or voice call yourself to confirm the result.
- **Telegram.** A built-in bridge for the desktop client and for your phone over the local network.
- **Per-app routing.** Apply settings only to selected programs, or exclude them instead.
- **DNS.** Provider presets, your own IPv4 addresses, and split DNS for specific domains only.
- **Strategy watchdog.** Checks the connection periodically and can run automatic selection and switch presets when quality drops.
- **Diagnostics.** Check response times and view logs. You can also prepare a test report in the app.
- **Themes and languages.** Eight themes are included. The interface supports English, Russian and Ukrainian.
- **Tailscale.** A tab for the official client: status, connect/disconnect, exit-node picker, preferences, manual and automatic updates, sign-in by browser link or auth key. While an exit node is active, the bypass pauses automatically and resumes the same preset when the exit node is turned off. You can also switch the exit node from the tray icon menu.

## First launch

Download the [latest release](https://github.com/xrerobus/zapret2-tailscale/releases/latest). Version 1.7.5 requires **Windows 10 or 11, x64**.

1. Under **Assets**, download `zapret2-v1.7.5-windows-x64-setup.exe`. The accompanying `.sha256` file contains its checksum. Source code archives are not installers.
2. Fully exit the old version via the tray before upgrading, run the installer and approve the Windows prompt. The WinDivert network driver requires administrator privileges.
3. On **Home**, choose **YouTube**, **Discord & games** or **Everything at once**. If you already have a preset selected, press the round start button.
4. Click **Check now**, then try the feature you need. Play a YouTube video and skip ahead, or join a Discord voice channel and check that you can hear each other.

To **stop the bypass**, press the round button again. Closing the window hides it in the system tray and the app keeps running. To quit completely, right-click the tray icon and choose **Выход из программы** (Exit).

> Download builds from [GitHub Releases](https://github.com/xrerobus/zapret2-tailscale/releases). There are no file-sharing mirrors. The original upstream project is [mqclass/zapret2-gui](https://github.com/mqclass/zapret2-gui).

## Troubleshooting

| Symptom | What to try |
| --- | --- |
| YouTube responds but a video won't load | The card checks whether a particular address responds, not the video itself. Click **Pick automatically**, then replay the same video and skip ahead. |
| Discord text chat works but voice fails | Test audio in both directions in the same channel. Note the step where the connection fails. |
| The app reports a conflict or fails to start a preset | Open **Diagnostics & Logs** and save the first startup error. Check whether another copy of zapret or GoodbyeDPI is running. |
| A preset that worked yesterday stopped working | Repeat the check on the same network. Run automatic selection and compare the results before and after switching presets. |
| I can't find the Telegram tab | Open **Telegram** in the sidebar or press `Ctrl+4`. |

If the issue persists, [file a report](https://github.com/xrerobus/zapret2-tailscale/issues/new/choose). Please include your app and Windows versions, provider, built-in preset name and what happened after a restart. “YouTube thumbnails load and playback starts, but skipping ahead leaves the player buffering” gives me much more to work with than “nothing works.”

Expand a service card and click **Prepare feedback**. Add your own test result, review the text and copy it into the issue. The app never submits feedback automatically. The template excludes IP addresses, personal profile names and logs. Keep full logs, secrets and proxy links out of public reports.

## Customize your setup

Most of what you need is on **Home**. Turn on **Expert** at the bottom of the sidebar for advanced settings. Press `Ctrl+K` to search commands, screens and strategies.

| Goal | Where to look |
| --- | --- |
| Choose a preset or add a domain | Open **Presets & Hosts**. See the [configuration guide](CONFIG_GUIDE.md) for custom profiles. |
| Apply settings only to a browser and Discord | Configure per-app routing on **Home**. You can include or exclude specific programs. |
| Change DNS | In **Speed & DNS**, select a provider or enter custom IPv4 addresses. Split DNS applies the chosen servers only to the listed domains. |
| Check the connection periodically | Enable the strategy watchdog in **Settings**. If quality drops repeatedly, it can run automatic selection and change the preset. |
| Start at Windows sign-in | Enable **Autostart**. Windows requests administrator approval when a standard user signs in. |

<details>
<summary><strong>Full, strict and gaming modes</strong></summary>

- **Full** applies the strategy to traffic covered by the selected preset.
- **Strict** limits processing to the YouTube and Discord domain list.
- **Gaming** adds ports for games and voice chat.

The switch applies to compatible Flowseal and Lua presets. `zapret2 RU Ultimate` and custom profiles use their own settings.

</details>

<details>
<summary><strong>Connect Telegram on a computer or phone</strong></summary>

Choose **Telegram** in the sidebar. Enable the bridge, click **Open in Telegram** and confirm the connection in the client. Send a message and open a photo to check both functions.

To connect a phone, enable LAN access and scan the QR code. The phone needs network access to your computer. Keep the computer and bridge running while your phone uses them. Keep the QR code and link private because they contain connection details.

In **1.7.0**, you can add up to eight of your own Workers compatible with tg-ws-proxy. Stop the bridge and enter one domain per line without a path or port. Select a media route, click **Save routes** and restart the bridge. Direct mode ignores saved Workers.

</details>

## What's new in 1.7.1

The first fork build with the official Tailscale client integrated.

- **Tailscale tab.** Status, connect/disconnect, exit-node picker, client preferences, sign-in via a browser link or an auth key. Sign-in persists across restarts via unattended mode. The app downloads and silently installs the official Tailscale MSI after verifying the publisher signature; Tailscale's own auto-update is turned off so the app controls updates.
- **Automatic pause while an exit node is active.** When a Tailscale exit node is enabled, the bypass pauses; when it is turned off, the same preset resumes. The pause survives restarts, and status-fetch errors never change it.
- **Exit-node in the tray.** The tray icon menu now has an **Exit-node** submenu: "No exit node" plus the peers that can act as exit nodes. Picking a node pauses the bypass first and then switches Tailscale; on failure the pause is rolled back and the preset resumes. Offline peers are marked "(offline)".
- **Installer.** If Tailscale is missing or outdated, the fork installer installs the official MSI. Uninstalling the app never removes Tailscale or changes your tailnet.
- **The service updates with the app.** On launch of a newer version, a stale `zapret2-svc.exe` is restarted automatically and restores the running preset.

## What's new in 1.7.0

The sun doubles as the start button. In Expert mode, you can reorder or hide dashboard sections and choose which services to plot. Telegram has a dedicated tab, and each service card lets you prepare feedback.

Before automatic selection on Home or Diagnostics, choose YouTube, Discord or both. This controls candidate selection, recommendations and when quick mode stops. Partial results are marked separately. Discord checks cover Gateway and CDN; test voice calls in Discord itself.

Open **Expert → Speed & DNS → Test your DNS server** to compare response times with your system DNS and save a profile locally. You can test UDP, TCP, DoH, DoT or DoQ. Custom ports work with `dns.example.com:5353` and `[2001:db8::1]:5353`. For DoH, enter a full URL such as `https://dns.example.com:8443/dns-query`. Testing and saving a profile leave network settings intact. On Windows you can transfer IPv4 addresses tested over UDP on port 53 to the system DNS list.

Open **Settings → Theme** to choose from six dark themes and two light ones, Mist and Daylight. You can also preview the experimental Slate design and adjust the accent color independently.

On Windows, **Settings → Network and data savings** remembers successful checks for YouTube, Discord and both services separately for each network. Automatic selection checks the saved strategy for the selected goal first. Results stay current for seven days until settings or engine files change. You can name the current network or forget its profile. Enable data savings manually or let Windows' metered connection setting control it: response checks run less often, while automatic list downloads and the watchdog pause. Manual checks remain available. This reduces the app's background requests; it does not change video quality or your provider's billing rules.

<p align="center">
  <img src="assets/themes-en.png" width="820" alt="Themes including Dawn, Dusk, Aurora, Deep, Sakura, Graphite, Mist and Daylight" />
</p>

Download official builds from [GitHub Releases](https://github.com/xrerobus/zapret2-tailscale/releases). Quit the running version from the tray before installing an update. If you find a bug, please [report it in Issues](https://github.com/xrerobus/zapret2-tailscale/issues/new/choose).

## Other platforms

Windows is the primary platform. Linux and macOS builds currently support a smaller set of features.

**Linux** is in development. The `dev` branch includes a GUI and service using `nfqws2` and `nftables`. Changing system DNS and applying split DNS are currently unavailable. There is no stable Linux package yet.

**macOS 12+** has a separate interface with three `tpws` profiles and a domain list editor. It handles IPv4 TCP on ports 80 and 443. UDP, QUIC, Lua and per-app routing are unavailable.

<details>
<summary><strong>Install or remove a macOS test build</strong></summary>

In [macOS Build](https://github.com/xrerobus/zapret2-tailscale/actions/workflows/macos.yml), look for an available `arm64` build for Apple Silicon or `x86_64` for Intel. Move `zapret2.app` from the `.dmg` to Applications, open it and choose **Install helper**. Approve the macOS Installer prompt, choose a profile and press **Start**.

Closing the window hides it in the menu bar. Launch at login opens the interface. Start traffic handling separately from the app.

To uninstall, disable launch at login and choose **Remove helper**. Wait for Installer to finish, then remove the app. The domain list is stored separately in `~/Library/Application Support/zapret2/lists/domains.txt`.

[Build and test the port](docs/macos-port.md) · [Signing and opening development builds](docs/macos-signing.md)

</details>

## For developers

The UI uses React and TypeScript. Tauri 2 and Rust handle desktop integration and system commands. On Windows, `zapret2.exe` opens the UI, `zapret2-svc.exe` runs the background service and `zapret2-logon.exe` handles startup from a standard account.

<details>
<summary><strong>Preview the UI or build the Windows app</strong></summary>

For the browser demo, install Git and Node.js 22 LTS with npm. The demo uses simulated data and leaves system network settings alone.

```powershell
git clone https://github.com/xrerobus/zapret2-tailscale.git
cd zapret2-tailscale
npm ci
npm run demo
```

For a desktop build, install stable Rust and the [Tauri prerequisites for Windows](https://v2.tauri.app/start/prerequisites/). Stop the demo server and run these commands from the repository root.

```powershell
npm run lint
npm run build
node scripts/check-lua.mjs
cargo test --locked --manifest-path src-tauri/Cargo.toml
powershell -ExecutionPolicy Bypass -File scripts/setup_binaries.ps1
cargo build --release --locked --manifest-path src-tauri/Cargo.toml --bin zapret2-svc
cargo build --release --locked --manifest-path src-tauri/Cargo.toml
```

The desktop frontend builds into `dist/` and the demo into `dist-demo/`. Executables appear in `src-tauri/target/release/`. The [Windows packaging workflow](https://github.com/xrerobus/zapret2-tailscale/blob/main/.github/workflows/build.yml) renames `zapret2-supervisor.exe` to `zapret2.exe` and includes the engine, lists and runtime files needed to run the app.

For a clean build, the [setup script](https://github.com/xrerobus/zapret2-tailscale/blob/main/scripts/setup_binaries.ps1) verifies SHA-256 hashes for [zapret2 v1.0.9](https://github.com/bol-van/zapret2/releases/tag/v1.0.9) and [Flowseal 1.10.4](https://github.com/Flowseal/zapret-discord-youtube/releases/tag/1.10.4). Per-app routing uses [our zapret2 fork](https://github.com/mqclass/zapret2). Existing local binaries are not upgraded automatically.

</details>

## Help the project

The original zapret2-gui is maintained by [mqclass](https://github.com/mqclass/zapret2-gui) — bugs in the original app belong there. Bugs and suggestions for this fork (Tailscale integration): [fork Issues](https://github.com/xrerobus/zapret2-tailscale/issues/new/choose).

All features are free. [Voluntary contributions](SUPPORT.md) go to the upstream project to help pay for testing, servers and development.

Thanks to [bol-van](https://github.com/bol-van/zapret2) for the engine, [Flowseal](https://github.com/Flowseal/zapret-discord-youtube) and [kinlay0](https://github.com/kinlay0/zapret2-discord-youtube-strats) for strategies and lists, [valnesfjord](https://github.com/valnesfjord/tg-ws-proxy-rs) for the Telegram bridge, [medvedeff-true](https://github.com/medvedeff-true/Zapret-Gui) for UI ideas, and [Tailscale Inc.](https://github.com/tailscale/tailscale) for the official Tailscale client.

[MIT license](LICENSE) · [Third-party components and licenses](docs/THIRD_PARTY_NOTICES.md) · [Tailscale is a trademark of Tailscale Inc.](licenses/Tailscale-LICENSE.txt)