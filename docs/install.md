# Install

## Requirements

`git` and network access, once per ttymap version, to fetch the [plugins marked ⬇](plugins.md) (about 9 MB on disk). ttymap starts right away and loads them when they arrive. Without git or the network the map and the shipped plugins work, and a notification explains the rest.

## Arch Linux (AUR)

```bash
yay -S ttymap       # built from source
yay -S ttymap-bin   # prebuilt for x86_64
```

Or any other AUR helper / plain `makepkg` against [`aur.archlinux.org/ttymap.git`](https://aur.archlinux.org/packages/ttymap) or [`aur.archlinux.org/ttymap-bin.git`](https://aur.archlinux.org/packages/ttymap-bin). Either installs `/usr/bin/ttymap` + `/usr/share/ttymap/` (bundled runtime).

## Nix

```bash
nix run github:Kohei-Wada/ttymap                 # try it without installing
nix profile install github:Kohei-Wada/ttymap     # install
nix profile upgrade ttymap                       # update
nix profile remove ttymap                        # remove
```

The flake builds the latest `main`; releases up to v0.9.0 have no flake. Its package carries the runtime and ttymap's own plugins in the store, so they match the binary and are not fetched with git. Those in their own repository in the ttymap org are fetched. It sets `TTYMAP_RUNTIME` to the store copy unless you set it yourself; that layer then ranks above `~/.config/ttymap`.

## Prebuilt binaries

Each [release](https://github.com/Kohei-Wada/ttymap/releases) ships archives for `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin` (`.tar.gz`) and `x86_64-pc-windows-msvc` (`.zip`), plus a `SHA256SUMS` file. Each archive unpacks to `ttymap-<version>-<target>/` holding the binary, the bundled `runtime/` tree (which the binary needs to start) and this page at `docs/install.md`.

```bash
version=v0.18.0 target=x86_64-unknown-linux-gnu
base=https://github.com/Kohei-Wada/ttymap/releases/download/$version
curl -LO "$base/ttymap-$version-$target.tar.gz" -LO "$base/SHA256SUMS"
sha256sum --check --ignore-missing SHA256SUMS   # macOS: shasum -a 256 --check --ignore-missing SHA256SUMS
tar -xzf "ttymap-$version-$target.tar.gz"
cd "ttymap-$version-$target"
TTYMAP_RUNTIME="$PWD/runtime" ./ttymap
```

The binary doesn't look for `runtime/` next to itself. Either keep `TTYMAP_RUNTIME` pointing at the unpacked `runtime/`, or copy its contents into the data dir it searches by default and put the binary on your `PATH`:

```bash
mkdir -p ~/.local/share/ttymap                 # macOS: ~/Library/Application Support/ttymap
rm -rf ~/.local/share/ttymap/lua               # files of an older version would hide newer ones
cp -r runtime/. ~/.local/share/ttymap/
install -m755 ttymap ~/.local/bin/ttymap
```

On Windows, unpack the `.zip` and set `TTYMAP_RUNTIME` to the unpacked `runtime` folder.

## From source

```bash
git clone https://github.com/Kohei-Wada/ttymap
cd ttymap
make install
```

Installs `~/.cargo/bin/ttymap` + `~/.local/share/ttymap/` (bundled runtime). Single-user, no root. `cargo install` alone fails fast with a "did you `make install`?" message because the runtime needs to be placed.

## Packaging

Distro packagers stage a system layout without root:

```bash
make install-system DESTDIR="$pkgdir" PREFIX=/usr
```

That writes `$DESTDIR$PREFIX/bin/ttymap` and `$DESTDIR$PREFIX/share/ttymap/`; the package manager does the privileged part. `/usr/local/share/ttymap` and `/usr/share/ttymap` are the binary's lowest-priority runtime tiers, so a per-user `make install` always shadows a packaged copy. A reference `PKGBUILD` lives in [`packaging/`](https://github.com/Kohei-Wada/ttymap/tree/main/packaging).

## The engine on another machine

Drawing the map takes most of ttymap's CPU. A laptop can leave that to a
stronger machine it reaches by ssh, while the map, the keys and the
plugins stay on the laptop. Install the same version of ttymap there, then
add to `~/.config/ttymap/init.lua`:

```lua
ttymap.opt.runtime.engine_command = { "ssh", "-T", "myserver", "ttymap", "engine-worker" }
```

- The words run as they are, with no shell. ssh must log in without asking, with a key or an agent: ttymap gives it no terminal to ask on.
- Both ends need the same version. Otherwise the engine refuses to start, and the error says which version each side has.
- The far machine keeps tiles in its own cache. Areas you save stay on this machine, and a far engine does not see them.
- The map shows each view a round trip late, still at up to 60 frames a second.
- When the line drops, ttymap says the engine died, and *Restart engine* in the palette starts it again.

## Platform support

CI runs on Linux, macOS, and Windows for every push to `main` and every pull request (see [`.github/workflows/ci.yml`](https://github.com/Kohei-Wada/ttymap/blob/main/.github/workflows/ci.yml)). Linux is the primary daily-driver target; macOS and Windows are smoke-tested but get less interactive testing.

## Fonts

ttymap draws the map with braille characters (U+2800–U+28FF), 2×4 dots per cell. The map looks best when the dots are evenly spaced within a cell and across cells, so no cell edges show.

ttymap reads the cell size in pixels from the terminal, so circles stay round when a cell is not exactly twice as tall as wide.

It takes it from the kernel's terminal size. When that has no pixels, as inside herdr, ttymap asks the terminal (`CSI 16 t`, else `CSI 14 t`) at start, and again on each resize if it answered at once. A terminal that answers neither is taken to have cells twice as tall as wide, as are `snap`, `--headless` and `--record`; [`cell_aspect`](configuration.md#cell-shape) sets the shape by hand.

These terminals draw braille themselves, so the font doesn't change the dots:

- [kitty](https://github.com/kovidgoyal/kitty/blob/v0.49.1/kitty/decorations.c) (since 0.19.2)
- [foot](https://codeberg.org/dnkl/foot/src/tag/1.27.0/box-drawing.c) (since 1.9.1), unless `box-drawings-uses-font-glyphs` is set
- [Ghostty](https://github.com/ghostty-org/ghostty/blob/v1.3.1/src/font/sprite/draw/braille.zig)
- [WezTerm](https://wezterm.org/config/lua/config/custom_block_glyphs.html), with `custom_block_glyphs` on (the default)
- Konsole, with "Use unicode Braille characters contained in font" off (it is on by default)

Others take braille from the font, among them Alacritty, xterm, VTE terminals such as GNOME Terminal, and Windows Terminal ([its built-in glyphs](https://github.com/microsoft/terminal/blob/main/src/renderer/atlas/BuiltinGlyphs.h) cover box drawing, not braille). In Alacritty at 16 px:

- **Terminus** (bitmap or TTF): even dots, no visible cell edges.
- **Cascadia Mono**, **Iosevka**: the dots bunch inside each cell, leaving gaps between cells.
- **DejaVu Sans Mono**, **JetBrains Mono**: no braille glyphs; the terminal falls back to another font (DejaVu Sans in our test), with the same gaps.

## Troubleshooting

- **Windows: install via `cargo` directly** — `make install` assumes a POSIX shell. Until the Makefile grows a Windows path, build with `cargo build --release` and copy `target/release/ttymap.exe` plus the `runtime/` directory to wherever you want them. Set `TTYMAP_RUNTIME=path\to\runtime` if you don't copy the contents of `runtime\` into the platform-default data dir (`%APPDATA%\ttymap\data`).
- **Windows: use Windows Terminal, not legacy ConHost** — Braille glyphs and xterm-256 colors need a font with full Braille coverage (Cascadia Mono works; see [Fonts](#fonts)) and a terminal that respects 256-color ANSI. Legacy ConHost (the default `cmd.exe` window pre-Windows 11) renders Braille as boxes and clamps to 16 colors.
- **macOS: the tile cache lives under `~/Library/Caches/ttymap`, the runtime and plugin data under `~/Library/Application Support/ttymap`** — different from Linux's XDG paths. The `directories` crate handles this transparently; only relevant if you script around the cache.
- **Mouse drag/scroll on Windows** — works in Windows Terminal; some third-party emulators don't forward mouse events.
