"""Refresh the CLI formula and the standalone Desktop cask in a tap checkout."""
from stable import HOME, Stable


if __name__ == '__main__':
    release = Stable.latest()
    version = release.version
    mac, mac_hash = release.asset(f'TUIONLY_e-tui-{version}-macos-arm64.tar.gz')
    linux, linux_hash = release.asset(f'TUIONLY_e-tui-{version}-linux-x64.tar.gz')
    dmg, dmg_hash = release.asset(f'e-desktop-{version}-macos-arm64.dmg')
    release.write('Formula/e-agent-tui.rb', f'''class EAgentTui < Formula
  desc "Terminal frontend for coding agents with a local session service"
  homepage "{HOME}"
  version "{version}"
  license any_of: ["MIT", "Apache-2.0"]

  on_macos do
    url "{mac}"
    sha256 "{mac_hash}"

    depends_on arch: :arm64
    depends_on macos: :sonoma
  end

  on_linux do
    url "{linux}"
    sha256 "{linux_hash}"

    depends_on arch: :x86_64
  end

  def install
    bin.install "e", "e-server"
    pkgshare.install "LICENSE-MIT", "LICENSE-APACHE", "KaTeX-OFL.txt", "gpu-lexer-MIT.txt"
  end

  test do
    system bin/"e", "--help"
    system bin/"e-server", "--help"
  end
end
''')
    release.write('Casks/e-agent.rb', f'''cask "e-agent" do
  version "{version}"
  sha256 "{dmg_hash}"

  url "{dmg}"
  name "e Desktop"
  desc "Desktop and terminal frontend for coding agents"
  homepage "{HOME}"

  depends_on arch: :arm64
  depends_on macos: ">= :sonoma"

  app "e Desktop.app"
end
''')
