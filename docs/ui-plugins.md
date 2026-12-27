---
title: Viewer plugins
parent: HOWTOs
nav_order: 4
---

# Viewer plugins: team-specific extensions of the annotation view

Team admins can add **viewer plugins** to their team: small JavaScript programs that run next to the image in the annotation view and
show task-specific things: the clinical data of the open slide, a curve over the frames of a movie, a 3D arrow for the motion in a
CLE sequence. They look like the rest of Exact, they have settings dialogs, and they run in a closed box.

This page is the concept (what users and admins see), the security model, and the guide for authors. The examples are in
[`examples/ui-plugins/`](https://github.com/DeepMicroscopy/Exact-Rust/tree/main/examples/ui-plugins).

Switched on by the site administrator with `EXACT_UI_PLUGINS=1` (off by default: nothing can be uploaded, listed or served).

## 1. Concept

### What people experience

| Who | What |
|---|---|
| **Team admin** | *Administration → Teams → (team) → Viewer plugins → Add or update a plugin…* and picks the two files of the plugin (`plugin.json` and its `.js`). The plugin is available for the team at once; *available* switches it off for everybody, *Team defaults* sets the defaults of its settings. A new upload with the same `key` is a new version. |
| **Team member** | Opens an image of the team's image sets. A puzzle-piece button in the top bar lists the plugins of the team. Switching one on shows once what it may do (*consent*), then a floating panel opens, like the image adjustments. The panel is remembered where it was put; the choice is the user's own. The ⚙ next to a plugin opens its settings. |
| **Someone else** | Sees nothing: plugins belong to the team of the image set. |

Design decisions for a good experience:

- **Nothing happens by surprise.** A plugin runs only after the user switched it on for themselves, having seen its permissions; a new
  version (new code, new permissions) asks again. Panels carry the word *plugin* in their title, so that nobody takes them for Exact.
- **Same look and feel.** The viewer hands its colours, radius and font to the plugin; the SDK brings buttons, cards, tables, key/value
  lists and so on that use them. A plugin written with the SDK looks native without a line of CSS.
- **No code for settings.** A plugin *declares* its settings in the manifest (boolean, number, select, colour, table, column of a
  table). The viewer builds the dialog, with the same widgets as everywhere, stores the values per user and merges them with the team
  defaults. Table and column fields are drop-downs filled from the image set's tables, so a plugin like the motion arrow is configured by
  choosing the table and its columns, not by editing code.
- **Plugins are not shown where they make no sense.** `"when": {"min_frames": 2}` hides a movie plugin on single images.
- **Data comes through the viewer.** A plugin never calls the server. It asks the viewer (`exact.tables.get("motion")`) and gets what
  the user may see anyway; the manifest says which kinds of data (`permissions`).

### Parts

```
 team admin ──upload──▶ server: exact_rust_ui_plugin (manifest, code, sha256)       one row per team and key
                                                                    │
 viewer (Exact page)                                                │  GET /plugin-frame/{id}?image=…   (CSP header, see 2.)
 ┌───────────────────────────────────────────────┐                  ▼
 │ PluginHost: button, consent, settings dialog  │   ┌───────────────────────────────────────────┐
 │ PluginFrame: the broker (checks every call)   │◀─▶│ <iframe sandbox="allow-scripts">          │
 └───────────────────────────────────────────────┘   │  SDK (global `exact`) + the plugin's code │
        postMessage, only these calls and events     │  no network, opaque origin                │
                                                     └───────────────────────────────────────────┘
```

- **Manifest** (`plugin.json`): `key`, `name`, `version`, `description`, `permissions`, `surfaces` (panels: `id`, `title`, `width`,
  `height`), `settings`, `when`.
- **Code**: one JavaScript file (bundle it with esbuild or Vite if you write TypeScript; at most 1 MiB).
- **Surfaces**: every surface is its own iframe (a plugin can have up to four: a panel with a curve and another with a table).
- **Settings**: three layers, each overriding the one before: the manifest's `default`, the team's defaults (team admin), the user's own values.

## 2. Security concept

The question is: what can a team admin, or anybody who gets hold of a team admin's account, do to the *other members* of the team and to
the server, with code that runs in their browsers? Team admins are not site administrators and the data of an image set can be sensitive
(patient images), so plugin code is treated as **untrusted**.

### Layers

1. **Closed box.** The iframe has `sandbox="allow-scripts"` without `allow-same-origin`: it has an *opaque origin*. It cannot read Exact's
   cookies, `localStorage`, DOM or JavaScript objects, cannot call Exact's API as the user (requests carry no cookie, and the CSP forbids
   them anyway), cannot navigate the page (`allow-top-navigation` is missing), open windows, submit forms or use plug-ins.
