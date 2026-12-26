# Written by .github/workflows/release.yml. Change packaging/formula.sh instead.
class ForeshellAT051 < Formula
  desc "Next-command suggestions for zsh and bash that learn from your history"
  homepage "https://foreshell.dev"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.5.1/foreshell-aarch64-apple-darwin.tar.gz"
      sha256 "0ad4838d14f163dc18978ad142241d9a91e1e38ec90615e6393b0c9d2b5c53bc"
    end
    on_intel do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.5.1/foreshell-x86_64-apple-darwin.tar.gz"
      sha256 "99250ea2f0dbffc9de83117395730fb653abcca324b45257f5f1008f6e075e9c"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.5.1/foreshell-aarch64-unknown-linux-musl.tar.gz"
      sha256 "6069e54f6474561c8f13984eaf26a4e9f145be4e52125528d318cc219aa60f06"
    end
    on_intel do
      url "https://github.com/thisisnsh/foreshell/releases/download/v0.5.1/foreshell-x86_64-unknown-linux-musl.tar.gz"
      sha256 "a59a6c9938f80e1afc49bcbd19377282dd540a718fe114a83282fa082b874ad7"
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
