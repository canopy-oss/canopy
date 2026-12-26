cask "canopy" do
  version "0.1.0"
  sha256 "REPLACE_WITH_MACOS_DMG_SHA256"

  url "https://github.com/canopy-oss/canopy/releases/download/v#{version}/Canopy-#{version}-darwin-universal.dmg"
  name "Canopy"
  desc "Native macOS workspace client for Canopy"
  homepage "https://github.com/canopy-oss/canopy"

  depends_on macos: ">= :ventura"

  app "Canopy.app"

  zap trash: [
    "~/Library/Application Support/canopy",
    "~/Library/Caches/dev.canopy.app",
    "~/Library/Preferences/dev.canopy.app.plist",
  ]
end
