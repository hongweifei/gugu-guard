# GuguGuard (咕咕鸽进程守护)

[中文文档](./README.md)

A cross-platform process guardian and manager built with Rust. Manage your service processes via CLI and WebUI.

## Features

- **Process Management** — Start, stop, restart, auto-restart, crash recovery
- **Web Dashboard** — Light and dark themes, with an option to follow the system, dynamic forms, real-time status updates
- **CLI Tool** — Full-featured command line with colored table output
- **Log Capture** — Automatic stdout/stderr capture, in-memory ring buffer + file persistence + auto rotation
- **Health Checks** — TCP port / HTTP request monitoring; restarts only after N consecutive failures (default 3), so transient blips don't kill healthy processes
- **Exit History** — the last 5 exits (time, exit code, whether it was auto-restarted) are visible on the card and via the API; every start/exit/revival is also appended to a 30-day rolling journal that survives daemon restarts, so availability and crash frequency stay measurable
- **Resource Monitoring** — samples CPU/memory for the whole process tree (including helpers like conhost), shown on the card and in `/metrics`; `max_memory_mb` restarts a process that exceeds its memory cap
- **Resource Hard Limits (cgroup v2 / Job Object)** — on Linux every process gets its own cgroup; `cpu_max` / `memory_max` / `pids_max` are enforced by the kernel (memory overrun OOMs the whole group, task count is capped), applied before the first instruction and cleaned up on exit. On Windows the same fields land on the process tree's Job Object (CPU rate hard cap, commit-memory cap, active-process cap)
- **Metric Time Series** — one bucket per minute kept for 24 hours (CPU/memory average and peak, connection count), read through the WebUI "metrics" panel and `GET /api/v1/processes/:name/history`
- **Port Preflight & Connections** — with `listen_ports` configured, startup fails loudly when the port is already taken (naming the owner), and established connections on those ports are counted while running
- **Readiness Probe** — `depends_on` now waits for the upstream to actually serve (health check passing or ports listening), up to `ready_timeout_secs`
- **Log Alerts** — keyword hits and short bursts of output raise notifications with a cooldown, so a retry storm can't flood the bot
- **Structured Logs & Search** — each line is parsed into level, message, structured fields and an in-line timestamp (JSON / logfmt / text heuristics), so the log panel shows level badges and field chips; logs on disk are searchable by level, keyword and stream, with hit and scan-range counts
- **Operation Audit** — who did what to which process and when: write operations (start/stop, add/update/delete, reload, daemon shutdown) are appended to `logs/audit.jsonl` with result, source, client and duration, kept for 90 days; the WebUI "Operation Audit" panel and `gugu audit` filter by action, result, time and keyword
- **Built-in WebUI Terminal** — a real PTY in the browser (ConPTY on Windows, openpty on Unix): `cd`, pagers, colors and TUI programs behave normally, and output streams back live. Off by default; when enabled it is gated by API Key auth and loopback binding. Up to 4 sessions per instance, 30-minute idle timeout, and both open and close are written to the operation audit
- **Multiple Nodes** — one hub manages several machines running gugu: list them under `[[nodes]]` with their URL and Key, then switch in the WebUI top bar to start/stop processes, read logs and edit config directly. Health is probed every 5 seconds; REST proxying and WebSocket relaying happen on the hub, so remote nodes need no extra setup
- **Host Bandwidth** — combined up/down rate across physical NICs, shown in the toolbar and metrics panel, exposed in `/metrics`
- **Version Update** — the sidebar version is the entry point: check the latest release, install it in one click, and let the daemon restart itself; auto-update can be off, check-only or install, with sources from GitHub, Gitee or your own manifest
- **Alerts** — notify on unrecoverable exit / unhealthy verdict / successful auto-restart / memory-limit restart via DingTalk, WeCom, Feishu custom bots or your own webhook
- **Direct Execution** — Commands launch without a shell by default, so args with spaces or special characters aren't split or injected; set `shell = true` for shell features
- **File Management** — Browser over whitelisted directories: listing, text preview (UTF-8 / GBK auto-decoded), raw downloads and zip archives of whole directories, uploads (drag and drop, whole folders, chunked resume for large files, live progress and cancel), archive extraction (zip / tar / tar.gz into a sibling folder, overwrite confirmed), cut and paste (a move on the same node, a hub-driven transfer across nodes), creating directories and empty files, rename/move, copy, delete. A single upload and a chunked resume are both capped by `daemon.web.max_upload_mb` (empty means 1024 MiB, `0` means unlimited); exceeding it returns 413 and cleans up the temp file. Writes are off by default; once enabled they sit behind both the whitelist and the API key, and every write is audited
- **Database Management (MySQL / MariaDB / PostgreSQL / Redis / SQLite)** — Manage local database instances: engine and version, running state, PID, listening ports and live connection count (counted from the OS socket table, without logging in); parse engine-specific settings and report static findings (listen surface, authentication, memory ceiling, persistence, page size and free pages); read and write configs (backup before, byte-for-byte read-back after), with start/stop and reload handed to managed processes; whole-database backup and restore (`mysqldump` / `pg_dump` / `redis-cli --rdb` / `VACUUM INTO`) plus a query console where read-only statements always work. The write switch `daemon.dbstack.write` is off by default; read-only mode still inspects, queries and backs up
- **Certificate Inspection & Issuance** — two sources: certificate paths referenced by web server configs, plus certificates declared under `[daemon.certs.entries]`. Each one reports its expiry, days left, host coverage, key pairing and chain completeness; the web service view shows the verdict in its TLS column and the full record on click. ACME orders renew by `renew_days` over HTTP-01; a successful issuance replaces the certificate and key atomically and reloads the web server when the write switch is on. `gugu web cert list` / `renew` do the same from a terminal
- **File Browser** — Server-side file browsing for quick directory and executable selection
- **API Key Auth** — Optional API key protection with WebUI login dialog
- **CORS Config** — Configurable allowed cross-origin origins
- **Process Dependencies** — `depends_on` for startup ordering with topological sort
- **Hot Config Reload** — SIGHUP (Linux) or `POST /api/v1/reload` to reload config at runtime
- **Settings Page** — manage the daemon, access control, agents, worker nodes and self-update from the WebUI: both a sectioned form and a raw TOML editor, validated before anything is written, hot-reloaded on save, with every section that still needs a restart listed explicitly
- **Smart Updates** — Non-runtime config changes (log paths, restart policies, etc.) don't restart the process
- **Portable Layout** — Config lives next to the binary by default; logs/PID resolve against the config folder, so the whole directory can be moved as-is
- **Auto-start on Boot** — three modes: system level (Windows Task Scheduler / Windows Service / Linux systemd) and user level (no admin rights needed), with `--dry-run` preview
- **Single Instance** — PID file lock to prevent duplicate daemons
- **Graceful Shutdown** — Ctrl+C / SIGTERM / SIGHUP signal handling
- **Cross-platform** — Windows & Linux

## Quick Start

### Install

**Option 1: Build from source**

```bash
git clone https://gitee.com/hongweifei/gugu-guard.git
cd gugu-guard
cargo build --release
# Binary at target/release/gugu
```

**Option 2: cargo install**

```bash
cargo install --git https://gitee.com/hongweifei/gugu-guard.git
```

**Option 3: prebuilt portable bundle**

Download the archive for your platform from Releases (`gugu-windows-x86_64.zip` / `gugu-linux-x86_64.tar.gz`)
and unpack it. The archive holds a single executable plus the license and an example config —
**config, PID file and logs are all created next to the binary on first run**, so the folder can be moved anywhere.

After compilation, you only need a single `gugu` binary — the WebUI is embedded at compile time, no extra files required.

### Config File (Portable)

The config **follows the program**. On startup it searches in this order, and if nothing is found it generates a commented template in the program's directory:

1. Path explicitly given with `-c` (highest priority)
2. `gugu.toml` in the **same directory as the binary** (recommended)
3. `gugu.toml` in the current working directory (handy when running from the source tree)

Relative paths inside the config (logs, PID, working dir) are resolved against **the config file's directory**, so the whole folder travels with the binary without editing anything:

```
gugu-guard/
├── gugu            # single file, WebUI embedded
├── gugu.toml       # auto-generated next to the binary on first run
├── gugu.pid
└── logs/           # process logs land here too
```

You can also copy the example and edit it:

```bash
cp config.example.toml gugu.toml
```

Edit `gugu.toml`:

```toml
[daemon]
# api_key = "your-secret-key"   # Optional, enables API + WebUI authentication

[daemon.web]
addr = "0.0.0.0"
port = 9090
# cors_origins = ["http://localhost:3000"]  # Optional, restrict CORS origins
# max_upload_mb = 1024          # Upload cap (MiB) for one upload and chunked resume; empty = 1024, 0 = unlimited

[processes.my-app]
command = "node app.js"
working_dir = "/home/user/my-project"
auto_start = true
auto_restart = true
max_restarts = 3
restart_delay_secs = 5
max_log_size_mb = 10             # Auto-rotate logs when exceeding 10MB
stdout_log = "logs/my-app-stdout.log"
stderr_log = "logs/my-app-stderr.log"
depends_on = ["my-db"]           # Wait for my-db to start first

[processes.my-app.health_check]
type = "tcp"
port = 8080
interval_secs = 30
timeout_secs = 5
# unhealthy_restart = true       # Auto-restart on health check failure
```

### Start the Daemon

```bash
# Run in foreground (reads gugu.toml next to the binary; auto-created on first run)
gugu run

# Specify config file
gugu run -c /path/to/config.toml

# Set API Key via CLI (overrides config file)
gugu --api-key "your-secret-key" run
```

Open `http://localhost:9090` in your browser to access the web dashboard.

The panel follows the system's light/dark preference by default. A theme button next to the version number
at the bottom of the sidebar offers three choices: follow system / light / dark. The choice is stored in the
browser and reused on the next visit, and an open terminal is recolored when the theme changes. In the menu,
the arrow keys move between choices, `Home` / `End` jump to the first or last, and `Esc` closes it and returns
focus to the button. While a dialog or drawer is open, `Esc` closes only the top layer, `Tab` cycles inside
that layer, and focus returns to whatever opened it.

