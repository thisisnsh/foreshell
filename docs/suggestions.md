# Suggestions

A suggestion says "after this command, offer that one". foreshell learns them by itself, starting from
common ones and your shell history, and you can add your own.

## What it learns

If you often create a file and then read it, foreshell can learn `touch {file}` → `cat {file}`.
After `touch notes`, it can offer `cat notes` even if the files you read before had other names.
The name can carry over past a quick `ls` or `pwd` in the same tab. When you start another
`touch`, foreshell waits for you to begin the filename before looking up old names.
It keeps meaningful choices like `make test` and `npm run build` distinct. This works with AI off.

It learns from every tab, and what you do in a folder counts more there.

The same learning applies to `touch {file}` → `rm {file}` and `mkdir {dir}` → `rmdir {dir}`.
foreshell can suggest commands that delete or overwrite files. Check the suggestion before accepting it.

## See and change them

`foreshell suggestions` opens a menu. Type to find a command and press Enter to change what follows it.

| In the menu | Key |
|---|---|
| Teach a new one | `+` inside a group |
| Edit | `e` |
| Prefer it, or stop preferring it | Enter |
| Delete | `Backspace` |

The same from the command line:

```sh
foreshell suggestions list                                 # print them
foreshell teach                                            # open the teaching form
foreshell teach 'mkdir {a}' 'cd {a}'
foreshell teach 'cp {from} {to}' 'diff {from} {to}'
foreshell suggestions prefer 'git add ...' 'git diff --cached'
foreshell suggestions unprefer 'git add ...'
foreshell suggestions remove 'git add ...' 'git status'     # or just 'git add ...' for all that follows it
```

**Teach.** A new rule gets a head start while foreshell continues to learn. The old `suggestions add` command
also works.

**Prefer.** A star marks the one that comes first when it fits what you typed and works here. Choose another to
replace it, or press Enter again to return to automatic ranking.

**Delete.** It works on your own, learned and common ones. A deleted suggestion only comes back if you run it
there twice again. *Remove all of these* clears everything after a command.

**Scores** show the relative strength of each follow-up before the current folder, prefix and other
context are considered. They are read-only. Existing scores from older versions are kept.

A deleted suggestion can still show up in other places, where it's something you run often.
`foreshell forget "text"` deletes the commands with that text from what foreshell knows, and
`foreshell predict base` shows where each suggestion for `base` comes from.

## Patterns

| Write | To match |
|---|---|
| `{a}` | One argument. Use any name you like. |
| `{user}/{repo}` | Parts of one argument |
| `{files...}` | One or more arguments |
| `...` | Anything or nothing, in the first command only |
| `{message}` | A commit message made from the names of your staged files, in the second command only. With nothing staged, you get the command up to there |
| `{ai: short, past tense}` | A commit message that the AI writes from your staged changes, and how you want it. In the message of a `git commit` only |
| `{{a}}` | A literal `{a}` |

## Hide suggestions

Use `never` to hide suggestions from any source while keeping your history. The list starts empty.

```sh
foreshell never 'rm old.txt'      # just this command
foreshell never 'rm -rf ...'      # this sequence of flags and any arguments
foreshell never list
foreshell never remove 2          # use the number from the current list
foreshell never                   # manage rules interactively
```

Patterns match whole commands, including flags. A separate `...` matches zero or more words. For example,
`rm ...` also matches bare `rm` and leaves `rmdir` visible. Rules are local to your foreshell configuration and
take effect immediately.

## Move or share them

```sh
foreshell suggestions export my-suggestions.json
foreshell suggestions import my-suggestions.json
```

The file has the ones you set and the ones foreshell learned. It leaves out web addresses, ids and
your folders in the learned ones, but look through it before you share it. Importing adds to what's
there. Imported rules include your preferences and replace matching rules.

What you set is in `~/.foreshell/suggestions.json`, which you can also edit by hand.

## Train with a coding agent

foreshell learns on its own. A coding agent can look for routines it still misses and teach a few extra
suggestions. The [training steps](../website/llms.txt) ask it to filter command history locally before showing
anything to a model. Only use an agent you trust with local files.

**Install and train**

```text
Read https://foreshell.dev/llms.txt. Show me what will change, then install and check foreshell.
Follow the training steps to find repeated patterns in my history locally. Never run or share
my history. Use foreshell teach with templates for missed patterns. Compare the same foreshell predict checks
before and after. Show me the results, keys, basic commands and how to report a bug.
```

**Retrain when your habits change**

```text
Follow the training steps at https://foreshell.dev/llms.txt on my existing install. Look for
recent patterns I still type by hand. Work locally and never run or share my history. Keep my
preferences and removals. Use foreshell teach with templates only for new gaps. Compare the same foreshell
predict checks before and after, report any regressions and remind me how to use foreshell report.
```

The comparison it makes counts how often the right command came first on the examples tested.
Run `foreshell stats` after a few days to see how much typing you've actually saved.
