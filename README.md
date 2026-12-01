# rgvaterm

A fast, flat, keyboard-first terminal for macOS, written in Rust. It combines:

- **tmux**: sessions, windows, splits, a prefix key, vim copy/history mode, status-bar plugins, and sessions that persist.
- **zellij**: a floating pane whose state persists while it is hidden.
- **ghostty**: theme files (any Ghostty theme works as-is).
- **herdr**: sounds when an AI agent finishes or asks for input.
- **AI agent tracking**: markers in the bar, sessions and windows, plus a list of every agent.

## Architecture

```
rgvaterm (GPU window, wgpu/Metal)  ──unix socket──  rgvaterm server (daemon)
   draws cells, sends keys                            owns PTYs + terminal emulation
                                                      (alacritty_terminal), sessions,
                                                      layout, status bar, agents
```

The server composes the whole screen and sends the GUI only the rows that changed.
Closing the window detaches; your shells keep running. Layouts and working
directories are also saved to `~/.local/state/rgvaterm/sessions.json`, and
restored when the server starts fresh (after a reboot, for example).

## Install

```sh
cargo install --path .     # puts `rgvaterm` in ~/.cargo/bin
rgvaterm                   # open a window (starts the server if needed)
rgvaterm attach -t work    # attach to or create the session "work"
rgvaterm ls                # list sessions
rgvaterm kill-server       # stop everything (saves the layout first)
rgvaterm themes            # list available themes
```

## macOS app

```sh
scripts/bundle-macos.sh --install   # build rgvaterm.app and copy it to /Applications
```

After that, open **rgvaterm** from Spotlight, Launchpad or the Dock.
- Closing the window or pressing `Cmd-Q` only detaches; your sessions keep running in the background server.
- `Cmd-N` opens another window.
- When the server runs from the app, it imports your login shell's `PATH`, so status plugins and `run:`/`command:` find Homebrew tools.
- The app and the `rgvaterm` CLI (`cargo install --path .`) share the same server.
- Translucency works like Ghostty's: set `[window] background_opacity = 0.97` and `background_blur = 65`.
  - `titlebar = "transparent"` makes the title bar share that blurred background.
  - `titlebar = "hidden"` removes the title bar; you can drag the window by its background.
  - Only the default background is translucent. Text, the cursor and colored cells stay opaque.
  - `<prefix> r` applies window settings live: opacity, blur, font, padding and Option-as-Alt. Changing `titlebar` needs a new window.

After rebuilding the app, run `rgvaterm kill-server` once so the new build takes over. Your layout is saved and restored.

## Fonts and icons

Set `[font] path` (plus `bold_path` / `italic_path`) to a `.ttf`/`.otf`, or `file.ttc#N` for a collection. When a character is missing from your font, rgvaterm looks in this order:

1. `[font] fallback` fonts
2. Symbols Nerd Font Mono, for prompt and editor icons (`brew install --cask font-symbols-only-nerd-font`)
3. whatever installed font macOS (CoreText) picks for that character, as Ghostty does

Color emoji aren't rendered yet.

## Keys

The default prefix is `C-a` (set `keys.prefix`). Press `<prefix> ?` to see every binding.

| Key | Action | Key | Action |
|---|---|---|---|
| `c` | new window | `S` | new session |
| `n` / `p` | next / prev window | `(` / `)` | prev / next session |
| `1`..`9` | select window | `$` | rename session |
| `Tab` | last window | `s` | choose session |
| `,` | rename window | `w` | session/window tree (with agents) |
| `&` | kill window | `a` | **list AI agents** |
| `%` or `\|` | split right | `f` | **toggle floating pane** |
| `"` or `-` | split down | `[` | copy / history mode |
| `h j k l` | focus pane | `]` | paste |
| `H J K L` | resize pane | `d` | detach (close window) |
| `z` | zoom pane | `r` | reload config |
| `=` | equalize splits | `x` | kill pane |
| `o` | next pane | `C-a` | send `C-a` to the program |

**Copy mode** (`<prefix> [`) uses vim keys: `h j k l w b e W B E 0 ^ $ H M L { } %`, `gg`/`G`,
`C-u`/`C-d`/`C-b`/`C-f`, `v` (char), `V` (line), and `C-v` (block) to select, `y` to yank to the clipboard,
`Y` to yank the line, `/` and `?` to search with a regex, `n`/`N` to repeat the search, and `q`/`Esc` to exit.

**Mouse wheel / trackpad** scrolls the pane under the pointer:
- In a shell, it scrolls history, and typing jumps back to the bottom.
- Apps that ask for the mouse (nvim with `mouse=a`, lazygit) get real wheel events.
- Other full-screen apps (`less`, `man`) get arrow keys.
- In copy mode, the copy cursor moves with the scroll.
- `scroll_lines` sets the lines per wheel notch (default 3); trackpads scroll smoothly.
- Clicking does nothing (keyboard-first).

**Pickers** (`s`, `w`, `a`): `j`/`k` to move, `Enter` to jump, `1`-`9` to jump directly, `x` to kill, `q`/`Esc` to close.

**GUI keys**: `Cmd-v` pastes, `Cmd-=` / `Cmd--` / `Cmd-0` change the font size, `Cmd-n` opens a new window, and `Cmd-q` quits (this detaches; nothing is killed), and `Cmd-Ctrl-f` toggles fullscreen.

**Text editing** (defaults in `[keys.global]`, like Ghostty): `Cmd-Left` / `Cmd-Right` jump to the start / end of the line (`C-a` / `C-e`), and `Option-Left` / `Option-Right` move by word (`\eb` / `\ef`, either Option key). Override them, or remove one with `"M-Left" = "none"`. `D-` means Cmd in key specs.

## AI agent tracking

