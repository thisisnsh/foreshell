# foreshell

**Your next command, already typed.** foreshell learns how you work in the terminal and, from
the first letter, shows the command you're about to type. Press `→` to take it. It works in the terminal you already use, with
zsh or bash.

```
$ mkdir shop
$ cd shop          ← type "c", the rest is grey text. Press → to accept
```

Website: [foreshell.dev](https://foreshell.dev)

## Features

* **Knows what comes next.** Make a folder, type `c`, and it offers to enter it. Stage files, type `g`,
  and it writes the commit message.
* **Learns from every tab.** It starts with common commands and your shell history, then learns from each
  command you run, in every tab. What you do in a folder counts more there.
* **Has more than one idea.** Not the one you wanted? Press `↓` to see the other options, or
  `←` to dismiss them all. In bash, press `→` again.
* **Knows what's there.** It completes files, folders, git branches, make targets, scripts and SSH hosts, even
  ones you've never used. Press `↓` to go through them.
* **Takes your corrections.** Teach it a follow-up, pick a favorite, or remove a suggestion.
* **Writes your commit messages.** Apple's AI or yours reads what you staged and says what changed. AI never
  picks commands, and it's optional.
* **Never runs anything.** Nothing runs until you accept it and press Enter.

## Install

```sh
curl -fsSL https://foreshell.dev/install.sh | sh
```

Or with Homebrew:

```sh
brew tap thisisnsh/foreshell https://github.com/thisisnsh/foreshell
brew install thisisnsh/foreshell/foreshell
foreshell install
```

Both install the latest release. What is on `main` but not released yet doesn't reach you.

When it finishes, open a new tab and start typing. To see what works, how to fix the rest and how to use it,
run `foreshell`:

```
foreshell is ready

✓  zsh          ready
✓  background   running
✓  suggestions  from common commands, learning as you go
○  AI           off, Apple Intelligence is off
                turn it on in System Settings > Apple Intelligence & Siri
                then run  foreshell

How to use it
  Example: type "git st" and you may see   git st[atus]   (the part in [ ] is grey)
  → accept     ↓ other options     ← dismiss
  Nothing runs until you press Enter
```

**You need** macOS or Linux, and zsh 5.3 or newer or bash 3.2 or newer. Nothing else: foreshell is a single
program.

**What the installer does**

1. Puts the program in `~/.foreshell/bin`, with a link to it in `~/.local/bin`. Homebrew keeps it in its
   own folder instead.
2. Adds a short, marked block to `~/.zshrc`, or to your bash startup files.
3. Starts a small background process that answers your shell.

It also reads your shell history, to know what you usually run. `foreshell install --no-import` leaves the
history alone.

If you use zsh-autosuggestions, foreshell takes its place while it's running. Tab completion keeps
working as before.

**Try it first.** You need [Rust](https://rustup.rs) for this. It opens a sandbox that is deleted when you
type `exit`. Your shell, history and settings aren't touched.

```sh
git clone https://github.com/thisisnsh/foreshell.git
cd foreshell
git checkout "$(git describe --tags --abbrev=0)"     # the latest release
./try.sh zsh        # or: ./try.sh bash
```

> **Note:** pulling or building from source might not give you the stable version. `main` can have changes that
> aren't ready yet, and this README describes `main`. The commands above and the
> [releases](https://github.com/thisisnsh/foreshell/releases) are stable.

**Update** with `foreshell update`. To install a particular release, run `foreshell update 0.2.0`.
The command uses the original installation method, keeps your data and restarts the background process.
Open a new tab to load the updated keys.

The update command arrived in 0.4.0. On 0.3.0 or earlier, including after a downgrade, run the install
command again or use `brew upgrade thisisnsh/foreshell/foreshell` for the unversioned Homebrew formula.

**Choose a version**, or go back to one if an update went wrong. Your settings and what it learned are kept.
The versions are on the [releases page](https://github.com/thisisnsh/foreshell/releases).

```sh
curl -fsSL https://foreshell.dev/install.sh | FORESHELL_VERSION=0.2.0 sh
```

Or with Homebrew, where it then stays at that version:

```sh
brew update
brew trust thisisnsh/foreshell
brew uninstall foreshell
brew install thisisnsh/foreshell/foreshell@0.2.0
foreshell install
```

**Uninstall** with `foreshell uninstall`, and add `--purge` to delete everything it has stored too. If you
used Homebrew, run `brew uninstall foreshell` after that, or `foreshell@0.2.0` if you chose a version.

## Usage

Type as you always do. When the grey text is what you want, press `→`. Nothing is suggested on an empty
line.

| Shell | You see | Accept | More options |
|---|---|---|---|
| zsh | Grey text after the cursor as you type | `→` `End` `Ctrl-F` | `↓` `↑` |
| bash 4 or newer | The suggestion on your line, once you press the key | `→` | `→` again |
| bash 3.2, the one in macOS | The likeliest next command in a dim line above the prompt | `Ctrl-]` | |

In zsh, `←` dismisses the suggestions until you clear the line or run something, and `→` or `↓` brings
them back sooner. To use `Esc` instead: `foreshell settings dismiss esc`. `↑` on the first option closes just
the list. In bash, `→` after the last option brings back what you typed.

In zsh, `⌥→` or `Alt-F` accepts one word at a time. bash 3.2 can't tell foreshell what you're typing, so it
shows the next command before you type.

`foreshell settings` and `foreshell suggestions` open menus in the terminal, with `Tab` between them. In
suggestions, type to find a command and press Enter to change what follows it. The keys are shown at the bottom. `foreshell stats` shows how many keystrokes you've saved, and what to teach it.

### What's already there

These are offered even if you've never used them. What you did use comes first.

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

In zsh, `↓` lists up to 20 and scrolls. When you accept a folder with a `/` at the end, it goes on with what's in it.
In bash 4 or newer, press `→` after typing the start. bash 3.2 can't show these.

### Suggestions

A suggestion says "after this command, offer that one". foreshell learns them by itself, starting from
common ones and your shell history, and you can add your own.

```sh
foreshell suggestions                                      # see and change them in a menu
foreshell suggestions list                                 # or print them
foreshell teach                                            # open the teaching form
foreshell teach 'mkdir {a}' 'cd {a}'
foreshell suggestions prefer 'git add ...' 'git diff --cached'
foreshell suggestions unprefer 'git add ...'
foreshell teach 'cp {from} {to}' 'diff {from} {to}'
foreshell suggestions remove 'git add ...' 'git push'     # or just 'git add ...' for all that follows it
```

| Write | To match |
|---|---|
| `{a}` | One argument. Use any name you like. |
| `{user}/{repo}` | Parts of one argument |
| `{files...}` | One or more arguments |
| `...` | Anything or nothing, in the first command only |
| `{message}` | A commit message made from the names of your staged files, in the second command only. With nothing staged, you get the command up to there |
| `{ai: short, past tense}` | A commit message that the AI writes from your staged changes, and how you want it. In the message of a `git commit` only |
| `{{a}}` | A literal `{a}` |

**Teach** with `foreshell teach` or press `+` inside a group. Use `e` to edit a suggestion.
A new rule gets a head start while foreshell continues to learn. The old `suggestions add` command also works.

**Prefer** with Enter on a suggestion. A star marks the one that comes first when it fits what you
typed and works here. Choose another to replace it, or press Enter again to return to automatic ranking.

**Scores** show the relative strength of each follow-up before the current folder, prefix and other
context are considered. They are read-only. Existing scores from older versions are kept.

**To delete one**, press `Backspace` on it in the menu, whether it's yours, learned or a common one. It only
comes back if you run it there twice again. *Remove all of these* clears everything after a command.

A deleted suggestion can still show up in other places, where it's something you run often.
`foreshell forget "text"` deletes the commands with that text from what foreshell knows, and
`foreshell predict base` shows where each suggestion for `base` comes from.

What you set is in `~/.foreshell/suggestions.json`, which you can also edit by hand.

To take your suggestions to another computer, or share them:

```sh
foreshell suggestions export my-suggestions.json
foreshell suggestions import my-suggestions.json
```

The file has the ones you set and the ones foreshell learned. It leaves out web addresses, ids and
your folders in the learned ones, but look through it before you share it. Importing adds to what's
there. Imported rules include your preferences and replace matching rules.

### Settings

```sh
foreshell settings                  # see and change them in a menu
foreshell settings list always      # change one
```

| Name | Default | What it does |
|---|---|---|
| `list` | key | `key` shows the options when you press `↓`, `always` keeps them open |
| `flicker` | on | Makes the grey text flicker like a flame. zsh only |
| `dismiss` | left | The key that dismisses suggestions: `left` or `esc`. zsh only. In vi mode, `esc` only closes the options |
| `all-tabs` | on | Also learns from tabs without foreshell, through your history file |
| `ai` | apple | The AI that writes commit messages: `apple`, `ollama`, `server`, `command` or `off` |
| `ai-timeout` | 8 | How many seconds to wait for the AI, 1 to 60. Slow models need longer |

The last one is only shown while AI is on.

### AI commit messages

After `git add`, foreshell suggests a commit twice: with a message the AI wrote from your staged changes, and
with one made from the names of the files. The AI starts as soon as you've run `git add`. Until it's done you see
the other one, and it never changes what you've accepted. `git commit -am` only has the one from the names.

To have it write in your style, add a suggestion that says how:

```sh
foreshell teach 'git add ...' 'git commit -m "{ai: lowercase, present tense, under 50 characters}"'
foreshell teach 'git add {file}' 'git commit -m "{file}: {ai: why it changed}"'
```

With AI off, none of these are suggested or listed.

On a Mac with Apple silicon and macOS 26 or newer, foreshell uses Apple's on-device model. It needs
Apple Intelligence turned on. You can use another model instead:

```sh
foreshell settings ai ollama qwen2.5-coder:1.5b                       # a model in Ollama
foreshell settings ai server http://localhost:1234/v1 --model NAME    # LM Studio, llama.cpp, vLLM, …
foreshell settings ai command 'my-model --quiet'                      # prompt on stdin, message on stdout
foreshell settings ai apple                                           # back to Apple's
foreshell settings ai off                                             # no AI at all
foreshell settings ai on                                              # what you used before
```

A model is saved only if it answers a test question. If you choose a server that isn't on your
computer, foreshell tells you what it will receive and asks first. API keys stay in an environment
variable that you name with `--key-env`.

### Commands

| Command | |
|---|---|
| `foreshell` | Shows what works, how to fix the rest and how to use it |
| `foreshell settings` | Shows or changes everything, including the AI model |
| `foreshell suggestions` | Shows or changes what is suggested after each command |
| `foreshell teach` | Teaches a follow-up interactively or with two quoted commands |
| `foreshell update [VERSION]` | Installs the latest release or a specific version |
| `foreshell version` | Shows which version you have, like `foreshell -v` |
| `foreshell predict --after "git add ."` | What it would suggest, and why |
| `foreshell stats` | Keystrokes saved, what to teach it and what you use most |
| `foreshell forget TEXT` | Deletes recorded commands that contain the text |
| `foreshell install` | Sets up your shell |
| `foreshell uninstall` | Removes it from your shell |

`foreshell --help` explains the options of each.

## Privacy

* What it learns is stored on your computer, in `~/.foreshell`, which other users can't open.
* There is no account, no tracking and no foreshell server.
* Your commands never leave your computer.
* The AI only sees changes you've staged with git, and the names of those files. With Apple's model, or a model
  on your computer, they stay there. If you choose a server somewhere else, it receives them when a commit could
  be next. Files like `.env` and lines that look like they contain a password, token or key are left out.
* **Stored for each command:** the text, the folder, when it ran, how long it took and whether it
  failed. Never what it printed. Also whether a suggestion helped, and which one you dismissed.
* **Never stored:** commands that start with a space, loops and scripts typed over several lines, and commands
  that look like they contain a password, token or key. No filter catches everything, so start a
  private command with a space.
* **Read while you type, never stored:** the names of files, git branches, remotes and changed files, the targets in
  a Makefile, the scripts in `package.json`, and the host names in `~/.ssh/config`.
* **Your shell history** is read when you install, unless you add `--no-import`. `all-tabs` also picks up new
  commands from that file.
* **Delete:** `foreshell forget "text"` deletes matching commands, and `foreshell uninstall --purge`
  deletes everything. Your shell keeps its own history file.

## Help

Run `foreshell` first. It finds most problems and prints the fix.

* **No suggestions?** Open a new tab. Then type a letter: on an empty line it stays quiet.
* **`→` does nothing in bash on a Mac?** The bash that comes with macOS is 3.2, and there the key is
  `Ctrl-]`.
* **`foreshell` isn't found?** `~/.foreshell/bin/foreshell` always works.
* **Want to keep zsh-autosuggestions?** Put `export FORESHELL_KEEP_AUTOSUGGEST=1` above the foreshell
  block in `~/.zshrc`.
* **It didn't learn from another tab?** Tabs without foreshell are picked up through the history file
  if it has timestamps: `setopt EXTENDED_HISTORY` in zsh, or `HISTTIMEFORMAT` in bash.

More at [foreshell.dev/help.html](https://foreshell.dev/help.html), or
[open an issue](https://github.com/thisisnsh/foreshell/issues).

## How it works

```
 zsh (zle widgets, zsocket, async)  ─┐                      ┌─ a tree of what you usually run, always
                                     ├─ unix socket ─ daemon ┤
 bash (PROMPT_COMMAND, bind -x)     ─┘   (0600, local)       └─ AI model, only for commit messages
```

**The tree** (`src/tree.rs`)

The tree combines what follows your last one, two or three commands with what follows a similar
command, recent habits and common follow-ups. A sequence seen only once has little influence.
Newer observations count more. Commands from live tabs provide more reliable sequence information
than imported history, where commands from different tabs can be mixed together.

* *Context matters.* The last command's exit status, the current tab, folder, package and repository
  help choose between matches. Local Git state can distinguish a failed add from changes ready to commit.
* *Corrections matter.* Taking a different option gives it a temporary boost over the first.
  Dismissing a suggestion temporarily lowers its score in similar contexts.
* *Less work as you type.* At a new prompt, foreshell prepares likely first letters in the background.
  Longer prefixes narrow the candidate list. Only the top matches are sorted.
* *Names carry over.* After `mkdir api` and `cd api`, making `web` suggests `cd web`. `git add F` is followed by
  `git commit -m "<message>"`, written from what's staged, in your own style.
* *Once could be chance.* If the arguments are uncertain, foreshell can offer just the common part, like `npm run`.
* *What's there but new to you.* Files, branches, targets and hosts are read when you type a command that takes
  them (`src/names.rs`). They're escaped, so a strange file name can't run anything.
* *Only what works here.* `cd`, `cat`, `npm run` and a few others are left out when the folder, file or script
  isn't there.
* *It forgets.* Old uses fade, and branches you don't come back to are dropped.

**The AI model** (`src/providers.rs`, `src/msggen.rs`)

It only fills in the message of a commit. When you run `git add`, the model gets the staged changes, shortened to
a few thousand characters with code before docs. Its answer is put in as plain text, so nothing in it can run, and
kept for as long as the same changes are staged.

`foreshell eval` replays your history and measures how good the suggestions would have been.

## Development

foreshell is one Rust program with no runtime dependencies. Building it needs [Rust](https://rustup.rs).

```sh
cargo test                                               # unit tests
cargo build --release
./install.sh                                             # install what's in this folder, stable or not

python3 -m venv .venv && .venv/bin/pip install pyte      # end-to-end tests: a real shell in a pty
.venv/bin/python tests/e2e_shell.py zsh --omz
.venv/bin/python tests/e2e_menu.py
.venv/bin/python tests/e2e_shell.py bash --shell /path/to/bash --llm
```

Set `FORESHELL_HOME=/tmp/fs` to run a copy with its own data.

In `src/`: `shellparse.rs` (lexer, names that carry over), `tree.rs` (counts, and the steps that pick), `here.rs` (what
works in this folder), `names.rs` (files, branches, targets and hosts to complete), `links.rs` (what you set), `starters.rs` (common commands), `eval.rs` (measuring),
`engine.rs` (what to offer), `daemon.rs` (socket server), `providers.rs` (AI models), `msggen.rs` (commit messages), `store.rs` (history), `know.rs` (reading history, export and import),
`stats.rs`, `menu.rs` (settings and suggestions in the terminal), `setup.rs` and `check.rs` (installing), `main.rs` (command
line). The plugins are in `shell/`, and `apple/helper.swift` connects to Apple's model.

**Releasing.** Pushing to `main` changes nothing for users. When it's ready, set the version in `Cargo.toml` and push
a tag like `v0.2.0`. The release workflow builds the programs, publishes them, updates the Homebrew formulas and puts
the website of that release live.

If a release turns out bad, `gh workflow run release.yml -f tag=v0.2.0` makes an earlier one the latest again.

The website is in `website/`, and `website/build.py OUT_DIR` builds it. foreshell.dev and its `install.sh` come from
the latest release. To put a fix live without a release, run `gh workflow run website.yml -f ref=main`.

## License

[MIT](LICENSE)
