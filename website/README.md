# Agent Pulse website

Standalone Astro static site for the MIT Agent Pulse plugin. The production target is [island-agent-pulse.pages.dev](https://island-agent-pulse.pages.dev/), Cloudflare Pages project `island-agent-pulse`. No private Island checkout is needed to build this website.

## Local development

Node 22.12 or newer is required. From this directory:

```sh
npm ci
npm run dev -- --ignore-lock
```

The server uses `http://127.0.0.1:4321`. To change its port, append `--port 4400`. Ctrl-C stops it. The `--ignore-lock` option keeps Astro 7 in the foreground for terminal automation.

## Build and verify

```sh
npm run build
npx playwright install chromium
npm test
```

The browser suite starts a preview server on port 4329. It checks 320, 375, 414, 768, 1280 and 1440px layouts, accessibility, keyboard navigation, command copying, no-JavaScript behavior, source links, notices, previews, and discovery metadata.

## Deploy to Cloudflare Pages

```sh
npx wrangler whoami
# Only for the initial project creation:
npx wrangler pages project create island-agent-pulse --production-branch main --force
npm run deploy
```

Wrangler is pinned in this project's dependencies. With this version, `--force` keeps the target on Pages and opts out of automatic delegation to Workers; it does not replace an existing project. `npm run deploy` builds and uploads `dist/` with branch `main`. Select the intended account with `CLOUDFLARE_ACCOUNT_ID` when necessary. For deployment from a dirty working tree, use `npm run build` followed by `npx wrangler pages deploy dist --branch main --force --commit-dirty=true`. Never store tokens in source control; `.env` and `.dev.vars*` are ignored. Production domains must be verified after upload, not just the deployment preview URL.

The optional `SITE_URL` environment variable changes canonical and social URLs. If moving production origins, also update the explicit homepage and preview URLs in `plugin.json`, the plugin manifest, and the reviewed Market snapshot.

## Market contract and assets

`plugin.json` supplies the page's feature copy and gallery, and is served at `/.well-known/island-plugin.json`. It follows [Island Plugin Website v1](https://github.com/Sullivansome/island-plugin-sdk/blob/main/docs/plugin-website.md). The HTML head advertises the descriptor with `rel="island-plugin"`. Publishing this site does not auto-publish a catalog or plugin binary.

Previews are unmodified copies of the plugin's `market/` renderer exports. They contain illustrative sessions, not captured user tasks. If the renderer changes, regenerate its exports, review them, and copy the selected images into `public/previews/`. The website does not simulate a live connection to visitors' agents. Provider asset provenance is retained in `public/notices/`; locally hosted fonts retain their SIL notices there too.

The source and plugin are MIT licensed. The Island app and CLI are separate proprietary software. Setup commands are displayed for the visitor to review and run; website development and deployment never install agent hooks.

## Initial production verification

On 2026-09-23, deployment `89d59066` was published to `island-agent-pulse.pages.dev`. The Astro build and 14 browser checks passed. The production homepage, exact discovery metadata, four previews, and license notices returned HTTP 200; Island's CLI also imported the live descriptor successfully. A production browser verified preview selection and setup navigation. These checks validate the site, not a new native plugin release. Deployment preceded the source commit; publishing a deployment does not push Git commits.


## Search and website analytics

Configured 2026-10-13. Keep `public/googlebf3bfddd00bb9fdc.html` for verified Google Search Console URL-prefix ownership, plus `public/robots.txt` and `public/sitemap.xml`. The sitemap is submitted; its Search Console fetch status still needs successful processing.

`src/components/GoogleAnalytics.astro` sends website page views to the existing Brighteng GA4 stream `G-ZXKPKDPRZW` only on the configured production hostname. It excludes query strings and fragments from page URLs and sends referrer origin only, with Google Signals and ad personalization disabled. Preview/local hosts do not collect. A real browser visit was received in GA4 Realtime. This measures the public website, not plugin usage or local agent/music data.
