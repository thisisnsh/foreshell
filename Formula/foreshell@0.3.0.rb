# Written by .github/workflows/release.yml. Change packaging/formula.sh instead.
class ForeshellAT030 < Formula
  desc "Next-command suggestions for zsh and bash that learn from your history"
  homepage "https://foreshell.dev"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.3.0/foreshell-aarch64-apple-darwin.tar.gz"
      sha256 "41a3666b72c97a0f7d9feacde1ada97d1808e8e82b57236a402969c3ee3e6c3a"
    end
    on_intel do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.3.0/foreshell-x86_64-apple-darwin.tar.gz"
      sha256 "c681fc99c000515581a9309a31827b49edd707cb786d6d2050de29f009622d47"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.3.0/foreshell-aarch64-unknown-linux-musl.tar.gz"
      sha256 "ea1a35903317a471cbefb6357f507b3ebbc9a24bce2d7f6ae29ebb3766721cd6"
    end
    on_intel do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.3.0/foreshell-x86_64-unknown-linux-musl.tar.gz"
      sha256 "80eaf774e415905336f2646b0f20ed0d4d6864ac21a751f4e1349181e14b9ae5"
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
