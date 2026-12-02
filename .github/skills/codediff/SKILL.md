---
name: codediff
description: Open a Git repository's uncommitted changes, revision comparison, branch diff, or commit range in codediff inside a live GUI terminal tab or window (locally or over SSH) so the user can visually review diffs. Trigger whenever the user asks to preview, inspect, or open changes in codediff or a terminal diff viewer.
---

# Preview Diffs in `codediff`

Launch `codediff` inside a persistent GUI terminal tab so the user can interactively inspect diffs, stage/unstage files (`Space`), and quit (`q`) without the window vanishing when your shell tool exits.

## Step 1 — Preflight & CLI Command Construction

Validate everything **before** spawning a GUI terminal so you never open a window that flashes and closes on error:

1. **Verify binary & Git revisions** (run locally, or on `<host>` via non-interactive `ssh <host> '...'` first):
   - Binary exists: `command -v codediff` (POSIX), `Get-Command codediff` (PowerShell), or `test -x <explicit_binary_path>` when reviewing with a local build. If missing, stop and inform the user instead of launching a terminal.
   - Repository is valid: `git -C <repo> rev-parse --git-dir`.
   - Revision endpoints resolve: `git -C <repo> rev-parse --verify '<rev>^{commit}'` for every revision named in the request.
2. **Build the exact `codediff` command** (`codediff [--config <PATH>] [--] [REV]`):
   - Working tree changes (unstaged, staged, and untracked files in one explorer with live `Space` stage/unstage):
     `codediff` *(note: there is no top-level `--staged` flag)*
   - Working tree compared against a single revision:
     `codediff <rev>` (e.g. `codediff main`, `codediff HEAD~1`)
   - Two-dot range between two revisions (empty side defaults to `HEAD`):
     `codediff <revA>..<revB>` (e.g. `codediff HEAD~1..HEAD`, `codediff main..`)
   - Three-dot branch diff from merge-base (empty side defaults to `HEAD`):
     `codediff <revA>...<revB>` (e.g. `codediff main...HEAD`)
   - Revision literally named `doctor` or `debug`:
     `codediff -- <rev>`
3. **Remote SSH targets MUST allocate a PTY**:
   - `codediff` is a full-screen TUI and exits immediately without a TTY.
   - Wrap the remote command in **single quotes** locally so the local shell never expands `$HOME` or splits `&&`, and leave `~` unquoted inside the remote string so the remote shell expands it:
     `ssh -t <host> 'cd ~/path/to/repo && codediff <rev>'`

## Step 2 — Terminal Selection & Single-Window Tab Reuse

Honor any terminal explicitly named by the user. Otherwise prefer an already-running tab-capable GUI terminal so repeated previews open as clean tabs in one review window, falling back to the OS default terminal:

### WezTerm (Windows / macOS / Linux)
1. **Discover the live GUI socket** in the same shell call that runs `wezterm cli` (when `WEZTERM_UNIX_SOCKET` is unset):
   - Inspect `gui-sock-*` in `~/.local/share/wezterm` (or `$XDG_RUNTIME_DIR/wezterm`), keep sockets whose trailing PID (`gui-sock-<sockPid>`) is alive (`Get-Process -Id $sockPid` on PowerShell—never assign to read-only `$PID`; `kill -0 "$sock_pid"` on POSIX), pick the newest one, and set `WEZTERM_UNIX_SOCKET` to its full path.
2. **Reuse the existing window as a tab** (inspect `wezterm cli list` for an active `WINID`, typically `0`):
   - POSIX (`sh`/`zsh`/`bash`):
     ```sh
     pane_id=$(wezterm cli spawn --window-id <win_id> --cwd "<local_dir>" -- <cmd...>)
     wezterm cli set-tab-title --pane-id "$pane_id" "<short title>"
     wezterm cli activate-pane --pane-id "$pane_id"
     ```
   - PowerShell:
     ```powershell
     $paneId = (wezterm cli spawn --window-id <win_id> --cwd "<local_dir>" -- <cmd...>).Trim()
     wezterm cli set-tab-title --pane-id $paneId "<short title>"
     wezterm cli activate-pane --pane-id $paneId
     ```
   *(For SSH targets, omit `--cwd` and pass `-- ssh -t <host> 'cd <repo> && <codediff_cmd>'`.)*
3. **Cold start** (only if no live GUI socket/window exists): launch `wezterm-gui start --cwd "<local_dir>" -- <cmd...>` detached via **Step 3**, poll briefly for `gui-sock-*` to appear, then set the tab title with `wezterm cli set-tab-title`.

### Windows Terminal (`wt.exe` on Windows)
```powershell
wt.exe -w codediff new-tab --title "<short title>" -d "<local_dir>" -- <cmd...>
```
`-w codediff` reuses a single dedicated `codediff` window across tabs and hands off creation over COM outside your process tree.

### Kitty (macOS / Linux)
- When remote control is active: `kitten @ launch --type=tab --tab-title "<short title>" --cwd "<local_dir>" <cmd...>`
- Otherwise cold-start `kitty --title "<short title>" --directory "<local_dir>" <cmd...>` detached via **Step 3**.

### macOS `Ghostty` / `iTerm2` / `Terminal.app`
- **Ghostty**: `open -na Ghostty --args --working-directory="<local_dir>" -e <cmd...>`
- **iTerm2 / Terminal.app**: run concise `osascript` to open a new tab in the front window (or a new window if none is open) executing `cd <local_dir> && <codediff_cmd>`.

## Step 3 — Process Detachment Rule (NEVER use `nohup`)

Never spawn a GUI terminal directly or with `nohup ... &`:
- Agent tool runners isolate each command in a Windows Job Object (`KILL_ON_JOB_CLOSE`), POSIX process group, or Linux cgroup and terminate every descendant when the tool call finishes.
- `nohup` only masks `SIGHUP`; it cannot survive Job Object closure, cgroup teardown, or `SIGKILL`.
- Always delegate process creation outside the agent's process tree:
  - **Terminal IPC first** (`wezterm cli spawn`, `wt.exe`, `kitten @ launch`): spawned by the running terminal server/broker—inherently detached with zero risk.
  - **macOS cold start**: `open -a <App> --args ...` (parented to `launchd`).
  - **Windows cold start** (for non-`wt` GUI apps like `wezterm-gui.exe`):
    `Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = '"C:\Program Files\WezTerm\wezterm-gui.exe" start -- ...' }` (parented to `WmiPrvSE.exe`, outside the agent Job Object).
  - **Linux cold start**: `systemd-run --user --scope <term> ...` (fallback: `setsid -f <term> ... >/dev/null 2>&1 < /dev/null`).
