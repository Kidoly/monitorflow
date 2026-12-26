# Static demo of the web interface

The web interface can be built as a read-only demo that needs no server: every API call is answered in the browser by made-up data, and every change is refused. It lives in this repository so the demo follows the interface as it changes.

## Building it

```
cd web
npm ci
npm run build:demo   # static files in web/out
```

`npm run build:demo` is the normal build with `NEXT_PUBLIC_MONITORFLOW_DEMO=1`. Three environment variables are read at build time:

| Variable | Effect |
| --- | --- |
| `NEXT_PUBLIC_MONITORFLOW_DEMO` | `1` builds the demo. `npm run build:demo` sets it. |
| `NEXT_PUBLIC_MONITORFLOW_SITE_URL` | Where the banner's "Website" link leads. Default `https://monitorflow.eu`. |
| `NEXT_PUBLIC_MONITORFLOW_BASE_PATH` | A path such as `/demo` to serve the demo under another site, as the website does at `/demo/`. Empty serves it at the root of its own address. Ignored outside a demo build: the product is always served at its root. |

To look at it, serve `web/out` with any static file server, for example `python3 -m http.server -d web/out 4173`.

## How it works

- `request` in `web/src/lib/api.ts` hands every call to `web/src/lib/demo/handler.ts` when the flag is on. Pages are not changed, so a new page works in the demo as soon as its reads are answered there.
- The data is in `web/src/lib/demo/`: about thirty servers on two sites with one relay, a few open incidents, the AI's chat on two of them (a command waiting for approval on db-02, ways forward to choose from on web-03), the audit log, an update campaign in its second batch, mirrors, notification channels, an on-call rotation, a dashboard and two network scans, one done and one running from the relay. Times are relative to when the page loads, and metric curves are worked out from the time (a daily cycle plus noise), so the demo never looks stale.
- Two servers, web-01 (Debian) and files-01 (Windows), allow remote terminals, files, processes and services: their Files tab browses made-up folders and reads a few text files, their Processes tab lists made-up processes whose processor use moves at each refresh, and their Services tab lists made-up services, one of them failed. files-01 also has a Registry tab with a few made-up keys and values. Downloads and every change, such as ending a process, restarting a service or setting a registry value, are refused like other writes.
- Addresses are in documentation ranges (192.0.2.0/24, 198.51.100.0/24, 203.0.113.0/24) and names under `example.com`.
- The visitor is signed in as `demo`, an administrator of everything. Sign-in, setup and password pages send to the fleet.
- Every POST, PUT, PATCH and DELETE fails with "This is a demo: changes are not saved.", shown like any other API error, in the reader's language. The few POSTs that only read (dashboard and display data, the AI's model list, a network scan's preview, a campaign's next window, what an acknowledge link acknowledges) are answered, and the person's preferences are kept for the tab so the theme and language can be switched. **Create install command** on Add servers answers with a made-up command, kept nowhere, so the page can be seen.
- A link the central server would answer itself (a PDF, CSV or backup to download, the API's document, Swagger UI) opens nothing: the banner says for a few seconds that there is no server behind it.
- A read the demo does not answer gets a 404, which pages show as an error. When a new endpoint is added, add its answer to `handler.ts`.
- Without the flag, the build inlines an empty value: the demo branch, its data and its banner are compiled away, and the normal build behaves as before.

## Where it is published

The website repository, `Kidoly/monitorflow-website`, checks out `web/` of this repository (`main` by default), runs `npm run build:demo` there with `NEXT_PUBLIC_MONITORFLOW_BASE_PATH=/demo` and `NEXT_PUBLIC_MONITORFLOW_SITE_URL` set to the site's address, and publishes `web/out` with the website, at `/demo/`.

## Screenshots in the README

The screenshots and the short animation in the README (`docs/images/screens/`) are taken from this demo, in English, in the light and the dark theme, at 1280 by 800 pixels with the banner hidden. The two pages with an incident are taken with the sidebar collapsed, which leaves room at that width for the AI's chat beside the incident, as on a larger screen. Retake them from the demo when a screen they show changes, so they never show real servers or addresses.

`web/scripts/readme-screens.ts` takes them all. It drives Chromium with `playwright-core`, which is not a dependency of the web interface: install it in a folder of its own, for example with `npm install --prefix ~/pw playwright-core`, and give that folder to the script. It also needs `ffmpeg` and `img2webp` (from the `webp` tools).

```
cd web
npm run build:demo
python3 -m http.server -d out 4173 --bind 127.0.0.1 &
node scripts/readme-screens.ts <folder with node_modules/playwright-core> http://127.0.0.1:4173
```

It writes `fleet`, `incident`, `ai-diagnosis`, `dashboard`, `campaign` and `uptime`, each as `<name>.png` and `<name>-dark.png` (256 colours), and the tour as `tour.webp` and `tour-dark.webp` (960 by 600 pixels, a cursor moving from the fleet to an incident, down to its chat with the AI, then to a dashboard). `--only=fleet,tour` takes only some of them, `--browser=<path>` names the Chromium to drive (default `/usr/bin/chromium`) and `--out=<folder>` writes elsewhere. Look at every image before committing it: the pages and the clicks are found by their English words, so a renamed button stops the script, and a moved one changes the picture.
