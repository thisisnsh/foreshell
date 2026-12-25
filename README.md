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
* **Learns from every tab.** It starts with common commands, then learns from each one you run in
  every tab. When nothing usually comes next, it completes what you type from your history.
* **Has more than one idea.** Not the one you wanted? Press `↓` to see the other options, or
  `←` to dismiss them all. In bash, press `→` again.
* **Takes your corrections.** Add your own suggestions, change how strongly one is offered, or turn
  one off for good.
* **Asks AI only when unsure.** A small model on your computer goes first. When unsure, it can ask
  Apple's AI or yours. AI is optional.
* **Never runs anything.** Nothing runs until you accept it and press Enter. AI never offers commands
  like `rm`.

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

When it finishes, open a new tab and start typing. To see what works, how to fix the rest and how to use it,
run `foreshell`:

```
foreshell is ready

✓  zsh          ready
✓  background   running
✓  history      completes from your commands
✓  connections  from the template, learning as you go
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

It reads your shell history to complete what you type, and asks if connections should learn from it too.
`foreshell install --no-import` leaves the history alone.

If you use zsh-autosuggestions, foreshell takes its place while it's running. Tab completion keeps
working as before.

**Try it first.** You need [Rust](https://rustup.rs) for this. It opens a sandbox that is deleted when you
type `exit`. Your shell, history and settings aren't touched.

```sh
git clone https://github.com/thisisnsh/foreshell.git
cd foreshell
./try.sh zsh        # or: ./try.sh bash
```

**Update** by running the install command again, or with `brew upgrade thisisnsh/foreshell/foreshell`.
**Uninstall** with `foreshell uninstall`, and add `--purge` to delete everything it has stored too. If you
used Homebrew, run `brew uninstall foreshell` after that.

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

`foreshell settings` and `foreshell connections` open menus in the terminal, with `Tab` between them. In
connections, type to find a command and press Enter to change what follows it. The keys are shown at the bottom. `foreshell stats` shows how many keystrokes you've saved, and what to teach it.

### Connections

A connection says "after this command, suggest that one". foreshell learns them by itself, and you
can add your own.

```sh
foreshell connections                                      # see and change them in a menu
foreshell connections list                                 # or print them
foreshell connections add 'mkdir {a}' 'cd {a}' --score 95
foreshell connections add 'cp {from} {to}' 'diff {from} {to}'
foreshell connections add 'git push ...' 'git push --force' --score 0      # never suggest it
foreshell connections remove 'git add ...' 'git push'     # or just 'git add ...' for all that follows it
```

| Write | To match |
|---|---|
| `{a}` | One argument. Use any name you like. |
| `{user}/{repo}` | Parts of one argument |
| `{files...}` | One or more arguments |
| `...` | Anything or nothing, in the first command only |
| `{message}` | A commit message written from your staged files, in the second command only. With nothing staged, you get the command up to there |
| `{{a}}` | A literal `{a}` |

The score is how likely that command is to come next, in percent. For each command, the scores of what
follows it add up to 100. Each stays between 1 and 99, because nothing is certain, and 0 means never.

Add a connection again to change its score, and the others share the rest. foreshell keeps learning after that: a command you
run once hardly changes the scores, and one you keep running moves to the top. Passing over a
suggestion once doesn't hurt it either, but doing that again and again does. Each command keeps its 5
likeliest connections.

To get rid of one, press `Backspace` on it in the menu, whether it's yours, learned or from the template.
It's back if you keep running it, so use 0 for what you never want to see. *Remove all of these* clears
everything after a command.

A removed connection can still show up as a match for what you type, because your history completes that
too. `foreshell forget "text"` deletes the commands with that text from foreshell's history, and
`foreshell predict base` shows where each suggestion for `base` comes from.

Your own connections are in `~/.foreshell/connections.json`, which you can also edit by hand.

### Where it starts from

What you type is always completed from common commands and your shell history. Connections start from
a template of common ones, and learn from every command you run. The installer asks if they should
learn from your shell history too. You can change that at any time:

```sh
foreshell settings history on     # the template and your history
foreshell settings history off    # only the template, and what you run from now on
```

Neither deletes anything, so you can go back and forth. Your own connections are kept. Turning it on also
reads your shell history again, unless you've used `foreshell forget`: what you deleted would come back.

To take your connections to another computer, or share them:

```sh
foreshell connections export my-connections.json
foreshell connections import my-connections.json
```

The file has your own connections and the ones foreshell learned. It leaves out web addresses, ids and
your folders in the learned ones, but look through it before you share it. Importing adds to what's
there. Where both have the same connection, the score in the file counts.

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
| `history` | asked at install | Connections learn from your shell history too |
| `ai` | apple | The AI model: `apple`, `ollama`, `server`, `command` or `off` |
| `ai-context` | session | What the AI sees: `none`, your `recent` 10 commands, this `session`, or the `screen` too, only inside tmux |
| `ai-when` | unsure | Asks the AI only when `unsure`, or `often` |
| `ai-timeout` | 8 | How many seconds to wait for the AI, 1 to 60. Slow models need longer |

The last three are only shown while AI is on.

### AI model

On a Mac with Apple silicon and macOS 26 or newer, foreshell uses Apple's on-device model. It needs
Apple Intelligence turned on. You can use another model instead:

```sh
foreshell settings ai ollama qwen2.5-coder:1.5b                       # a model in Ollama
foreshell settings ai server http://localhost:1234/v1 --model NAME    # LM Studio, llama.cpp, vLLM, …
foreshell settings ai command 'my-model --quiet'                      # prompt on stdin, command on stdout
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
| `foreshell settings` | Shows or changes everything, including the history and the AI model |
| `foreshell connections` | Shows or changes what is suggested after each command |
| `foreshell predict --after "git add ."` | What it would suggest, and why |
| `foreshell stats` | Keystrokes saved, what to teach it and what you use most |
| `foreshell forget TEXT` | Deletes recorded commands that contain the text |
| `foreshell install` | Sets up your shell |
| `foreshell uninstall` | Removes it from your shell |

