#!/usr/bin/env bash
set -euo pipefail

# Renders Homebrew tap formulae (`Formula/canopy.rb`, `Formula/canopy-server.rb`)
# and optionally the macOS desktop cask (`Casks/canopy.rb`) from built release
# `.sha256` checksum files.
#
# Usage:
#   scripts/render-homebrew-tap.sh \
#     --version 0.1.0 \
#     --dist-dir dist/release \
#     --out-dir /path/to/homebrew-tap \
#     [--repo canopy-oss/canopy] \
#     [--tap canopy-oss/tap]

version=""
dist_dir=""
out_dir=""
repo="canopy-oss/canopy"
tap="canopy-oss/tap"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --version)
            version="$2"
            shift 2
            ;;
        --dist-dir)
            dist_dir="$2"
            shift 2
            ;;
        --out-dir)
            out_dir="$2"
            shift 2
            ;;
        --repo)
            repo="$2"
            shift 2
            ;;
        --tap)
            tap="$2"
            shift 2
            ;;
        *)
            echo "Unknown argument: $1" >&2
            exit 1
            ;;
    esac
done

if [[ -z "$version" || -z "$dist_dir" || -z "$out_dir" ]]; then
    echo "Usage: $0 --version <ver> --dist-dir <dir> --out-dir <dir> [--repo owner/repo] [--tap owner/tap]" >&2
    exit 1
fi

read_sha() {
    local file="$1"
    if [[ -f "$file" ]]; then
        awk '{print $1}' "$file"
    fi
}

render_platform_blocks() {
    local prefix="$1"
    local darwin_arm64 darwin_x86_64 linux_arm64 linux_x86_64
    darwin_arm64="$(read_sha "${dist_dir}/${prefix}-${version}-darwin-arm64.tar.gz.sha256")"
    darwin_x86_64="$(read_sha "${dist_dir}/${prefix}-${version}-darwin-x86_64.tar.gz.sha256")"
    linux_arm64="$(read_sha "${dist_dir}/${prefix}-${version}-linux-arm64.tar.gz.sha256")"
    linux_x86_64="$(read_sha "${dist_dir}/${prefix}-${version}-linux-x86_64.tar.gz.sha256")"

    if [[ -z "$darwin_arm64" && -z "$darwin_x86_64" && -z "$linux_arm64" && -z "$linux_x86_64" ]]; then
        echo "No release .sha256 files found for ${prefix}-${version} in ${dist_dir}" >&2
        exit 1
    fi

    if [[ -n "$darwin_arm64" || -n "$darwin_x86_64" ]]; then
        echo "  on_macos do"
        if [[ -n "$darwin_arm64" ]]; then
            cat <<EOF
    on_arm do
      url "https://github.com/${repo}/releases/download/v#{version}/${prefix}-#{version}-darwin-arm64.tar.gz"
      sha256 "${darwin_arm64}"
    end
EOF
        fi
        if [[ -n "$darwin_x86_64" ]]; then
            [[ -n "$darwin_arm64" ]] && echo ""
            cat <<EOF
    on_intel do
      url "https://github.com/${repo}/releases/download/v#{version}/${prefix}-#{version}-darwin-x86_64.tar.gz"
      sha256 "${darwin_x86_64}"
    end
EOF
        fi
        echo "  end"
    fi

    if [[ -n "$linux_arm64" || -n "$linux_x86_64" ]]; then
        [[ -n "$darwin_arm64" || -n "$darwin_x86_64" ]] && echo ""
        echo "  on_linux do"
        if [[ -n "$linux_arm64" ]]; then
            cat <<EOF
    on_arm do
      url "https://github.com/${repo}/releases/download/v#{version}/${prefix}-#{version}-linux-arm64.tar.gz"
      sha256 "${linux_arm64}"
    end
EOF
        fi
        if [[ -n "$linux_x86_64" ]]; then
            [[ -n "$linux_arm64" ]] && echo ""
            cat <<EOF
    on_intel do
      url "https://github.com/${repo}/releases/download/v#{version}/${prefix}-#{version}-linux-x86_64.tar.gz"
      sha256 "${linux_x86_64}"
    end
EOF
        fi
        echo "  end"
    fi
}

mkdir -p "${out_dir}/Formula"

cli_blocks="$(render_platform_blocks "canopy")"
server_blocks="$(render_platform_blocks "canopy-server")"

cat > "${out_dir}/Formula/canopy.rb" <<EOF
class Canopy < Formula
  desc "Canopy CLI, TUI, and plugin developer tools"
  homepage "https://github.com/${repo}"
  license "MIT"
  version "${version}"

${cli_blocks}

  def install
    bin.install "bin/canopy"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/canopy --version")
  end
end
EOF

cat > "${out_dir}/Formula/canopy-server.rb" <<EOF
class CanopyServer < Formula
  desc "Canopy server with embedded web UI and bundled first-party plugins"
  homepage "https://github.com/${repo}"
  license "MIT"
  version "${version}"

  depends_on "${tap}/canopy"

${server_blocks}

  def install
    bin.install "bin/canopy-server"
    (share/"canopy/plugins").install Dir["share/canopy/plugins/*.tgz"]
  end

  service do
    run [opt_bin/"canopy-server"]
    keep_alive true
    log_path var/"log/canopy-server.log"
    error_log_path var/"log/canopy-server.log"
  end

  def caveats
    <<~EOS
      Start Canopy in the background:
        brew services start ${tap}/canopy-server

      Or run in the foreground:
        canopy-server

      Complete first-time passkey setup (or register another passkey later):
        canopy-server tenant setup --open

      Shipped plugins: #{opt_share}/canopy/plugins
    EOS
  end

  test do
    assert_predicate bin/"canopy-server", :executable?
    assert_predicate share/"canopy/plugins", :exist?
    assert_operator Dir[share/"canopy/plugins/*.tgz"].length, :>=, 4
  end
end
EOF

dmg_arch=""
dmg_sha=""
for candidate in universal arm64 x86_64; do
    sha_file="${dist_dir}/Canopy-${version}-darwin-${candidate}.dmg.sha256"
    if [[ -f "$sha_file" ]]; then
        dmg_arch="$candidate"
        dmg_sha="$(read_sha "$sha_file")"
        break
    fi
done

if [[ -n "$dmg_sha" ]]; then
    mkdir -p "${out_dir}/Casks"
    cat > "${out_dir}/Casks/canopy.rb" <<EOF
cask "canopy" do
  version "${version}"
  sha256 "${dmg_sha}"

  url "https://github.com/${repo}/releases/download/v#{version}/Canopy-#{version}-darwin-${dmg_arch}.dmg"
  name "Canopy"
  desc "Native macOS workspace client for Canopy"
  homepage "https://github.com/${repo}"

  depends_on macos: ">= :ventura"

  app "Canopy.app"

  zap trash: [
    "~/Library/Application Support/io.github.canopy-oss.app",
    "~/Library/Caches/io.github.canopy-oss.app",
    "~/Library/Preferences/io.github.canopy-oss.app.plist",
  ]
end
EOF
    echo "Rendered Formula/canopy.rb, Formula/canopy-server.rb, and Casks/canopy.rb (${dmg_arch}) for v${version}"
else
    echo "Rendered Formula/canopy.rb and Formula/canopy-server.rb for v${version} (no macOS DMG present; skipped Casks/canopy.rb)"
fi
