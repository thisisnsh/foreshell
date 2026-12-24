#!/bin/sh
# Print the Homebrew formula for a release:  packaging/formula.sh URL DIR_WITH_SHA256_FILES
set -eu
URL=$1; DIR=$2
one() { printf 'url "%s/foreshell-%s.tar.gz"\n      sha256 "%s"' "$URL" "$1" "$(cut -d' ' -f1 "$DIR/foreshell-$1.tar.gz.sha256")"; }
cat <<RUBY
# Written by .github/workflows/release.yml. Change packaging/formula.sh instead.
class Foreshell < Formula
  desc "Next-command suggestions for zsh and bash that learn from your history"
  homepage "https://foreshell.dev"
  license "MIT"

  on_macos do
    on_arm do
      $(one aarch64-apple-darwin)
    end
    on_intel do
      $(one x86_64-apple-darwin)
    end
  end

  on_linux do
    on_arm do
      $(one aarch64-unknown-linux-musl)
    end
    on_intel do
      $(one x86_64-unknown-linux-musl)
    end
  end

  def install
    bin.install "foreshell"
    libexec.install "foreshell-apple" if File.exist?("foreshell-apple")
  end

  def caveats
    <<~EOS
      Set it up in your shell:
        foreshell install
      Before removing it with brew, take it out of your shell:
        foreshell uninstall
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/foreshell --version")
    ENV["FORESHELL_HOME"] = testpath/"fs"
    assert_match "cd photos", shell_output("#{bin}/foreshell predict --after 'mkdir photos'")
  end
end
RUBY
