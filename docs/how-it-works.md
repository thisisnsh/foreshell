# How it works

```
 zsh (zle widgets, zsocket, async)  ─┐                      ┌─ a tree of what you usually run, always
                                     ├─ unix socket ─ daemon ┤
 bash (PROMPT_COMMAND, bind -x)     ─┘   (0600, local)       └─ AI model, only for commit messages
```

## The tree

Code: [`src/core/tree.rs`](../src/core/tree.rs)

This is machine learning from first principles: a small language model whose words are whole commands. It learns
the odds of the next command from the ones before it, a little more with each one you run. It's written from
scratch in Rust with no machine learning library, so it needs no GPU, no model to download and no server.

The tree combines what follows your last one, two or three commands with what follows a similar
command, recent habits and common follow-ups. A sequence seen only once has little influence.
Newer observations count more. Commands from live tabs provide more reliable sequence information
than imported history, where commands from different tabs can be mixed together.

* *Context matters.* The last command's exit status, the current tab, folder, package and repository
  help choose between matches. Local Git state can distinguish a failed add from changes ready to commit.
* *Corrections matter.* Taking a different option gives it a temporary boost over the first.
  Dismissing a suggestion temporarily lowers its score in similar contexts.
* *Less work as you type.* At a new prompt, foreshell prepares likely first letters in the background.
  Longer prefixes narrow the candidate list. Only the top matches are sorted.
* *Names carry over.* After `mkdir api` and `cd api`, making `web` suggests `cd web`. `git add F` is followed by
  `git commit -m "<message>"`, written from what's staged, in your own style.
* *Once could be chance.* If the arguments are uncertain, foreshell can offer just the common part, like `npm run`.
* *What's there but new to you.* Files, branches, targets and hosts are read when you type a command that takes
  them (`src/sources/names.rs`). They're escaped, so a strange file name can't run anything.
* *Only what works here.* `cd`, `cat`, `npm run` and a few others are left out when the folder, file or script
  isn't there.
* *It forgets.* Old uses fade, and branches you don't come back to are dropped.

## The AI model

Code: [`src/ai/providers.rs`](../src/ai/providers.rs), [`src/commands/git/commit.rs`](../src/commands/git/commit.rs)

It only fills in the message of a commit. When you run `git add`, the model gets the staged changes, shortened to
a few thousand characters with code before docs. Its answer is put in as plain text, so nothing in it can run, and
kept for as long as the same changes are staged.

## Measure suggestions

`foreshell eval` needs at least 50 commands. It replays your history in order and scores the
newest 20% by default. Add `--with-taught` to apply your current rules, preferences and removals
throughout the replay. This can overstate gains when you learned the rules from the same history.
Neither mode uses AI or live folder checks. To test a rule in context, compare
`foreshell predict c --after 'touch notes'` before and after teaching, in the same folder
with the file present.