`foreshell --help` explains the options of each.

## Privacy

* What it learns is stored on your computer, in `~/.foreshell`, which other users can't open.
* There is no account, no tracking and no foreshell server.
* Your commands leave your computer only if you choose an AI model that runs somewhere else. That
  server gets your recent commands, folder names and git file names, and your tmux screen if you
  turned that on.
* **Stored for each command:** the text, the folder, when it ran, how long it took and whether it
  failed. Never what it printed. Also whether a suggestion helped, and which one you dismissed.
* **Never stored:** commands that start with a space, commands with more than one line, and commands
  that look like they contain a password, token or key. No filter catches everything, so start a
  private command with a space.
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
 zsh (zle widgets, zsocket, async)  ─┐                      ┌─ stage 1: ranker, always
                                     ├─ unix socket ─ daemon ┤
 bash (PROMPT_COMMAND, bind -x)     ─┘   (0600, local)       └─ stage 2: AI model, only when unsure
```

**Stage 1: the learned ranker** (`src/model.rs`)

* *Connections first* (`src/follow.rs`). For each kind of command, foreshell keeps the probabilities of
  what comes next, as a Dirichlet distribution whose older evidence fades. The template is its prior.
  Each command you run is one observation: it gains, and everything else that could have run there
  loses a little. It takes about two to become a connection.
* *Then the best match.* Everything else that starts with what you typed is scored by a linear model
  over 18 features: how often and how recently you ran it, in which folder, after which commands, and
  how often it failed. When you run a command, the model is updated toward what you ran.
* *Arguments carry over.* Seeing `mkdir api → cd api` once teaches `mkdir X → cd X`.
  `git checkout -b B → git push -u origin B` works for any branch. `git add F → git commit -m "<message>"`
  writes the message from what's staged, in your own style.
* *Then common commands* and the programs you have installed, so there's nearly always something.

**Stage 2: the AI model** (`src/providers.rs`)

When stage 1 is unsure, the daemon asks the model to continue the session, written as a shell
transcript (recent commands, exit codes, folder, git branch and staged files). If a connection fits what
you typed, the model's idea comes after it, as another option. If none does, it competes with the other
matches. Take it, and it becomes a connection. The reply arrives a moment later, and zsh updates the grey
text in place.

## Development

foreshell is one Rust program with no runtime dependencies. Building it needs [Rust](https://rustup.rs).

```sh
cargo test                                               # unit tests
cargo build --release
./install.sh                                             # install what's in this folder

python3 -m venv .venv && .venv/bin/pip install pyte      # end-to-end tests: a real shell in a pty
.venv/bin/python tests/e2e_shell.py zsh --omz
.venv/bin/python tests/e2e_menu.py
.venv/bin/python tests/e2e_shell.py bash --shell /path/to/bash --llm
```

Set `FORESHELL_HOME=/tmp/fs` to run a copy with its own data.

In `src/`: `shellparse.rs` (lexer, templates), `model.rs` (ranker), `train.rs` (replay, eval),
`links.rs` (your own connections), `starters.rs` (the template), `follow.rs` (how likely each is),
`engine.rs` (what to offer), `daemon.rs` (socket server), `providers.rs` (AI models), `store.rs` (history), `know.rs` (using history, export and import),
`stats.rs`, `menu.rs` (settings and connections in the terminal), `setup.rs` and `check.rs` (installing), `main.rs` (command
line). The plugins are in `shell/`, and `apple/helper.swift` connects to Apple's model.

**Releasing.** Set the version in `Cargo.toml`, then push a tag like `v0.2.0`. The release workflow builds the
programs, publishes them and updates the Homebrew formula.

The website is in `website/`. `website/build.py OUT_DIR` builds it, and every push to `main` that
changes it goes live at foreshell.dev.

## License

[MIT](LICENSE)
