# Install

```sh
curl -fsSL https://foreshell.dev/install.sh | sh
```

Or with Homebrew:

```sh
brew install thisisnsh/tap/foreshell && foreshell install
```

Both install the latest release. What is on `main` but not released yet doesn't reach you.

**You need** macOS or Linux, and zsh 5.3 or newer or bash 3.2 or newer. Nothing else: foreshell is a single
program.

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

## What the installer does

1. Puts the program in `~/.foreshell/bin`, with a link to it in `~/.local/bin`. Homebrew keeps it in its
   own folder instead.
2. Adds a short, marked block to `~/.zshrc`, or to your bash startup files.
3. Starts a small background process that answers your shell.

It also reads your shell history, to know what you usually run. `foreshell install --no-import` leaves the
history alone.

If you use zsh-autosuggestions, foreshell takes its place while it's running. Tab completion keeps
working as before.

## Try it first

You need [Rust](https://rustup.rs) for this. It opens a sandbox that is deleted when you type `exit`. Your
shell, history and settings aren't touched.

```sh
git clone https://github.com/thisisnsh/foreshell.git
cd foreshell
git checkout "$(git describe --tags --abbrev=0)"     # the latest release
./try.sh zsh        # or: ./try.sh bash
```

> **Note:** pulling or building from source might not give you the stable version. `main` can have changes that
> aren't ready yet, and these docs describe `main`. The install commands above and the
> [releases](https://github.com/thisisnsh/foreshell/releases) are stable.

## Update

```sh
foreshell update            # the latest release
foreshell update 0.2.0      # a particular one
```

It uses the original installation method, keeps your data and restarts the background process. Open a new tab
to load the updated keys.

The update command arrived in 0.4.0. On 0.3.0 or earlier, including after a downgrade, run the install
command again or use `brew upgrade foreshell` for the unversioned Homebrew formula. If you went back to 0.5.1 or
earlier with Homebrew, run `brew uninstall foreshell@VERSION`, then the Homebrew command at the top.

## Choose a version

Install a particular version, or go back to one if an update went wrong. Your settings and what it learned are
kept. The versions are on the [releases page](https://github.com/thisisnsh/foreshell/releases).

```sh
curl -fsSL https://foreshell.dev/install.sh | FORESHELL_VERSION=0.2.0 sh
```

Or with Homebrew, where it then stays at that version:

```sh
brew update
brew tap thisisnsh/tap
brew trust thisisnsh/tap
brew uninstall foreshell
brew install thisisnsh/tap/foreshell@0.2.0
foreshell install
```

## Uninstall

```sh
foreshell uninstall             # removes it from your shell
foreshell uninstall --purge     # also deletes everything it has stored
```

If you used Homebrew, run `brew uninstall foreshell` after that, or `foreshell@0.2.0` if you chose a version.
