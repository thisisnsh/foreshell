# Written by .github/workflows/release.yml. Change packaging/formula.sh instead.
class ForeshellAT050 < Formula
  desc "Next-command suggestions for zsh and bash that learn from your history"
  homepage "https://foreshell.dev"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.5.0/foreshell-aarch64-apple-darwin.tar.gz"
      sha256 "c603c554c4aa881ff4621be218c50325ff118842a17447c56f9dd127e4669331"
    end
    on_intel do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.5.0/foreshell-x86_64-apple-darwin.tar.gz"
      sha256 "d59de4857aa15aa68a251c8459161031a6b7d3653d56e074fc6117a944062010"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.5.0/foreshell-aarch64-unknown-linux-musl.tar.gz"
      sha256 "d6ff43a4414339b5347c55b5fd4988661dfadcc2fe6977305aba37e1b184c88f"
    end
    on_intel do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.5.0/foreshell-x86_64-unknown-linux-musl.tar.gz"
      sha256 "227cd8bfd8841a240259d6a1c1e9719bee28ec35b6c8facb84bb258bc07524a9"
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