### Auto-start on Boot

Three modes — pick by "needs admin?" and "must it run before logon?":

| Mode | Platforms | Rights | Behaviour |
|---|---|---|---|
| `--mode task` (default) | Windows / Linux | admin / sudo | Windows Task Scheduler (`onstart`, as SYSTEM) / Linux systemd system unit |
| `--mode service` | Windows only | admin | Windows Service (AutoStart + crash recovery at 5s/10s/30s) |
| `--mode user` | Windows / Linux | **none needed** | Per-user at logon: Windows Run key / Linux `systemd --user` (add `loginctl enable-linger` to run before logon) |

```bash
# System level (admin / sudo)
gugu install                       # Windows: Task Scheduler
sudo gugu install                  # Linux: systemd system unit
gugu install --mode service        # Windows: register as a Windows Service

# User level (no privileges required, starts at logon)
gugu install --mode user

# Preview what would be written/executed; changes nothing
gugu install --mode task --dry-run
gugu uninstall --dry-run
```

Install performs a **permission pre-check** (it tells you to use sudo/admin, or to switch to `--mode user`),
then **reads the state back** (`systemctl is-enabled` / `schtasks /query` / `reg query` / `sc query`);
uninstall tolerates "not installed at all"; `--dry-run` only prints the plan.

> Paths containing spaces work: both the systemd unit and the Windows auto-start command quote their paths.

### Hot Config Reload

```bash
# Linux: send SIGHUP signal
kill -HUP $(cat gugu.pid)

# Any platform: via CLI
gugu reload

# Or call the API directly
curl -X POST http://localhost:9090/api/v1/reload
```

## CLI Usage

```bash
gugu run                          # Start the daemon (foreground)
gugu daemon start                 # Start detached in background (logs to file)
gugu daemon stop                  # Graceful stop (children → server → pid file)
gugu daemon restart               # Restart (graceful stop, then a successor takes over)
gugu status                       # Show process status
gugu list                         # List configured processes
gugu nodes                        # List managed nodes with online state
gugu --node web1 status           # Operate a remote node through the hub, same syntax
gugu --node web1 logs api -l 50
gugu start <name>                 # Start a process
gugu stop <name>                  # Stop a process
gugu restart <name>               # Restart a process
gugu logs <name> [-l 100]         # View logs
gugu logs <name> --level warn -q timeout --stream stderr
                                  # Live logs filtered by minimum level / keyword / stream
gugu logs <name> --file -q timeout   # Search the on-disk log file (last 4MB by default)
gugu history <name> [-m 60]       # Metric time series (CPU/memory/connections, one bucket per minute)
gugu exits <name> [-m 60]         # Exit history and availability (persisted journal)
gugu net [-m 60]                  # Host bandwidth time series
gugu audit [-l 100] [--failed]    # Operation audit (newest first; --action by code, --since in minutes)
gugu fs ls [PATH] [--json]        # List a directory (defaults to the first whitelist root)
gugu fs cat <PATH> [--limit N]    # Preview text (UTF-8 / GBK auto-decoded; N bytes max)
gugu fs get <PATH> [-o DIR] [-r]   # Download a file; -r pulls a whole directory and keeps its layout
gugu fs put <LOCAL> <PATH> [--overwrite] [-r]  # Upload; -r pushes a directory, both show progress
gugu fs extract <PATH> [-d DEST] [--overwrite] [--no-collapse]
                                  # Unpack zip / tar / tar.gz; sibling folder by default,
                                  # --no-collapse keeps the archive's top directory
gugu fs mkdir <PATH> [-p]         # Create a directory; -p creates parents
gugu fs touch <PATH>              # Create an empty file
gugu fs mv <FROM> <TO> [--overwrite]   # Rename or move
gugu fs mv <FROM> <TO> --from-node edge
                                  # Cross-node move: source lives on edge, target on the current --node
gugu fs cp <FROM> <TO> [--overwrite]   # Copy a file or a directory
gugu fs rm <PATH> [-r]            # Delete; directories need -r
gugu web list [--json]            # Managed web servers: engine, version, state, ports, site count
gugu web status <name> [--json]   # Instance detail with its sites
gugu web sites <name> [--json]    # Sites only: domains, listen, root, upstream, TLS, source line
gugu web test <name>              # Validate config (nginx -t / caddy validate); changes nothing
gugu web reload <name>            # Make the running instance reload its config (needs daemon.webstack.write)
gugu web config <name> [--path P] # Print a config file; the main config by default
gugu web save <name> [--path P] [--file F]
                                  # Write a config: back up, validate, roll back on failure; stdin by default
gugu web cert list [--json]       # Inspect certificates: expiry, days left, name coverage, key pairing, chain, renewal plan
gugu web cert renew [--name N]    # Issue or renew ACME orders; a name forces that single order
gugu db list [--json]             # Managed databases: engine, version, state, port, connections
gugu db status <name> [--json]    # Instance detail: key settings and findings
gugu db check <name> [--json]     # Read-only inspection; logs in nowhere, touches no file
gugu db config <name> [--path P]  # Print a config file; password values masked
gugu db save <name> [--path P] [--file F]
                                  # Write a config: back up, land, read back and compare; stdin by default
gugu db start <name>              # Start/stop go to the managed process named by `process`
gugu db stop <name>
gugu db restart <name>
gugu db reload <name>             # Config is read at startup, so reload restarts the process
gugu db query <name> "<statement>" [--limit 200] [--json]
                                  # Run one statement: reads always allowed, writes need daemon.dbstack.write
gugu db backup <name> [--json]    # Dump the whole database; older backups beyond `keep` are pruned
gugu db backups <name> [--json]   # Backup list with directory and keep count
gugu db restore <name> <FILE>     # Overwrite the database with a backup (needs the write switch)
gugu db rm-backup <name> <FILE>   # Delete one backup (needs the write switch)
gugu add <name> -x "node app.js"  # Add a process
gugu remove <name>                # Remove a process
gugu reload                       # Reload config file
gugu update --check               # Check for a newer release (changes nothing)
gugu update                       # Download and install it, wait until the new version is up
gugu update --version 0.2.0       # Install a specific version
gugu check                        # Validate config (read-only, starts nothing)
gugu status --json                # JSON output for scripts (also: list)
gugu install                      # Register auto-start (--mode task|service|user)
gugu install --mode user          # Per-user auto-start (no admin, starts at logon)
gugu install --dry-run            # Preview only, changes nothing
gugu uninstall                    # Remove auto-start (also takes --mode / --dry-run)
```

Global options:

```bash
-c, --config <PATH>      # Config file path (default: gugu.toml next to the binary)
    --server <URL>       # Server URL to connect to
    --api-key <KEY>      # API Key (overrides config file)
    --node <NAME>        # Target node (id from gugu nodes; default local)
```

### Add Process Examples

```bash
gugu add my-api -x "python -m uvicorn main:app --host 0.0.0.0" \
  --dir /home/user/api \
  --env PORT=8000,DEBUG=false \
  --port 8000 \
  --cpu-max 50% --memory-max 512M --pids-max 128 \
  --start

gugu add frontend -x "bun run dev" \
  --dir /home/user/web \
  --no-auto-start
```

