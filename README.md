<p align="center">
  <img src="docs/assets/readme/agentmochi.svg" width="72" height="72" alt="AgentMochi" />
</p>

<h1 align="center">AgentMochi</h1>

<p align="center">
  <strong>See how much AI quota you have left and when it resets, right on the Windows taskbar.</strong>
</p>

<p align="center">English · <a href="README.zh-CN.md">简体中文</a></p>

<p align="center">
  <a href="https://github.com/chukui2005/AgentMochi/releases/download/v0.0.22/AgentMochi-v0.0.22-windows-x64-setup.exe"><strong>Download for Windows x64</strong></a>
  · <a href="https://github.com/chukui2005/AgentMochi/releases/download/v0.0.22/AgentMochi-v0.0.22-windows-x64.zip">Portable ZIP</a>
  · <a href="https://github.com/chukui2005/AgentMochi/releases/tag/v0.0.22">v0.0.22&nbsp;pre-release</a>
  · <a href="docs/getting-started.md">Quick start</a>
</p>

<p align="center">
  <picture>
    <source media="(max-width: 600px) and (prefers-reduced-motion: no-preference)" srcset="docs/assets/readme/workflow-mobile-en.webp" />
    <source media="(max-width: 600px)" srcset="docs/assets/readme/dashboard-en.webp" />
    <source media="(prefers-reduced-motion: no-preference)" srcset="docs/assets/readme/workflow-en.webp" />
    <img src="docs/assets/readme/overview-en.webp" width="920" alt="The ring around the orange Claude icon shows the top arc dropping from 72% to 15% while the bottom stays at 49%. A Claude sprite yawns in the lower right. Clicking the ring opens a usage chart in the dashboard." />
  </picture>
</p>

<p align="center">
  <sub>The Claude Code ring shows your remaining 5-hour quota on top and your remaining 7-day quota below. A sprite appears for five seconds when an alert fires.</sub><br />
  <sub>Sample data · <a href="docs/assets/readme/workflow-en.webp">Watch the taskbar demo</a> · <a href="docs/assets/readme/overview-en.webp">Still image</a> · <a href="docs/getting-started.md#try-a-sprite">Install a sprite</a></sub>
</p>

Before a long coding session, hover over the taskbar ring to check your quota and reset time. Click to open the dashboard and switch between **Claude Code**, **OpenAI Codex** and **GitHub Copilot**, or check a **DeepSeek API** balance. AgentMochi is a Windows utility built in Rust with egui.

## Try a sprite

Open **Settings → Sprites**, choose a character and click **Install**. No account is required. Pick a yawn, slump or startle under **Preview**. Each animation disappears after five seconds.

Use **Select packs** to choose several and see the total download size. With a fresh reading, AgentMochi can suggest a matching sprite locally. Installing a pack leaves your monitoring preferences unchanged. [See which services trigger alerts](docs/getting-started.md#try-a-sprite) · [View the settings screen](docs/releases/sprites-en.png)

## Get your first reading

1. Quit any earlier tray instance. Run **Setup** (4.33 MiB) and open AgentMochi from Start, or extract the **ZIP** (5.64 MiB) and open `agentmochi.exe`.
2. For English, open **设置 → 通用**, select **English** and save. Select **Add account**, pick a service and give it a local name, such as `Work`. Enter a key only for a key-based service.
3. Open **Settings → Connections**. Check the destination or signed-in app, then authorize one test. Enable background monitoring separately where available.

**Development pre-release.** The provider integrations have been tested with offline samples. [Live account checks](docs/providers.md) are at **0 of 9**. Windows may show an unknown publisher. Compare your download with [SHA256SUMS](https://github.com/chukui2005/AgentMochi/releases/download/v0.0.22/SHA256SUMS) using the [verification guide](docs/getting-started.md#verify-a-download).

## What you can check

| Source | Reading | How it updates |
| --- | --- | --- |
| Claude Code | Five-hour and weekly limits, reset times | Configure the `statusLine` bridge, then read local samples |
| OpenAI Codex | Quota windows and available credits | Manual checks with your signed-in `codex.exe`. Approve each check. No background monitoring. |
| GitHub Copilot | Plan allowances and reset date | One-time check with a compatible `copilot-runtime.exe` |
| DeepSeek · Kimi (Moonshot AI) | API balances by currency | Test a saved key or opt in to monitoring |
| Zhipu GLM | Personal Coding Plan usage in China | Read the plan's reported units with a saved key |
| OpenRouter | Key limit, with account credits queried separately | Key limit by default, account query via CLI |
| New API · One API · Sub2API · Custom HTTPS | Relay balance or quota in the site's units | Review the destination and refresh manually |

Cursor and SiliconFlow China support local entries only. [Connection instructions and limitations](docs/getting-started.md#connect-a-service)

## Plan the next session

- **Find the next reset.** The 24-hour timeline puts upcoming resets in local time. Compare quota spent with time elapsed in each window.
- **Track token usage.** Import a `ccusage` daily JSON report for 7- and 30-day totals. Missing days and zero-use days stay distinct. [See a report](docs/assets/readme/usage-en.webp)
- **Keep track of renewals.** Record monthly or yearly subscriptions, see costs by currency and get a reminder before renewal.
- **Share your screen.** Privacy mode hides account names and amounts in the dashboard, taskbar and new alerts.

## Control what runs

**Settings → General → Start when I sign in** starts the tray app. Background queries and daily update checks each have their own permission. Windows DPAPI protects saved keys for your user account. Setup and ZIP share a local profile. Switching the displayed account leaves the provider's login and billing unchanged.

The ring shows the current provider’s icon. All nine icons work offline. Sprite animations download on demand. AgentMochi is an independent project with no affiliation to the listed providers.

## Documentation and development

[User guide](docs/getting-started.md) · [Install, update and roll back](docs/releases/distribution.md) · [Documentation index](docs/README.md) · [Roadmap](ROADMAP.md) · [Changelog](CHANGELOG.md)

On Windows x64 with the Rust stable MSVC toolchain, Visual Studio C++ Build Tools and the Windows SDK, run the following from the repository root.

```powershell
cargo build --release --workspace --locked
.\target\release\agentmochi.exe --version
```

[Build and test](docs/build.md) · [Report a problem](https://github.com/chukui2005/AgentMochi/issues) · [Apache-2.0 license](LICENSE) · [Third-party notices](docs/licenses.md)
