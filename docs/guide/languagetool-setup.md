# LanguageTool Setup

Language Check ships with [Harper](https://github.com/elijah-potter/harper) for fast, offline grammar checking. For deeper analysis — advanced grammar rules, style suggestions, and multilingual support — you can optionally connect a [LanguageTool](https://languagetool.org/) server.

This guide walks through every way to get a LanguageTool server running locally.

## Quick Start (Docker)

The fastest path. Requires [Docker](https://docs.docker.com/get-docker/) installed.

```bash
# From the lang-check repo root (uses the bundled docker-compose.yml)
docker compose up -d
```

LanguageTool is now running at `http://localhost:8010`. Skip to [Connect to Language Check](connect-to-language-check).

## Install LanguageTool

Pick the method that matches your system.

### Option A: Docker

Best for most users — no Java required, isolated, easy to update.

::::{tab-set}

:::{tab-item} Linux
```bash
docker pull erikvl87/languagetool
docker run -d --name languagetool -p 8010:8010 -e Java_Xmx=1g --restart unless-stopped erikvl87/languagetool
```
:::

:::{tab-item} macOS
```bash
docker pull erikvl87/languagetool
docker run -d --name languagetool -p 8010:8010 -e Java_Xmx=1g --restart unless-stopped erikvl87/languagetool
```
:::

:::{tab-item} Windows
```powershell
docker pull erikvl87/languagetool
docker run -d --name languagetool -p 8010:8010 -e Java_Xmx=1g --restart unless-stopped erikvl87/languagetool
```
:::

::::

`Java_Xmx=1g` gives the server 1 GB of memory. The image's own 512 MB is not enough for German with `level: picky`.

Verify it's running:

```bash
curl http://localhost:8010/v2/languages
```

### Option B: Package Manager

Install the standalone Java server via your system package manager.

::::{tab-set}

:::{tab-item} Linux (apt)
```bash
sudo apt update
sudo apt install languagetool
languagetool-server --port 8010 &
```
:::

:::{tab-item} Linux (Arch)
```bash
sudo pacman -S languagetool
languagetool-server --port 8010 &
```
:::

:::{tab-item} macOS (Homebrew)
```bash
brew install languagetool
languagetool-server --port 8010 &
```
:::

:::{tab-item} Windows (Scoop)
```powershell
scoop install languagetool
languagetool-server --port 8010
```
:::

::::

### Option C: Manual (JAR)

Works anywhere with Java 11+.

::::{tab-set}

:::{tab-item} Linux / macOS
1. Install Java if needed:

   ```bash
   java -version  # Check if Java 11+ is installed
   ```

   If not:

   ```bash
   # Debian/Ubuntu
   sudo apt install default-jre

   # macOS
   brew install openjdk
   ```

2. Download and run LanguageTool:

   ```bash
   curl -L https://languagetool.org/download/LanguageTool-stable.zip -o languagetool.zip
   unzip languagetool.zip
   cd LanguageTool-*/

   java -cp languagetool-server.jar \
     org.languagetool.server.HTTPServer \
     --port 8010 \
     --allow-origin "*"
   ```
:::

:::{tab-item} Windows
1. Install Java if needed — download from [Adoptium](https://adoptium.net/) (Temurin JRE 11+).

2. Download and run LanguageTool:

   ```powershell
   Invoke-WebRequest -Uri "https://languagetool.org/download/LanguageTool-stable.zip" -OutFile languagetool.zip
   Expand-Archive languagetool.zip -DestinationPath .
   cd LanguageTool-*

   java -cp languagetool-server.jar `
     org.languagetool.server.HTTPServer `
     --port 8010 `
     --allow-origin "*"
   ```
:::

::::

## Run as a System Service

To have LanguageTool start automatically on boot:

::::{tab-set}

:::{tab-item} Linux (systemd)
Create `/etc/systemd/system/languagetool.service`:

```ini
[Unit]
Description=LanguageTool Server
After=network.target

[Service]
Type=simple
ExecStart=/usr/bin/java -cp /opt/languagetool/languagetool-server.jar \
  org.languagetool.server.HTTPServer --port 8010 --allow-origin "*"
Restart=on-failure
User=languagetool

[Install]
WantedBy=multi-user.target
```

Then enable it:

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now languagetool
```
:::

:::{tab-item} macOS (launchd)
Create `~/Library/LaunchAgents/org.languagetool.server.plist`:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN"
  "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>org.languagetool.server</string>
  <key>ProgramArguments</key>
  <array>
    <string>java</string>
    <string>-cp</string>
    <string>/opt/languagetool/languagetool-server.jar</string>
    <string>org.languagetool.server.HTTPServer</string>
    <string>--port</string>
    <string>8010</string>
    <string>--allow-origin</string>
    <string>*</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
</dict>
</plist>
```

Then load it:

```bash
launchctl load ~/Library/LaunchAgents/org.languagetool.server.plist
```
:::

:::{tab-item} Docker (auto-restart)
The Docker method already handles this with `--restart unless-stopped`. To start it after a reboot, just make sure Docker itself starts on boot:

```bash
sudo systemctl enable docker
```
:::

::::

(connect-to-language-check)=
## Connect to Language Check

Once LanguageTool is running, enable it in your `.languagecheck.yaml`:

```yaml
engines:
  harper: true
  languagetool:
    enabled: true
    url: "http://localhost:8010"
```

### Request concurrency

A document is checked one prose range at a time, and a page of prose is
hundreds of small ranges — so wall-clock is dominated by request latency
rather than by LanguageTool's own work. Up to `max_concurrent_requests`
(default `8`) checks are therefore in flight at once.

```yaml
engines:
  languagetool:
    enabled: true
    max_concurrent_requests: 1   # one at a time
```

Lower it when pointing at a shared or rate-limited server — the public
`api.languagetool.org` in particular. `1` restores strictly serial checking.

## Multi-Engine Mode

When both Harper and LanguageTool are enabled, they run one after another and
their diagnostics overlay. Findings that agree — the same rule over the same
byte range — are merged into one report keeping the higher severity, with the
suggestions interleaved so each engine's best guess comes before either
engine's tail. The two tokenize independently, so a finding whose span differs
even by a byte stays separate.

```yaml
engines:
  harper: true
  languagetool: true
```

For non-English languages (e.g. `spell_language: de-DE`), Harper is
automatically skipped since it only supports English, and LanguageTool
handles all checking.

## Verify the Connection

Run a quick check to confirm everything is wired up:

```bash
curl -s -X POST "http://localhost:8010/v2/check" \
  -d "language=en-US" \
  -d "text=This is a test sentnce." | python3 -m json.tool
```

<!-- lang-check-disable-next-line -->
You should see a JSON response with a match for the misspelling "sentnce".

In VS Code, open any Markdown file — diagnostics from both Harper and LanguageTool will now appear.

## Troubleshooting

Connection refused
: Make sure the server is actually running on the expected port:

  ```bash
  curl http://localhost:8010/v2/languages
  ```

  If this fails, the server isn't running. Restart it using the method you chose above.

Checks fail now and then, and the container restarts
: The server ran out of memory. Look for `OutOfMemoryError`:

  ```bash
  docker logs languagetool 2>&1 | grep OutOfMemoryError
  ```

  If it is there, remove the container and start it again with `-e Java_Xmx=1g`, or more for several languages at once. With the bundled `docker-compose.yml`, `docker compose up -d` is enough.

Slow first check
: LanguageTool loads language models on the first request. The first check can take 5-10 seconds; subsequent checks are fast.

Port conflict
: If port `8010` is taken, pick another port and update both the server command and your `.languagecheck.yaml`:

  ```bash
  # Start on port 8011 instead
  docker run -d --name languagetool -p 8011:8010 -e Java_Xmx=1g erikvl87/languagetool
  ```

  ```yaml
  engines:
    languagetool:
      url: "http://localhost:8011"
  ```

Java version errors
: LanguageTool requires Java 11+. Check your version with `java -version`.
