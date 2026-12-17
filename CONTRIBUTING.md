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
  [docs/plugin-api.md](docs/plugin-api.md). Reference
  plugins:
  - Simplest fetch+render: `plugins/lua/plugin/quake.lua`
  - Full panel + selection + modal: `plugins/lua/plugin/wiki/`
  - Debounced palette picker: `runtime/lua/plugin/search.lua`
- **Add a feature to core** — open an issue first to sanity-check it
  isn't plugin material. Core stays lean (see the Roadmap section
  in [README.md](README.md#roadmap)).
- **Fix a bug** — PRs welcome. Small fixes don't need a prior issue.

## Dev workflow

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

CI runs these three on Linux, macOS and Windows. Rust 2024 edition;
the build compiles the tile protobuf with `protox`, so no system
`protoc` is needed.

Docs are part of done. When you change a key, flag, option or module,
grep `README.md`, `CLAUDE.md` and `docs/` for it in the same PR. Each
fact lives in one file; other files link to it.

## Docs

- A user page says what a thing does, how to use it, its options and the one gotcha; a reference page lists every name, each entry short; an internals page says only what the code can't.
- Describe what the code does, not how it came to be: no history, measurements or tried-and-dropped ideas (git and the pull requests keep them). Reread as someone who saw neither.
- Say a thing once and link to it; don't repeat the reference in a guide.
- Each page has a word limit in `.vale.ini`. Over it, cut or split the page; never raise the limit.
- `nix develop -c make docs` runs every docs check.

## License

By contributing, you agree your contributions will be dual-licensed
under Apache-2.0 and MIT, matching the rest of the project (see
[LICENSE-APACHE](LICENSE-APACHE) / [LICENSE-MIT](LICENSE-MIT)).
