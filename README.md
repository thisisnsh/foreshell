<p align="center"><img src="docs/shell.gif" width="100%" alt="A small pixel nautilus shell that breathes. Its open end flickers like a flame."></p>

<h1 align="center">foreshell</h1>

<p align="center"><b>Your next command, already typed.</b><br>
foreshell works out what you need from where you are and what you are doing.<br>
Nothing else in your terminal is this smart.</p>

<p align="center">
<a href="https://foreshell.dev">Website</a> ·
<a href="#install">Install</a> ·
<a href="docs/usage.md">Docs</a> ·
<a href="docs/privacy.md">Privacy</a> ·
<a href="#support">Support</a>
</p>

<p align="center"><img src="docs/demo.gif" width="100%" alt="A terminal session. After git clone, typing c shows cd shop in grey. The right arrow accepts it and Enter runs it. The same happens for vim login.js, git add, a commit message and git push."></p>

**Free, fast and built from machine learning first principles to run on your device.** It works on macOS and Linux,
with zsh and bash, in the terminal you already use.

## Install

```sh
curl -fsSL https://foreshell.dev/install.sh | sh
```

Or with Homebrew:

```sh
brew install thisisnsh/tap/foreshell && foreshell install
```

Open a new tab and start typing. Run `foreshell` any time to check the setup and see your keys.

## It knows what comes next

<table>
<tr>
<td width="33%" valign="top"><img src="docs/examples/resume.gif" width="100%" alt="After claude --resume, foreshell offers the last session ID"><br><b>Picks up where you left off</b><br>It finds your last Claude or Codex session in this folder, so you never copy an ID.</td>
<td width="33%" valign="top"><img src="docs/examples/folder.gif" width="100%" alt="After mkdir api, typing c offers cd api"><br><b>Stays one step ahead</b><br>Make a folder and it takes you there. Clone a repository and it does the same.</td>
<td width="33%" valign="top"><img src="docs/examples/docker.gif" width="100%" alt="After docker build -t shop ., typing d offers docker run --rm -it shop"><br><b>Types the long ones for you</b><br>Build an image and it offers to run it, by name, with the flags already in place.</td>
</tr>
<tr>
<td width="33%" valign="top"><img src="docs/examples/venv.gif" width="100%" alt="After python3 -m venv .venv, typing s offers source .venv/bin/activate"><br><b>Fills in the right names</b><br>It carries folders, images and branches into the next command, even brand new ones.</td>
<td width="33%" valign="top"><img src="docs/examples/commit.gif" width="100%" alt="After git add ., typing g offers a commit with its message written"><br><b>Writes your commit messages</b><br>On-device AI reads what you staged and says what changed, in your own style.</td>
<td width="33%" valign="top"><img src="docs/examples/branch.gif" width="100%" alt="git switch f lists the branches that start with f"><br><b>Knows what is around you</b><br>Branches, files, scripts and servers are there to pick, even if you never typed them.</td>
</tr>
<tr>
<td width="33%" valign="top"><img src="docs/examples/tabs.gif" width="100%" alt="npm install, then n offers npm run dev in a new tab"><br><b>Learns how you work</b><br>It starts from your shell history, then learns from every tab and each project you use.</td>
<td width="33%" valign="top"><img src="docs/examples/teach.png" width="100%" alt="After scp {file} {host}:, offer ssh {host}"><br><b>Takes your word for it</b><br>Teach it what comes next, choose a favorite or tell it never to suggest something.</td>
<td width="33%" valign="top"><img src="docs/examples/keys.png" width="100%" alt="The right arrow accepts and Enter runs"><br><b>Never runs anything itself</b><br>You accept with one key and run with Enter. Until then, it is only a suggestion.</td>
</tr>
</table>

It carries names from one command into the next, even the first time you use them:

| You just ran | You type | foreshell offers |
|---|---|---|
| `git clone git@github.com:you/shop.git` | `c` | `cd shop` |
| `docker compose build` | `d` | `docker compose up -d` |
| `npm install` | `n` | `npm run dev` |
| `kubectl rollout restart deploy/api` | `k` | `kubectl rollout status deploy/api` |

And it completes what's around you, even if you never typed it before:

| You type | foreshell offers |
|---|---|
| `cd `, `vim `, `cp ` | Folders and files |
| `git switch `, `git push `, `git add ` | Branches, remotes and changed files |
| `npm run `, `make ` | The scripts and targets in this project |
| `ssh `, `scp ` | The hosts you've set up |
| `claude --resume `, `codex resume ` | Your recent sessions in this folder |

