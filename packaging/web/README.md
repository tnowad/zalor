# Web packaging

This directory is the home for the WebAssembly/web build packaging of zalor.

The web build itself lives in `apps/zalor-web` and is published to GitHub Pages from the
`gh-pages` branch; see [docs/web.md](../../docs/web.md) for what it is, how to build and run it
locally, and how deployment works.

`deploy.sh` does the publish: it builds the site locally with trunk and pushes the output to
`gh-pages` (no GitHub Actions).

```sh
packaging/web/deploy.sh
```
