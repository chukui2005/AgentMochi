<p align="center">
  <img src="docs/assets/readme/agentmochi.svg" width="72" height="72" alt="AgentMochi" />
</p>

<h1 align="center">AgentMochi</h1>

<p align="center"><strong>An open-source AI usage monitor for the Windows taskbar.</strong></p>

<p align="center">Hover over the ring to check your remaining quota. A sprite appears when you’re running low. Click the ring to see usage trends and reset times across accounts.</p>

<p align="center">English | <a href="README.zh-CN.md">简体中文</a></p>

<p align="center">
  <a href="https://github.com/chukui2005/AgentMochi/releases/download/v0.1.2/AgentMochi-v0.1.2-windows-x64-setup.exe"><strong>Windows x64 installer</strong></a>
  · <a href="https://github.com/chukui2005/AgentMochi/releases/download/v0.1.2/AgentMochi-v0.1.2-windows-x64.zip">Portable ZIP</a>
  · <a href="https://github.com/chukui2005/AgentMochi/releases/tag/v0.1.2">v0.1.2 Stable</a>
  · <a href="docs/getting-started.md">User guide</a>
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
  <sub>Sample data · Claude Code’s five-hour quota drops from 72% to 15% while its weekly quota stays at 49%. <a href="docs/assets/readme/overview-en.webp">View still image</a></sub>
</p>

## Check usage from the taskbar

- **Taskbar.** The center icon identifies the service. The shorter the arc, the less quota remains. For Claude Code, the top arc shows the five-hour window and the bottom arc shows the weekly window.
- **Multiple providers.** In [Settings → Taskbar](docs/getting-started.md), select providers to show side by side or rotate every 10 seconds. Choose a ring, a number or a progress bar.
- **Sprite alerts.** A sprite appears for five seconds when your quota runs low. AgentMochi skips the Windows banner for the same alert.
- **Dashboard.** Click the ring to compare accounts. Open **24h resets** to see which account resets first, in your local time.

## Download and install

On Windows x64, run the [installer](https://github.com/chukui2005/AgentMochi/releases/download/v0.1.2/AgentMochi-v0.1.2-windows-x64-setup.exe) and open AgentMochi from Start. For the [portable version](https://github.com/chukui2005/AgentMochi/releases/download/v0.1.2/AgentMochi-v0.1.2-windows-x64.zip), extract the ZIP and double-click `agentmochi.exe`. Quit the old tray app before upgrading.

Upgrading from the Beta? Open **Settings → Updates**. This release was tested on Windows 11 and only offers stable updates.

Windows may show an “Unknown publisher” warning because the installer and app have no Authenticode certificate. [Verify your download](docs/getting-started.md#verify-a-download).

If the app opens in Chinese, go to **设置 → 通用**, choose **English** and save.

## Connect an account

Choose a service and name it in **Settings → Add account**. Saving a Codex or DeepSeek account opens its **Connections** page. Verify the source and choose a one-time check or automatic monitoring.

| Service | What you can check | How to connect |
| --- | --- | --- |
| Claude Code | Five-hour and weekly limits, reset times | Set up the `statusLine` bridge to read quota from Claude Code |
| OpenAI Codex | Remaining quota by window, available credits | Sign in to Codex with ChatGPT and review the suggested `codex.exe` path |
| GitHub Copilot | Plan allowances, reset date | Select a compatible, signed-in `copilot-runtime.exe` |
| DeepSeek | Balance by currency and API availability | Enter the API key and select **Allow one check** or **Allow monitoring** |
| Kimi (Moonshot AI) | API balance | Enter your API key when adding the account |
| Zhipu GLM | Personal Coding Plan usage in China | Enter your API key when adding the account |
| OpenRouter | Limit on an individual key | Enter your API key when adding the account |

Codex and DeepSeek have been checked with live accounts. The other services in the table have been tested with offline samples. Cursor and SiliconFlow China support local records only. [See connection details](docs/getting-started.md#connect-a-service).

### Monitor Codex or Copilot automatically

Verify the full program path and signed-in account, then choose **Enable monitoring** and confirm. After the first successful reading, AgentMochi refreshes every three minutes by default. Choose **Refresh now** for an immediate reading. If you only want to try it, choose **Check once** instead of enabling monitoring.

You can monitor one sign-in per service. Stop monitoring before switching accounts or workspaces, then authorize the new sign-in. If monitoring pauses after an update, [check the program and sign-in](docs/getting-started.md#if-something-looks-wrong) before enabling it again.

[Connection instructions for each service and relay](docs/getting-started.md#connect-a-service)

## Try a sprite

Open **Settings → Sprites**, install any of the eight packs and choose **Preview**. You can try **Yawn**, **Slump** and **Startle** before adding an account.

For automatic alerts, enable monitoring for the account, turn on **Show sprites on alerts** and save. **Claude Code, Codex, DeepSeek and Kimi** support sprite alerts. Codex uses the ChatGPT sprite. The other four packs are available for preview.

## Screen sharing

Usage history stays on your PC. Before sharing your screen, enable [privacy mode](docs/getting-started.md#share-your-screen-safely) in **Settings → General** to hide account names and amounts on the dashboard and in new alerts.

[User guide](docs/getting-started.md) · [Report a problem](https://github.com/chukui2005/AgentMochi/issues) · [Contributing](CONTRIBUTING.md#english-quick-start) · [Apache-2.0 license](LICENSE) · [Third-party notices](docs/licenses.md)
