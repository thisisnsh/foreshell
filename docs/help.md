# Help

Run `foreshell` first. It finds most problems and prints the fix.

**No suggestions?** Open a new tab. Then type a letter: on an empty line it stays quiet.

**`→` does nothing in bash on a Mac?** The bash that comes with macOS is 3.2, and there the key is `Ctrl-]`.

**`foreshell` isn't found?** `~/.foreshell/bin/foreshell` always works.

**Want to keep zsh-autosuggestions?** Put `export FORESHELL_KEEP_AUTOSUGGEST=1` above the foreshell block in
`~/.zshrc`.

**It didn't learn from another tab?** Tabs without foreshell are picked up through the history file if it has
timestamps: `setopt EXTENDED_HISTORY` in zsh, or `HISTTIMEFORMAT` in bash.

**An update went wrong?** [Go back to an earlier version](install.md#choose-a-version).

## Report a bug

Run `foreshell report` to open a draft on GitHub, or `foreshell report --print` to get the link. It includes your
foreshell version, OS, architecture and any title you supply. Leave private details out of the title and steps.
You review and submit the issue yourself.

You can also [send an email](../README.md#support).

See [more help](https://foreshell.dev/help.html) or
[existing issues](https://github.com/thisisnsh/foreshell/issues).
