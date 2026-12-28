# Contributing

PRs and issues are very welcome — bug reports, feature requests,
plugin ideas, doc fixes, all of it. Don't hesitate to open an
issue even for a half-formed thought.

**Got a fun plugin idea or an API you wish ttymap had?** Send it
over. "It would be cool if ttymap could show X" / "the Lua API
should expose Y" issues are exactly the kind of input that shapes
the roadmap — even if you don't plan to implement it yourself.

> ⚠️ **Heads up:** ttymap is under active development. Breaking
> changes (CLI flags, Lua API, config schema, internal interfaces)
> can land without a deprecation cycle. Sorry in advance — I'll try
> to call them out in commit messages and release notes, but if
> your downstream code or `init.lua` breaks after a `git pull`,
> that's on this project, not on you. File an issue and I'll help
> you migrate.

## How to contribute

- **File an issue** — anything goes. Bug reports, "is this
  intentional?", "would you take a PR for X?", plugin proposals.
- **Write a plugin** — fastest way to extend ttymap without touching
  Rust. Drop a `*.lua` into `~/.config/ttymap/lua/plugin/` to test
  without rebuilding. See
  [Writing plugins](docs/plugin-api.md). Reference
  plugins:
  - Simplest fetch+render: [ttymap-quake](https://github.com/ttymap/ttymap-quake)
  - Full panel + selection + modal: [ttymap-wiki](https://github.com/ttymap/ttymap-wiki)
  - Debounced palette picker: `runtime/lua/plugin/search.lua`
- **Add a feature to core** — open an issue first to sanity-check it
  isn't plugin material. Core stays lean ([Principles](#principles)).
- **Fix a bug** — PRs welcome. Small fixes don't need a prior issue.

## Principles

- **Core stays lean.** A map viewer and a plugin runtime, not a GIS: tile rendering, projection, navigation, the plugin host. Anything domain-specific is a Lua plugin.
- **Plugin-first.** Every built-in feature is a Lua plugin, so the API is used by its own makers.
- **Boring where it matters.** Stable formats (MVT, OSM), predictable use of resources, one binary and a runtime directory.

Work and plugin ideas are tracked in [GitHub issues](https://github.com/Kohei-Wada/ttymap/issues).

## Dev workflow

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

CI runs these three on Linux, macOS and Windows. Rust 2024 edition;
the build compiles the tile protobuf with `protox`, so no system
`protoc` is needed. CI also runs `nix develop -c cargo machete`, which
fails on a dependency no crate uses, and checks the workspace against
`Cargo.lock` with the Rust that `rust-version` in `Cargo.toml` names.

Only a debug build finds the checkout's `runtime/`; run a release build
from the checkout with `TTYMAP_RUNTIME=$PWD/runtime`.

`nix develop -c make lua-lint` checks the Lua in `runtime/` and `plugins/`:
its form (StyLua, `stylua runtime plugins` fixes it), luacheck and the types
lua-language-server sees. CI and the pre-commit hook run it too.

The pre-commit hook (`.cargo-husky/hooks/pre-commit`) checks the format,
clippy over every target and the Lua, but runs no tests: run them before
a PR. The first `cargo test` in a clone installs it. A changed hook replaces
yours only after `cargo clean -p cargo-husky` and the next `cargo test`.

Docs are part of done. When you change a key, flag, option or module,
grep `README.md`, `CLAUDE.md` and `docs/` for it in the same PR. Each
fact lives in one file; other files link to it.

## Docs

- A user page says what a thing does, how to use it, its options and the one gotcha; a reference page lists every name, each entry short; an internals page says only what the code can't.
- Describe what the code does, not how it came to be: no history, measurements or tried-and-dropped ideas (git and the pull requests keep them). Reread as someone who saw neither.
- Say a thing once and link to it; don't repeat the reference in a guide.
- Each page has a word limit in `.vale.ini`. Over it, cut or split the page; never raise the limit.
- `nix develop -c make docs` runs every docs check.
- The site (`site/` and `docs/`) goes live on GitHub Pages with each release tag. To publish main in between, run `gh workflow run docs.yml --ref main`. Once a day the commit last published is rebuilt, with the organization's plugins as they are then.

## License

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual-licensed under [Apache-2.0](LICENSE-APACHE) and
[MIT](LICENSE-MIT), without any additional terms or conditions.
