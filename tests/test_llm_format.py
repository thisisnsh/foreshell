from foreshell.llm import build_context, split_buffer, training_pair
from foreshell.store import Event


def test_split_buffer_cuts_before_partial_word():
    assert split_buffer("") == ("$", " ")
    assert split_buffer("git st") == ("$ git", " st")
    assert split_buffer("git ") == ("$ git", " ")
    assert split_buffer("ls") == ("$", " ls")


def test_training_and_inference_agree():
    hist = [Event(0, "s", None, "git add a.py"), Event(0, "s", None, "make test", exit=2)]
    ctx = build_context(hist, None, None)
    assert "$ make test  # exit 2\n" in ctx and ctx.endswith("\n")
    pair = training_pair(hist, None, "git commit -m 'x'")
    head, frag = split_buffer("")
    # inference prompt == training prompt, and the healed fragment starts the completion
    assert pair["prompt"] == ctx + head
    assert pair["completion"].startswith(frag)
