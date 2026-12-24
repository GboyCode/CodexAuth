<img src="site/assets/codex.svg" width="84" alt="CapySwitch" />

# CapySwitch

[中文](README.md) · [Downloads](https://github.com/GboyCode/CodexAuth/releases) · [0.3.0 upgrade guide](docs/releases/0.3.0.md)

**CodexAuth is now CapySwitch.** Look for the new capybara icon. Manage Codex and Antigravity accounts and quotas in the panel and widget on Windows and macOS.

![CapySwitch upgrade with example accounts](site/assets/panel-settings.png)

## Upgrade from CodexAuth

> **Windows users** If other files share the old CodexAuth installation folder, back them up elsewhere and verify the backup. Some older uninstallers can remove the entire folder. You can upgrade without running the old uninstaller. Installing CapySwitch leaves that uninstaller in place.

1. Quit CodexAuth from the tray or menu bar. Install CapySwitch separately. Existing Coding Auth installations can reuse their folder and account store.
2. With the same computer and OS user, choose Import on first launch or later under More. Allow Keychain access on Mac when prompted.
3. Check your saved accounts, names and active login. Valid credentials carry over. The original library and current Codex login stay in place. Retry failed entries and sign in again for expired credentials. For a different machine use password-protected Codex exports.
4. Disable the old login item and enable CapySwitch at login if desired. Avoid running both apps together.

## Antigravity support

![Antigravity sample accounts](site/assets/panel-accounts.png)

Install the [official agy CLI](https://antigravity.google/docs/install/) to add Google accounts and check five-hour and weekly Gemini quotas. You can also save an existing local login. Optional switching verifies a standby account and shows a cancellable countdown. Resume Antigravity tasks manually. Codex recovery applies to eligible interruptions.

## Account storage and transfers

If Windows restores the system drive on each reboot, installing on another drive still leaves the account store in the user profile. Version 0.3.3 uses a fixed data directory. Use **More → Export credentials** to save encrypted files on a persistent drive and import them after a reset. The export excludes settings, chats and recovery history. A raw copy of the account directory depends on the original Windows user's DPAPI keys.

The shared data root is `%APPDATA%\coding-auth` on Windows and `~/Library/Application Support/coding-auth` on macOS. Codex uses `accounts.json`, `accounts/` and `backups/`. Antigravity uses `antigravity/vault.json` and keeps a current copy plus up to two earlier copies under `antigravity/backups/`. Windows DPAPI or a key from the macOS Keychain protects credentials. Account names, email addresses and quota metadata remain readable. Keep these folders private.

- Quit the old version before upgrading. On Windows the app reads the former `%LOCALAPPDATA%\Coding Auth\Antigravity\vault.json` once and adds missing accounts. Existing entries in the new vault take precedence. The original stays in place and is no longer synced. On Mac the app reuses the existing folder.
- If the Antigravity file is missing or malformed, the app tries the latest readable backup and keeps any damaged file. Deleting an account clears its historical copies. A newer format or an access error stops writes. If access was denied, use **Retry access** on the Antigravity Accounts tab.
- To transfer accounts, save any unsaved Antigravity login. Choose **More → Export credentials** for one or both providers. Each account gets a separate password-encrypted `.codingauth` file. Import up to 100 files together with the same password, including legacy Codex files. Importing preserves active logins, skips existing Antigravity accounts and asks before replacing inactive Codex credentials.
- Quota checks use isolated temporary agy CLI profiles. Temporary plaintext credentials are removed on completion, with cleanup retried on launch after interruptions. A failed check labels the last quota as cached. Expired credentials may require signing in again.

## Safety Boundary

Saved accounts are encrypted locally. Switching changes the actual client login. Save your work before enabling client restarts. Sign-in and quota checks connect to the provider. Use your own accounts and review the [terms](https://antigravity.google/terms/). This independent project is unaffiliated with OpenAI and Google.

## Development

Use Node.js, Rust and Tauri 2. Run `npm ci`, `npm run verify`, install Playwright Chromium and run `npm run test:ui`. Build with `npm run pack:mac` or `npm run pack:win` on the target platform. See [release channels](docs/releases/channels.md). Process detection uses work from [CoGravity](https://github.com/keithligh/CoGravity) ([license](src/ui/CoGravity-LICENSE.txt)).

<details>
<summary>Archived CodexAuth Switch guide · previous features, paths and installation steps</summary>

## Who It Is For

- Users who manage multiple Codex App login accounts on Windows or macOS.
- Users who want to switch the active OpenAI Codex / Codex App account quickly.
- Users who want to safely save and restore local `~/.codex/auth.json` login snapshots.
- Users who want to view local session quota, weekly quota, remaining resets.
- Users who want a live quota check before switching to a standby account.

## Search Keywords

Codex account switcher, Codex multi account, Codex App account manager, OpenAI Codex account switcher, Codex auth.json switcher, Codex local login manager, Codex quota viewer, Codex Windows macOS desktop app, Codex DPAPI Keychain encryption, Codex local quota tracking, Codex local history read-only.

## Features

- **Sign-in and account management**: official browser authentication from the panel, automatic encrypted import without logging out, existing-login import, account names and switching.
- **Credential protection and migration**: Windows DPAPI / macOS Keychain snapshots, backups before changes, password-encrypted `.codexauth` import/export, and stale-credential warnings.
- **Automatic recovery (Windows and macOS, opt-in)** verifies standby quota and resumes eligible tasks and goals. Windows also supports starting the countdown immediately when ordinary quota runs out.
- **Account selection**: Plus, five-hour Business, then weekly-only Business. Older snapshots showing at most 2% remaining are rechecked last.
- **Quota overview** shows session and weekly balances, reset times and saved account snapshots.
- **Widget and privacy display**: main window, tray and quick-switch widget; hide emails in the quota overview and expand credential-storage or compatibility details.
- **Updates and project links**: checks on startup and prompts when a newer release is available, with manual checks, GitHub and developer WeChat links.

Windows keeps its desktop widget. On macOS the outer menu bar ring shows the remaining session quota and the inner ring shows the remaining weekly quota. Hover for percentages, account and snapshot time, or click to open the account panel. Both platforms support optional automatic recovery. Enabling it watches paginated Codex turns for quota failures. A compatible desktop with thread queue support is required. New installations default to a five-second countdown. Windows recovery opens the original chat before sending the continuation. If a completed turn uses the last of the five-hour or weekly allowance, a live quota check precedes the countdown. The switcher then returns to the completed chat without submitting another message. The macOS menu bar refreshes the current account’s local snapshot every minute with immediate manual refresh; when SQLite has no quota snapshot, at most five recent session files are read. Native macOS sign-in, Keychain, Tahoe icons and menu bar interactions still require end-to-end testing.

## Screenshots

| Main Window | Floating Quick View |
| --- | --- |
| ![CodexAuth Switch main window screenshot](docs/assets/screenshot-dashboard.png) | ![CodexAuth Switch floating widget screenshot](docs/assets/screenshot-widget.png) |

## Safety Boundary

CodexAuth Switch is intentionally scoped to the local Codex login file and the app's own storage directory.

### Files It Writes

- `~/.codex/auth.json`
  - The active local login file used by Codex App.
  - During account switching, the app replaces this file with a saved account snapshot.
- `~/.codex/config.toml`
  - Ensures the top-level setting contains `cli_auth_credentials_store = "file"` so current Codex releases continue using switchable `auth.json` credentials.
  - Creates a timestamped `config.toml.codexauth-backup-*` copy in the same directory before changing the file.
- App account metadata: `%APPDATA%\codex-auth-switcher\accounts.json` on Windows; `~/Library/Application Support/codex-auth-switcher/accounts.json` on macOS.
- Encrypted account snapshots: `%APPDATA%\codex-auth-switcher\accounts\*.dpapi` on Windows; `~/Library/Application Support/codex-auth-switcher/accounts/*.keychain` on macOS.
- Encrypted backups created before operating on the active account: `%APPDATA%\codex-auth-switcher\backups\*.dpapi` on Windows; `~/Library/Application Support/codex-auth-switcher/backups/*.keychain` on macOS.

### Files It Only Reads

- `~/.codex/auth.json`
  - Used to import the current login and identify the account.
- `~/.codex/sessions/**/rollout-*.jsonl`
  - Used for local usage and quota snapshot calculation.
- `~/.codex/session_index.jsonl`
  - Used to enrich local session metadata when available.
- `~/.codex/logs_2.sqlite`
  - Opened in read-only mode to read local Codex quota events.

### What It Does Not Do

- It does not directly rewrite existing conversation logs; opt-in recovery lets Codex receive continuation messages and append normal task records.
- It does not delete `~/.codex/sessions`.
- It does not write to `logs_2.sqlite`.
- It does not upload credentials, account data, logs or usage to the project author or third parties. User-triggered official sign-in and continuation communicate with OpenAI through Codex.
- Codex renews the active login. CodexAuth synchronizes the latest `auth.json` into encrypted snapshots and supports read-only online quota checks on macOS.
- Standby quota reads send the access token and workspace ID to `https://chatgpt.com/backend-api/wham/usage`. A manual refresh also reads the reset balance from `wham/rate-limit-reset-credits` on the same host. Only opt-in reset recovery can call `/consume`. Refresh credentials go to `https://auth.openai.com/oauth/token`. No conversation or usage logs are sent, and redirects are refused.

Features that intentionally affect Codex App runtime state include account switching, reauth, deleting the active account, restarting Codex App, and opt-in automatic switching and continuation. These actions may update `config.toml`, replace or remove the current `auth.json`, and restart Codex App so the new local login state takes effect. Automatic continuation also asks the local Codex interface to verify the active account's quota and send a continuation prompt; Codex itself performs the associated service requests.

## How It Works

### Account Identification

When importing the current login, the app reads `~/.codex/auth.json` and validates that it matches Codex App's ChatGPT login format.

It parses JWT payloads locally and extracts fields such as email, user ID, and workspace/account ID. Account matching does not rely on a single claim. It combines personal identity and workspace identity when possible, because one person can belong to multiple workspaces and one workspace can contain multiple users.

### Credential Storage

Saved account snapshots are encrypted with Windows DPAPI or the existing v10 format with a key from macOS Keychain. During panel sign-in, the official helper temporarily stores plaintext `auth.json` under `login-sessions/login-*` in the app data directory. These files are removed after import, cancellation or failure; the next app launch retries cleanup of leftovers.

Windows uses `DataProtectionScope.CurrentUser`; macOS uses the current user's Keychain.

This binds encrypted snapshots to the current operating-system user. Other users, machines, or operating systems cannot directly decrypt them.

Saved account snapshots are stored in:

- Windows: `%APPDATA%\codex-auth-switcher\accounts`
- macOS: `~/Library/Application Support/codex-auth-switcher/accounts`

Backups created before operating on the active login are stored in:

- Windows: `%APPDATA%\codex-auth-switcher\backups`
- macOS: `~/Library/Application Support/codex-auth-switcher/backups`

Codex renews the active account, and CodexAuth watches and encrypts the latest `auth.json`. Standby credentials can renew during scheduled keep-alive or quota checks when the access token expires within five minutes, or the last renewal is older than seven days or unknown. A quota HTTP 401 permits one renewal and retry. Renewal shares the account-mutation queue with switching, importing and deletion. Replacement credentials are atomically encrypted before further queries or mutations; failed writes retain the pending replacement, block account changes and are retried before exit.

Renewal does not guarantee a permanent login. Definitively expired, revoked or reused refresh tokens require sign-in again; network errors and rate limits retain credentials and back off. An inactive account may still need a new sign-in. Separate sign-ins per machine are recommended because concurrent refresh-token rotation on different machines can invalidate saved copies.

The newest 60 encrypted backups are retained. Atomic-write temporary files older than one hour are cleaned at startup so long-running switching and usage tracking do not create unbounded cache growth.

### Account Switching Flow

When switching accounts, the app:

1. Decrypts and validates the target snapshot and identity.
2. Checks for conflicts before stopping the desktop and its app-server when restart is enabled, or requires clients to be closed first. Manual switching on Windows lists conflicting CLI or daemon processes by name, PID and path, with options to cancel or end them and continue. Automatic switching reports conflicts without ending independent processes.
3. Reads the final old credential, saves it, and creates an encrypted backup; backup failure blocks replacement.
4. Writes an encrypted journal, verifies Codex has exited and atomically replaces each affected project, backup, login and installation file.
5. Verifies the files, commits the account index and starts Codex if enabled.

After an interruption, the next launch uses the index commit ID to decide whether to roll back. Recovery only rewrites files that still match the interrupted switch. A conflict preserves the external change and the encrypted `switch.pending` journal.

On Windows, restart stops the desktop process group belonging to the Codex installation. On macOS, it detects the current `ChatGPT` or legacy `Codex` application process, waits for it to exit, and relaunches it through Launch Services.

The Windows conflict dialog defaults to Cancel, preserving the current account and Codex windows. Ending conflicting processes interrupts their tasks. The app rechecks executable paths and start times before ending them; unverifiable processes or shutdown failures stop the switch with a clear message.

### Reauth Flow

If a saved account's refresh token becomes invalid, the app can start a reauth flow:

1. Stop the desktop and its app-server and verify no other Codex clients remain.
2. Encrypt a backup of the final `auth.json`, then remove the current login; stop if backup fails.
3. Start Codex App.
4. Let the user complete the official login flow inside Codex App.
5. After Codex App writes a fresh `auth.json`, CodexAuth Switch watches for it and saves it back to the matching account.

This does not bypass or replace official login. The real login still happens inside Codex App.

### Resume after a manual switch and clear a local account

- Enable resume in the panel, widget or settings. The preference persists across restarts and applies to the tray as well. Confirm the destination and task count before restarting Codex. Only eligible quota or sign-in interruptions from the last 30 minutes can resume.
- If the new account also lacks quota, CapySwitch checks other standby accounts. A positive countdown lets you cancel each switch. Manual recovery skips previously tried accounts, never spends reset credits and stops with a notice when no verified account is available.
- Clearing a local account requires a second, typed confirmation. Clearing the active account closes Codex and removes the matching `auth.json` without creating a logout backup. Clearing a standby account leaves the current login intact.
- This operation removes matching vault entries and identifiable backups. It cannot revoke remote sessions. Sign out of all devices if credentials may have been exposed.

### Automatic Switching and Continuation

Automatic switching is off by default. When enabled, normal checks run about every three seconds. An estimate in the widget or a cached percentage alone cannot trigger a restart.

On Windows, enable **Switch as soon as quota runs out** to start the countdown on confirmed exhaustion of ordinary Codex quota. CapySwitch verifies a standby account before closing Codex. If none is available it keeps the current login and checks again in one minute. This mode suspends reset cards and skips the wait for unrelated tasks or queued messages. **Running work may be interrupted.** Independent CLI processes and unverified clients still block the restart. Cancel with Esc to dismiss that exhaustion event.

After restart, CapySwitch checks quota again and moves on if the new account is also exhausted. It resumes only the most recent eligible quota or sign-in interruption from the prior login, including background tasks. With no eligible interruption it only switches accounts. Manual recovery checks the first unpinned local Codex task in Recent.

Native quota exhaustion during context compaction also triggers recovery, even when the desktop interface omits the error code or the widget balance has not caught up. Ordinary compaction failures, network errors and manual interruptions do not trigger recovery.

With immediate switching off, CapySwitch waits for active work and queued messages before verifying standby quota and showing a countdown. An explicit sign-in failure still follows these checks.

On macOS, a persistent-mode chat waiting solely on a native `clock.sleep` timer can join a switch triggered by another chat. The switcher rechecks the timer before restart. If the same turn is interrupted, the continuation asks Codex to wait until the original wake time before resuming. A timer alone never triggers a switch. Active goals, other running tools or uncertain timer states still defer switching.

Switch countdown accepts whole numbers from 0 to 300 seconds. The default is 5 seconds for new installations. Upgrades preserve saved values. Click Confirm or press Enter to save the duration for the next countdown. At 0, ordinary Codex switches have no cancellation window. Reset cards and Antigravity use 5 seconds when set to 0.

The switcher skips the current account and accounts already tried in this recovery. It checks likely available accounts first, then unknown balances, then older depletion records. Within each group it keeps the existing plan order and favors more remaining quota before an earlier reset. When standby verification precedes the countdown, it shows the lowest verified remaining percentage. A failed check, missing window data or any window with 2% or less remaining causes the switcher to check another account. It rechecks before shutdown and verifies the new account in Codex before continuing. If no account is available, automatic recovery checks again in one minute.

After restarting, Windows recovery verifies quota, opens the saved thread ID and checks the failed turn before sending a visible continuation. Manual account operations cancel pending recovery. Uncertain sends are never replayed. A compatible desktop interface is required. Using reset credits requires separate opt-in on Windows.

### Quota Mode

Standby quota checks support Windows manual proxy settings. Account details distinguish timeouts, connection failures and server errors. Expired quota windows and stale reset counts prompt a refresh instead of showing old figures.

On Windows, active-account quota is read through Codex every 30 seconds, with local logs and timestamped snapshots as fallback. macOS supports both local and online checks. Requests share a one-minute cache, deduplicate concurrent reads and back off on failure. The post-countdown query bypasses the success cache. Quota sources use consistent online snapshot, local snapshot and local cache labels. Failed checks preserve the last successful snapshot and its timestamp, with an error; an old snapshot never authorizes automatic switching.

- **Background quota refresh** is enabled by default. Standby accounts and the macOS active account normally refresh every 1–2 hours. Scheduled checks run at least five minutes apart. Resets can advance checks, while rate limits and large account lists may delay them. Opening Usage also checks snapshots older than 15 minutes.
- **Keep standby accounts signed in** is enabled by default. Checks run about 90 seconds after launch, after waking and every six hours. Quota queries can still renew credentials when this setting is off. Closing the Codex desktop alone does not stop CodexAuth background requests.
- The two settings are independent. Manual checks, automatic recovery, Windows subscription checks at startup and hourly, and update checks run separately. Expand an account to see its last check and next scheduled refresh. Settings → Storage and diagnostics can copy a redacted report with version, platform, counts and scheduling status. It excludes account identifiers, paths and credentials.

### Weekly Reset Fallback (Windows, Optional)

The automatic-switch settings include an opt-in weekly reset fallback, disabled by default. The old Business-only toggle does not automatically authorize the expanded Plus scope. Ordinary usable accounts are tried first. When none can be confirmed usable, standby accounts with freshly confirmed 100% weekly usage and available reset credit are tried in this order: Plus, Team / Business with a 5-hour limit, then weekly-only Team / Business. An exhausted 5-hour window with weekly quota remaining never authorizes redemption. Missing or unknown weekly quota, the 2% switching threshold, and an exhausted additional model pool alone also never authorize redemption.

Card details are read only when reset fallback is needed. The plan priority above is preserved; accounts within the same group are ranked by their earliest-expiring eligible full reset, with known expiration before an unspecified date and stable account-ID order for ties. Expired or malformed dates are excluded. Each account also uses its earliest eligible card. Details have a one-minute cache and failure backoff, with no periodic polling.

The cancellable warning uses the configured duration (5 seconds by default or when set to 0) and identifies the one-credit redemption. Quota and card details are fetched fresh afterward; if the selected card or expiration changes, selection and countdown must run again instead of silently spending a different card. After checking idle tasks, the original failure, identity, settings and expiration, the selected card is redeemed. Switching requires a fresh successful quota check afterward. Account, credit and idempotency identifiers are persisted before POST. An uncertain result or quota that remains unavailable pauses further automatic redemptions across restarts, without retrying POST or spending another card. Check Codex Usage and refresh that account to confirm recovery. The same exhaustion window cannot be redeemed twice.

According to [OpenAI's reset documentation](https://help.openai.com/en/articles/20001498-how-banked-codex-resets-work), a full reset changes the weekly reset date. Requests use the machine's current network route; there is no per-account IP isolation or new periodic polling. Redemption requires a running Codex recovery flow. The signed-in account remains managed by Codex; this feature redeems only standby Plus / Business accounts. Tokens are sent only to the fixed official `wham/rate-limit-reset-credits` and `/consume` endpoints on `https://chatgpt.com/backend-api/`.

### Quota snapshots

The quota page shows the active and saved accounts, snapshot times and reset times. Refresh All checks each account and retains the last snapshot if a check fails. Both platforms read quota and reset records without aggregating local token totals or deriving quota estimates from token counts.

### Network Isolation

Tauri checks commands and parameters against the native window label. The system WebView loads local assets and its content security policy allows local resources and IPC. Rust handles requests to approved HTTPS endpoints. Account tokens stay outside the UI.

The app checks for updates once, three seconds after startup; manual checks remain available in Settings. These main-process HTTPS requests use this repository's fixed public GitHub endpoint without reading GitHub login data or Codex credentials. Startup checks only prompt for a newer release; current or older releases and network failures stay silent. Only matching OS and architecture installer links within this repository are accepted. Download opens the browser after a click; installation remains manual.

User-triggered account sign-in also connects to OpenAI authentication services through the system browser and an isolated official Codex helper, using the official local callback. Renderer pages remain offline.

## Usage

### Installing or updating on Windows

Run the installer, select English or 简体中文, choose the destination, then click Install. Setup installs the app and opens the main window in that language. Updates reuse the current user's Tauri installation folder and keep saved accounts, encrypted credentials and other settings. You can change the language later in Settings. Use the same Windows account so the app can decrypt your saved credentials.

### Install Dependencies

```sh
npm ci
```

### Start The App

Install stable Rust and native build tools first. Debug mode uses a disposable profile. Installed release builds use the existing account store.

```sh
npm start
```

### Import Accounts

1. Install Codex desktop and open CodexAuth Switch.
2. Click “添加账号” (Add account), then “登录新账号” (Sign in to a new account).
3. Select the desired account on the official page and complete authentication.
4. The encrypted account is added automatically; the active Codex login stays unchanged.
5. Repeat to add more accounts, or choose “保存当前登录” (Save current login) in the same dialog. Credential file import is available in the panel's More menu.

To use a different browser or profile on this computer, select **Don't open the default browser automatically** when adding an account. While sign-in is pending, click **Copy sign-in link** and paste it into your preferred browser. Keep the link private.

If the browser selects an existing account automatically, choose the intended account on the official page. Pending sign-in can be cancelled or reopened and times out after five minutes.

### Switch Accounts

1. Select a saved account in CodexAuth Switch.
2. Check the five-hour and weekly quota in the account row, then click Switch. Expand the row for reset times and details.
3. Enable restart to stop and relaunch Codex automatically; otherwise close Codex App and CLI before switching, then start Codex manually.

The app pins current Codex releases to file-backed credentials and fully restarts the desktop app when “restart after switch” is enabled, so the selected account takes effect after relaunch.

### Reauth A Saved Account

Use reauth when Codex reports that a refresh token can no longer be refreshed, or when a saved account has become stale.

Stale accounts show a Reauth button directly; other accounts offer it in the row's More menu. Automatic switching, reset credits and restart after switching are managed in Settings at the top of the panel.


The app clears the current local login and restarts Codex App. You then complete the official login inside Codex App. After Codex writes a new `auth.json`, CodexAuth Switch captures and saves it.

## Development

### Checks and packaging

Install dependencies with `npm ci`. UI tests use a temporary browser profile and synthetic accounts. If Chrome is unavailable, run `npx playwright install chromium` first.

| Command | Purpose |
| --- | --- |
| `npm run verify` | Rust formatting, Clippy, native tests, UI modules, translations, motion and icons |
| `npm run test:ui` | Playwright panel and widget interactions |
| `npm run smoke:tauri` | System WebView and IPC with a disposable profile |
| `npm run pack:win` | Build the NSIS installer on Windows x64 |
| `npm run pack:mac` | Build and verify a DMG for the current Mac architecture |

Packages appear in `release/`. See the [Tauri migration guide](docs/tauri.md).

## Project Structure

[Native backend guide](docs/main-process.md) · [UI module guide](docs/renderer.md)

| Path | Contents |
| --- | --- |
| `src-tauri/src/` | Rust backend, OS integration, windows and tray |
| `src-tauri/src/bridge.js`, `channels.json` | UI calls and events |
| `src/ui/` | Panel, widget, countdown and dialogs |
| `src-tauri/fixtures/` | Synthetic legacy encrypted sample |
| `scripts/` | Packaging and regression tests |
| `site/` | Independent website |

## Limitations

- Windows and macOS are supported; Linux is not currently supported.
- Encrypted snapshots are bound to the current system user and cannot be copied directly across machines or platforms.
- This targets Codex App local login switching, not Codex CLI-only workflows.
- Local estimate mode is a best-effort interpretation of local logs.
- Quota snapshots may stay stale until Codex writes new local rate-limit records.
- Do not share saved credential snapshots across machines or operating-system users.

## Release

Windows installers and Intel / Apple Silicon macOS DMGs are uploaded through GitHub Releases. The current builds are not commercially code-signed or Apple-notarized, so the operating system may show a security warning.

## License

MIT License. See [LICENSE](LICENSE).

## Responsible Use

Only save and switch accounts that you own or are authorized to use. Do not share `auth.json`, encrypted snapshots, or backup files with other people.

## Version History

<details>
<summary>Expand historical development notes (current feature documentation takes precedence)</summary>

## 0.1.36: Developer WeChat contact

The sidebar developer link now opens `https://ryanlin.me/assets/contact/wechat-qr.png` in the system browser and is labeled “开发者微信” (Developer WeChat).

## 0.1.35: Sidebar project and update links

Below local diagnostics, the sidebar now shows a GitHub icon and project link, the running app version, an update-check button and developer Ryan Lin's website. Links open this repository or `https://ryanlin.me` in the system browser. Version text comes from the app. Header and sidebar share the existing update check and display newer-release, up-to-date, newer-local-build or failure status. Starting with v0.1.83, the app also checks once on startup.

## 0.1.34: Skip near-empty accounts and add a Business fallback

Automatic recovery skips an account when any quota window has 2% or less remaining and has not reached a valid reset time. An unknown reset time does not lift this restriction. A passed reset can make that window eligible again, subject to other windows and live verification. This threshold is a selection rule, not proof of official exhaustion.

Existing plan priority is unchanged. Business accounts (including `team`) with missing or unknown quota are attempted only after recorded candidates are unavailable; unknown quota is never treated as 100%. A known low window cannot become a fallback because another window is missing. Reauthentication requirements, exhaustion cooldown and the seven-day limit for recorded snapshots remain in place.

Each attempt retains the cancellable countdown, idle checks and live identity/quota verification before continuation. All unavailable candidates lead to waiting, not repeated restarts. Simulated boundary, reset, weekly bottleneck, fallback sequence, cancellation, cooldown and restart recovery checks passed; no real-account exhaustion test was performed.

## 0.1.33: Sign in and add accounts directly

The account panel now opens the installed Codex app-server's [official browser sign-in flow](https://learn.chatgpt.com/docs/app-server). Complete authentication in your system browser to import an encrypted account without logging out of or switching the active Codex account. Cancel, reopen and a five-minute timeout are supported. Existing accounts are updated; the active identity retains its live credential.

The helper uses an isolated temporary `CODEX_HOME`, without the real configuration, sessions or credentials, and starts no model tasks. The official helper temporarily writes plaintext `auth.json` there. Imported snapshots use existing DPAPI / Keychain encryption; temporary files are cleaned after completion, cancellation or failure, and leftovers are cleaned on the next launch. Automatic switching pauses while login is pending. Passwords and verification codes stay on the official page.

Isolated import, duplicate identity, encrypted rollback, cancellation, timeout and UI checks passed. Starting and cancelling the installed official login flow preserved the real auth and configuration. Real user authentication and macOS runtime behavior remain untested. Run `npm run account-login:validate`.

## 0.1.32: Credential switching and recovery race fixes

Account switching now stops the desktop and its app-server before saving the final old credential, backing up, replacing auth, and checking the target identity. Remaining independent Codex CLI clients block the change; they are not automatically terminated. Switching without restart requires clients to be closed first. Re-login and active-account deletion follow the same ordering, and backup failures block replacement.

Quota validation, goal recovery and continuation share the manual account-operation queue. Manual login operations immediately invalidate and persist cancellation of pending recovery. Identity is checked again before goal mutation and transport dispatch; the goal helper must exit before the queue is released.

Older, undated or conflicting same-date imports show a rollback warning and require re-login. Import, metadata hydration and unchanged-file synchronization preserve existing re-login markers. Validation uses fake credentials, mocked processes and desktop services, plus a local pipe. No real-account switching or exhaustion test was performed; external clients do not share a global file lock, and platform enforcement is outside these fixes.

## 0.1.31: Hide account emails in the quota overview

The all-accounts quota overview now has an eye toggle beside its heading. It replaces account names with numbered aliases and restores them on the next click. The local display preference survives refresh and restart and applies only to this overview.

## 0.1.30: Compact switch reminder and automatic task navigation

The switch reminder is now a 320 × 112 card matching the widget, retaining the 15-second countdown, cancel button and Escape shortcut. Target account and task count are available on hover instead of in a large text block.

After confirming the original task has a new continuation turn, recovery opens it through Codex's `navigate_to_codex_page`. A batch opens only its first confirmed task once. Navigation failure or an unsupported interface does not interrupt recovery or resend a continuation; the status suggests opening the task manually. The rendered card, countdown/cancel interaction, batch deduplication and failure isolation were checked, and the local task navigation interface was exercised successfully.

## 0.1.29: Recognize Plus usage-limit failures without error codes

Recognizes the complete native `You’ve hit your usage limit. Upgrade to Pro (...)` template when the desktop returns it in a failed turn without an error code. Recovery is triggered by the failed turn, not by the widget estimate reaching zero; a 99%-used snapshot does not suppress exhaustion detection. Busy-task checks, the cancellable 15-second countdown, post-switch verification and continuation deduplication are retained.

Regression fixtures based on the observed local error verify countdown, switching and continuation with 1% remaining. A 99% snapshot alone, completed/interrupted turns, historical failures, tool text and non-quota errors do not trigger recovery. The full production flow has not been tested by exhausting another real account.

## 0.1.28: Distinguish local usage from official lifetime totals

The current-account usage scope is now labeled as the current local period, with its account-switch start time shown above the metrics. All-local usage explicitly includes different accounts. Missing login, an untracked account, or a missing switch boundary yields unknown usage instead of assigning all local history to the current account.

The official profile's lifetime token count comes from server-side `stats.lifetime_tokens`, with a `stats_as_of` cutoff. Local event totals are a different metric. The observed official profile cache has no account identifier, so the active login or cache timestamp alone cannot safely assign it to an account. This version retains local-only reads and adds no official network queries.

## 0.1.27: Faster usage reads and more accurate attribution

Current-account statistics skip session files last modified before the account switch. Growing JSONL logs retain parsing checkpoints and process appended data only. Incomplete lines are re-read after completion; truncation, replacement or detected rewrites trigger full parsing. Compressed archives retain full reads. Concurrent refreshes share work, and invalidated in-flight requests cannot refill a newer cache.

Independent sessions with coincident timestamps and token counters are no longer incorrectly deduplicated; copies and inherited fork history remain deduplicated. Project usage follows the directory at each event. Switching between current-account and all-local statistics cannot be overwritten by an older response.

In a local benchmark with approximately 2.8 GB across 240 log files, initial current-account usage loading fell from 12.7 seconds to 0.11 seconds by reading 5 relevant files. Appending to a roughly 12 MB fixture fell from 30 ms to 1 ms. Fixed event samples preserved all token totals, and incremental, concurrent, compressed-log, deduplication and scope regression checks passed. Results vary with local data; the first all-local read still scans historical logs, and totals remain limited by local log coverage.

## 0.1.26: Detect exhausted workspace credits and recover connection status

Recognizes failed turns where Codex reports `Your workspace is out of credits. Add credits to continue.` without an error code. Only the latest eligible failure after enablement is handled; ordinary network/tool errors, manual interruptions and failures already followed by another turn remain excluded.

Read-only probes rediscover the local endpoint and retry once after a transport failure. Continuation requests are never automatically replayed. A successful scan clears a stale connection error. Validated the observed error shape, simulated switching/recovery, reconnection and duplicate-send guards, plus read-only connectivity to the installed desktop. The full flow has not been retested by exhausting a real account.

## 0.1.25: Goal mode recovery

The existing automatic recovery toggle now recognizes local goals entering `usageLimited` after enablement, including interruptions between goal turns. Multiple goals share the existing batch recovery and cancellable countdown. Manually paused, blocked, completed, budget-limited and historical goals are excluded. Other active goals prevent restarting, including idle gaps between turns.

After verifying the new account and quota, Codex's `thread/goal/get` and `thread/goal/set` APIs restore only the original goal's status, preserving its objective, budget, token usage and elapsed time. A short-lived metadata helper never loads a thread or starts model work; continuation uses the desktop app. Recovery confirms both a new turn and the original goal's running state. Incompatibility or uncertain results require manual inspection without duplicate sends. Requires a compatible Windows Codex desktop installation.

Validated simulated batch recovery and cancellation/state-change guards, plus the installed Codex goal API in an isolated home with preserved accounting and no model turn. Real quota exhaustion, account switching, restart and sustained goal continuation have not been tested end to end.

## 0.1.24: Fix multiplatform releases

Credential file associations now use platform-specific configuration: Windows keeps its dedicated ICO, while macOS uses the generated application icon. This fixes the missing ICNS resource during Mac packaging. Includes the countdown, cancellation, automatic recovery and batch credential migration updates from 0.1.23. Automatic recovery remains Windows only.

## 0.1.23: Countdown and cancellation before switching

The long explanation is now behind a hover/focus information icon. Before every automatic switch, including fallback accounts, an always-on-top reminder beside the floating widget shows the target account and a 15-second countdown. Cancel, close, or Escape skips this batch of interrupted turns without disabling recovery for new failures. Cancellation persists across application restarts.

The countdown starts after the reminder loads. Disabling recovery, a failed reminder, or a sleep/stall that skips the countdown cancels the operation. Accounts and task activity are checked again afterward. Recovery sends a continuation message to the original task; it does not restore an interrupted process. A real quota-exhaustion recovery has not been tested end to end.

## 0.1.22: Account priority by plan and five-hour limit

Automatic recovery now prefers **Plus → Business with a five-hour limit → weekly-only Business without a five-hour limit**. The local `team` plan name is treated as Business; a recorded 300-minute quota window identifies the five-hour variant. Within each group, higher estimated remaining quota comes first, then the earlier upcoming reset. Other plans and ambiguous window metadata come last. Existing availability checks and exhausted-account exclusions still apply.

## 0.1.21: Optional automatic account switching and task continuation

Enable the new toggle in the account page's switching settings (off by default). Every 15 seconds, CodexAuth checks local tasks for explicit quota exhaustion failures occurring after enablement. It uses the plan priority above, then ranks each group by the lower estimated remaining session/weekly percentage, breaking ties by the earliest upcoming reset. Recorded snapshots older than seven days and unreset windows with 2% or less remaining are excluded. Only Business accounts with missing or unknown quota can serve as the final fallback. Passed reset times may make an account a candidate, but are never treated as verified availability: after switching, Codex verifies the active account and actual quota before continuing. An unavailable candidate is skipped for another account and excluded for 30 minutes.

Recovery waits for other local tasks to finish, switches credentials using the existing backup flow, restarts Codex, verifies the target account and available quota, then sends a visible continuation prompt to the original task without changing its model or permissions. Restart is required regardless of the manual-switch restart preference. A durable local `auto-recovery.json` journal prevents duplicate sends. Disabling cancels subsequent recovery steps; already started tasks continue. Reset credits are never automatically consumed.

Currently Windows only. Keep CodexAuth running and the Codex task window available. The desktop app-tools interface is version-dependent; incompatibility or recovery errors appear beside the toggle. Read-only desktop integration and simulated recovery have been validated; a real quota-exhaustion account switch has not been tested.

## 0.1.20: Select files before entering the import password

The credential importer now opens a multi-select file picker first (up to 100 files), then asks once for their shared migration password. Retry an incorrect password without selecting the files again. Import files with different passwords separately. The whole batch is validated before writing; existing accounts use one update confirmation, and the current login is preserved.

## 0.1.19: Refresh credential icons after installation

Notify Explorer after the `.codexauth` file type and icon have been registered, so an open folder does not keep the old generic file type and blank icon after an upgrade.

## 0.1.18: Credential file icon

The Windows installer now installs a standalone ICO for `.codexauth` credentials and registers it as the file type icon. Reinstalling refreshes the association and notifies Explorer. Credentials are still imported through the main window.

## 0.1.17: Export the current account or all accounts

Click **Export account credentials** and choose the current account or all accounts. Export all creates a new folder containing one encrypted `.codexauth` file per saved account, including the current login without duplicates. All files use the chosen migration password, and the current account uses its latest credentials. Each file works with the existing importer.

## 0.1.16: Reset-credit cache and snapshot fixes

Discover redirected Codex cache profiles from Windows Store / MSIX installations and continue past damaged responses in cache hash chains. Account-verified reset credits can now be read without a switch timestamp and saved without a new quota event. Concurrent refreshes preserve the newest reset record, including snapshots with no quota windows. All quota reads remain local; missing records remain unknown.

## 0.1.15: Version display and GitHub update checks

Click the version above the main window title or beside the widget brand to check the latest public GitHub release. A newer release offers the installer matching the current OS and architecture; Download opens it in your browser for manual installation. Failed checks can be retried, and newer local builds are not offered a downgrade.

Checks send no account, credential or usage data and never install automatically. Startup checks were added in v0.1.83. Uses the public [GitHub Releases API](https://docs.github.com/en/rest/releases/releases#get-the-latest-release).

## 0.1.14: Credential file icon

After installation, `.codexauth` encrypted credential files use the CodexAuth app icon. Use Import credentials in the main window to import a file.

[Windows downloads](https://github.com/GboyCode/CodexAuth/releases/latest) · [macOS downloads](https://github.com/GboyCode/CodexAuth/releases?q=macos-v) · [Full v0.1.15 release notes](docs/releases/v0.1.15.md)

## 0.1.13: portable account credentials

Use **Export current account** on computer A with a migration password of at least 10 characters. Install this version or newer on computer B, import the encrypted `.codexauth` file with the same password, then select **Switch** for the imported account. Importing does not automatically change the active login or restart Codex.

The file encrypts account labels and credentials using scrypt and AES-256-GCM. Imported credentials are protected again by the destination's DPAPI or macOS Keychain. Updating an existing inactive account requires confirmation and creates a local encrypted backup; an already active account keeps its local credentials. Passwords are not saved or recoverable.

Valid credentials may avoid signing in again, but cannot bypass verification. Expiration, revocation or refresh-token rotation can require a new export or official sign-in. Validate with `npm run portable:validate`.

## 0.1.12: simplified quota display

- Remove additional quota pools from the widget, account details and usage dashboard. Session quota, weekly quota and reset counts remain available.
- Reduce the widget minimum height while retaining two complete account rows.

## 0.1.11: startup race fix

- Repeated launches wait for initialization and IPC registration before opening either window, preventing the missing `state:get` handler error.
- Initialization failures show an error and exit. Validate with `npm run startup:validate`.

## 0.1.10: widget minimum-height fix

- Reserve enough minimum height for two complete account rows, including the additional-pool summary. Previously saved smaller bounds are corrected automatically.
- Compact the reset-count line and label its source as Codex cache.

## 0.1.9: per-account quick overview

- The widget account popover and main account details show saved reset counts, source, timestamp and additional quota pools for each account.
- Snapshots remain available after switching accounts. Missing values stay unknown and stale reset counts are labeled; no online refresh is performed for other accounts.

## 0.1.8: local reset-credit cache support

- Read existing Codex browser usage-response caches after matching both account ID and user ID to the active account.
- Label the cache source and timestamp, with stale-data indicators. Missing or unverifiable data remains unknown; no official API requests are made.
- Validate with `npm run browser-cache:validate`.

## 0.1.7: local compatibility and statistics

- Quotas are separated by limit ID, with correct weekly-only window placement. Null usage means unknown.
- Token totals use event deltas across sessions and archived sessions, with copied-event deduplication, per-model/day attribution and gzip/Zstandard support where the runtime supports it. Cached input and reasoning output are subsets, not additional tokens. Exact counts and scan coverage are shown. Counter resets or missing baselines are reported rather than guessed.
- Quota estimates learn only from this account's local samples for the same model, explicit speed tier, limit ID and window. Unknown/new models do not inherit GPT-5.5 prices. At least three local samples are required; snapshots remain visible without calibration.
- Earned reset counts are shown only from structured local Codex records. Missing data is Unknown, not zero. Stale or expired records are labeled; there are no online queries or reset-redemption actions.
- Local diagnostics show the running app version, credential sync and log availability. A corrupted account index is recovered from decryptable snapshots after preserving the damaged index and encrypted blobs in a recovery directory.
- Run `npm run local-data:validate` for the fixture-based parser, recovery and integration checks.

</details>

</details>
