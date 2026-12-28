# AgentMochi for Windows

[Home](../README.md) · [简体中文](getting-started.zh-CN.md) · [All documentation](README.md) · [Download v0.0.22](https://github.com/chukui2005/AgentMochi/releases/tag/v0.0.22)

AgentMochi runs on Windows 10 and 11 x64. The current build is a **development pre-release**. Use the provider's own account page to confirm a reading before making a purchase or planning a large job.

## Install and open

| Choose | Start here | Keep in mind |
| --- | --- | --- |
| [Setup](https://github.com/chukui2005/AgentMochi/releases/download/v0.0.22/AgentMochi-v0.0.22-windows-x64-setup.exe) | Install for your Windows user and open **AgentMochi** from Start | Includes an uninstaller |
| [Portable ZIP](https://github.com/chukui2005/AgentMochi/releases/download/v0.0.22/AgentMochi-v0.0.22-windows-x64.zip) | Extract to its own folder and double-click `agentmochi.exe` | Keep this folder in place if you enable sign-in startup |

Both editions read the same Windows user profile. Quit an older copy from its right-click menu before switching. Reopening the program brings the dashboard forward. Closing the dashboard leaves the tray app running.

To change the language, open **设置 → 通用** (Settings → General), select **English** and save.

## Try a sprite

1. Open **Settings → Sprites**, choose a character and click **Install**. You can do this before adding an account. There is no archive to extract or preference to save.
2. For several characters, choose **Select packs**, tick the ones you want, review the total and click **Install selected**. **Recommended** selects matches for your current readings. You can adjust the list before installing.
3. Choose **Preview → Yawn**, **Slump** or **Startle**. Each clip has 60 frames and lasts five seconds. **Manage → Remove pack** frees space and keeps imported skins.

<p align="center">
  <img src="releases/sprites-en.png" width="720" alt="Sprite settings showing recommendations, installs and previews with sample data." />
</p>

**What triggers an alert?** For monitored Claude Code, DeepSeek and Kimi accounts, check **Show sprites on alerts** and save. The first reading sets a baseline. The sprite appears when risk crosses a threshold or escalates. Full screen, mute and Do Not Disturb suppress alerts. Codex supports repeated manual checks and ChatGPT sprite previews. It has no automatic alerts. Grok, Gemini, Doubao and Qwen currently support manual previews.

Suggestions use valid local readings and disappear in privacy mode. Only an install, repair or retry requests a pack from GitHub. Its filename identifies the sprite. After an interruption, use **Retry failed** to keep completed packs. [See all eight packs and sizes](releases/v0.0.21.md).

## Connect a service

Start with **Add account**. Choose the service, give the account a local name and save it. This records which account you want to see. Continue in **Settings → Connections** and select that account.

<p align="center">
  <img src="assets/readme/connections-en.webp" width="720" alt="Connections for a sample DeepSeek account. Authorize test and Allow monitoring are separate controls." />
</p>

| Service | First reading |
| --- | --- |
| **DeepSeek, Kimi, GLM, OpenRouter** | Supply the API key when adding the account. Verify the URL in Connections, then select **Authorize test**. Kimi reads Moonshot API balances. GLM reads the China personal Coding Plan. OpenRouter defaults to the key limit. A [separate CLI request](balance.md) can read account credits if permitted. |
| **Claude Code** | Select **Copy bridge JSON** and merge it into Claude Code's `settings.json`. Preserve any existing `statusLine` command with a [wrapper](quota.md). The bridge is silent. After Claude Code sends a rate-limit sample, select **Authorize test** to read it. |
| **OpenAI Codex** | Sign in to Codex first. Verify the full path to `codex.exe` or choose **Browse…**. Select **Authorize test**, confirm the current sign-in belongs to this local account, then **Confirm and run once**. Repeat whenever needed. Each check requires approval. Readings stay in memory for twice the refresh interval (six minutes by default) or until exit. Refreshing the dashboard does not query Codex. |
| **GitHub Copilot** | Use an installed, signed-in, compatible `copilot-runtime.exe`. Check its path and identity as above. A successful one-time SDK request saves a local usage snapshot. The runtime is supplied separately. |
| **Cursor, SiliconFlow China** | You can organize accounts locally. These entries currently have no live quota source. |

**For relays**, open **Settings → Relays → Add site**. Use a dedicated key and HTTPS URL. Review the destination and preview the units before saving. New API, One API, Sub2API and a [custom JSON mapping](releases/v0.0.17.md) are available. Refresh manually from **Manage site**. Keep keys out of URLs.

**For recurring checks**, select **Allow monitoring** in Connections for a supported key-based account or Claude Code. Select **Revoke** to stop. A test alone leaves monitoring off. **Settings → General → Start when I sign in** controls the tray app independently.

## Read the dashboard

The center icon identifies the provider. Claude Code uses the orange burst and DeepSeek uses the blue whale. The outer ring changes with the reading.

- **Hover** over the ring for remaining limits or the last known balance. A stale reading may need a new sample. A missing value does not imply zero.
- **Click** to inspect the trend. Open **24h resets** to compare upcoming reset times in your local timezone. The pace indicator compares quota used with time elapsed at the last valid sample.
- **Right-click** for settings and exit. If Windows cannot fit the ring inside the main taskbar, check the notification area and its overflow menu.

## See daily token totals

In **Settings → Usage → Daily**, import a `ccusage` daily JSON file. Review the preview before saving. The saved report contains dates and counts. Importing a new report replaces the previous one. AgentMochi does not scan conversations to build this chart.

<p align="center">
  <img src="assets/readme/usage-en.webp" width="720" alt="A sample seven-day token chart. November 26 has no report and November 28 has a confirmed zero." />
</p>

The 7- and 30-day ranges end on the report's last date. A dash means no report. A zero means a reported day with no usage. [Format and size limits](releases/v0.0.19.md)

## Share your screen safely

Turn on **Settings → General → Privacy mode** and save before sharing. Check the dashboard first. Account names and amounts are masked on the main surfaces and in new alerts. Old Windows notifications, command output, other apps and files remain visible. Management pages are hidden while privacy mode is on.

Windows DPAPI protects stored service and relay keys for the current user. Settings, sample history and account names are local data and may be readable on disk. Keep `%APPDATA%\AgentMochi` private. Uninstalling preserves the profile. [Local files](local-data.md)

## Verify a download

Windows may show an unknown publisher because these files have no Authenticode certificate. Download [SHA256SUMS](https://github.com/chukui2005/AgentMochi/releases/download/v0.0.22/SHA256SUMS) alongside the file you chose. In PowerShell in that folder, run the commands below, replacing the filename for the ZIP.

```powershell
Get-FileHash -Algorithm SHA256 -LiteralPath .\AgentMochi-v0.0.22-windows-x64-setup.exe
Get-Content -LiteralPath .\SHA256SUMS
```

Compare all 64 hexadecimal characters with the entry for that exact filename. Stop if the values differ. Matching checksums confirm the bytes against the list. They do not verify the Windows publisher.

## Update or go back

Open **Settings → Updates → Check for updates**. Daily checks are off by default. The app verifies the signed update manifest, the downloaded file size and SHA-256. You decide when to download and run the installer. After upgrading between installed versions, use **Restore previous version** in Start to roll back once. For ZIP builds, keep the previous folder. When changing paths, turn off sign-in startup in the old copy first, then enable it in the new one.

## If something looks wrong

| Symptom | Try this |
| --- | --- |
| The account exists but shows no reading | Check that it is enabled. Run a test in Connections and check the selected account and its source. |
| Claude Code is waiting or stale | Wait for a fresh quota event from Claude Code. Rereading the previous sample preserves its timestamp. |
| Codex or Copilot is missing | Use **Browse…** to choose the correct local executable. Verify the full path and the signed-in account before confirming. |
| Settings are obscured | Disable privacy mode under General, then save. |
| The icon is missing | Expand the primary taskbar, check hidden icons, or reopen AgentMochi to bring up the dashboard. |

[Report an issue](https://github.com/chukui2005/AgentMochi/issues) with the app version, Windows build, display scale, provider and steps to reproduce. Remove keys, account names, private URLs, configuration files and conversation content from your report.
