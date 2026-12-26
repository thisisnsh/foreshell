# Written by .github/workflows/release.yml. Change packaging/formula.sh instead.
class ForeshellAT020 < Formula
  desc "Next-command suggestions for zsh and bash that learn from your history"
  homepage "https://foreshell.dev"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.2.0/foreshell-aarch64-apple-darwin.tar.gz"
      sha256 "bfe249d9cead214e56a0f260057ad0769317ed54690a1c6df9fefdf7b0517bf3"
    end
    on_intel do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.2.0/foreshell-x86_64-apple-darwin.tar.gz"
      sha256 "2b2c27bbc88b22c8ab3e659ec75fa1ff482bcee8bdec9fb311cc4139b9b241ac"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.2.0/foreshell-aarch64-unknown-linux-musl.tar.gz"
      sha256 "8536f5bbe9d403610308dea8103a48073c59cdd7d4aede9aaf733551492a73c8"
    end
    on_intel do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.2.0/foreshell-x86_64-unknown-linux-musl.tar.gz"
      sha256 "a9f267eaae117e2e2212b9181a5ec9633589c09f8d667bacdd45e7f13a5b8829"
    end
  end

  conflicts_with "thisisnsh/foreshell/foreshell", because: "both install foreshell"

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
