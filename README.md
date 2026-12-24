# foreshell

**Cursor-style next-line prediction for your terminal.** foreshell learns how *you*
work in the shell and predicts the command you're about to type, and the one after
it, as grey ghost text in the terminal you already use.

```
$ git add README.md
$ git commit -m "update readme"          ← ghost text, press → to accept
```

* **Works in your existing terminal.** It's a shell plugin, so it runs in Terminal.app,
  iTerm2, Ghostty, Alacritty, kitty, the VS Code terminal and over SSH. zsh gets inline
  ghost text; bash gets a hint line and → completion.
* **More than one idea.** Press `↓` to see the other options.
* **Learns from you, in every tab.** It starts from your existing shell history and keeps learning
  from every command you run. New to the terminal? Common commands are built in until it knows yours.
* **Yours to steer.** Add connections like `mkdir {a}` → `cd {a}`, change any score, or tell it
  "never suggest this here".
* **AI, private by default.** A fast ranker answers in about 1 ms. When it's unsure, it asks
  Apple's on-device model (macOS 26+), or any model you run yourself.

## Install

From a checkout:

```sh
./install.sh            # uses uv, pipx or a private venv, then runs `foreshell install`
./try.sh zsh            # or just try it first, in a sandbox (also: bash, bash-5.3, zsh --omz)
```

foreshell isn't on PyPI yet, so don't `pip install foreshell`: that name isn't ours.
To install from somewhere else, set `FORESHELL_SRC` to a path or `git+https://…` address.

`foreshell install`:
1. adds a small, clearly marked block to `~/.zshrc` (and/or `~/.bash_profile`/`~/.bashrc`),
2. learns from `~/.zsh_history` / `~/.bash_history` (skipping anything that looks like a secret),
3. trains the ranker on it (a few seconds),
4. starts the background daemon (shells also start it on demand), and
5. shows what works, and what to do about anything that's off.

Run `foreshell check` to see that list again, for example after turning on Apple Intelligence:

```
foreshell is ready

✓  zsh       ready, replaces zsh-autosuggestions
✓  history   learned from 6,320 commands
○  AI        off, Apple Intelligence is off
             turn it on in System Settings > Apple Intelligence & Siri
             then run  foreshell check
```

Open a new tab and type. `foreshell uninstall` removes the hook (`--purge` also deletes all data).

### Keys

| shell | suggestion | accept | more options | accept one word |
|---|---|---|---|---|
| zsh | grey text as you type, and on an empty prompt | `→` `Ctrl-F` `End` | `↓` and `↑` | `⌥→` `Alt-F` |
| bash 4+ | dim line above the prompt with the next command | `→` (also completes what you typed) | `→` again | |
| bash 3.2 (macOS `/bin/bash`) | the same dim line | `Ctrl-]` | | |

`↓` only opens the list on the line you're typing. While you browse history, both arrows work as before.

Tested on zsh 5.9 and bash 3.2, 4.2, 4.4, 5.2 and 5.3.

**foreshell replaces zsh-autosuggestions.** You don't need it, and if you have it, it's paused while
foreshell is loaded (`FORESHELL_KEEP_AUTOSUGGEST=1` keeps it). Tab completion keeps working.

foreshell never runs anything by itself: a suggestion only becomes a command when you
accept it *and* press Enter.

## Connections

A connection says "after this command, suggest that one". foreshell learns them, and you can add
your own, in the browser with `foreshell ui` or on the command line:

```sh
foreshell connections                                      # every option after each command, with its score
foreshell connections add 'mkdir {a}' 'cd {a}' --score 95
foreshell connections add 'git clone https://{host}/{user}/{repo}' 'cd {repo}'
foreshell connections add 'cp {from} {to}' 'diff {from} {to}'
foreshell connections set 2 --score 40
foreshell connections hide 'git push ...' 'git push --force'
foreshell connections remove 2
```

| in a template | means |
|---|---|
| `{a}` | one argument; use as many names as you like |
| `{user}/{repo}` | parts of one argument |
| `{files...}` | one or more arguments |
| `...` | anything or nothing, ignored (first command only) |
| `{message}` | a commit message written from the staged files (second command only) |
| `{{a}}` | a literal `{a}` |

Flags you don't mention are ignored, so `mkdir {a}` also matches `mkdir -p x`. Values are quoted
for where they land.

**Scores** run from 0 to 100, and the number you see is the one that decides: after a command, the
highest is offered and the rest are the other options. Move any score and it becomes yours, exactly
as you set it. 0 means never. Your connections are stored in `~/.foreshell/connections.json`, which
you can edit by hand while foreshell is running.

An option has one of three sources:

* **yours**: you added it or changed its score,
* **learned**: from your history, with foreshell's confidence as the score,
* **starter**: built in (`foreshell/starters.py`), like `git clone …/{repo}` → `cd {repo}`. They count
  in full for someone new and fade as foreshell learns what you do after that kind of command.

## Settings

`foreshell ui` has a Settings tab, or use the command line:

```sh
foreshell settings                  # all of them
foreshell settings list always      # show the options without pressing ↓
```

| setting | default | |
|---|---|---|
| `options` | 5 | how many options to choose from, 1 to 9 |
| `list` | key | `key` shows the options on `↓`, `always` shows them all the time |
| `next` | on | suggest the next command before you type |
| `cutoff` | 30% | how sure to be before doing that |
| `starters` | on | built-in suggestions |
| `all-tabs` | on | also learn from tabs without foreshell, through the shell's history file |
| `ai-context` | session | what the AI sees: `session`, `recent` (last 10 commands) or `none` |
| `ai-screen` | off | also show it what's on the screen, only inside tmux |
| `ai-next` | off | let the AI guess the next command before you type |

