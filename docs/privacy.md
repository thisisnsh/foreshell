# Privacy

* What foreshell learns is stored on your computer, in `~/.foreshell`, which other users can't open.
* There is no account, no tracking and no foreshell server.
* Your command history stays local. A separate coding agent has its own privacy settings.

**Stored for each command:** the text, the folder, when it ran, how long it took and whether it failed. Never
what it printed. Also whether a suggestion helped, and which one you dismissed.

**Never stored:** commands that start with a space, loops and scripts typed over several lines, and commands
that look like they contain a password, token or key. No filter catches everything, so start a private command
with a space.

**Read while you type, never stored:** the names of files, git branches, remotes and changed files, the targets
in a Makefile, the scripts in `package.json`, and the host names in `~/.ssh/config`.

**Your shell history** is read when you install, unless you add `--no-import`. The `all-tabs` setting also picks
up new commands from that file.

**The AI** only sees changes you've staged with git, and the names of those files. With Apple's model, or a model
on your computer, they stay there. If you choose a server somewhere else, it receives them when a commit could be
next. Files like `.env` and lines that look like they contain a password, token or key are left out.

**Live lookups** for Docker, GitHub, Kubernetes and Terraform are [off by default](settings.md#live-lookups). When
on, they may contact the services those tools are set up with.

**Delete:** `foreshell forget "text"` deletes matching commands, and `foreshell uninstall --purge` deletes
everything. Your shell keeps its own history file.