2. **No network, enforced by the server.** The page of a surface is served with
   `Content-Security-Policy: sandbox allow-scripts; default-src 'none'; script-src 'nonce-…'; connect-src 'none'; img-src data: blob:; frame-src 'none'; worker-src 'none'; form-action 'none'; base-uri 'none'; object-src 'none'`.
   A header cannot be loosened by the script in the page (a `<meta>` tag could be): no `fetch`, XHR, WebSocket, image beacon, font,
   stylesheet, nested frame or worker leaves the box. The `sandbox` directive repeats layer 1 in the header, in case a client ignores
   the attribute. The code is inlined into the page with a per-response nonce, so there is nothing to load from anywhere.
3. **A narrow, checked doorway.** The only way out is `postMessage` to the viewer, answered by a fixed list of calls
   (`tables.list`, `tables.get`, `viewer.seek`, `notify`, `settings.set`, `settings.open`). Each is checked against the manifest's
   `permissions`; messages from any window but the plugin's own iframe are ignored. Tables are read **only from the image set of the
   open image**, with the user's own rights (the viewer's request carries the user's session; the plugin never sees it). There is
   no generic "fetch this URL" call.
4. **Scoped to the team.** `GET /plugin-frame/{id}` checks that the caller may read the image, that the image belongs to a set of the
   plugin's team, and that the plugin is available. Managing plugins needs team admin (or site admin) and a signed-in session, not an
   access token.
5. **Consent and integrity.** Each user consents per *version*: the consent is bound to a SHA-256 over the code and the manifest, so a
   changed plugin runs only after the user agreed again. The fingerprint is shown in the dialog.
6. **Kill switches.** Off for the whole site (`EXACT_UI_PLUGINS` unset), off per team (*available*), off per user (the toolbar menu or
   the ✕ of the panel). Plugins can be removed with their settings.
7. **Validated input.** Manifests are normalised (unknown keys dropped, permissions from a fixed list, sizes limited); stored settings are
   cut to the declared keys and types (a plugin cannot store anything else through `settings.set`).

### What a malicious plugin still can do (residual risk)

| Risk | Assessment |
|---|---|
| **Deceive the user** inside its panel (a fake "please type your password" form) | Possible; it cannot see Exact's pages. Mitigations: *plugin* in the panel title, consent dialog, only team admins can upload. Teach users: Exact never asks for a password in a panel. |
| **Read the tables of the image set and show them** | By design (permission `tables.read`, shown at consent). It cannot send them anywhere. |
| **Burn CPU / freeze its own tab area** | An endless loop slows the browser; modern Chrome isolates sandboxed frames in a process of their own, and the user can close the panel; the admin can switch it off. No server impact. |
| **Side channels** (timing, covert channels to other plugins of the same page) | Without network, the only receiver would be another plugin of the same user; plugins do not see each other (separate frames, opaque origins). Not a practical channel. |
| **Browser bugs** (sandbox escapes) | Defence in depth is the best available; keep browsers updated. |
| **Stolen team-admin account** | The attacker can upload code, but only get the abilities above, and each member sees a consent dialog for a changed plugin. The plugin records who uploaded the current version. |

### Not in version 1 (deliberately), planned with the same model

- **Writing** annotations or tables (`annotations.write`, `tables.write`): needs its own permission, an extra confirmation text,
  attribution (*created by plugin X*) and rate limits.