[Everything it completes](docs/usage.md#what-it-completes)

## How it understands you

* **What you just did.** The last few commands say a lot about the next one.
* **Where you are.** Every project has its own routine, and it learns each one.
* **What you do often.** It starts from your shell history and learns from every tab. Newer habits count for more.
* **What you turn down.** Pick something else and it adjusts for next time.

Behind it is a small model of what you run, written from scratch for this one job. It learns as you work, with no
GPU, no model to download and no server. [How it works](docs/how-it-works.md)

You can also just tell it. Say you always log in to a server after copying a file there:

```sh
foreshell teach 'scp {file} {host}:' 'ssh {host}'
```

Or tell it what to keep to itself:

```sh
foreshell never 'rm -rf ...'
```

[Teaching and patterns](docs/suggestions.md)

## What it learns stays with you

There is no foreshell server. All the intelligence is local, on the device.

| | |
|---|---|
| **Commands you run** | Stay on your device |
| **Passwords and keys** | Filtered out |
| **What commands print** | Never read |
| **Account and tracking** | None |
| **Artificial intelligence** | Optional, on device and private, cloud ready |

## AI that writes your commit messages

Suggestions don't need AI. It has one job today: run `git add`, type `g`, and the commit message is there, written
from the changes you staged. Tell it how you like them:

```sh
foreshell teach 'git add ...' 'git commit -m "{ai: lowercase, present tense, under 50 characters}"'
```

Use Apple's on-device model, Ollama, or any model you run or trust, in the cloud too. You can also turn it off.
[Choose a model](docs/settings.md#ai-commit-messages)

If you know what it should write next, [tell us](https://github.com/thisisnsh/foreshell/issues).

## Let your agent teach you

Paste this into Claude Code, Codex, Cursor or another agent. It explains the keys, the patterns and the settings,
one step at a time.

```text
Read https://foreshell.dev/llms.txt and teach me how to use foreshell. Ask which shell and tools I use, then
go one short step at a time: the keys, what it completes, teaching it patterns with foreshell teach, hiding
suggestions with foreshell never, and commit messages in my style. Give me examples I can paste. Don't read my
history or change anything unless I ask.
```

## Commands

| Command | What it does |
|---|---|
| `foreshell` | Check the setup and see your keys |
| `foreshell suggestions` | See and change what it suggests |
| `foreshell teach` | Teach it what comes after a command |
| `foreshell never 'rm -rf ...'` | Never suggest this |
| `foreshell settings` | Change anything, including the AI |
| `foreshell stats` | See how much typing you've saved |
| `foreshell update` | Get the latest release |
| `foreshell uninstall` | Remove it from your shell |

**Learn more:** [keys and all commands](docs/usage.md) · [suggestions](docs/suggestions.md) ·
[settings](docs/settings.md) · [versions and uninstall](docs/install.md) · [how it works](docs/how-it-works.md)

### Resume the session from this tab

`claude --resume ` and `codex resume ` work without any setup: foreshell offers the sessions in this folder, newest
first. If you keep several open in the same folder, a hook can put the one from this tab first. You add it once.

For Claude, put this in `~/.claude/settings.json`, next to any
[hooks](https://code.claude.com/docs/en/hooks) you already have. For Codex, put it in `~/.codex/hooks.json` with
`foreshell session-hook codex` as the command ([Codex hooks](https://developers.openai.com/codex/hooks/)).

```json
{
  "hooks": {
    "SessionStart": [
      {"hooks": [{"type": "command", "command": "foreshell session-hook claude"}]}
    ]
  }
}
```

It tells foreshell which session belongs to which tab. foreshell remembers that until its background process
restarts, and everything stays on the device. Flags you used before, including ones that skip permissions, can
appear in suggestions.

## Contributing

Contributions are open to everyone: fixes, ideas, docs, or support for a tool you use.
[Start here](docs/development.md).

## Support

* Run `foreshell report` to open a bug report with your version filled in
* [Open an issue](https://github.com/thisisnsh/foreshell/issues) on GitHub
* Email hello@thisisnsh.com

Most problems have a quick fix. [Check the common ones](docs/help.md).

If foreshell saves you some typing, please give it a star ⭐. It helps other people find it.

## License

[GPL-3.0](LICENSE)
