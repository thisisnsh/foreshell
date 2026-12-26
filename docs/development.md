# Development

foreshell is one Rust program with no runtime dependencies. Building it needs [Rust](https://rustup.rs).

```sh
cargo test                                               # unit tests
cargo build --release
python3 tests/e2e_handlers.py                           # isolated CLI and session fixtures
./install.sh                                             # install what's in this folder, stable or not

python3 -m venv .venv && .venv/bin/pip install pyte      # end-to-end tests: a real shell in a pty
.venv/bin/python tests/e2e_shell.py zsh --omz
.venv/bin/python tests/e2e_menu.py
.venv/bin/python tests/e2e_shell.py bash --shell /path/to/bash --llm
```

Set `FORESHELL_HOME=/tmp/fs` to run a copy with its own data.

## Adding a command handler

Read [the command grouping guidelines](../src/commands/AGENTS.md) first.

1. Register a program or aliases in `src/commands/mod.rs`. A handler takes the current
   argument and preceding tokens, then requests lists of names. See `scripts.rs` for a small example.
2. Reuse a list in `src/sources/names.rs` or add a reader. The cache in `src/sources/cache.rs`
   batches lookups outside the prediction lock. Keep remote queries opt-in in `src/sources/tools.rs`.
3. For arguments with an authoritative order, use `override_for`. An empty result suppresses
   stale suggestions. An unavailable source can return `None` to fall back to normal ranking.
4. Describe reusable arguments in `src/commands/roles.rs`. Check live candidates and history
   together through `Here::allows` when paths or branches can disappear.
5. Check `foreshell predict 'your-tool '` and add fixtures to `tests/e2e_handlers.py`.

## Where things are

`src/core/` contains the prediction engine, learning, ranking and user rules.
`src/history/` handles storage and imports. `src/ai/` contains model providers.
`src/shell/` parses shell syntax. The shell plugins in `shell/` talk to `src/daemon.rs`.

## Releasing

Pushing to `main` changes nothing for users. When it's ready, set the version in `Cargo.toml`, push
`main`, and on a Mac with Apple silicon run:

```sh
packaging/mac.sh release                     # runs the tests, then puts the Mac programs in a draft release
git tag v0.2.0 && git push origin v0.2.0
```

The release workflow builds the Linux programs, publishes them all, updates the Homebrew formulas, here and in
[homebrew-tap](https://github.com/thisisnsh/homebrew-tap), and puts
the website of that release live. It stops if the draft has no Mac programs from the same commit.

The Mac part is local because [GitHub is short of Macs](https://github.com/actions/runner-images/issues/15291) and
cancels jobs that wait too long for one. The tests on GitHub only cover Linux for the same reason, so run
`packaging/mac.sh` after changing something that could behave differently on a Mac.

If a release turns out bad, `gh workflow run release.yml -f tag=v0.2.0` makes an earlier one the latest again.

## Website

The website is in `website/`, and `website/build.py OUT_DIR` builds it. foreshell.dev and its `install.sh` come from
the latest release. To put a fix live without a release, run `gh workflow run website.yml -f ref=main`.
