# AgentMochi for Windows

[Home](../README.md) · [简体中文](getting-started.zh-CN.md) · [All documentation](README.md) · [Download the latest stable release](https://github.com/chukui2005/AgentMochi/releases/latest)

**AgentMochi** runs on Windows x64. Use the provider's own account page to confirm a reading before making a purchase or planning a large job.

## Install and open

Open **Assets** on the [latest release](https://github.com/chukui2005/AgentMochi/releases/latest) and choose by filename.

| Choose | Start here | Keep in mind |
| --- | --- | --- |
| Installer `…-windows-x64-setup.exe` | Install for your Windows user and open **AgentMochi** from Start | Includes an uninstaller |
| Portable `…-windows-x64.zip` | Extract to its own folder and double-click `agentmochi.exe` | Keep this folder in place if you enable sign-in startup |

Both editions read the same Windows user profile. Quit an older copy from its right-click menu before switching. Reopening the program brings the dashboard forward. Closing the dashboard leaves the tray app running.

To change the language, open **设置 → 通用** (Settings → General), select **English** and save.

## Try a sprite

1. Open **Settings → Sprites**, choose a character and click **Install**. You can do this before adding an account. There is no archive to extract or preference to save.
2. For several characters, choose **Select packs**, tick the ones you want, review the total and click **Install selected**. **Recommended** selects matches for your current readings. You can adjust the list before installing.
3. Choose **Preview → Yawn**, **Slump** or **Startle**. Each clip has 60 frames and lasts five seconds. **Manage → Remove pack** frees space and keeps imported skins.

<p align="center">
  <img src="releases/sprites-en.png" width="720" alt="Sprite settings showing recommendations, installs and previews with sample data." />
</p>

**What triggers an alert?** For monitored Claude Code, Codex, DeepSeek and Kimi accounts, check **Show sprites on alerts** and save. The first reading sets a baseline. The sprite appears when risk crosses a threshold or escalates. Full screen, mute and Do Not Disturb suppress alerts. Codex alerts use the ChatGPT sprite. Grok, Gemini, Doubao and Qwen currently support manual previews.

Open **Settings → Alerts**, choose a display, then click or drag the marker to position alerts. Use **Preview text** to try it without an account or skin. Click **Save** to apply the position to sprites and text alerts.

AgentMochi shows one alert for about five seconds. If a sprite cannot play, the app uses the **Text alerts when no sprite is shown** setting. Version 0.1.2 and earlier use Windows banners for text alerts.

Suggestions use valid local readings and disappear in privacy mode. Only an install, repair or retry requests a pack from GitHub. Its filename identifies the sprite. After an interruption, use **Retry failed** to keep completed packs. [See all eight packs and sizes](releases/v0.0.21.md).

## Connect a service

The local Codex app and DeepSeek connections have been verified with live accounts. Codex OAuth, Claude Code, GitHub Copilot, Kimi, GLM and OpenRouter have been tested with offline samples only.

In **Add account**, choose a service, give the account a name and save. Codex and DeepSeek open the new account in **Connections**. For other services, select the account in **Settings → Connections**. Saving an account does not start a query.

<p align="center">
  <img src="assets/readme/deepseek-en.png" width="720" alt="A sample DeepSeek account with separate controls for a one-time check and ongoing monitoring." />
</p>

| Service | First reading |
| --- | --- |
| **DeepSeek** | Enter your API key when adding the account. Verify `https://api.deepseek.com/user/balance` and choose **Allow one check**. Select **Allow monitoring** for automatic updates. |
| **Kimi, GLM, OpenRouter** | Supply the API key when adding the account. Verify the URL in Connections, then select **Allow one check**. Use a Kimi China key for the available API balance. GLM reads the China personal Coding Plan. OpenRouter defaults to the key limit. A [separate CLI request](balance.md) can read account credits if permitted. |
| **Claude Code** | Select **Copy bridge JSON** and merge it into Claude Code's `settings.json`. Preserve any existing `statusLine` command with a [wrapper](quota.md). The bridge is silent. After Claude Code sends a rate-limit sample, select **Read local sample**. |
| **OpenAI Codex** | Sign in to Codex with ChatGPT. Check the suggested path to `codex.exe` or select [OAuth](#codex-oauth). One-time readings stay in memory for up to two refresh intervals or until exit. |
| **GitHub Copilot** | Install and sign in to a compatible `copilot-runtime.exe`. Verify the path and enable monitoring or choose **Check once**. Both save a local usage snapshot. |
| **Cursor, SiliconFlow China** | You can organize accounts locally. These entries currently have no live quota source. |

**For relays**, open **Settings → Relays → Add site**. Use a dedicated key and HTTPS URL. Review the destination and preview the units before saving. New API, One API, Sub2API and a [custom JSON mapping](releases/v0.0.17.md) are available. Refresh manually from **Manage site**. Keep keys out of URLs.

### Codex OAuth

If Codex stores your sign-in in a local `auth.json` file, you can check your quota while Codex is closed. If you use a system keyring, keep **Local app** and verify the detected path or select **Browse…** to locate `codex.exe`.

1. Choose your Codex account in **Settings → Connections**. If you already monitor it, choose **Stop monitoring** first. Your history stays on this PC.
2. Select **OAuth**. For a single reading, choose **Check once → Confirm and run once**. For recurring checks, choose **Enable monitoring → Confirm monitoring** separately.
3. After confirmation, AgentMochi reads the local sign-in and sends the access token and workspace ID to `chatgpt.com` to check usage. Codex handles sign-in and renewal. Keep your login file private. You never need to paste a token.

If the sign-in expires, open Codex to renew it for the same account, then choose **Refresh now**. If monitoring has paused, verify the workspace, stop monitoring and authorize again. [View the confirmation screen](reviews/codex-oauth/confirm-en.png).

### Automatic refresh

<p align="center">
  <img src="releases/runtime-en.png" width="720" alt="Example Copilot connection with a 180-second interval and buttons to refresh, stop monitoring or view details." />
</p>

- **Codex and GitHub Copilot**. In **Connections**, verify the selected source and current sign-in, then choose **Enable monitoring → Confirm monitoring**. After the first successful reading, the tray app checks every three minutes by default. Choose **Refresh now** or **Stop monitoring** at any time.
- **API keys and Claude Code**. Choose **Allow monitoring** on the same page. Select **Revoke** to stop. Claude Code needs fresh samples from its status line.

A one-time check cannot enable or resume monitoring. **Start when I sign in** controls tray startup separately. Quitting the app pauses checks until you open it again.

Codex and Copilot each support one monitored sign-in. Stop monitoring before switching accounts or workspaces, then approve the intended account. Older Codex versions may omit the workspace name. Workspaces with the same name and email may be indistinguishable. Use separate local accounts for separate histories.

**Codex from the Microsoft Store** can keep monitoring after an in-place update. At the next check, AgentMochi verifies the registered package and your sign-in. If the program is temporarily unavailable, it retries automatically. Approve the program again if monitoring has already paused or you replaced a standalone Codex, npm or Copilot executable.

Windows DPAPI protects the approved path and login fingerprint. Usage history stays on this PC. Stopping monitoring removes the binding and leaves history subject to normal retention.

## Read the dashboard

In **Settings → Taskbar**, choose one or more accounts under **Accounts**, select a display mode and a style, then click **Save**. **Auto** picks one account. **Rotate · 10 s** cycles through your selection and pauses on hover. **Side by side** shows them together. If space runs low, AgentMochi switches to a row of rings, then a single rotating ring until the full row fits again.

**Usage ring** shows remaining quota around the service icon. **Single line** puts the percentage or balance beside it. **Progress bar** adds a line when the remaining percentage is known. For example, choose **Side by side** and **Single line** to see your Codex percentage and DeepSeek balance together.

- **Hover** over the taskbar indicator for remaining limits or the last known balance. A stale reading may need a new sample. A missing value does not imply zero.
- **Click** to inspect the trend. Open **24h resets** to compare upcoming reset times in your local timezone. The pace indicator compares quota used with time elapsed at the last valid sample.
- **Right-click** for settings and exit. If Windows cannot fit the ring inside the main taskbar, check the notification area and its overflow menu.

**Recent use.** If quota falls from 60% to 54% in 15 minutes, the rate is 24 percentage points per hour (24 pp/h). Select a period to see its rate beside the chart title. If this pace would empty the quota before reset, the footer estimates how long it may last. [How estimates work](panel.md#近期消耗速度)

## See daily token totals

In **Settings → Usage → Daily**, import a `ccusage` daily JSON file. Review the preview before saving. The saved report contains dates and counts. Importing a new report replaces the previous one. AgentMochi does not scan conversations to build this chart.

<p align="center">
  <img src="assets/readme/usage-en.webp" width="720" alt="A sample seven-day token chart. November 26 has no report and November 28 has a confirmed zero." />
</p>

The 7- and 30-day ranges end on the report's last date. A dash means no report. A zero means a reported day with no usage. [Format and size limits](releases/v0.0.19.md)

## Share your screen safely

Turn on **Settings → General → Privacy mode** and save before sharing. You can also right-click the indicator and choose **Privacy mode**. The item is disabled while windows update. Reopen the menu and check for a tick, then verify the dashboard before sharing. Quota percentages stay visible. Account names and amounts are masked on the main surfaces and in new alerts. Old Windows notifications, command output, other apps and files remain visible. Management pages are hidden while privacy mode is on.

Windows DPAPI protects stored service and relay keys for the current user. Settings, sample history and account names are local data and may be readable on disk. Keep `%APPDATA%\AgentMochi` private. Uninstalling preserves the profile. [Local files](local-data.md)

## Verify a download

Windows may show an unknown publisher because these files have no Authenticode certificate. Save `SHA256SUMS` from the same release as your download. In PowerShell in that folder, run the commands below using your actual filename.

For the v0.1.4 example below, the matching files are the [installer](https://github.com/chukui2005/AgentMochi/releases/download/v0.1.4/AgentMochi-v0.1.4-windows-x64-setup.exe), [portable ZIP](https://github.com/chukui2005/AgentMochi/releases/download/v0.1.4/AgentMochi-v0.1.4-windows-x64.zip) and [SHA256SUMS](https://github.com/chukui2005/AgentMochi/releases/download/v0.1.4/SHA256SUMS).

```powershell
Get-FileHash -Algorithm SHA256 -LiteralPath .\AgentMochi-v0.1.4-windows-x64-setup.exe
Get-Content -LiteralPath .\SHA256SUMS
```

Compare all 64 hexadecimal characters with the entry for that exact filename. Stop if the values differ. Matching checksums confirm the bytes against the list. They do not verify the Windows publisher.

## Update or go back

Starting in v0.1.5, installed copies check daily and download updates in the background by default. Existing preferences are preserved. Turn off **Settings → Updates → Download updates automatically** to check and download manually. A normal exit never installs an update.

- **Installed app** — When a red dot appears, open **Updates → Restart and update**. On v0.1.3 or v0.1.4, first download the installer and confirm **Install and restart**. For v0.1.2 or earlier, quit the tray app and run the installer. After upgrading, use **Restore previous version** in Start to roll back once.
- **Portable ZIP** — If you start AgentMochi at sign-in, turn that option off first. Quit the app, extract the ZIP to a new folder and keep the old folder for rollback. Open the new copy and turn sign-in startup back on if needed.

Starting with v0.1.4, AgentMochi switches to GitHub Releases if the GitHub API rate limit is reached. If your current version cannot check for updates, [download the release directly](https://github.com/chukui2005/AgentMochi/releases/latest). If the folder button fails, open `%LOCALAPPDATA%\AgentMochi\updates` in File Explorer. [Troubleshoot updates](releases/distribution.md#english).

## If something looks wrong

| Symptom | Try this |
| --- | --- |
| The account exists but shows no reading | Check that it is enabled. Run a test in Connections and check the selected account and its source. |
| Claude Code is waiting or stale | Wait for a fresh quota event from Claude Code. Rereading the previous sample preserves its timestamp. |
| A rejected key paused monitoring | In **Connections**, use **Update key** to save a new key for the same account. Choose **Allow one check** to verify it, then **Reauthorize** to resume. If monitoring is active, revoke it before changing the key. |
| Codex or Copilot paused after an update or sign-in change | Stop monitoring, verify the selected source and sign-in, then enable monitoring again. |
| Codex returns no limits | Check your ChatGPT sign-in. If you use OAuth, [check where Codex stores the sign-in](#codex-oauth). An API key alone cannot show subscription limits. |
| DeepSeek reports an unavailable API or an unconfirmed balance | Totals include grants and top-ups. Each currency is separate. A reported balance can remain visible if the API is unavailable. Retry later if a total is missing. |
| Codex or Copilot is missing | Use **Browse…** to choose the correct local executable. Verify the full path and the signed-in account before confirming. |
| Settings are obscured | Disable privacy mode under General, then save. |
| The icon is missing | Expand the primary taskbar, check hidden icons, or reopen AgentMochi to bring up the dashboard. |

[Report an issue](https://github.com/chukui2005/AgentMochi/issues) with the app version, Windows build, display scale, provider and steps to reproduce. Remove keys, account names, private URLs, configuration files and conversation content from your report.
