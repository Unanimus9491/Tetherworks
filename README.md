# Tetherworks: Industry & Blueprint Suite

Industry and blueprint tools for EVE Online, starting with an AlecaFrame-style card grid for collecting
every Blueprint Original (BPO). Formerly *Slipway* and, before that, *EVE BPO Tracker*.
It's a single Windows `.exe` written in Rust, and it doesn't need anything else installed.

## Getting the exe
Download `Tetherworks.exe` from the latest [GitHub Release](https://github.com/Unanimus9491/Tetherworks/releases/latest).

GitHub Actions only builds when a version tag is pushed, or when you start it by hand:

- **Release:** push a version tag (`git tag v0.5.5`, then `git push origin v0.5.5`). The exe is built,
  tested and attached to a GitHub Release, where the in-app updater finds it.
- **Test build without releasing:** open the repo's **Actions** tab, pick **Build Windows exe** and click
  **Run workflow**. When it finishes, download the **Tetherworks** artifact (a zip containing `Tetherworks.exe`).

Pushing to `main` doesn't trigger a build, so test locally first (see below).

### Building it yourself
Install Rust from https://rustup.rs, then run `cargo build --release` in this folder.
The exe ends up at `target/release/tetherworks.exe`.

## First run
Click **Download**. The app fetches EVE's official Static Data Export (about 100 MB, one-off)
and keeps only the blueprint list. Repeat via *File › Download / update game data* after big patches.

## The hub
Tetherworks is a set of tools behind a home screen. The hub shows a tile per tool: **Blueprint Collection**
(with your owned / fully researched dial and running jobs), **Industry Planner** (your saved plans) and,
coming later, **Planetary Interaction** and **Fleet Planner**. Below the tiles are your EVE characters, which every tool
shares. Click a tile to open the tool.

Right-click anything on the hub to edit it (its size, and a link's details) or hide it. Hidden items wait in the
**Hidden items** tray at the bottom of the window: drag one back onto the hub, or use **Hub › Hidden items**.

Tetherworks reopens the tool you used last, unless you tick **Preferences › Always open the hub on start**. To get back to the hub, click **⌂ Tetherworks** at the top left,
press **Ctrl+H**, use **File › Home**, or press the mouse back button (inside an open group it leaves the
group first). Each tool has its own menu after *File*, *Characters* and *Help*, e.g. **Blueprint Collection ›
Export collection to CSV…**.

The hub's numbers for Blueprint Collection always use the same rules, whatever the tool's filters are set
to: market-listed blueprints only, unobtainable tiers only if you own them, ignored ones left out, all
categories and all characters.

## Using the Industry Planner
The planner needs recipes in the game data: if it says so, click **Download game data** once.

**Plan selection** lists your saved plans (click one to open it; Rename and Delete are on the right).
**+ New plan** opens a picker: your favourites (the ★ blueprints from Blueprint Collection) come first, and
typing searches every blueprint, owned or not, with BPO / BPC badges. The link at the bottom jumps to
Blueprint Collection to manage favourites.

The **worktree** reads like EVE's industry window: the final product is on the right and its inputs flow in
from the left. Each stage shows how many are needed, the runs (and output per run), anything left over, job
time, your blueprint (BPO, BPC with runs left, or none) and its ME / TE.
- **Build an input:** gold-edged tiles with a **+** can be made. Click one and its stage and inputs appear
  further left, down to raw materials. A small BPO / BPC tag means you own that blueprint.
- **Quantity to make** at the top recalculates every input down the chain.
- **Click a stage** for its pop-up: its figures, its ME and TE (they start at your best BPO or BPC, or 0, and
  apply to that item across the plan), and **As Input** to collapse the branch back into a bought item (a
  dashed tile; click it to build it again).
- **View**: **Detailed** shows full cards with every figure; **Compact** uses slim cards in tight columns, with
  bought inputs as a small strip on each card's left, so long chains fit on screen. Both are remembered.
- **Merge duplicates** shows each item once, with the amounts needed across the plan added up (and runs
  rounded once, so it can need less). It works in both views. Building or pressing As Input on a merged item
  applies everywhere it's used.
- **Drag** to pan, **scroll** to zoom, **Fit** to see everything; **Expand all** / **Collapse all**.
- The **shopping list** adds up everything to buy across the tree (items you could build but buy are marked
  **BUY**), with the number of jobs and the total job time.

Materials use EVE's formula, max(runs, ⌈base × runs × (1 − ME%)⌉), without structure or rig bonuses; job
times use blueprint TE only. A new plan is saved with **Save plan** (leaving without saving asks first);
after that, changes save automatically to `plans.json`.

## Using Blueprint Collection
Each card is one blueprint and has three slots:
- **BPO**: click to mark owned or missing. A badge shows quantity when you own more than one.
- **ME**: click for +1 (max 10). Shift-click for −1.
- **TE**: click for +2 (max 20). Shift-click for −2.

The card lights up in pale gold when owned and gets a Solus Gold border at ME 10 / TE 20.
Click ☆ to favourite. Right-click for more (copies, max research, ignore).
The side panel edits the selected card, including notes.
The grid opens sorted by group, showing **market-listed blueprints only** with **unobtainable tiers hidden**.
Most blueprints that aren't market listed can't be obtained as originals, and Tech II, Tech III, Storyline,
Faction, Officer and Deadspace blueprints normally only exist as copies (BPCs), apart from rare event or
legacy BPOs. Any of those you own are always shown. The owned totals follow these filters too. Untick
**Hide unobtainable** to see the rest (the tech filter appears when it's unticked).
Each group is a card with a progress dial: the outer ring is owned, the inner ring fully researched.
**Click group** sets what clicking a group card does. **Open** shows only that group's blueprints, with
a Back button (or Esc / the mouse back button) to return. **Expand** opens it in place under a header,
with **Expand all / Collapse all**; expanded groups are remembered between sessions.
**File › Preferences…** (Ctrl+,) sets the card style: Rounded, Chamfered (default), Clipped or Machined.
Ship groups follow the in-game ship tree (frigates → destroyers → cruisers → battlecruisers →
battleships → capitals → industrial). Other groups are alphabetical. The ship order is a
hand-made list in `crates/core/src/gamedata.rs` (`SHIP_TREE_ORDER`), because the game data doesn't include the tree layout.

Outside ships and reactions, groups are sections of the in-game market tree, so related item groups share
one header (e.g. light, heavy, auto-targeting and assault missiles all sit under **Missiles**). Each card
still shows its own item group. Very broad market sections (`SPLIT_SECTIONS` in `crates/core/src/gamedata.rs`: Turrets &
Launchers, Rigs, Components) are split one level deeper.

**Ignore** removes a blueprint from your completion count, for example BPC-only items
you don't count as part of the set.

## Syncing from EVE
**Characters › Log in with EVE** (or the button at the top right) opens EVE's official login page
in your browser. Pick a character and approve access. Tetherworks
only reads: blueprints, industry jobs, skills, implants, PI colonies, wallet and assets.
After that it fills in your collection automatically: on start-up, and whenever you click **Sync**.
Add more characters the same way and their blueprints are combined.

- With two or more characters, a picker next to **Sync** shows **All characters** or just the ones you
  tick, without logging anyone out. Cards, totals and group headers then count only those characters'
  originals. Hand-ticked blueprints only appear under All characters, and ownership edits are made there.
- **Industry jobs:** research, copying and manufacturing jobs show on their card. A soft light sweeps
  across the card while a job is running. The ME or TE slot shows e.g. **7→9** with a progress bar,
  and the card says how long is left, or "ready to deliver". The side panel lists each job, and the
  status filter has **Researching (ME/TE)** and **In industry (any job)** options. Blueprints away in a research or copy job stay owned.
  This needs the `esi-industry.read_character_jobs.v1` permission. Characters that logged in before it
  was added just need to log in again.
- Only **originals** count. Copies are ignored.
- If you own several originals of one blueprint, the card shows the total and the **best** ME/TE.
  The side panel lists every original with its character and ME/TE.
- EVE refreshes blueprint data about once an hour, so a sync can lag slightly behind the game.
- Sync wins for anything EVE reports. Blueprints a previous sync marked as owned are marked missing
  once they're gone. Anything you ticked by hand, plus favourites, notes and ignores, is left alone.
- If any character fails to sync, nothing is changed, so a hiccup can't wipe blueprints.

The login uses EVE's PKCE flow for desktop apps, so no secret is stored in the app.
Login tokens are kept in `accounts.json` in your data folder. Remove a character via the
Characters menu, or revoke access at any time from the third-party applications page of your EVE account.

## Updating
From 0.4.0 on, the app checks GitHub for a newer release each time it starts. When there is one,
a banner offers **Update and restart**: it downloads the new exe, swaps it in and reopens the app.
You can also use **Help › Check for updates…**. The previous exe is set aside as `….exe.old` and
deleted automatically once the new version has started, and nothing changes if the download fails.
A copy still named `Slipway.exe` or `EVE-BPO-Tracker.exe` renames itself to `Tetherworks.exe` when it starts
(from 0.7.1; an update installs under the new name too), so re-pin it if you had the old name pinned to the
taskbar or Start menu. It never overwrites a `Tetherworks.exe` that's already in the folder.

This needs the repo's releases to be public. Keep the exe in a folder you own, like Documents or
Desktop, rather than Program Files, so it's allowed to replace itself.

**Help › What's new** shows what changed in the version you're running, with earlier versions below.
The notes come from [`CHANGELOG.md`](CHANGELOG.md), which is built into the exe; each GitHub release
uses its version's section too, so the banner's **What's new** shows the same text. Every release
needs a `## <version>` section there (a test checks it).

## Your data
Saved automatically in `%APPDATA%\Tetherworks\`: `collection.json` (your progress), `bpos.json`
(blueprint list), `recipes.json` (what every blueprint uses and makes, for planning), `plans.json`
(your Industry Planner plans), `settings.json`
(the tool you used last, expanded groups, the Click group setting, the card style and the planner's view), `accounts.json`,
`sync_details.json`, `sync_copies.json` and `jobs.json` (EVE logins, synced originals and copies, and industry
jobs) and `icons\` (image cache from images.evetech.net). If you used the app before the rename, the old
`%APPDATA%\Slipway\` or `%APPDATA%\EVE BPO Tracker\` folder is moved here on first run, so existing progress carries over
(including from the earlier Python version).
Use *Blueprint Collection › Back up collection* occasionally. *Export collection to CSV* gives you a spreadsheet.

## Notes
- "Not on market" means the blueprint type has no market group in the SDE. That's usually faction,
  storyline, T2 or event items, many of which only exist as BPCs.
- Tech level, group and category come from the item the blueprint makes.
- The UI font is Inter, under the SIL Open Font License (`assets/fonts/OFL.txt`).

## Project layout
Tetherworks is a Cargo workspace. Each tool is its own crate and depends only on `tetherworks-core`, never on
another tool; the app at the root hosts them. `cargo build --release` still builds one `tetherworks.exe`,
and plain `cargo test` runs every crate's tests.

- `src/` (the app, package `tetherworks`): `main.rs`, and `shell/` for the window around the tools: menus,
  shared dialogs, EVE sync, updates, and `hub.rs`, the hub screen (tool tiles and characters)
- `crates/core/` (`tetherworks-core`): shared by every tool
  - `tool.rs`: the `Tool` interface a tool implements so the shell can host it
  - `gamedata.rs`: blueprint list builder (from the SDE), app constants, data folder
  - `esi.rs`: EVE login (SSO with PKCE) and blueprint sync
  - `shared.rs`: the state every tool sees (game data, characters, jobs, settings, updates)
  - `settings.rs`: `settings.json`, shared by the shell and the tools
  - `recipes.rs`: manufacturing and reaction recipes (`recipes.json`), built with the game data
  - `changelog.rs`: the built-in copy of `CHANGELOG.md` for Help › What's new
  - `icons.rs`: background image loading and disk cache
  - `updater.rs`: in-app updates from GitHub releases
  - `instance.rs`: keeps Tetherworks to one running copy
  - `theme.rs`, `widgets.rs`: Solus colours and fonts, card shapes, shared widgets
- `crates/collection/` (`tetherworks-collection`): Blueprint Collection (card grid, filters, detail panel),
  `store.rs` (your collection, CSV export) and `motifs.rs` (card animations)
- `crates/industry/` (`tetherworks-industry`): Industry Planner: `plan.rs` (plans, the worktree maths,
  shopping list), `canvas.rs` (the pannable worktree) and `lib.rs` (plan selection, dialogs)

The version is set once, under `[workspace.package]` in the root `Cargo.toml`.

## License
The code is released under the [MIT License](LICENSE). Copyright © 2026 Unanimus.

This licence covers this project's own code only. The bundled Inter font is under the SIL Open Font License
(`assets/fonts/OFL.txt`). Game data and images the app downloads from CCP (the SDE, ESI and
images.evetech.net) stay subject to CCP's own terms.

EVE Online and the EVE logo are trademarks of CCP hf. All EVE-related data and imagery is the intellectual
property of CCP hf. This project is not affiliated with or endorsed by CCP hf.