**Every tab.** All tabs teach the same memory, and a new tab continues from what you last did in
the others, the same folder first. After that each tab follows its own thread. Commands from tabs
without foreshell are picked up within a minute or two if the shell writes timestamps to its history
file (zsh's `EXTENDED_HISTORY`, on in oh-my-zsh, or bash's `HISTTIMEFORMAT`).

## AI model

```sh
foreshell llm use apple                          # the default: macOS 26+, nothing to download
foreshell llm use ollama qwen2.5-coder:1.5b      # or leave the name out to use your first model
foreshell llm use server http://localhost:1234/v1 --model NAME    # LM Studio, llama.cpp, vLLM, …
foreshell llm use command 'my-model --quiet'     # prompt on stdin, command line on stdout
foreshell llm use mlx                            # a small model you can train on your history
foreshell llm test | status | disable
```

Apple's model is reached through its public FoundationModels framework. That needs Apple silicon,
Apple Intelligence turned on, and Apple's Command Line Tools, which compile a small helper once.
Without them the AI stays off and everything else works.

An AI guess is never shown for destructive commands (`rm`, `kill`, `git push --force`, …). Those
are only completed from your own history.

A choice is only saved if the model answers a test question. How good the suggestions are is up
to the model you pick. foreshell asks only when its ranking is unsure and you pause typing; in
bash, when you press `→` and there's nothing else to offer. Models don't guess on an empty prompt
unless you turn on `foreshell settings ai-next on`: on one real history Apple's model got
1 of 30 exactly right there.

The model sees the commands you ran in this tab, up to 50, topped up from other tabs when the tab is
new. On one real history that made Apple's model right 16 times out of 50, against 2 with only the last
3 commands, at the same speed. Only commands are recorded, not what they print. Inside tmux,
`foreshell settings ai-screen on` lets it read the visible screen too, with secrets removed.

A server that isn't on your computer receives the same: your commands (and the screen, if you turned that on), folder names and git file
names, so foreshell asks first. API keys stay in an environment variable you name with `--key-env`.

## How it works

```
 zsh (zle widgets, zsocket, async)  ─┐                      ┌─ stage 1: ranker   ~1 ms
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
adapter honestly against the base model.

*Token healing* (MLX only). BPE tokenizers glue a word to its leading space (`" status"`), so a
prompt ending in `git st` or `$ ` sits on a token boundary the model never sees in
training. foreshell ends the prompt before the partial word and uses a logits processor
to force the first generated tokens to spell it out. That alone took the base model's
completion accuracy from 6.7% to 15%.

## Measuring it on your own history

```sh
foreshell eval            # replays your history in time order, scores the newest 20%
foreshell eval --llm 150  # + base vs LoRA-tuned LLM on the newest 150 commands
```

Evaluation is *prequential*: each command is predicted only from what came before it,
which is exactly the live setting. Example from a real 5.9k-command history (imported
history has no cwd/exit info; live recording adds both):

| ranker, held-out newest 20% (1,175 commands) | foreshell | zsh-autosuggestions-style |
|---|---|---|
| keystrokes saved | **57.8%** | 52.0% |
| next command on an empty prompt, top-1 / top-3 | 26% / 45% | n/a (no prediction) |
| empty-prompt ghost text: how often shown / right when shown (default threshold 0.3) | 27% / 48% | |
| completion correct after 3 typed chars | 50% | |

About 21% of held-out commands had never been run before, so no history-based method can
predict them exactly. That gap is what the LLM is for:

| MLX model, newest 200 commands (never trained on) | base Qwen2.5-Coder-0.5B | LoRA-post-trained on your history |
|---|---|---|
| next command exact, empty prompt | 7.0% | **12.5%** |
| completion exact after 3 typed chars | 15.0% | **33.5%** |
| latency per prediction (M5) | 74 ms | 72 ms |

Post-training took about 4 minutes for 589 iterations on an M5 and adapts 1.5M of the
model's 494M parameters.

## Commands

```
foreshell ui                     settings, stats and connections in the browser
foreshell settings [NAME VALUE]  see above
foreshell stats [--json]         typing saved, most used, aliases worth making, what fails
foreshell connections …          see above
foreshell llm …                  see above
foreshell check                  what works here, and what to do about the rest
foreshell status                 daemon / data / hooks / AI model
foreshell predict --after "git add README.md"   what it would suggest, and why
foreshell train [--llm]          retrain the ranker; --llm post-trains the MLX model
foreshell forget PATTERN         delete matching commands from memory
foreshell config KEY VALUE       everything else, e.g. llm.threshold 0.6
foreshell uninstall [--purge]
```

## Privacy

* All data lives in `~/.foreshell` (mode 0700): a SQLite log, weights, LoRA adapters.
  The socket is user-only (0600). Nothing goes over the network unless you choose an AI
  server that isn't on your computer, or `mlx`, which downloads its model once.
* `foreshell ui` listens on 127.0.0.1 only while it runs, and needs the random token in its link.
* Never stored: commands starting with a space, multi-line commands, and anything matching
  secret patterns (`*_TOKEN=`, `--password`, bearer headers, `sk-…`, `ghp_…`, AWS keys,
  `user:pass@` URLs, `mysql -p…`, `curl -u user:pass`, `docker login -p`, …). No filter catches
  everything: start a command with a space to be sure.
* `foreshell forget <text>` deletes matching history; `foreshell uninstall --purge` deletes everything.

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
