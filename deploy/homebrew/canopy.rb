class Canopy < Formula
  desc "Canopy CLI, TUI, and plugin developer tools"
  homepage "https://github.com/canopy-oss/canopy"
  license "MIT"
  version "0.1.0"

  on_macos do
    on_arm do
      url "https://github.com/canopy-oss/canopy/releases/download/v#{version}/canopy-#{version}-darwin-arm64.tar.gz"
      sha256 "REPLACE_WITH_CLI_DARWIN_ARM64_SHA256"
    end

    on_intel do
      url "https://github.com/canopy-oss/canopy/releases/download/v#{version}/canopy-#{version}-darwin-x86_64.tar.gz"
      sha256 "REPLACE_WITH_CLI_DARWIN_X86_64_SHA256"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/canopy-oss/canopy/releases/download/v#{version}/canopy-#{version}-linux-arm64.tar.gz"
      sha256 "REPLACE_WITH_CLI_LINUX_ARM64_SHA256"
    end

    on_intel do
      url "https://github.com/canopy-oss/canopy/releases/download/v#{version}/canopy-#{version}-linux-x86_64.tar.gz"
      sha256 "REPLACE_WITH_CLI_LINUX_X86_64_SHA256"
    end
  end

  def install
    bin.install "bin/canopy"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/canopy --version")
  end
end
