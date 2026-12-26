# Written by .github/workflows/release.yml. Change packaging/formula.sh instead.
class ForeshellAT040 < Formula
  desc "Next-command suggestions for zsh and bash that learn from your history"
  homepage "https://foreshell.dev"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.4.0/foreshell-aarch64-apple-darwin.tar.gz"
      sha256 "95a0e97fa18e8dec7763547686e1d36fc5255f691489c7a118cd4508abb712b4"
    end
    on_intel do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.4.0/foreshell-x86_64-apple-darwin.tar.gz"
      sha256 "dd26f5c5536167dea35fd40deb95816b23dca5397c04dea37b779ae2c5927cc5"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.4.0/foreshell-aarch64-unknown-linux-musl.tar.gz"
      sha256 "e1898cf3bbfe0ae6abec86f914d7e8cb676fc6c7782c517e8d6170c6c5cb7046"
    end
    on_intel do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.4.0/foreshell-x86_64-unknown-linux-musl.tar.gz"
      sha256 "7777c6cd951ffa8f5e2c04573af5cc09d2df16a794f889a7b1d7d36f8f5d8348"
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
    mkdir "photos"
    assert_match "cd photos", shell_output("#{bin}/foreshell predict --after 'mkdir photos'")
  end
end