- **Reading annotations** (`annotations.read`) and viewer events with pixel data.
- **An overlay surface** drawn over the image (`pointer-events: none`, receives the viewport), and toolbar actions.
- **Separate origin** (`EXACT_PLUGIN_ORIGIN`): serving frames from another host name as an additional layer; with the `sandbox` header
  the origin is opaque anyway.
- **Signed plugins** for sites that want an administrator to approve each version.

## 3. Writing a plugin

A plugin is a folder with `plugin.json` and `main.js`:

```json
{
  "key": "image-table",
  "name": "Image data from a table",
  "version": "1.0.0",
  "permissions": ["tables.read"],
  "surfaces": [{ "id": "card", "title": "Image data", "width": 340, "height": 240 }],
  "settings": [
    { "key": "table", "type": "table", "label": "Table" },
    { "key": "match", "type": "column", "table": "table", "label": "Column with the image name" },
    { "key": "hide_empty", "type": "boolean", "label": "Hide empty cells", "default": true }
  ]
}
```

```js
exact.connect().then(async () => {
  const t = await exact.tables.get(exact.settings.get("table"));
  const row = t.find(exact.settings.get("match"), exact.image.name);
  exact.ui.mount(exact.ui.card(t.name, exact.ui.keyValue(row ?? {})));
});
```

### The SDK (global `exact`, typed by `/plugin-sdk/v1.d.ts`)

| | |
|---|---|
| `await exact.connect()` | the context: `surface`, `image` (`id`, `name`, `width`, `height`, `frames`, `frame_rate`, `mpp`, `set`, `set_name`), `frame` (`index`, `frames`, `position`), `settings`, `permissions` |
| `exact.on("frame" \| "image" \| "settings" \| "theme", cb)` | events; returns a function that removes the handler |
| `exact.tables.list()` / `.get(nameOrId)` | needs `tables.read`; a table has `columns`, `rows` (objects by column name), `numbers(col)`, `values(col)`, `find(col, value)`, `has(col)` |
| `exact.settings.get(key)` / `.all()` / `.onChange(cb)` / `.set(key, value)` | the merged settings (default < team < user) |
| `exact.seek(frame)` | needs `viewer.control` |
| `exact.notify(text)`, `exact.openSettings()`, `exact.resize(height)` | |
| `exact.ui` | `el`, `mount`, `card`, `button`, `keyValue`, `stat`, `message`, `table`, `sparkline` |
| `exact.gfx.Scene3D` | a small 3D renderer on a canvas (lines, arrows, axes; drag to turn, wheel to zoom) |

Setting types: `boolean`, `number` (`min`, `max`, `step`), `string`, `select` (`options`), `color`, `table` (a table of the image set),
`column` (`table`: the key of the table setting it belongs to).

### Develop and upload

```sh
EXACT_URL=https://exact.example.org EXACT_USER=me EXACT_PASSWORD=… examples/ui-plugins/push.sh my-plugin <team-id>
```

(or choose the two files in the administration). A new upload with the same `key` replaces the plugin and asks the members again.
For TypeScript: `/// <reference path="plugin-sdk.d.ts" />` (download `/plugin-sdk/v1.d.ts`), bundle with `esbuild main.ts --bundle --outfile=main.js`.
An error in the plugin shows in the plugin menu; the browser console of the frame has the details.

### Examples

| Folder | What it shows |
|---|---|
| `image-table` | the row of a table that belongs to the open image (a column holds the image names): clinical data per slide |
| `frame-readout` | a column as a curve over the frames, the value of the frame in view, click to jump (`viewer.control`) |
| `cle-motion-arrow` | the guinea pig: a 3D arrow per frame of a CLE sequence from a table of motion data (columns for frame, x, y, z), with a trail of earlier frames, colouring by speed and orbit controls |

`frontend/e2e/uiplugins.mjs` runs all three in the viewer and also tries ten ways of getting out of the box (network, parent page,
storage, cookies, navigation, pop-ups, forms, image beacons); all have to fail.
