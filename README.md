<p align="center"><img src="docs/shell.gif" width="100%" alt="A small pixel nautilus shell that breathes. Its open end flickers like a flame."></p>

<h1 align="center">foreshell</h1>

<p align="center"><b>Your next command, already typed.</b><br>
foreshell suggests your next command from where you are, what you just did and what you're likely to do next.<br>
It starts working before you even type.</p>

<p align="center">
<a href="https://foreshell.dev">Website</a> ·
<a href="#install">Install</a> ·
<a href="docs/usage.md">Docs</a> ·
<a href="docs/privacy.md">Privacy</a> ·
<a href="#support">Support</a>
</p>

**Free, fast and built from machine learning first principles to run on your device.** It works on macOS and Linux,
with zsh and bash, in the terminal you already use.

---

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/fade-dark.png"><img src="docs/fade-light.png" width="100%" alt=""></picture>

## Install

```sh
curl -fsSL https://foreshell.dev/install.sh | sh
```

Or with Homebrew:

```sh
brew install thisisnsh/tap/foreshell && foreshell install
```

Open a new tab and start typing. Run `foreshell` any time to check the setup and see your keys.

---

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/fade-dark.png"><img src="docs/fade-light.png" width="100%" alt=""></picture>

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

<table>
<tr><th align="left" width="420">You just ran</th><th align="left" width="120">You type</th><th align="left" width="460">foreshell offers</th></tr>
<tr><td><code>git clone git@github.com:you/shop.git</code></td><td><code>c</code></td><td><code>cd shop</code></td></tr>
<tr><td><code>docker compose build</code></td><td><code>d</code></td><td><code>docker compose up -d</code></td></tr>
<tr><td><code>npm install</code></td><td><code>n</code></td><td><code>npm run dev</code></td></tr>
<tr><td><code>kubectl rollout restart deploy/api</code></td><td><code>k</code></td><td><code>kubectl rollout status deploy/api</code></td></tr>
</table>

And it completes what's around you, even if you never typed it before:

<table>
<tr><th align="left" width="400">You type</th><th align="left" width="600">foreshell offers</th></tr>
<tr><td><code>cd </code>, <code>vim </code>, <code>cp </code></td><td>Folders and files</td></tr>
<tr><td><code>git switch </code>, <code>git push </code>, <code>git add </code></td><td>Branches, remotes and changed files</td></tr>
<tr><td><code>npm run </code>, <code>make </code></td><td>The scripts and targets in this project</td></tr>
<tr><td><code>ssh </code>, <code>scp </code></td><td>The hosts you've set up</td></tr>
<tr><td><code>claude --resume </code>, <code>codex resume </code></td><td>Your recent sessions in this folder</td></tr>
</table>

[Everything it completes](docs/usage.md#what-it-completes)

---

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/fade-dark.png"><img src="docs/fade-light.png" width="100%" alt=""></picture>

## How it understands you

There is no foreshell server. All the intelligence is local, on your device.

* **What you just did.** The last few commands say a lot about the next one.
* **Where you are.** Every project has its own routine, and it learns each one.
* **What you do often.** It starts from your shell history and learns from every tab. Newer habits count for more.
* **What you turn down.** Pick something else and it adjusts for next time.

Behind it is a small model of what you run, written from scratch for this one job. It learns as you work, with no
GPU and no model to download. [How it works](docs/how-it-works.md)

You can also just tell it. Say you always log in to a server after copying a file there:

```sh
foreshell teach 'scp {file} {host}:' 'ssh {host}'
```

Or tell it what to keep to itself:

```sh
foreshell never 'rm -rf ...'
```

[Teaching and patterns](docs/suggestions.md)

---

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/fade-dark.png"><img src="docs/fade-light.png" width="100%" alt=""></picture>

## GenAI, on device or in the cloud

> [!NOTE]
> foreshell doesn't need GenAI to work. We built its algorithm from machine learning first principles, so every
> suggestion is worked out on your device, for free. [How it works](docs/how-it-works.md)

GenAI is an optional extra that writes things for you. On a Mac with Apple Intelligence it works from the start, and
you can turn it off with `foreshell settings ai off`. You choose where it runs:

<table>
<tr><th align="left" width="400">Where</th><th align="left" width="600">What you can use</th></tr>
<tr><td><b>On device</b></td><td>Apple's model on your Mac, Ollama, LM Studio, or your own command</td></tr>
<tr><td><b>In the cloud</b></td><td>Any server you trust that speaks the OpenAI API. foreshell asks you before it sends anything</td></tr>
</table>

```sh
foreshell settings ai ollama qwen2.5-coder:1.5b
```

**Commit messages come first.** Run `git add`, type `g`, and the message is there, written from the changes you
staged. Tell it how you like them:

```sh
foreshell teach 'git add ...' 'git commit -m "{ai: lowercase, present tense, under 50 characters}"'
```

**More is on the way.** If you know what it should write next, [tell us](https://github.com/thisisnsh/foreshell/issues).

[Choose a model](docs/settings.md#ai-commit-messages)

---

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/fade-dark.png"><img src="docs/fade-light.png" width="100%" alt=""></picture>

## Let your agent teach you

Paste this into Claude Code, Codex, Cursor or another agent. It explains the keys, the patterns and the settings,
one step at a time.

```text
Read https://foreshell.dev/llms.txt and teach me how to use foreshell. Ask which shell and tools I use, then
go one short step at a time: the keys, what it completes, teaching it patterns with foreshell teach, hiding
suggestions with foreshell never, and commit messages in my style. Give me examples I can paste. Don't read my
history or change anything unless I ask.
```

---

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/fade-dark.png"><img src="docs/fade-light.png" width="100%" alt=""></picture>

## Commands

<table>
<tr><th align="left" width="400">Command</th><th align="left" width="600">What it does</th></tr>
<tr><td><code>foreshell</code></td><td>Check the setup and see your keys</td></tr>
<tr><td><code>foreshell suggestions</code></td><td>See and change what it suggests</td></tr>
<tr><td><code>foreshell teach</code></td><td>Teach it what comes after a command</td></tr>
<tr><td><code>foreshell never 'rm -rf ...'</code></td><td>Never suggest this</td></tr>
<tr><td><code>foreshell settings</code></td><td>Change anything, including the AI</td></tr>
<tr><td><code>foreshell stats</code></td><td>See how much typing you've saved</td></tr>
<tr><td><code>foreshell update</code></td><td>Get the latest release</td></tr>
<tr><td><code>foreshell uninstall</code></td><td>Remove it from your shell</td></tr>
</table>

**Learn more:** [keys and all commands](docs/usage.md) · [suggestions](docs/suggestions.md) ·
[settings](docs/settings.md) · [versions and uninstall](docs/install.md) · [how it works](docs/how-it-works.md)

---

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/fade-dark.png"><img src="docs/fade-light.png" width="100%" alt=""></picture>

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
