<p align="center"><img src="docs/shell.gif" width="480" alt="A pixel nautilus shell that breathes. Its open end flickers like a flame."></p>

<h1 align="center">foreshell</h1>

<p align="center"><b>Your next command, already typed.</b><br>
foreshell looks at what you just ran and offers the whole next command from its first letter.</p>

<p align="center">
<a href="https://foreshell.dev">Website</a> ·
<a href="#install">Install</a> ·
<a href="docs/usage.md">Docs</a> ·
<a href="#support">Support</a>
</p>

<p align="center"><img src="docs/demo.gif" width="800" alt="A terminal session. After git clone, typing c shows cd shop in grey. The right arrow accepts it and Enter runs it. The same happens for vim login.js, git add, a commit message and git push."></p>

**Most autocomplete repeats your history. foreshell works out what comes next.** Build a Docker image, type `d`,
and it offers to run that image, by name. Stage your changes, type `g`, and the commit message is already
written. Press `→` to take it. Nothing runs until you press Enter.

It learns how you work, on your own computer. Works on macOS and Linux, with zsh and bash, in the terminal you
already use.

## Install

```sh
curl -fsSL https://foreshell.dev/install.sh | sh
```

Or with Homebrew:

```sh
brew install thisisnsh/tap/foreshell && foreshell install
```

Open a new tab and start typing. Run `foreshell` any time to check the setup and see your keys.

Want a coding agent to set it up for you? [Give it this prompt](docs/suggestions.md#train-with-a-coding-agent).

## One letter, the whole command

It picks up where your last command left off, with the right names filled in, even the first time you use them.

| You just ran | You type | foreshell offers |
|---|---|---|
| `git clone git@github.com:you/shop.git` | `c` | `cd shop` |
| `python3 -m venv .venv` | `s` | `source .venv/bin/activate` |
| `npm install` | `n` | `npm run dev` |
| `docker build -t shop .` | `d` | `docker run --rm -it shop` |
| `kubectl rollout restart deploy/api` | `k` | `kubectl rollout status deploy/api` |
| `git add .` | `g` | `git commit -m "Fixed the login redirect"` |

It also knows what's around you, even things you've never typed before:

| You type | foreshell offers |
|---|---|
| `git switch ` | Your branches |
| `npm run ` | The scripts in this project |
| `make ` | The targets in the Makefile |
| `ssh ` | The hosts you've set up |
| `claude --resume ` | Your recent sessions in this folder |

## How it understands you

* **What you just did.** The last few commands say a lot about the next one.
* **Where you are.** Each project has its own routine, and foreshell keeps track of it.
* **What you do often.** It starts with your shell history and learns from every tab. Newer habits count more.
* **What you turn down.** Pick something else and it adjusts.

You can also just tell it. Say you always log in to a server after copying a file there:

```sh
foreshell teach 'scp {file} {host}:' 'ssh {host}'
```

What it learns stays on your computer. No account, no tracking. [See what is stored](docs/privacy.md).

## Where AI fits in

Suggestions don't need AI. It has one job today: **writing your commit messages**. Run `git add`, type `g`,
and the message is there, written from the changes you staged.

Tell it how you like them:

```sh
foreshell teach 'git add ...' 'git commit -m "{ai: lowercase, present tense, under 50 characters}"'
```

Use Apple's on-device model, Ollama, or any model you run or trust. You can also turn it off.
[Choose a model](docs/settings.md#ai-commit-messages)

Commit messages are the start, and the same idea can go further. If you know what it should write next,
[tell us](https://github.com/thisisnsh/foreshell/issues).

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