`--port` accepts repeats or a comma-separated list; ports are what enable the preflight check and
connection counting. `--no-port-check` disables the preflight, `--ready-timeout` sets how long a
dependency may take to become ready (default 60s). `--cpu-max` / `--memory-max` / `--pids-max` are
cgroup v2 hard limits on Linux and Job Object limits on Windows (see
[Resource Hard Limits](#resource-hard-limits)).

## REST API

| Method | Endpoint | Description |
|--------|----------|-------------|
| GET | `/api/v1/processes` | List all processes |
| POST | `/api/v1/processes/:name` | Create a process |
| GET | `/api/v1/processes/:name` | Get process info |
| PUT | `/api/v1/processes/:name` | Update a process |
| DELETE | `/api/v1/processes/:name` | Delete a process |
| POST | `/api/v1/processes/:name/start` | Start |
| POST | `/api/v1/processes/:name/stop` | Stop |
| POST | `/api/v1/processes/:name/restart` | Restart |
| GET | `/api/v1/processes/:name/logs?lines=100&level=warn&q=keyword&stream=stderr` | Live logs, filterable by level / keyword / stream |
| GET | `/api/v1/processes/:name/logs/search?q=keyword&level=warn&limit=200&budget_mb=4` | Search on-disk logs; returns hits plus scanned lines/bytes and truncation flag |
| GET | `/api/v1/processes/:name/config` | Get config |
| GET | `/api/v1/processes/:name/history?minutes=60` | Metric time series (one bucket per minute, up to 24h) |
| GET | `/api/v1/processes/:name/exits?minutes=60&limit=50` | Exit events and availability stats |
| GET | `/api/v1/system?minutes=60` | Host bandwidth time series and current rate |
| GET | `/api/v1/audit?limit=100&action=process.start&ok=false&q=keyword&since_minutes=60` | Operation audit records (write operations, newest first) |
| GET | `/api/v1/terminal` | Terminal availability, shell, working directory, session limit and idle timeout |
| WS | `/api/v1/terminal/ws` | Built-in terminal session (JSON frames: `input` / `resize` / `data` / `exit`) |
| GET | `/api/v1/update` | Current version, last check result, auto-update policy and install progress |
| POST | `/api/v1/update/check` | Check the latest release now (GitHub / Gitee / manifest) |
| POST | `/api/v1/update/apply` | Download and install the given or latest version; the daemon restarts after the swap |
| POST | `/api/v1/update/settings` | Switch the auto-update policy (`off` / `check` / `install`) and write it back to the config file |
| GET | `/api/v1/config` | Config path, raw text, writable flag, parsed config, validation problems and the sections that need a restart (`config` is `null` when parsing fails, raw text is still returned) |
| PUT | `/api/v1/config` | Save structured settings `{daemon, nodes}`: read the file as baseline → merge → validate → write → hot reload |
| PUT | `/api/v1/config/raw` | Save raw text `{raw}`: parse first, write only when it validates, keep `<config file>.bak` |
| POST | `/api/v1/config/validate` | Validate without writing: `{daemon, nodes}` or `{raw}`; problems still return 200 with the list |
| GET | `/api/v1/nodes` | Node table: local plus remote nodes with online state, latency, version, process counts |
| GET | `/api/v1/node` | This node's own info (also what the hub probes every 5 seconds) |
| ANY | `/api/v1/nodes/{node}/...` | Proxy to the same API on a remote node (method, query, body and download headers forwarded) |
| WS | `/api/v1/ws?node=web1` | Real-time push for the selected node (hub relays to the node) |
| GET | `/api/v1/stats` | Statistics |
| GET | `/api/v1/fs/roots` | Whitelisted roots and the current write mode |
| GET | `/api/v1/fs/list?path=.` | List a directory (limited by `daemon.web.fs_roots`; out-of-root paths return 403) |
| GET | `/api/v1/fs/stat?path=...` | Kind, size, mtime and read-only flag of one path |
| GET | `/api/v1/fs/read?path=...&limit=1048576` | Text preview (UTF-8 / GBK auto-decoded; binaries return a flag only) |
| GET | `/api/v1/fs/download?path=...` | Stream the raw file (UTF-8 name via RFC 5987) |
| GET | `/api/v1/fs/archive?path=...&flat=false` | Zip a path (streamed; a directory nests under its own name by default, `flat=true` lays content at the archive root; a single file becomes one entry; symlinks skipped, raw content above 2 GB refused) |
| POST | `/api/v1/fs/extract?path=...` | Unpack an archive `{path, dest?, overwrite, collapse?}` (zip / tar / tar.gz; sibling folder by default; `collapse=false` keeps the archive's top directory) |
| POST | `/api/v1/fs/transfer?from=...` | Cross-node move `{from, to, from_node?, to_node?, overwrite}`: the source packs / streams the content, the hub relays it, the target lays it down, then the source is deleted. Same node on both ends returns 400; use `/fs/rename` |
| POST | `/api/v1/fs/upload?path=...&overwrite=false` | Upload: the body is the content, streamed to a temp file then renamed |
| POST | `/api/v1/fs/upload/session?path=...` | Open a chunked session `{path, size, overwrite}`, returns `{id, offset}` |
| GET | `/api/v1/fs/upload/session/{id}` | Bytes received so far; read this offset before resuming |
| PUT | `/api/v1/fs/upload/session/{id}?offset=N` | Append one chunk; the offset must match the server's, otherwise 400 |
| POST | `/api/v1/fs/upload/session/{id}/finish` | Verify the total size and rename the temp file into place |
| DELETE | `/api/v1/fs/upload/session/{id}` | Abandon the upload and delete the temp file |
| PUT | `/api/v1/fs/write` | Save text `{path, content, create}` |
| POST | `/api/v1/fs/mkdir` | Create a directory `{path, parents}` |
| POST | `/api/v1/fs/touch` | Create an empty file `{path}` |
| POST | `/api/v1/fs/rename` | Rename or move `{from, to, overwrite}` |
| POST | `/api/v1/fs/copy` | Copy a file or directory `{from, to, overwrite}` |
| DELETE | `/api/v1/fs?path=...&recursive=false` | Delete; directories require `recursive=true` |
| GET | `/api/v1/webstack` | Managed web server instances, whether writes are enabled, and config problems |
| GET | `/api/v1/webstack/{name}` | Instance detail: engine, version, state, ports, sites and parse warnings |
| GET | `/api/v1/webstack/{name}/sites` | Site list (domains, listen, root, upstream, TLS, source line) |
| POST | `/api/v1/webstack/{name}/test` | Validate config (`nginx -t` / `caddy validate`); returns command, output and elapsed time |
| POST | `/api/v1/webstack/{name}/reload` | Reload config (requires `daemon.webstack.write`) |
| GET | `/api/v1/webstack/{name}/config?path=...` | Read a config file (main config by default, confined to the config directory) |
| PUT | `/api/v1/webstack/{name}/config` | Write a config `{content, path?}`: back up, validate, roll back on failure (422) |
| GET | `/api/v1/certs` | Certificate inspection: per-certificate findings, totals, renewal plan and collection warnings |
| POST | `/api/v1/certs/renew` | Issue or renew ACME orders `{name?}`: a name forces it, otherwise only due orders run; any failed order answers 422 with the per-order results |
| GET | `/api/v1/dbstack` | Managed database instances, whether writes are enabled, and config problems |
| GET | `/api/v1/dbstack/{name}` | Instance detail: engine, version, state, ports, connections, settings and findings |
| POST | `/api/v1/dbstack/{name}/check` | Re-inspect config and data files, returning findings and elapsed time |
| GET | `/api/v1/dbstack/{name}/config?path=...` | Read a config file (main config by default; password values masked) |
| PUT | `/api/v1/dbstack/{name}/config` | Write a config `{content, path?}`: back up, land, read back and compare (requires `daemon.dbstack.write`) |
| POST | `/api/v1/dbstack/{name}/query` | Run one statement `{statement, limit?}`: reads always allowed, writes need the write switch |
| POST | `/api/v1/dbstack/{name}/start` | Start the managed process registered on the instance |
| POST | `/api/v1/dbstack/{name}/stop` | Stop the managed process registered on the instance |
| POST | `/api/v1/dbstack/{name}/restart` | Restart the managed process registered on the instance |
| POST | `/api/v1/dbstack/{name}/reload` | Reload config (read at startup, so this restarts the process) |
| GET | `/api/v1/dbstack/{name}/backups` | Backup list with directory and keep count |
| POST | `/api/v1/dbstack/{name}/backups` | Dump a backup; older ones beyond `keep` are pruned |
| DELETE | `/api/v1/dbstack/{name}/backups/{file}` | Delete one backup (requires the write switch) |
| POST | `/api/v1/dbstack/{name}/restore` | Overwrite the database with a backup `{file}` (requires the write switch; Redis answers 400 with manual steps) |
| POST | `/api/v1/reload` | Reload config |
| POST | `/api/v1/shutdown` | Graceful daemon shutdown (stops all children first) |
| POST | `/api/v1/restart` | Restart the daemon (graceful stop, then a successor process); shares the config write gate, and refuses a broken config with 400 |
| WS | `/api/v1/ws` | Real-time status |

> When `api_key` is set, all API requests require the `Authorization: Bearer <key>` header. WebSocket connections require `?token=<key>` query parameter.
> Proxy paths are protected by the hub's own auth; remote node keys live only in the hub config and are never returned by `GET /api/v1/nodes`.

## Project Structure

```
gugu-guard/
├── crates/
│   ├── core/       # Core lib: config (unknown-key warnings), process management (lifecycle/deps/resource caps/health
│   │               # checks), logging (capture/parsing/rotation/search), metrics & exit journal, socket probes,
│   │               # file management (scoped read/write, archive, chunked upload, extract, cross-node relay),
│   │               # web server management, database management (inspection/query/backup/restore/config write),
│   │               # certificates (parsing/inspection/ACME issuance and renewal), self-update, audit
│   ├── server/     # Web server: REST API by resource, WebSocket, auth, audit middleware, built-in terminal,
│   │               # node proxy, file transfer, update service, static assets
│   └── cli/        # Command line tool: client split by command domain, local commands handled in place
├── web/            # WebUI (no build step, ES modules embedded into the binary)
│   ├── index.html  # Page shell: eight view sections, drawer, overlays
│   ├── css/        # tokens(design tokens) / layout(shell) / components(shared controls) / panels(panels) / views(view-specific)
│   ├── tools/      # check.mjs: static checks for import targets, layering, export surface and DOM ids
│   └── js/         # core(state/API/live channel/formatting) · ui(primitives/overlay/dialog/drawer/toast/error reporting)
│                   # views(registry/sidebar/topbar/stats/groups/process table/master-detail shell/files/web servers/databases/audit/terminal/agent/settings)
│                   # panels(overview/logs/metrics/update/process drawer) · forms(fields/dynamic rows/health/network/alerts/file browser/form body)
│                   # main(wiring & boot)
├── config.example.toml
└── Cargo.toml      # Workspace root config
```

## Development Conventions

- **Dependency direction**: `core ← server ← cli`. Core holds no HTTP concepts; server only adapts the protocol and
  wires modules; the CLI talks HTTP and local files.
- **Single error outlet**: `crates/server/src/api/error.rs` maps `GuguError` to HTTP status codes; handlers and
  submodules call `failure` / `finish` instead of picking a status code themselves.
- **Startup gate**: the terminal, file-write, web-server-write and database-write switches share one check and one
  message in `crates/server/src/exposure.rs`; the CLI validates the same four switches before starting.
- **Frontend layering**: `core → ui → views / panels / forms → main`. Higher layers may import lower ones; a reverse
  import fails `web/tools/check.mjs`. Views read only `core` API and state, and `main.js` does the final wiring and boot.
- **View registry**: navigation order, title, subtitle, icon, topbar tools, lifecycle and per-node availability all live
  in `web/js/views/registry.js`; sidebar rendering, the title bar and view switching read that single copy, so a new view
  only touches the registry plus its section in `index.html`. View-specific styles live in `web/css/views.css`.
- **Master-detail views**: list-plus-detail views are assembled with `createMaster` from `views/master.js`;
  `views/dbstack/` splits store, list, detail, check, control, config, console and backup by responsibility, with
  structural class names prefixed `master-`.
- **Error reporting**: `core/api.js` throws only `ApiError` carrying `status` and `code`; call sites go through
  `reportError` in `ui/report.js`, and 401 is left to the login layer without a duplicate toast.
- **Frontend check**: `node web/tools/check.mjs` verifies that every import target exists, plus layering, export
  surface, DOM ids and color literals, exiting non-zero on failure. Colors may only be defined in `tokens.css`;
  every other style and script must reference a variable. Changes under `web/` need a rebuild and a daemon restart,
  since static assets are embedded at compile time.
- **Tests**: unit tests sit next to the module under test (`#[cfg(test)] mod tests`); integration tests that need a
  temp dir or a real config live in each crate's `tests/`, with shared fixtures in `tests/common/mod.rs`. A single test
  file is split by resource domain: `crates/server/tests/api/` separates processes, logs, monitoring, admin, files and
  groups, and `crates/core/src/tests/config/` separates parsing, validation, write-back, paths and nodes, with the
  shared wiring kept in `support.rs` or `mod.rs` of the same directory.

## Configuration Reference

When a config file has a key the schema does not know, the startup log and `gugu check` name its full
path and suggest the closest field at the same level (for example `memory_maxx (did you mean
memory_max?)`). Such keys never block startup or a save and restart from the settings page, but they are
ignored, so `gugu check` reports "N unknown keys ignored" in its verdict. `gugu reload` and
`POST /api/v1/reload` log newly introduced unknown keys the same way.

### Daemon Configuration

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `daemon.pid_file` | string | — | PID file path |
| `daemon.log_dir` | string | — | Log directory |
| `daemon.node_name` | string | hostname | Display name of this machine in the node table; the node id stays `local` |
| `daemon.api_key` | string | — | API Key, enables auth when set |
| `daemon.webhook_url` | string | — | Alert webhook (DingTalk / WeCom / Feishu bot or your own endpoint) |
| `daemon.webhook_format` | string | `dingtalk` | Payload shape: `dingtalk` (WeCom shares it) / `feishu` / `raw` |
| `daemon.cgroup_root` | string | `/sys/fs/cgroup` | Where Linux cgroup v2 limits are created; point it at a writable subtree in containers or systemd delegation |
| `daemon.web.addr` | string | `0.0.0.0` | Listen address |
| `daemon.web.port` | u16 | `9090` | Listen port |
| `daemon.web.cors_origins` | string[] | `[]` | Allowed CORS origins (empty = allow all) |
| `daemon.web.fs_roots` | string[] | `[]` | File-management whitelist; empty means unrestricted, otherwise only these roots and their subdirectories |
| `daemon.web.fs_write` | bool | `false` | Allow file writes (upload, create, rename, copy, delete); read-only mode still browses, previews and downloads |
| `daemon.web.max_upload_mb` | u64 | `1024` | Cap on the cumulative size of one upload (chunked resume included), in MiB; empty uses 1024, `0` means unlimited, maximum 1048576 (1 TiB); takes effect after a daemon restart |
| `daemon.web.terminal` | bool | `false` | Enable the built-in WebUI terminal; a non-loopback bind also requires `api_key` |
| `daemon.web.config_write` | bool | `true` | Allow saving the config from the settings page; inert when bound publicly without `api_key`, leaving the panel read-only |
| `daemon.webstack.write` | bool | `false` | Allow reloading instances and writing their configs; a non-loopback bind in this mode also requires `api_key` |
| `daemon.update.enabled` | bool | `true` | Allow checking and installing; when off the update endpoints refuse outright |
| `daemon.update.provider` | string | `github` | Release source: `github` / `gitee` / `manifest` |
| `daemon.update.repo` | string | `hongweifei/gugu-guard` | Repository as `owner/name` |
| `daemon.update.manifest_url` | string | — | Manifest URL for `provider = "manifest"` |
| `daemon.update.mirror` | string | — | Download mirror prefix, either `https://mirror/` or a `{}` template; applies to assets only |
| `daemon.update.auto` | string | `off` | Auto-update policy: `off` / `check` / `install` |
| `daemon.update.check_hours` | u64 | `24` | Hours between automatic checks |
| `daemon.update.restart` | bool | `true` | Start the daemon again after the swap |
| `daemon.update.keep_backup` | bool | `true` | Keep the replaced binary as `gugu.exe.bak` |
| `daemon.update.timeout_secs` | u64 | `30` | Timeout for manifest and asset requests (5–600) |

> The daemon writes its own runtime log to `gugu-daemon.<date>.log` in `log_dir`, rotated daily (last 30 kept). All three run modes (foreground, boot task, Windows service) write the file; it also prints to the console only when stdout is a terminal.

### Process Configuration

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `command` | string | **required** | Command to execute |
| `args` | string[] | `[]` | Command arguments |
| `working_dir` | string | — | Working directory |
| `env` | map | `{}` | Environment variables |
| `auto_start` | bool | `true` | Auto-start when daemon starts |
| `auto_restart` | bool | `true` | Auto-restart on crash |
| `max_restarts` | u32 | `3` | Max consecutive crash restart attempts |
| `restart_delay_secs` | u64 | `5` | Restart delay in seconds |
| `restart_reset_secs` | u64 | `60` | After the process stays up this many seconds, its crash-restart counter resets to zero, keeping the watchdog effective long-term |
| `shell` | bool | `false` | When true, command+args are concatenated and run through a shell (pipes, etc.); default launches the executable directly |
| `stop_timeout_secs` | u64 | `10` | Stop timeout in seconds |
| `depends_on` | string[] | `[]` | Process dependencies, start in dependency order |
| `max_memory_mb` | u64 | — | Process tree memory cap; exceeding it restarts via the auto-restart path |
| `cpu_max` | string | — | Resource hard cap: `50%` / `0.5` (cores) / `50000 100000` (quota period); cgroup quota on Linux, machine-share throttling on Windows |
| `memory_max` | string | — | Resource hard cap: `512M` / `2G` / bytes; kernel OOMs the group on Linux, Job commit cap on Windows |
| `pids_max` | string | — | Resource hard cap on processes/tasks, fork-bomb protection; Windows counts processes only |
| `max_log_size_mb` | u64 | — | Log file size limit (MB), auto-rotate when exceeded |
| `unhealthy_restart` | bool | `false` | Auto-restart on health check failure |
| `listen_ports` | u16[] | `[]` | Ports this process listens on: used for the startup preflight, connection counting and dependency readiness |
| `port_check` | bool | `true` | Check that `listen_ports` are free before starting |
| `ready_timeout_secs` | u64 | `60` | How long downstream waits for this process to become ready |
| `log_alert` | table | — | Keyword/burst log alerts, see below |
| `stdout_log` | string | — | stdout log file path |
| `stderr_log` | string | — | stderr log file path |
| `log_format` | string | `auto` | Structured format for log lines: `auto` / `json` / `logfmt` / `text` |
| `encoding` | string | `auto` | Text encoding for logs: `auto` (UTF-8 first, GBK fallback) / `utf-8` / `gbk` (`cp936`) |

### Health Check

```toml
[processes.my-app.health_check]
type = "tcp"              # or "http"
port = 8080               # TCP mode
# url = "http://localhost:8080/health"  # HTTP mode
interval_secs = 30
timeout_secs = 5
fail_threshold = 3        # consecutive failures before a process is judged unhealthy (only restarts with unhealthy_restart = true)
```

### Ports, Readiness and Log Alerts

```toml
[processes.my-app]
listen_ports = [8080]     # drives the preflight, connection counting and readiness of dependents
port_check = true         # fail the start when the port is already taken, naming the owner
ready_timeout_secs = 60   # cap for waiting on this process as a dependency

[processes.my-app.log_alert]
patterns = ["panic", "exception", "error"]  # any keyword hit raises an alert (lowercase substring match)
window_secs = 10          # burst window
burst_lines = 200         # alert when the window holds this many lines, 0 disables burst detection
cooldown_secs = 300       # silence for the same alert, so a retry storm can't flood the bot
```

A downstream of `depends_on` no longer waits for "the process started" but for it to actually serve:
with a health check it waits for that to pass, otherwise for every `listen_ports` entry to be listening.
On timeout, or if the dependency exits meanwhile, that downstream is skipped for this round and a
notification is sent.

> Note: connection counts are established TCP connections on those **listening ports**, read from the
> system socket table. Host bandwidth is the sum of physical NICs, not a per-process figure — the kernel
> does not account NIC bytes per process.

### Log Format & Search

```toml
[processes.my-app]
stdout_log = "logs/my-app-stdout.log"
stderr_log = "logs/my-app-stderr.log"
log_format = "auto"       # auto: try JSON → logfmt → text per line; pin it with json / logfmt / text
encoding = "auto"         # auto: UTF-8 first, GBK fallback; pin it with utf-8 / gbk
```

- **Encoding** — the panel, WebSocket broadcasts and search decode with `encoding`: `auto` tries
  strict UTF-8 first and falls back to GBK (code page 936 on Chinese Windows). GBK output from
  `ping`, cmd built-ins and Python now reads correctly; log files always keep the raw bytes the
  process wrote, so downloads match the original

- **Parsing** — each line yields a level (`trace` / `debug` / `info` / `warn` / `error` / `fatal`;
  numeric levels accept both syslog 0-7 and bunyan/pino 10-60), a message, structured fields and an
  in-line timestamp. `level` / `msg` / `time` keys are lifted out of JSON and logfmt lines, the rest
  stays as fields, and nested objects flatten to `a.b.c`
- **ANSI handling** — the in-memory buffer, WebSocket pushes and search results have colour/cursor
  escapes stripped; files on disk keep the original bytes, so exported logs match process output
- **Live search** — `level` / `q` / `stream` on `GET /logs` filter the in-memory ring buffer
  (1000 lines per stream per process)
- **History search** — `GET /logs/search` reads backwards from the newest data; `budget_mb` (default 4,
  max 32) is the total amount read in one search: the current file first, then the `.1`…`.6` rotations
  while budget remains. It parses lines with the same parser and filters them; the response carries hit
  counts, scanned lines/bytes and a truncation flag
- **No invented timestamps** — a history line without its own timestamp is never given the capture
  time; a time filter simply excludes such lines

### Operation Audit

```bash
gugu audit                        # last 100 control-plane operations, newest first
gugu audit --failed --since 60    # failed operations in the last hour
gugu audit --action process.start --json
```

- **What is recorded** — every write request that changes state: create/update/delete, start/stop/restart,
  health check, log clear, group start/stop/restart, config reload and daemon shutdown. Read-only GET
  requests are not audited, so the audit panel's own query cannot loop into itself
- **One record** — time, action code and human-readable name, target, HTTP method and path, status,
  duration, source address, client (`gugu-cli/<version>` / WebUI / other User-Agent), auth outcome
  (`none` / `key` / `denied`), plus the failure reason (truncated to 300 characters)
- **Persistence** — appended to `<log_dir>/audit.jsonl` (default `logs/audit.jsonl`) and kept for 90 days:
  the retention window is applied on the first write of each day, and again immediately whenever the file
  passes 8 MB (newest half kept if still oversized). The newest 500 entries stay in memory for fast queries
- **Denied auth is recorded too** — a 401 lands as `denied` with source, target and path, so unauthorised
  attempts leave a trail
- **Source resolution** — the first hop of `X-Forwarded-For`, then `X-Real-IP`, else the peer address.
  Behind a reverse proxy, have it set those headers or you will see the proxy address. Those headers are
  client-controlled when the API is exposed directly, so only trust them behind a trusted proxy
- **Query** — `GET /api/v1/audit?limit=100&action=process.start&ok=false&q=ghost&since_minutes=60`:
  `action` is the action code, `ok=true/false` keeps successes or failures only, `q` matches target,
  path, source and reason, and `since_minutes` bounds the time window

### File Management

```toml
[daemon.web]
fs_roots = ["D:/projects", "/srv/apps"]   # empty means unrestricted
fs_write = true                           # defaults to false: read-only browsing
```

The **Files** view in the WebUI, the "choose file / choose directory" dialogs in the process form and
the `gugu fs` commands all share the same endpoints and whitelist. Every request is resolved to a real
path first, then checked against the roots; `..` and symlinks are expanded at that step, and anything
outside returns 403.

```mermaid
flowchart LR
    U["WebUI Files view<br/>gugu fs"] --> A["Auth + audit middleware"]
    A --> S["Scope<br/>roots + write flag"]
    S -->|"list / read / download / archive"| R["Entries, file content and zip"]
    S -->|"upload / write / mkdir / touch<br/>rename / copy / delete"| W["Same-directory temp file → rename"]
    S -->|"upload/session chunks"| C["Session table<br/>offset checks and resume"]
    S -->|"extract an archive"| X["Unpack into a temp folder<br/>→ rename into place"]
    S -->|"transfer across nodes"| T["Source packs / streams<br/>→ hub relays<br/>→ target lays down → source deleted"]
    S -.->|"outside roots or read-only"| D["403"]
```

- **Read-only by default** — `fs_write` defaults to `false`; browsing, preview and download always work.
  Every write returns 403 with a message naming the config line to enable. The WebUI disables the write
  buttons and shows one hint instead
- **Component-wise scope** — `/data` does not cover `/database`; Windows comparison is case-insensitive.
  Without a start directory the first root is used
- **Preview rules** — at most 1 MB per read; strict UTF-8 first, GBK as fallback; a NUL byte within the
  first 8 KB marks the file binary and no body is returned. A truncated preview is not editable; saves
  are capped at 8 MB
- **Uploads** — the body *is* the file content, written to a same-directory temp file and renamed into
  place; an existing target needs an explicit `overwrite=true`. The WebUI switches files above 8 MB to a
  chunked session: 8 MB chunks are appended in order, the server validates every offset, and a resend is
  rejected outright. A dropped chunk resumes from the server's recorded offset. Unfinished uploads are
  kept in the browser's session storage, so after a reload the same file can be picked and continued
- **Downloads** — a single file streams with `Content-Disposition` carrying both an ASCII fallback and the
  RFC 5987 UTF-8 name. Directories go through `/fs/archive`: the zip is built in the system temp
  directory, deleted once the response ends, symlinks are skipped, and raw content above 2 GB is refused
  with a hint to download subdirectories
- **Extraction** — zip, tar and tar.gz / tgz are supported. The target defaults to a sibling folder named
  after the archive (`foo.zip` → `foo/`) and can be given explicitly; an existing target needs an explicit
  overwrite, and overwriting replaces the whole directory instead of merging. Entries are unpacked into a
  `.gugu-unpack-` folder next to the target and renamed into place only after every entry succeeds, so a
  failure leaves no half-built directory. A single top-level directory carrying the target's own name is
  folded up, so `foo.zip` holding `foo/` unpacks to `foo/` rather than `foo/foo/`; a differently named
  top level is kept as the author laid it out
- **Extraction limits** — `..`, absolute paths and drive letters in entry names are skipped, and symlink
  and device entries are skipped as well (a link pointing outside the roots would bypass the scope check).
  Unpacked content is capped at 2 GB and 20,000 entries; compression ratio is not limited, the byte cap
  covers zip bombs
- **Cut and paste** — the row button "Cut" records the source and its node in the tab's session storage,
  and the toolbar shows "Paste <name>" plus "Cancel". The paste target is the current directory plus the
  original name: the same node goes through `/fs/rename` (i.e. a move), a different node goes through the
  hub's `/fs/transfer`. An existing target asks for confirmation first and retries with `overwrite`. The
  clipboard holds one item, so cutting elsewhere replaces it; it survives a node switch, which is what
  makes a cross-node paste possible
- **Cross-node move** — the hub orchestrates four steps: the source packs the directory flat (a single
  file streams as is) → the hub relays through its system temp directory → the target lays it down
  (extract for directories, write-then-rename for a file) → the source is deleted. The source is removed
  only on success; a failed removal returns 500 and says the content already reached the target, rather
  than claiming success. Checks run first: source exists and is not a symlink, the target's parent exists,
  the target itself is not silently replaced
- **Transfer leftovers** — directories: `<system temp>/.gugu-transfer-*.zip` on the hub and
  `<target parent>/.gugu-move-*.zip` on the target, both removed after extraction. Single files: the target
  first writes `<target parent>/.gugu-part-*.bin` and renames it into place. All of them sit under the
  `.gugu-` prefix, so listing and archiving skip them
- **Same node belongs to rename** — `/fs/transfer` returns 400 pointing at `/api/v1/fs/rename` when
  `from_node` and `to_node` match, so the same job has a single implementation; the WebUI and CLI branch on
  that comparison themselves
- **Progress and cancel** — uploads read progress from XHR, downloads compute a percentage from
  `Content-Length` and the bytes read. The WebUI shows one transfer row with name, percentage and bytes
  received, plus a cancel button. Cancelling only aborts the request: the bytes already received stay in
  the server session, and re-picking the same file continues from that offset; "Discard" deletes the
  session and its temp file
- **Drag and drop** — dropping files or folders onto the Files view uploads them, creating directories
  first and keeping the original layout; the "Upload folder" button uses the same path
- **No half-written files** — text saves, single-request uploads and chunk appends all land in a temp file
  prefixed `.gugu-`; a failure never leaves a partial file or damages the original. Listing and archiving
  skip these transfer leftovers
- **Root protection** — deleting a directory requires `recursive=true`; a whitelist root itself cannot be
  deleted or renamed, so no single click removes the whole view's entry point
- **Audit codes** — `fs.upload` / `fs.upload.begin` / `fs.upload.chunk` / `fs.upload.abort` / `fs.write` /
  `fs.extract` / `fs.transfer` / `fs.mkdir` / `fs.create` / `fs.rename` / `fs.copy` / `fs.delete`, with the
  concrete path as the target. Audit runs before the request body is read, so write calls carry the path in
  the `path` or `from` query parameter as well (the CLI and WebUI do); custom clients can do the same to
  have the file name recorded
- **Multiple nodes** — on a remote node the view goes through the hub proxy to that machine's whitelist;
  uploads, chunk appends, extraction and archive downloads are proxied as streams and are not bound by the
  4 MB proxy body limit. A cross-node move goes the other way round: the hub calls both ends' endpoints
  itself, because one request touches two machines at once and cannot be forwarded as a whole
- **Exposure gate** — enabling writes on a non-loopback bind without an `api_key` makes the daemon refuse
  to start; read-only mode has no such restriction. Startup logs print the root count and read/write mode
- **Health check** — `gugu check` prints whether each root exists; an empty entry is a config error

### Settings Page

The **Settings** view in the WebUI brings `[daemon]` and `[[nodes]]` into the browser: nine sections on the left (daemon / web & access / agent / worker nodes / web servers / databases / certificates / self-update / raw TOML) and the matching form on the right. Agent definitions, worker nodes, web server and database instances, certificate entries and ACME orders are cards you can add and remove.

```mermaid
flowchart TB
    F["Nine section forms<br/>fields and object cards"] --> P["payload: {daemon, nodes}<br/>empty list rows and env keys dropped"]
    R["Raw TOML editor"] --> RP["{raw}"]
    P --> V["POST /config/validate"]
    P --> S["PUT /config<br/>file baseline → merge → validate → write"]
    RP --> W["PUT /config/raw<br/>parse → backup → write text"]
    V --> C["Problem list<br/>nothing written while problems remain"]
    S --> A["Hot reload process table and notification targets"]
    W --> A
    A --> D["restart list<br/>panel names each section that needs a restart"]
    D --> R["Restart daemon in the top bar<br/>POST /restart → graceful stop → successor process"]
```

- **One validation for both paths** — `AppConfig::problems()` checks field values, agent definitions (enabled with no definition, empty command, illegal env keys), certificate and self-update sections, every process, dependency cycles and unknown keys. The panel's **Validate** button calls `/config/validate`; save recomputes the same list and refuses with 400 plus every reason, leaving the file untouched. Unknown keys are advisory and never block a save
- **Structured saves write two sections** — the body is `{daemon, nodes}`. The server reads the file as the baseline, replaces those two sections and writes back, so the process table always stays as it is on disk. A settings draft therefore cannot overwrite edits made in the process view or through `gugu add`
- **Save hot-reloads** — the new config is pushed to the runtime right after the write, so the process table and notification targets take effect immediately; `reloaded` reports whether the runtime kept up. The node table and the subsystems are built at boot, so their changes go through the restart list
- **Restart list** — `restart_fields()` compares the saved config with the boot snapshot section by section (`daemon.web`, `daemon.api_key`, `daemon.node_name`, `daemon.pid_file`, `daemon.log_dir`, `daemon.agent`, `daemon.webstack`, `daemon.dbstack`, `daemon.certs`, `daemon.update`, `nodes`) and returns the changed ones with readable names. The panel lists each as "takes effect after restart" and puts the restart entry point at the end of the report
- **Restart from the panel** — the top-bar **Restart daemon** button calls `POST /api/v1/restart`: the daemon gracefully stops every managed child, then brings itself back according to how it was started. Under `gugu run` the successor re-executes `run -c <config>`; under a Windows service the successor waits for the service state to reach STOPPED and runs `sc start`; for a systemd unit it runs `systemctl restart`. The successor starts in its own process group without inherited handles, so the old process exiting does not take it down; every step goes to `relaunch.log` in the log directory. The button shows "restarting…" while the daemon is down, and the page reloads once the service is back, rebuilding every view and the live connection
- **Same gate, up-front check** — restarting shares the `daemon.web.config_write` gate with saving: whoever may edit the config may take the service down briefly. The server re-reads the file on request, and refuses with 400 — explaining that a restart would not come back up — when it fails to parse or has validation problems. `gugu daemon restart` uses the same endpoint and waits for the port to answer again
- **Raw TOML is kept** — the raw editor is for comments, ordering and sections the form does not cover. It parses before writing, refuses broken text without touching the file, and keeps `<config file>.bak` after a successful write. The top-bar Save in this section is the same action as **Save raw text**
- **Shape-preserving writes** — structured saves merge through `toml_edit` against the original document: comments, key order and multi-line arrays survive, only changed values are touched, and saving identical values leaves the file byte-for-byte identical. Only the edited `[daemon]` and `[[nodes]]` fields are expanded; every other section stays as it is
- **Object cards** — worker nodes, web server instances, database instances, certificate entries and ACME orders are object arrays: one card per entry, add and remove immediately, and a renamed identifier follows the card title. Required fields (identifiers, certificate paths) keep an empty string when cleared, so the server reports a readable reason instead of failing deserialization
- **Write permission is its own switch** — saving from the panel is gated only by `daemon.web.config_write` (default `true`), independent of `fs_write`: file management can stay read-only while the config is still editable. The gate is "the switch is on and the panel is not publicly bound without an API key": with `0.0.0.0` and no key the panel is read-only, because anyone who can reach it could rewrite the daemon config. Configure `daemon.api_key` (or `GUGU_API_KEY`), or set `daemon.web.addr` to `127.0.0.1`, to make it writable
- **Read-only states its reason** — `GET /api/v1/config` returns `readonly_reason`, the panel shows it under the top bar, and the Save tooltip carries the same sentence. `gugu check` prints the same conclusion so the CLI and the panel agree
- **Broken configs stay repairable** — `GET /api/v1/config` returns the raw text even when parsing fails (`config` is `null`), and the panel opens the raw editor so the file can be fixed and saved
- **Audit** — both save paths record `daemon.config.write` with the config path as the target

### Web Servers (nginx / OpenResty / Caddy)

```toml
[daemon.webstack]
# Write switch (default off). Read-only mode still lists instances and sites and runs validation;
# enabling writes to reload or edit configs makes a non-loopback bind require daemon.api_key.
write = false

[[daemon.webstack.instances]]
name = "main"                          # Instance id used by gugu web and the panel
kind = "nginx"                         # nginx / openresty / caddy; inferred from the binary path when omitted
binary = "C:/nginx/nginx.exe"          # Binary; relative paths resolve against the config file's directory
config = "C:/nginx/conf/nginx.conf"    # Main config, same base
# admin = "http://127.0.0.1:2019"      # Caddy only: admin endpoint when it is not the default
```

The module covers four things: read the configuration, validate it, make a running instance reload it, and edit it
when necessary. Start and stop stay with the existing process management. With no instances declared it discovers
the usual install locations (`/etc/nginx`, `/usr/local/nginx`, `/usr/local/openresty`, `/opt/homebrew/etc/nginx`,
`/etc/caddy`, `C:/nginx`, `C:/openresty`, `C:/Program Files/nginx`, `C:/caddy`) plus `nginx` / `caddy` on `PATH`,
so the read-only capabilities need no configuration at all.

- **Site extraction** — nginx configs are scanned character by character and `include` is expanded in place
  (relative paths resolve against the main config's directory, matching nginx's `conf_prefix`; wildcards match file
  names, and nesting is bounded). `server` blocks inside `http` / `stream` and those written at the top level are
  collected; `server` entries inside `upstream` are members, not sites. Domains come from `server_name`, listen
  values are kept verbatim (`443 ssl`), the root from `root`, the upstream from the first `proxy_pass` inside a
  `location`, and TLS from either `listen ... ssl` or `ssl_certificate`. A wildcard include with no matches is
  silent, exactly as nginx behaves; only a plain include pointing at a missing file leaves a hint, and the sites
  are still collected. For Caddy the site address blocks are
  parsed and `root` / `reverse_proxy` / `tls` map onto the same model, while the global options block is skipped.
  Every site carries its source file and line
- **Validation and reload** — fixed binary plus fixed arguments, never through a shell: `nginx -t -c <config>`,
  `nginx -s reload -c <config>`, `caddy validate --config <Caddyfile> --adapter caddyfile` and `caddy reload ...`
  (with `--address` when `admin` is set). Output goes to a temporary file so a full pipe cannot block the child;
  validation times out at 15 seconds, reload at 20; output is truncated at 8 KiB with a marker, and the response
  keeps the exact command so it can be replayed in a terminal
- **Editing** — writes are confined to the instance's config directory: a lexical pass rejects `..`, a real-path
  pass rejects symlinks leading outside, the target must already exist, and a single file is capped at 2 MiB.
  The previous content is saved as `<file>.gugu-bak-<YYYYMMDD-HHMMSS>` (numbered on same-second collisions) and the
  last 10 backups per file are kept
- **Rollback** — a validation runs right after the write. On failure the original bytes are written back, the new
  backup is removed, and the request returns 422 with the tool output as the body, so the instance keeps serving the
  old configuration
- **Audit** — `web.test`, `web.reload` and `web.save`, with the instance name as the target
- **Security gate** — `write = true` on a non-loopback bind without `daemon.api_key` makes the daemon refuse to
  start: write access means changing nginx / Caddy configs and triggering reloads. Set a key, bind loopback, or
  turn the write switch off
- **Problems are reported, not fatal** — a declared instance with a missing binary, a missing config or a duplicate
  name lands in the list's `problems` and the instance's `problem`; the daemon still starts and other instances
  keep working

```mermaid
flowchart TD
    A["PUT /api/v1/webstack/{name}/config"] --> B["Resolve the path inside the config directory; symlinks must stay inside"]
    B --> C["Back up to file.gugu-bak-timestamp"]
    C --> D["Write the new content"]
    D --> E["Validate: nginx -t / caddy validate"]
    E -->|Passes| F["Keep the new content, prune backups beyond 10, return 200"]
    E -->|Fails| G["Write the original bytes back and drop this backup"]
    G --> H["Return 422 with the tool output"]
```

### Certificates (inspection and ACME issuance)

```toml
[daemon.certs]
warn_days = 30                          # Days left at or below this value raise an expiring warning

[[daemon.certs.entries]]                # Register certificates the web server configs never mention
name = "api"                            # Display name, also used for de-duplication
cert = "certs/api/fullchain.pem"        # Certificate chain; relative paths resolve against the config directory
key = "certs/api/privkey.pem"           # Private key, used to check pairing
hosts = ["api.example.com"]             # Hosts the certificate must cover; empty skips coverage checks

[daemon.certs.acme]
enabled = true                          # Background renewal every hour
contact = "mailto:ops@example.com"      # Account contact
webroot = "/var/www/acme"               # Where HTTP-01 challenge files are written
renew_days = 30                         # Renew when days left are at or below this value

[[daemon.certs.acme.orders]]
name = "site"                           # Order name used by gugu web cert renew --name
domains = ["example.com", "www.example.com"]
cert = "certs/site/fullchain.pem"
key = "certs/site/privkey.pem"
# webroot = "/var/www/site"             # Per-order override of the global webroot
```

Two sources feed the inspection, merged by file path: certificate paths found in web server configs
(`ssl_certificate` / `ssl_certificate_key`, Caddy's `tls <cert> <key>`) and entries declared under
`[daemon.certs.entries]`. When several sites share one file the hosts are unioned, and a declared entry keeps its
private key and hosts.

- **Inspection** — files are read and parsed on every request, nothing is cached: validity window and days left,
  SANs, key algorithm and size, signature algorithm, self-signed and CA flags. When a private key is configured it is
  reduced to a public key DER and compared byte for byte against the certificate SPKI, not just by algorithm name
- **Verdict levels** — only error findings fail a certificate: `cert.expired`, `cert.not-yet-valid`,
  `cert.host-missing` (host absent from the SANs, wildcards match one label), `cert.key-mismatch`,
  `cert.read` / `cert.parse`. Warnings are `cert.expiring`, `cert.self-signed`, `cert.chain-short`,
  `cert.chain-order` and `cert.key-unreadable`; an unsupported key algorithm is reported as the info
  `cert.key-unchecked`
- **Issuance and renewal** — ACME over HTTP-01: account credentials land in `state_dir` (default
  `certs/acme/account.json`), challenge files go under `<webroot>/.well-known/acme-challenge/` and are removed
  afterwards. The old certificate and key are backed up as `<file>.gugu-bak`, and new content is written to a
  same-directory temp file and renamed into place. The key is stored first; if writing the certificate fails, the key
  is restored to its previous content (or removed on a first issuance), so a new key never ends up paired with an old
  certificate. Keys and account credentials are written with mode 0600
- **Reload** — after a successful renewal the daemon follows `daemon.webstack.write`: with the switch on it reloads
  every managed instance, with it off the response says to reload from the web view
- **Audit** — `cert.renew`, with the order name as the target and failures in the detail
- **Wildcards** — HTTP-01 cannot validate wildcards, so config validation rejects them and points at DNS-01

```mermaid
flowchart TD
    A["gugu web cert list / GET /api/v1/certs"] --> B["Collect sources: scan web configs + declared entries"]
    B --> C["Merge by certificate path, union the hosts"]
    C --> D["Parse each: validity, SANs, chain, key pairing"]
    D --> E{"Any error finding"}
    E -->|Yes| F["Fail, list every reason"]
    E -->|No| G["Pass; expiring and self-signed stay warnings"]
    B --> H["Renewal plan: decide due by renew_days"]
    H --> I["gugu web cert renew"]
    I --> J["ACME order, HTTP-01 challenge, download"]
    J --> K["Temp file, backup, rename into place"]
    K --> L{"daemon.webstack.write"}
    L -->|On| M["Reload managed instances"]
    L -->|Off| N["Tell the caller to reload manually"]
```

The local verification covers the whole order flow: a fake ACME directory (directory / nonce / account / order /
authz / challenge / finalize / cert) exercises account registration and persistence, order progress, challenge files
written and read back by the server, CSR, certificate download and cleanup. A real Let's Encrypt issuance needs a
public hostname pointing at the machine with port 80 open, and that last step is left to the operator's own
environment.

### Databases (MySQL / MariaDB / PostgreSQL / Redis / SQLite)

```toml
[daemon.dbstack]
# Write switch (default off). Read-only mode still inspects, queries, reads configs and backs up;
# enabling writes to edit configs, run write statements or restore makes a non-loopback bind require daemon.api_key.
write = false
backup_dir = "backups/db"   # Where backups land; relative paths resolve against the config file's directory
keep = 7                    # Backups kept per instance; older ones are pruned

[[daemon.dbstack.instances]]
name = "main"                       # Instance id used by gugu db and the panel
kind = "mysql"                      # mysql / mariadb / postgres / redis / sqlite; inferred from binary or config name
binary = "C:/mysql/bin/mysqld.exe"  # Server binary; relative paths resolve against the config file's directory
config = "C:/mysql/my.ini"          # Main config, same base
datadir = "C:/mysql/data"           # Data directory: PID lookup and disk usage use it
port = 3306
host = "127.0.0.1"
socket = "/tmp/redis.sock"           # Optional: Redis over a unix socket; the client then connects with -s
user = "root"
password_env = "GUGU_MYSQL_PASSWORD" # Name of the environment variable holding the password; never stored or echoed
database = "app"                    # Default database for queries and logical dumps
process = "mysql"                   # Managed process to hand start/stop/reload to
```

The module reads configuration, inspects it statically, runs statements, and backs databases up; process lifecycle
stays with the existing process management.

- **No new dependencies** — queries, backups and version probes all call the local clients (`mysql`, `psql`,
  `redis-cli`, `sqlite3`, `mysqldump`, `pg_dump`) instead of pulling in a driver. Resolution order: the instance
  `binary` when its file name matches or is a prefix, then `<client>` and `<client>.exe` in the binary's directory,
  then `PATH`. A missing client returns 503 and names the program
- **Discovery** — with no instances declared, candidates are probed in install order: `/etc/mysql`, `/etc/my.cnf`,
  `/etc/postgresql/<version>/main`, `/usr/local/pgsql` and `/etc/redis` on Linux, Homebrew paths on macOS, and
  `C:/Program Files/MySQL/MySQL Server <version>`, `C:/Program Files/MariaDB <version>`,
  `C:/Program Files/PostgreSQL/<version>`, `C:/Program Files/Redis`, `C:/MySQL` and `C:/redis` on Windows; engines
  found on `PATH` with an existing config are merged in. A candidate counts only when both the program and the config
  exist, so a wrong guess produces no entry. SQLite is a file rather than a service and must be declared under
  `daemon.dbstack.instances`. Discovered instances are read-only usable; inspection and queries depend on no switch
- **Settings and findings** — three config grammars (ini, `key = value`, whitespace-separated) are parsed into ports,
  listen addresses, data directories, connection ceilings, memory bounds and persistence settings, returned together
  with findings. Codes are stable and machine-checkable, for example `skip-grant-tables`, `public-bind` and
  `datadir-missing` for MySQL, `bad-port` and `weak-password-encryption` for PostgreSQL, `open-without-auth` and
  `daemonize-enabled` for Redis, `freelist-large`, `wal-present` and `integrity-ok` for SQLite
- **Connections without logging in** — established connections on the instance's listening ports are counted from the
  OS socket table, the same source as the process view. No credentials are needed and the database records no login
- **Start, stop and reload** — the instance's `process` names a managed process, and all four actions forward to
  `/api/v1/processes/{name}/...`. Databases read listen address, port and data directory at startup, so `reload`
  restarts the managed process. Without `process` the call returns 400 and names the missing field
- **Password handling** — the config only holds `password_env`, and the password reaches the client through an
  environment variable (`MYSQL_PWD` / `PGPASSWORD` / `REDISCLI_AUTH`), never through argv, the API or the logs.
  Config previews and details mask password keys (`password`, `requirepass`, `masterauth`) as `******`
- **Query console** — `POST /{name}/query` and `gugu db query`. The first word decides: `SELECT`, `SHOW`,
  `DESCRIBE`, `EXPLAIN` and `WITH`, plus the Redis read subcommands (`INFO`, `DBSIZE`, `CONFIG GET`, `CLIENT LIST`,
  `MEMORY USAGE`), always run; everything else counts as a write and is refused while `daemon.dbstack.write` is off.
  Unknown keywords count as writes, so the switch cannot be bypassed; one statement per request (semicolons inside
  quotes are ignored). Results carry a row limit (200 by default, 1000 at most), a truncation marker, elapsed time and
  the client's own output, and commands never go through a shell
- **Backup** — `mysqldump --single-transaction --quick --routines --events` for MySQL, `pg_dump --clean --if-exists`
  for PostgreSQL, `redis-cli --rdb` for Redis, `sqlite3 "VACUUM INTO '<target>'"` for SQLite. Files are named
  `<instance>-<YYYYMMDD-HHMMSS>.<extension>` with a numeric suffix on same-second collisions. Backups ignore the write
  switch: read-only mode can still take a snapshot
- **Restore** — MySQL and PostgreSQL replay the dump through their clients; SQLite checks the 16-byte header, copies
  the live database to `<dbfile>.pre-restore-<timestamp>` and then renames the backup into place, so every restore can
  be undone. Redis does not support online restore: the RDB is only read at startup, so the call returns 400 with
  manual steps (stop the server, overwrite `dump.rdb`, start it again)
- **Retention** — after each backup the newest `keep` files (1–100) stay and older ones are deleted; the listing
  reports the directory and the count
- **Editing** — the same path constraints as web servers: a lexical pass rejects `..`, a real-path pass rejects
  symlinks leading outside, the target must exist, and a single file is capped at 2 MiB. Databases have no generic
  validation command like `nginx -t`, so no syntax check is claimed: the previous content is saved as
  `<file>.gugu-bak-<timestamp>`, the new content is read back byte for byte and the instance is re-inspected; a
  mismatch or a failed inspection rolls back to the original bytes. In the panel a file whose password was masked
  cannot be edited and saved directly
- **Audit** — `db.check`, `db.query`, `db.save`, `db.start`, `db.stop`, `db.restart`, `db.reload`, `db.backup`,
  `db.restore` and `db.backup.delete`, with the instance name as the target
- **Security gate** — `write = true` on a non-loopback bind without `daemon.api_key` makes the daemon refuse to
  start: write access means running write statements, overwriting databases with backups and editing configs, gated by
  the same table as the terminal, file writes and web server writes
- **Problems are reported, not fatal** — a declared instance with a missing engine, a missing config or database file,
  or a duplicate name lands in the list's `problems` and the instance's `problem`; the daemon still starts and other
  instances keep working

```mermaid
flowchart TD
    A["POST /api/v1/dbstack/{name}/query"] --> B["First word decides: anything outside the read set is a write"]
    B -->|Write while write = false| R["403 DbReadOnly naming the switch"]
    B -->|Allowed| C["Locate the client: same name as binary / same directory / PATH"]
    C -->|Missing| U["503 DbUnavailable naming the program"]
    C --> D["Run with fixed arguments; the password travels in the environment"]
    D --> E["Parse header and rows: columns, count, truncation, elapsed"]
    E --> F["Return rows and the client's own output; writes are audited as db.query"]
```

```mermaid
flowchart LR
    B["POST /{name}/backups"] --> C["Dump by engine: mysqldump / pg_dump / redis-cli --rdb / VACUUM INTO"]
    C --> D["Land in backup_dir with the instance name and a timestamp"]
    D --> E["Prune backups beyond keep"]
    R["POST /{name}/restore"] --> G{"Can the engine restore online"}
    G -->|Redis| H["400: stop, overwrite dump.rdb, start again"]
    G -->|"MySQL / PostgreSQL / SQLite"| I["Replay; SQLite keeps a .pre-restore copy first"]
    I --> J["Audit as db.restore"]
```

### Built-in WebUI Terminal

```toml
[daemon]
api_key = "your-secret-key"      # required for 0.0.0.0 / LAN binds, or startup fails

[daemon.web]
terminal = true                  # default false; enables a real shell in the browser
addr = "127.0.0.1"               # loopback-only use may omit the API Key
```

- **A real PTY, not a line executor** — ConPTY on Windows and `openpty` on Unix (`portable-pty`), so the shell
  believes it is attached to a terminal: `cd`, `less`, colors, completion and TTY-only programs work. Output is
  streamed to the browser in chunks and rendered by xterm.js
- **Security gate** — the terminal is off by default. A bind on `127.0.0.1` / `localhost` / `::1` relies on local
  isolation; any other address (including `0.0.0.0`) requires `daemon.api_key` (or `GUGU_API_KEY` / `--api-key`),
  otherwise the daemon refuses to start. The check runs before the manager starts, so you never get a half-working
  daemon whose panel opens but whose terminal cannot
- **Auth and same-origin** — terminal routes live under the protected router and inherit API Key auth; the browser
  passes it as `?token=`. WebSockets are not constrained by the browser same-origin policy, so the handshake also
  requires `Origin` to match `Host`; without an API Key, `Host` must be a loopback address, which blocks DNS rebinding
  that points a malicious domain at 127.0.0.1. When disabled, `GET /api/v1/terminal` returns `{"enabled": false}` and
  the WebSocket returns 403 before upgrading
- **Session limits** — at most 4 concurrent sessions (the 5th gets 429); 30 minutes without input or output closes
  the session and reclaims the PTY; closing the panel, losing the network or pressing Close kills the child and
  releases the slot
- **Audit** — opening records `terminal.open` (status 101); closing records `terminal.close` (status 200, detail
  carries duration and shell). The User-Agent is the browser's; the source prefers `X-Forwarded-For` / `X-Real-IP` and
  falls back to `-` because a WebSocket upgrade has no peer address. The upgrade request is a GET, so the audit
  middleware does not see it; the terminal handler records it itself
- **Working directory** — new sessions start in the config file's directory, so relative paths from the config can
  be inspected directly with `cd logs`
- **Assets** — xterm.js 5.3.0 and fit addon 0.8.0 are vendored under `web/vendor/` (MIT, licenses alongside),
  embedded in the binary and never loaded from a CDN; upgrading them requires a rebuild
- **Protocol** — client `{"type":"input","data":"..."}` and `{"type":"resize","cols":120,"rows":30}`; server
  `{"type":"ready","shell","cwd","max_sessions","idle_timeout_secs"}`, `{"type":"data","data":"..."}` and
  `{"type":"exit","code","reason"}`

### Multiple Nodes

```toml
[daemon]
node_name = "hub"                # Display name, defaults to the hostname

[[nodes]]
name = "web1"                    # Node id: used in the URL path and by --node; not . or ..
label = "Shanghai Web"           # Display name, optional
url = "http://10.0.0.12:9090"    # Remote node address
api_key = "that node's daemon.api_key"   # required for non-loopback addresses
```

- **Topology** — only the hub needs this config. Remote nodes keep running gugu as usual and do not need to know about the hub; they only expose their HTTP port and, when needed, their own `daemon.api_key`
- **Switching is operating** — the top-bar selector repoints the process list, logs, metrics, audit and forms at that node, so start/stop and config edits apply there directly. Live status and logs follow through `WS /api/v1/ws?node=`, which the hub relays, still one push every 2 seconds
- **Health** — the hub probes each node's `GET /api/v1/node` every 5 seconds and records online state, round-trip latency, version and process counts. The top-bar dot and `gugu nodes` read the same data; when a node is offline the last error is shown in a banner
- **HTTP proxy** — `/api/v1/nodes/{node}/...` forwards method, query string, body, `Content-Type` and download headers unchanged, signing the request with that node's key; the response is streamed through, so downloading a large log does not build a copy in the hub's memory
- **Source chain** — forwarded requests carry `X-Forwarded-For`: an existing chain is kept as-is and the hub appends the peer it sees; WebSocket upgrade requests carry the same header. The node's audit and terminal sessions record the original client rather than the hub
- **CLI** — `gugu nodes` lists nodes; `--node <name>` routes any client command through the hub, e.g. `gugu --node web1 restart api`. The id is escaped as a URL path segment, and `.` / `..` are rejected before the request is sent, so they can never fold back onto the hub's own API
- **Audit** — a proxied write is recorded on the hub with the same action code, and the target is prefixed with the node id (`web1/api`) so local and remote operations stay distinguishable. In the remote node's own audit the client address is the first hop of the hub-forwarded `X-Forwarded-For`, while the client type (CLI / WebUI) is preserved from the forwarded headers
- **Security** — a node pointing at a non-loopback address must have an `api_key`, otherwise the daemon refuses to start (the same gate as the terminal); remote keys appear only in the hub config and in forwarded requests
- **Terminal** — the built-in terminal operates the machine running gugu and is local-only; the entry is hidden while a remote node is selected, so use that node's own panel when you need a shell there
- **When it applies** — the node table is read at daemon startup; restart the daemon after editing `[[nodes]]` (`gugu reload` reloads process config and daemon settings, it does not rebuild the node table)

### Resource Hard Limits

```toml
[daemon]
cgroup_root = "/sys/fs/cgroup"   # Linux only; point it at a writable subtree in containers or systemd delegation

[processes.my-app]
cpu_max = "50%"                  # half a core; also 0.5 (cores) or "50000 100000"
memory_max = "512M"              # crossing it hits the hard limit — this is not a restart
pids_max = "128"                 # process/task cap, fork-bomb protection
```

Linux uses cgroup v2 and Windows uses a Job Object. Both apply at startup: a configured limit must take
effect, and a limit that cannot be created fails the start.

- **Linux prerequisites** — the cgroup v2 unified hierarchy (`cgroup.controllers` under the mount point)
  and write access: run as root, or point `cgroup_root` at a subtree delegated to you. A missing
  cpu / memory / pids controller fails the start and names the missing one
- **Linux when it applies** — before exec, the daemon creates `<cgroup_root>/gugu/<name>-<hash>`, writes
  the limits, and the child writes itself into `cgroup.procs` between `fork` and `exec`: the whole tree
  is limited from its first instruction, with no "start it, then move it" window
- **Linux inheritance and cleanup** — children and grandchildren stay in the same cgroup; when the
  process exits or is stopped the daemon writes `cgroup.kill` and removes the directory, so no orphan
  escapes. A leftover directory from a previous run is cleared on the next start
- **Linux memory semantics** — `memory.max` is a kernel limit: crossing it triggers the cgroup OOM and
  the whole group is killed (`memory.oom.group = 1`), with `memory.swap.max = 0` so swapping cannot
  dodge the cap. The daemon only sees the exit (usually 137); `auto_restart` can bring it back
- **Windows mapping** — `memory_max` becomes the Job commit-memory cap (`JobMemoryLimit`), `pids_max`
  becomes the active-process cap (`ActiveProcessLimit`), and `cpu_max` becomes a CPU rate hard cap
  (`JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP`). Limits are written when the Job is created; the main
  process is assigned right after `spawn`, and processes it spawns inherit the same Job
- **Windows semantics** — CPU is throttled rather than killed, and `CpuRate` is a share of the whole
  machine: `cpu_max = "10%"` on a 16-logical-core host becomes 0.625% of the machine, printed in the
  start log. `memory_max` caps committed memory for the whole Job; overruns make new allocations fail
  and the process usually reports an error and exits. `pids_max` counts processes, not threads
- **Versus `max_memory_mb`** — `max_memory_mb` is the daemon's own watchdog: sample, then restart.
  `memory_max` is enforced by the OS, so the process cannot overuse before being killed. Both may be set
- **Other platforms** — configuring any limit fails the start with an explicit message; it is never
  silently ignored

### Check, Update and One-click Upgrade

```toml
[daemon.update]
provider = "github"              # github / gitee / manifest
repo = "hongweifei/gugu-guard"
auto = "check"                   # off / check / install
check_hours = 24
# mirror = "https://mirror.example.com/"   # assets only; the manifest is fetched directly
# restart = true                  # start the daemon again after the swap
```

The entry sits at the bottom of the sidebar: click the version to open "Version & Update", which shows the
current and latest versions, the release notes and the auto-update policy; "Install now" runs the download
and the swap. On the command line the same thing is `gugu update --check` and `gugu update`.

```mermaid
sequenceDiagram
    participant UI as WebUI / CLI
    participant D as Daemon
    participant S as Release source
    participant H as Swap helper
    UI->>D: POST /api/v1/update/apply
    D->>S: Download the asset for this platform
    D->>D: Unpack, then verify sha256 / --version
    D->>H: Start __apply-update from the new binary in the staging dir
    D-->>UI: 202, then shut down gracefully
    H->>H: Wait for the old process, rename it to .bak, move the new file in
    H->>D: gugu daemon start
    UI->>D: Reconnect and read the new version
```

- **Why a helper process** — a running executable cannot be overwritten on Windows and cannot be written
  on Unix (ETXTBSY), so the swap has to come from another process after the old one exits. The helper runs
  from `<binary dir>/.gugu-update/<version>/`, so replacing the target does not touch itself; its output
  goes to `apply.log` in the same directory
- **Verification** — after unpacking, the new binary is run with `--version` and its answer must equal the
  target version; when the release asset carries a `digest` (GitHub) or the manifest provides `sha256`, the
  archive digest is checked as well. Files are touched only after both pass
- **Failure handling** — if the move fails after the target has been set aside, the helper puts `.bak`
  back and records the reason; with `keep_backup = true` the old binary stays as `gugu.exe.bak`, so a
  manual rollback is always one rename away
- **Port handover** — the helper starts the new daemon without inherited handles and the listening socket
  itself is marked non-inheritable, so the port is released together with the old process. While the
  address is still in `TIME_WAIT`, binding retries every 500 ms for up to 30 seconds; when the port belongs
  to another live process the bind fails at once
- **Service managers** — under systemd or the Windows service wrapper set `restart = false` and let the
  manager bring the daemon back; a second start from the helper would collide with the PID file and port
  (the new binary is already in place either way)
- **Auto-update** — `check` only checks and lights the sidebar badge; `install` runs the whole flow and
  restarts as needed. The first automatic check happens 30 seconds after startup, then every `check_hours`
- **Sources** — `github` and `gitee` read their release list APIs and skip drafts and pre-releases;
  `manifest` reads a JSON file you host:
  `{"version":"0.2.0","notes":"…","assets":{"windows-x86_64":"https://…/gugu.zip"}}`.
  Internal deployments can maintain just that file, or put a proxy prefix in front of the official
  assets with `mirror`
- **Scope** — an update acts on the binary running on this machine; while a remote node is selected the
  same entry operates on that node

## CI & Release

- **CI** (`.github/workflows/ci.yml`): on Windows and Linux it runs `cargo fmt --check`,
  `cargo clippy -- -D warnings` and `cargo test`; on `master` it also mirrors branches and tags to Gitee
  (set the `GITEE_TOKEN` secret; the step skips itself when the secret is absent)
- **Release** (`.github/workflows/release.yml`): pushing a `v*` tag builds both platform bundles and
  creates a Release with `gugu-windows-x86_64.zip` / `gugu-linux-x86_64.tar.gz`
- Equivalent local gates (same as CI):

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Changelog

See [CHANGELOG.md](CHANGELOG.md) for release notes.

## License

MIT — see [LICENSE](./LICENSE)
