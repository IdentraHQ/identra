# The Homebrew formula for the memory binary.
#
# It lives here rather than only in the tap so the formula is version-controlled beside the thing
# it installs, and the release workflow copies it into `identra-dev/homebrew-identra` with the
# version and the checksums filled in. A formula that only exists in a tap is a formula nobody
# reviews in a pull request.
#
# The CLI only. The app is a signed bundle with a webkit runtime and a 130MB model inside it, which
# is a cask and a different conversation; this is the one line someone pastes to try the idea.
class Identra < Formula
  desc "Project memory for coding agents, delivered at the MCP handshake"
  homepage "https://identra.dev"
  license "Apache-2.0"
  version "0.2.0"

  on_macos do
    on_arm do
      url "https://github.com/identra-dev/identra/releases/download/v#{version}/identra-aarch64-apple-darwin"
      sha256 "REPLACED_AT_RELEASE"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/identra-dev/identra/releases/download/v#{version}/identra-x86_64-unknown-linux-gnu"
      sha256 "REPLACED_AT_RELEASE"
    end
  end

  def install
    bin.install Dir["identra-*"].first => "identra"
  end

  def caveats
    <<~EOS
      Register Identra with your agent CLI, from inside a project:

        claude mcp add identra -- #{opt_bin}/identra serve

      Then start an agent there and ask it what it already knows.
      To check on it: identra doctor
    EOS
  end

  test do
    assert_match "identra", shell_output("#{bin}/identra --version")
  end
end
