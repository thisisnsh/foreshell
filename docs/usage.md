# Usage

Type as you always do. When the grey text is what you want, press `→`. Nothing is suggested on an empty
line, except in bash 3.2.

## Keys

| Shell | You see | Accept | More options |
|---|---|---|---|
| zsh | Grey text after the cursor as you type | `→` `End` `Ctrl-F` | `↓` `↑` |
| bash 4 or newer | The suggestion on your line, once you press the key | `→` | `→` again |
| bash 3.2, the one in macOS | The likeliest next command in a dim line above the prompt | `Ctrl-]` | |

**In zsh**

* `←` dismisses the suggestions until you clear the line or run something. `→` or `↓` brings them back sooner.
  To use `Esc` instead: `foreshell settings dismiss esc`.
* `↑` on the first option closes just the list.
* `⌥→` or `Alt-F` accepts one word at a time.

**In bash**, `→` after the last option brings back what you typed. bash 3.2 can't tell foreshell what you're
typing, so it shows the next command before you type.

## What it completes

foreshell can suggest names you've never used. It combines what's on your computer with your history and any
rules you've taught it.

| Type | To get |
|---|---|
| `cd ` | Folders, the ones that changed last first |
| `cat `, `vim `, `cp ` and others | Files and folders. After any other command, type a path with a `/` |
| `make ` | The targets in the Makefile. foreshell reads the file and never runs `make` for this |
| `npm run `, `pnpm run `, `yarn run `, `bun run ` | The scripts in `package.json` |
| `ssh `, `scp `, `sftp `, `rsync ` | The hosts in `~/.ssh/config` |
| `git switch `, `git merge `, `git rebase ` and others | Branches |
| `git push `, `git pull `, `git fetch ` | Remotes, then branches |
| `git add `, `git diff ` | Changed files, and new ones for `git add` |
| `mv `, `cp `, `ln ` | Existing sources and destinations, including files that could be overwritten. Multiple sources require a directory |
| `claude --resume `, `claude -r ` | Claude sessions in this project, most recently modified first |
| `codex resume `, `codex fork ` | Recent interactive sessions in this directory and `--last`. Use `--all ` to include other directories |
| `cargo run --bin `, `--example `, `-p ` | Binaries, examples and workspace packages from offline Cargo metadata |
| `brew info `, `aws --profile `, `tmux attach -t ` | Installed packages, configured profiles and tmux sessions |
| `kill -0 12` | Matching process IDs for your user. Signal zero checks process existence |

In zsh, `↓` lists up to 20 and scrolls. When you accept a folder with a `/` at the end, it goes on with what's
in it. In bash 4 or newer, press `→` after typing the start. bash 3.2 can't show these.

Docker, GitHub, Kubernetes and Terraform names are [off by default](settings.md#live-lookups).

## Resume the session from this tab

After `claude --resume ` or `codex resume `, foreshell can put the last session from the current tab first.
Add a [Claude SessionStart hook](https://code.claude.com/docs/en/hooks) in `~/.claude/settings.json`
or a [Codex SessionStart hook](https://developers.openai.com/codex/hooks/) in `~/.codex/hooks.json`.
Merge this example into existing hooks. Use `foreshell session-hook codex` for Codex.

```json
{
  "hooks": {
    "SessionStart": [
      {"hooks": [{"type": "command", "command": "foreshell session-hook claude"}]}
    ]
  }
}
```

The shell plugins export `FORESHELL_TAB`, and the hook passes the session ID and working directory to the local
background process. Tab preferences last until it restarts.

Without the hook, foreshell still finds sessions by folder. It uses Claude project filenames and modification
times, or a read-only query of Codex's local threads database. These formats can change across versions. The
results are kept in memory. Commands you run go through the usual history filters. Flags you used before,
including permission bypass flags, can appear in suggestions.

## Commands

| Command | |
|---|---|
| `foreshell` | Shows what works, how to fix the rest and how to use it |
| `foreshell settings` | Shows or changes everything, including the AI model |
| `foreshell suggestions` | Shows or changes what is suggested after each command |
| `foreshell teach` | Teaches a follow-up interactively or with two quoted commands |
| `foreshell never PATTERN` | Hides suggestions matching the pattern |
| `foreshell forget TEXT` | Deletes recorded commands that contain the text |
| `foreshell stats` | Keystrokes saved, what to teach it and what you use most |
| `foreshell predict --after "git add ."` | What it would suggest, and why |
| `foreshell eval [--with-taught]` | Replays history to measure suggestions, optionally including your rules |
| `foreshell report [TITLE]` | Opens a GitHub bug report for you to review |
| `foreshell update [VERSION]` | Installs the latest release or a specific version |
| `foreshell version` | Shows which version you have, like `foreshell -v` |
| `foreshell install` | Sets up your shell |
| `foreshell uninstall` | Removes it from your shell |

`foreshell settings` and `foreshell suggestions` open menus in the terminal, with `Tab` between them. The keys
are shown at the bottom. `foreshell --help` explains the options of each command.
