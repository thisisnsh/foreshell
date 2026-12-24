# foreshell

**Your next command, already typed.** foreshell learns how you work in the terminal and shows the
command you're about to type. Press `→` to take it. It works in the terminal you already use, with
zsh or bash.

```
$ mkdir shop
$ cd shop          ← grey text, press → to accept
```

Website: [foreshell.dev](https://foreshell.dev)

## Features

* **Suggests the next step.** Make a folder and it offers to enter it. Stage files and it writes the
  commit message.
* **Learns from every tab.** It starts from the history you already have, then learns from each
  command in every tab. New to the terminal? Common commands are built in until it knows yours.
* **Has more than one idea.** Not the one you wanted? Press `↓` to see the other options, and
  `Esc` to close them. In bash, press `→` again.
* **Takes your corrections.** Add your own suggestions, change how strongly one is offered, or turn
  one off for good.
* **Asks AI only when unsure.** A small model on your computer goes first. When unsure, it can ask
  Apple's AI or yours. AI is optional.
* **Never runs anything.** Nothing runs until you accept it and press Enter. AI never offers commands
  like `rm`.

## Install

```sh
git clone https://github.com/thisisnsh/foreshell.git
./foreshell/install.sh
```

When it finishes, open a new tab and start typing. To see what works and how to fix the rest, run
`foreshell check`:

```
foreshell is ready

✓  zsh       ready
✓  history   learned from your commands
○  AI        off, Apple Intelligence is off
             turn it on in System Settings > Apple Intelligence & Siri
             then run  foreshell check
```

**You need** macOS or Linux, Python 3.9 or newer, and zsh 5.3 or newer or bash 3.2 or newer. bash
also needs the `nc` command: macOS has it, and on Debian and Ubuntu you install `netcat-openbsd`.
foreshell isn't on PyPI, so don't `pip install foreshell`: that name isn't ours.

**What the installer does**

1. Installs the `foreshell` command with uv or pipx if you have one, or in its own folder if you don't.
2. Adds a short, marked block to `~/.zshrc`, or to your bash startup files.
3. Learns from your existing shell history, skipping anything that looks like a secret.
4. Starts a small background process that answers your shell.

If you use zsh-autosuggestions, foreshell takes its place while it's running. Tab completion keeps
working as before.

**Try it first.** This opens a sandbox that is deleted when you type `exit`. Your shell, history and
settings aren't touched.

```sh
cd foreshell
python3 -m venv .venv && .venv/bin/pip install -e .
./try.sh zsh        # or: ./try.sh bash
```

**Update** with `git pull && ./install.sh`. **Uninstall** with `foreshell uninstall`, and add `--purge`
to delete everything it has stored too.

## Usage

Type as you always do. When the grey text is what you want, press `→`.

| Shell | You see | Accept | More options |
|---|---|---|---|
| zsh | Grey text after the cursor, also on an empty line | `→` `End` `Ctrl-F` | `↓` `↑` |
| bash 4 or newer | The next command in a dim line above the prompt | `→` | `→` again |
| bash 3.2, the one in macOS | The same dim line | `Ctrl-]` | |

In zsh, `Esc` closes the options, as does `↑` on the first one or just typing. In bash, `→` after the last
option brings back what you typed.

In zsh, `⌥→` or `Alt-F` accepts one word at a time. In bash 4 or newer, `→` also completes what you've
started typing.

`foreshell ui` opens a page on your computer with your settings, connections and stats.

### Connections

A connection says "after this command, suggest that one". foreshell learns them by itself, and you
can add your own.

```sh
foreshell connections                                      # all of them, with their scores
foreshell connections add 'mkdir {a}' 'cd {a}' --score 95
foreshell connections add 'cp {from} {to}' 'diff {from} {to}'
foreshell connections set 2 --score 40
foreshell connections hide 'git push ...' 'git push --force'
foreshell connections remove 2
```

| Write | To match |
|---|---|
| `{a}` | One argument. Use any name you like. |
| `{user}/{repo}` | Parts of one argument |
| `{files...}` | One or more arguments |
| `...` | Anything or nothing, in the first command only |
| `{message}` | A commit message written from your staged files, in the second command only |
| `{{a}}` | A literal `{a}` |

Scores go from 0 to 100. The highest is suggested first, and 0 means never. A score you set stays
exactly as you set it. Your own connections are in `~/.foreshell/connections.json`, which you can also
edit by hand.

### Settings

```sh
foreshell settings                  # all of them
foreshell settings list always      # change one
```

| Name | Default | What it does |
|---|---|---|
| `options` | 5 | How many options to choose from, 1 to 9 |
| `list` | key | `key` shows the options when you press `↓`, `always` keeps them open |
| `next` | on | Suggests the next command before you type |
| `cutoff` | 30% | How sure it has to be to do that |
| `starters` | on | Built-in suggestions, until it knows yours |
| `all-tabs` | on | Also learns from tabs without foreshell, through your history file |
| `ai-context` | session | What the AI sees: this session, your `recent` 10 commands, or `none` |
| `ai-screen` | off | Also shows the AI what's on the screen, only inside tmux |
| `ai-next` | off | Lets the AI guess before you type. Often wrong. |

### AI model

On a Mac with Apple silicon and macOS 26 or newer, foreshell uses Apple's on-device model. It needs
Apple Intelligence turned on and Apple's Command Line Tools. You can use another model instead:

```sh
foreshell llm use ollama qwen2.5-coder:1.5b                       # a model in Ollama
foreshell llm use server http://localhost:1234/v1 --model NAME    # LM Studio, llama.cpp, vLLM, …
foreshell llm use command 'my-model --quiet'                      # prompt on stdin, command on stdout
foreshell llm use apple                                           # back to Apple's
foreshell llm disable                                             # no AI at all
```

A model is saved only if it answers a test question. If you choose a server that isn't on your
computer, foreshell tells you what it will receive and asks first. API keys stay in an environment
variable that you name with `--key-env`.

On Apple silicon you can also train a small model on your own history: run `./install.sh --mlx`, then
`foreshell train --llm`.

### Commands

| Command | |
|---|---|
| `foreshell check` | Shows what works here and how to fix the rest |
| `foreshell ui` | Settings, stats and connections in the browser |
| `foreshell settings` | Shows or changes settings |
| `foreshell stats` | Typing saved, most used commands, what fails |
| `foreshell connections` | Shows or changes connections |
| `foreshell llm` | Chooses, tests or turns off the AI model |
| `foreshell predict --after "git add ."` | What it would suggest, and why |
| `foreshell eval` | Measures it on your own history |
| `foreshell train` | Learns the ranking again from your history |
| `foreshell forget TEXT` | Deletes recorded commands that contain the text |
| `foreshell uninstall` | Removes it from your shell |

## Privacy

* What it learns is stored on your computer, in `~/.foreshell`, which other users can't open.
* There is no account, no tracking and no foreshell server.
* Your commands leave your computer only if you choose an AI model that runs somewhere else. That
  server gets your recent commands, folder names and git file names, and your tmux screen if you
  turned that on.
* **Stored for each command:** the text, the folder, when it ran, how long it took and whether it
  failed. Never what it printed.
* **Never stored:** commands that start with a space, commands with more than one line, and commands
  that look like they contain a password, token or key. No filter catches everything, so start a
  private command with a space.
* **Delete:** `foreshell forget "text"` deletes matching commands, and `foreshell uninstall --purge`
  deletes everything. Your shell keeps its own history file.

## Help

Run `foreshell check` first. It finds most problems and prints the fix.

* **No suggestions?** Open a new tab. On an empty line it stays quiet unless it's sure enough. To see
  more, lower the bar: `foreshell settings cutoff 15`.
* **`→` does nothing in bash on a Mac?** The bash that comes with macOS is 3.2, and there the key is
  `Ctrl-]`.
* **`foreshell` isn't found?** `~/.foreshell/bin/foreshell check` always works.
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
 bash (PROMPT_COMMAND, bind -x, nc) ─┘   (0600, local)       └─ stage 2: AI model, only when unsure
```

**Stage 1: the learned ranker** (`foreshell/model.py`, pure stdlib)

* *Statistics* updated on every command: P(next | previous), P(next | previous two),
  per-directory frequency, recency and failure rate.
* *Argument-binding workflow rules.* Each transition is also stored abstractly, keyed by
  the previous command's verb, with arguments bound to it. Seeing `mkdir api → cd api` once
  teaches `mkdir X → cd X`. `git checkout -b B → git push -u origin B` works for any branch.
  `git add F → git commit -m "<message>"` synthesizes the message from what's actually
  staged (`git diff --cached`), in your own style (lowercase vs Capitalized).
* *Online learning-to-rank.* Candidates are scored by a linear model over 18 features.
  When you run a command, the suggestions shown for that line get a pairwise-logistic
  update toward what you actually ran. Prompt prediction and as-you-type completion have
  separate weights.
* *Confidence head.* A small logistic model, also trained online, predicts whether the top
  suggestion is right. It decides when ghost text appears on an empty prompt. Suggestions
  that reuse an argument (`mkdir x` → `cd x`) get a lower bar, because they're right more often
  than their confidence says.

**Stage 2: the AI model** (`foreshell/providers.py`)

When the ranker is unsure, the daemon asks the model to continue the session,
written as a shell transcript (recent commands, exit codes, cwd, git branch and staged
files). Its proposal is re-scored by the same ranker (feature `llm`), so the
system learns how much to trust it. The reply arrives asynchronously; zsh updates the ghost
text in place.

`foreshell train --llm` **post-trains** the MLX model (`foreshell/llm.py`) on your history: it builds
prompt → next-command pairs in the same transcript format and runs LoRA (MLX) on them.
The newest 10% of commands are held out, so `foreshell eval --llm N` measures the
adapter on commands it never saw.

*Token healing* (MLX only). BPE tokenizers glue a word to its leading space (`" status"`), so a
prompt ending in `git st` or `$ ` sits on a token boundary the model never sees in
training. foreshell ends the prompt before the partial word and uses a logits processor
to force the first generated tokens to spell it out.

## Development

```sh
python3.12 -m venv .venv && .venv/bin/pip install -e '.[dev,llm]'
.venv/bin/pytest tests                                   # unit tests
FORESHELL_HOME=/tmp/fs .venv/bin/foreshell import && FORESHELL_HOME=/tmp/fs .venv/bin/foreshell start
FORESHELL_HOME=/tmp/fs .venv/bin/python tests/e2e_shell.py zsh --omz   # real zsh in a pty
FORESHELL_HOME=/tmp/fs .venv/bin/python tests/e2e_shell.py bash --shell /path/to/bash --llm
```

Layout: `foreshell/shellparse.py` (lexer, templates), `model.py` (ranker), `train.py`
(replay, eval, LoRA data), `links.py` (connections), `starters.py` (built-in ones), `board.py`
(all options with their scores), `settings.py`,
`providers.py` (AI models), `llm.py` (MLX), `stats.py`, `ui.py` + `web/` (browser page), `daemon.py` (socket server), `cli.py`,
`shell/foreshell.{zsh,bash}` (plugins).

The website is in `website/`. `website/build.py OUT_DIR` builds it, and every push to `main` that
changes it goes live at foreshell.dev.

## License

[MIT](LICENSE)
