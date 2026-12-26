# Settings and AI

```sh
foreshell settings                  # see and change them in a menu
foreshell settings list always      # change one
```

| Name | Default | What it does |
|---|---|---|
| `list` | key | `key` shows the options when you press `↓`, `always` keeps them open |
| `flicker` | on | Makes the grey text flicker like a flame. zsh only |
| `dismiss` | left | The key that dismisses suggestions: `left` or `esc`. zsh only. In vi mode, `esc` only closes the options |
| `all-tabs` | on | Also learns from tabs without foreshell, through your history file |
| `ai` | apple | The AI that writes commit messages: `apple`, `ollama`, `server`, `command` or `off` |
| `ai-timeout` | 8 | How many seconds to wait for the AI, 1 to 60. Slow models need longer. Only shown while AI is on |

## AI commit messages

After `git add`, foreshell suggests a commit twice: with a message the AI wrote from your staged changes, and
with one made from the names of the files. The AI starts as soon as you've run `git add`. Until it's done you see
the other one, and it never changes what you've accepted. `git commit -am` only has the one from the names.

AI never picks commands, and it's optional.

### Your style

Add a suggestion that says how you want the message:

```sh
foreshell teach 'git add ...' 'git commit -m "{ai: lowercase, present tense, under 50 characters}"'
foreshell teach 'git add {file}' 'git commit -m "{file}: {ai: why it changed}"'
```

With AI off, none of these are suggested or listed.

### Choose a model

On a Mac with Apple silicon and macOS 26 or newer, foreshell uses Apple's on-device model. It needs
Apple Intelligence turned on. You can use another model instead:

```sh
foreshell settings ai ollama qwen2.5-coder:1.5b                       # a model in Ollama
foreshell settings ai server http://localhost:1234/v1 --model NAME    # LM Studio, llama.cpp, vLLM, …
foreshell settings ai command 'my-model --quiet'                      # prompt on stdin, message on stdout
foreshell settings ai apple                                           # back to Apple's
foreshell settings ai off                                             # no AI at all
foreshell settings ai on                                              # what you used before
```

A model is saved only if it answers a test question. If you choose a server that isn't on your
computer, foreshell tells you what it will receive and asks first. API keys stay in an environment
variable that you name with `--key-env`.

## Live lookups

These are off by default. Turn on the tools you want.

| Setting | Example completions |
|---|---|
| `foreshell settings live-docker on` | Containers for `docker logs`, images for `docker run`, networks and Compose services |
| `foreshell settings live-gh on` | Pull request and issue numbers, repositories |
| `foreshell settings live-kubectl on` | Contexts, namespaces and pods in the default context |
| `foreshell settings live-terraform on` | Workspaces for Terraform and OpenTofu |

They run the installed CLI with your existing credentials and may contact its configured services. foreshell uses
fixed query arguments, waits up to three seconds in the background and caches results for 15 seconds. zsh refreshes
the suggestion when results arrive. In bash, ask again after the first lookup.

Local lookups use Git, Cargo, Homebrew, AWS CLI, tmux and ps when their arguments call for it. They need no setting.
