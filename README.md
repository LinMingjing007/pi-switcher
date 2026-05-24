# Pi Switcher

Pi Switcher is a small Tauri desktop app for switching Pi Coding Agent OpenAI-compatible gateway profiles.

It is designed for users who use proxy gateways, multiple API keys, and need quick switching similar to `ccswitch`.

## Features

- Switch Pi `openai` provider `base_url + api_key` with one click.
- Keep `openai-codex` untouched to avoid mixing proxy keys with official Codex auth.
- Save current Pi config as a profile.
- Test current/profile connectivity via `/v1/models`.
- Initialize missing Pi OpenAI provider files from the UI.
- Tray menu quick switching.
- Local profile storage at `~/.pi/agent/profiles.json`.
- Automatic `.bak` backup before modifying Pi config files.

## What It Modifies

When applying a profile, Pi Switcher updates:

- `~/.pi/agent/settings.json` → `openaiBaseUrl`
- `~/.pi/agent/router-provider/extensions/router-provider.ts` → default `baseUrl`
- `~/.pi/agent/auth.json` → `openai.key`

It does not write `openai-codex.key`.

## First-Time Setup

If Pi Switcher detects missing Pi OpenAI provider files, it shows an `Init` / `Initialize` action.

Initialization creates only the missing minimum files:

- `~/.pi/agent/settings.json`
- `~/.pi/agent/auth.json`
- `~/.pi/agent/router-provider/extensions/router-provider.ts`

Existing files are preserved. Existing API keys are not overwritten.

After initialization, add a profile with your gateway URL and API key, then click `Apply`.

## Development

Requirements:

- Node.js
- Rust/Cargo
- Tauri Linux dependencies

Run in development mode:

```bash
npm install
npm run tauri dev
```

Build a desktop release:

```bash
npm run tauri build -- --bundles deb
```

The release binary is generated at:

```text
src-tauri/target/release/pi-switcher
```

## Desktop Launcher

On Linux, you can create a launcher that runs the release binary:

```bash
mkdir -p ~/.local/bin ~/.local/share/applications
cat > ~/.local/bin/pi-switcher <<'SH'
#!/usr/bin/env bash
set -euo pipefail
APP="$HOME/pi-switcher/src-tauri/target/release/pi-switcher"
PROJECT="$HOME/pi-switcher"
if [ ! -x "$APP" ]; then
  cd "$PROJECT"
  npm run tauri build -- --bundles deb
fi
cd "$PROJECT"
exec "$APP"
SH
chmod +x ~/.local/bin/pi-switcher
```

## Safety

Do not commit your real `~/.pi/agent/auth.json`, `profiles.json`, or API keys.

Profiles are local-only and may contain secrets.