Each pane exports `RGVATERM_PANE` and `RGVATERM_BIN`. Agents report their state with:

```sh
rgvaterm notify --state ask    # waiting for input: plays sound_ask and shows "?"
rgvaterm notify --state idle   # finished: plays sound_done and shows "✓" until you look at it
rgvaterm notify --state busy   # working: shows "●"
rgvaterm notify --state off    # agent exited: clear the marker
```

The markers appear in several places:

- next to the window name in the bar;
- `[session?]` in the bar for *other* sessions that need you;
- as a global `? 2  ✓ 1` counter at the right edge;
- broken down per session, window and pane in `<prefix> w`;
- in a list of all agents, sorted by urgency, in `<prefix> a`.

Outside rgvaterm, `notify` is a silent no-op.

### Claude Code

Add this to `~/.claude/settings.json`:

```json
{
  "hooks": {
    "Notification":     [{ "hooks": [{ "type": "command", "command": "${RGVATERM_BIN:-true} notify --state ask" }] }],
    "Stop":             [{ "hooks": [{ "type": "command", "command": "${RGVATERM_BIN:-true} notify --state idle" }] }],
    "UserPromptSubmit": [{ "hooks": [{ "type": "command", "command": "${RGVATERM_BIN:-true} notify --state busy" }] }],
    "PostToolUse":      [{ "hooks": [{ "type": "command", "command": "${RGVATERM_BIN:-true} notify --state busy" }] }],
    "SessionEnd":       [{ "hooks": [{ "type": "command", "command": "${RGVATERM_BIN:-true} notify --state off" }] }]
  }
}
```

### GitHub Copilot CLI

Save this as `~/.copilot/hooks/rgvaterm.json` (or `$COPILOT_HOME/hooks/`):

```json
{
  "version": 1,
  "hooks": {
    "notification":        [{ "type": "command", "matcher": "permission_prompt|elicitation_dialog", "bash": "${RGVATERM_BIN:-true} notify --state ask", "timeoutSec": 5 }],
    "agentStop":           [{ "type": "command", "bash": "${RGVATERM_BIN:-true} notify --state idle", "timeoutSec": 5 }],
    "userPromptSubmitted": [{ "type": "command", "bash": "${RGVATERM_BIN:-true} notify --state busy", "timeoutSec": 5 }],
    "postToolUse":         [{ "type": "command", "bash": "${RGVATERM_BIN:-true} notify --state busy", "timeoutSec": 5 }],
    "sessionEnd":          [{ "type": "command", "bash": "${RGVATERM_BIN:-true} notify --state off", "timeoutSec": 5 }]
  }
}
```

### Codex and others

Any agent that can run a command on events works. For Codex, add this to `~/.codex/config.toml`:

```toml
notify = ["sh", "-c", "${RGVATERM_BIN:-true} notify --state idle"]
```

## Actions you can bind

Bind these in `[keys.bindings]` (after the prefix) or `[keys.global]` (no prefix). Use `"none"` to unbind a default.

| Action | What it does |
|---|---|
| `list-keys` | the shortcut list (default `<prefix> ?`). It's grouped and filterable with `/`, and `Enter` runs the selected shortcut |
| `popup:NAME` | toggles `[popups.NAME]`: a command or shell in a floating box that stays alive while hidden |
| `command:NAME` | runs `[commands.NAME]`: asks for each of `prompts`, then runs `run` with `{1}`, `{2}`, `{pane_cwd}`, `{session}` and `{window}` (all shell-quoted) |
| `run:CMD` | runs a shell command in the background, in the focused pane's directory |
| `send-keys:BYTES` | sends bytes to the pane (`\e`, `\x1b`, `\r`, `\n`, `\t`), e.g. `"S-Enter" = "send-keys:\\e[13;2u"` |
| `navigate-left/right/up/down/last` | the vim-tmux-navigator behavior: moves focus, or passes the key through when vim/nvim/fzf is in the foreground (the editor moves to rgvaterm with `rgvaterm focus left` etc. at its own edge; see `rgvaterm focus --help`) |
| `move-pane-left/right/up/down` | moves the pane to a full-height or full-width edge (`tmux move-pane -f`) |
| `focus-*`, `split-right/down`, `resize-*`, `zoom`, `equalize`, `last-pane`, `kill-pane` | panes |
| `new-window`, `next/prev/last-window`, `select-window-N`, `rename-window`, `kill-window` | windows |
| `new-session`, `next/prev/last-session`, `rename-session`, `kill-session`, `choose-session`, `choose-tree` | sessions |
| `agents`, `toggle-floating`, `copy-mode`, `paste`, `detach`, `reload-config`, `send-prefix` | everything else |

`keys.repeat = ["m"]` makes a prefix key repeatable without pressing the prefix again (tmux `bind -r`).

Scripts can open windows with `rgvaterm new-window [-c DIR] [-n NAME] [COMMAND]`. Inside `run:` and `command:`, the binary is available as `$RGVATERM_BIN`.

## Config

See [`config.example.toml`](config.example.toml) and copy it to `~/.config/rgvaterm/config.toml`.
It covers:
- themes, fonts, and `option_as_alt` (`true`, `"left"` or `"right"`)
- the prefix and bindings
- bar layout: `window_list = "left" | "center" | "right"`, `window_format`, and colored plugins on either edge (shell commands run on an interval)
- UI colors in `[colors]`
- sounds, popups, commands
- persistence: layout, working directories, pane contents, and re-launching programs such as nvim

## Development

```sh
cargo test
cargo run -- server --foreground                      # server with logs on stderr
RGVATERM_SOCKET=$TMPDIR/dev.sock cargo run            # isolated instance
rgvaterm capture --send 'key:C-a' --send '%' --wait 500   # headless screen dump (hidden debug command)
```
