# Written by .github/workflows/release.yml. Change packaging/formula.sh instead.
class ForeshellAT060 < Formula
  desc "Next-command suggestions for zsh and bash that learn from your history"
  homepage "https://foreshell.dev"
  license "GPL-3.0-only"

  on_macos do
    on_arm do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.6.0/foreshell-aarch64-apple-darwin.tar.gz"
      sha256 "32caeb56d012d5b97740022cc0c1b4e8a2f8782003537b10d171e07c1abb464d"
    end
    on_intel do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.6.0/foreshell-x86_64-apple-darwin.tar.gz"
      sha256 "31ade9d6834eda22dbbdcc20c39ce433010ec4de830693d21398d00fee021f64"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.6.0/foreshell-aarch64-unknown-linux-musl.tar.gz"
      sha256 "2acf01759999747410fefddb01c663b2e4078fbefe046e4df7b5af53cdebb369"
    end
    on_intel do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.6.0/foreshell-x86_64-unknown-linux-musl.tar.gz"
      sha256 "59cee78c44ca3d0f55a434d8a0b6de0abb43236bd363569d302878a6c2e0faa3"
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
