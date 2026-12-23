# Changelog

What's new in each version of Tetherworks (called Slipway before 0.7.0). The app shows these under Help › What's new, and each GitHub
release uses its version's section. Newest first; one `## <version>` heading per release.

## 0.9.4
- Hide anything on the hub: right-click a tool, character, link or "+ Add" button and choose Hide. Hidden items wait in a Hidden items tray at the bottom of the window: open it and drag one back onto any free cells, or place it from the new Hub menu at the top. Hiding only affects the hub: other tools can still open a hidden tool, and hidden characters still sync.
- Every hub item now has an Edit… window (right-click it) with its size and Hide from hub. Links keep their title, address and icon colour there too.
- Dragging something to the top or bottom edge of the hub now scrolls it.
- With the layout locked you can still hide things, but not place or resize them. Reset hub layout also brings back everything that's hidden.
- Preferences › Always open the hub on start: start on the hub instead of the tool you used last.
- Add character and Add link have an icon each, so you can tell them apart at 1×1.
- Links can have a picture of your own: Choose image… in Add link or a link's Edit… window takes a PNG, JPG, ICO or BMP, for sites whose own icon is tiny or missing. It works with the Solus Gold tick, and Use the site's icon switches back.
- Characters now show their EVE portraits, on the hub and in Planetary Interaction, where each character's colour is a ring around theirs. Even the smallest hub tile has the name under it.
- Hub character tiles show more: 2×1 has the skill in training with its time left, 3×1 adds net worth and wallet, and 2×2 has training, net worth and total SP. "Not training" shows when a skill queue is empty or paused. Net worth is an estimate, your wallet plus your assets at EVE's average prices; blueprints, market orders and contracts aren't counted. Characters need to log in again once (the hub marks them) so Tetherworks can read their skill queue, wallet and assets.
- Fixed the section options button on the hub showing as a broken character.
- The donation line on the hub has a × to hide it for good. It's now in Help › About as well.

## 0.9.3
- The hub is now a grid you arrange. Every tool tile, character and link sits on cells and stays where you drop it, so a big screen can show everything at once, laid out your way. Drag anything to move it, and drop it on another item to swap the two. Drag an item's bottom-right corner to resize it, or right-click it to pick a size: tools from 1×1 up to 4×2 and 3×3, characters and links from 1×1 to 3×1 (characters 2×2 too). At 1×1 a tile is just its icon, with its name on hover.
- Hub sections: Tools, EVE Characters and Links are now sections you can rename, reorder, add and remove, and anything can go in any section. Right-click a section's name (or click its ⋯) to set how many rows it has, or leave it on Auto, which fits what's in it. New characters and links appear beside their "+ Add" button.
- Hub columns (in a section's menu, or Preferences): Auto stretches as many columns as fit across the window; Fit uses just enough for what you've placed; or pick a number. Fit and a set number keep tiles their natural width and centre the grid, so a compact layout sits in the middle of a big screen. While you drag, a spare row (and with Fit, a spare column) appears to drop into.
- Hub tiles make more of their space: tall tiles get a bigger dial, and one-wide tiles show their tool's headline. The Industry Planner shows your next manufacturing job to finish, with time left, and the Fleet Planner shows your best m³/h from a fleet your own characters can fully fly (hypothetical pilots don't count). Both also lead the stat lines on bigger tiles.
- Lock layout (in a section's menu, or Preferences) stops the hub moving while you click around, and Preferences › Reset hub layout puts everything back.

## 0.9.2
- Fleet Planner is out of Beta.
- Fleet Planner: its cards now follow the card style setting like the rest of Tetherworks, and Clear a site's cards line up: the three top cards are the same height, every card shares one right edge, and scroll bars no longer cover the figures.
- Fleet Planner, Clear a site: a fleet that can't mine anything in the scan now shows ∞ (the end of time itself) instead of "<1s", and a time too long to be real (usually a mistyped scan) just says "A while". The fleet's rate moves under the fleet picker, one line each for ore, ice and gas (mined in gold + lost to residue in terracotta), replacing the line under the time; the ore table keeps the time.
- Fleet Planner: implants. Your characters now mine with the implants in their active clone (Michi's, Highwall, Yeti, mindlinks and the rest), shown on each ship's card (mining ones in gold) and as a step in its working. Hypothetical pilots can have mining implants too, set per slot in their editor. Characters need to log in again once (the hub marks them) so Tetherworks can read implants. Implants in a pasted fit are kept but not used: they come from the pilot.
- Fleet Planner: hypothetical pilots you name and keep, like "T1 Retriever" or "Max Hulk". Add one under Hypothetical pilots and set each skill with five squares, starting from all V, all 0 or a copy of one of your characters; the list shows only the skills that matter to your fits. Right-click a pilot to rename, edit, duplicate or delete it, or double-click its name to rename it. The All V pilot is now one of these, so you can rename or change it too.
- Fleet Planner: pilots who lack the skills for their ship, a module, a rig, a drone, a crystal or a burst charge are now flagged. Their card in the Pilots list and their ship on the board get a terracotta "!", and the card says how many items they can't use. Hover the card for the missing skills, shown EVE's way with five squares, and click the ship for the same list on its card, where hovering a skill shows what needs it. These ships still count in the fleet's numbers, as if trained. Update game data once after updating, so Tetherworks knows the skill level each item needs.

## 0.9.1
- Two new tools are on the way, shown on the hub as Coming soon: NPC Market, a browser for everything NPCs sell across every region, and Hoarder's Vault, for your ore stockpile, what its minerals are worth and how many ships your blueprints can build from it.

## 0.9.0
- Fleet Planner is here, in Beta: plan a mining fleet and see what it brings in, worked out from EVE's own game data. Update game data once after updating, so Tetherworks can read ships, modules and their mining bonuses.
- Fits: paste a fit from EVE's fitting window (or any EFT fit) and it's read line by line, with anything it doesn't recognise listed. Or build one in the app: pick a hull and fill its slots. Each fit gets a role on the fleet board, Booster, Miner, Hauler or Guard, worked out from what it carries, and you can change it. Gold tags show which modules count, and you're told when more bursts or gas scoops are fitted than the hull can run.
- Fleet board: drag your characters, or as many all-V pilots as you like, into space and give each a fit. Ships snap to a grid; drag empty space to move around, and arrows on the edge point to ships off screen. Click a ship for its card: its output, which crystal it runs (Tech I or II, Type A, B or C), which burst charges it runs, its industrial core, and the holds a hauler fills. Working › shows how each figure is made, from base through hull, crystal, skills, fit and boosts, and you can type over any of them.
- The fleet's totals: what it mines per hour (units per hour for ice), critical success chance and bonus, residue and how much it wastes, the boosts in use, and how long each hauler takes to fill, with compression if a compressor in the fleet covers the ore and its industrial core is on.
- Clear a site: paste your survey scanner results and pick a fleet to see how long it takes to clear, ore by ore and rock by rock (nearest first), with residue emptying rocks faster. It also shows the site's total units, m³ and scanner value, and how many hauler loads it is, compressed or not, counting boosters' fleet hangars and ore holds.
- Crystals and burst charges are assumed to be stocked, so pasted fits don't need anything in cargo: pick the crystal and charges per ship on the fleet board.
- Tools can now come out as Beta: open to everyone while they're smoothed out, with a BETA chip on the hub tile and a Beta pill by the tool's name. Tools still in development show as Coming soon instead of Under construction.

## 0.8.0
- Planetary Interaction is here. Plan PI chains for any product, see every character's colonies in one place, find systems with the planets you need, and link it all to your Industry Planner plans. Update game data once after updating, so Tetherworks can read EVE's PI buildings and map.
- Plans: pick a product and a rate per hour to see the whole chain, from raw materials up, with how many facilities each step needs. Plans are kept per character, and Totals adds up what all of them need.
- Skill check: can a character hold the plan? Each planet's buildings are checked against the command center their skills allow, keeping room for links. Planets are split until each one fits, and the planet count covers all of a character's plans together, sharing a factory planet, or a planet extracting the same raw material, where they fit. Building figures and which planets have which raw materials come straight from EVE's data.
- Live plans: a stage card turns a faint cog while that character's colonies have a factory making it, and ripples while an extractor is pulling its raw material, with "2 of 2 running" or the time left on the card. A stage that's set up but idle, or whose extractor has finished, gets a terracotta outline. If you've built more factories than the plan needs, the card shows what they really make at full speed, like "6 running · ~30/h". Hover a card to see which colony is doing what.
- Colonies tab: every character's PI colonies from EVE in one place. Each planet leads with how many of its facilities are active, shown as a row of lamps, then what it's making, how long each extractor has left and how full its storage is. "Needs attention" shows only colonies with idle factories, finished extractors or full storage, and clicking a colony lists every facility. EVE only updates factories and storage when you open the colony in game, so each card says when you last did; extractor times count down live.
- Locations tab: search any system, k-space or wormhole (filter by high, low or null security, or W-space; wormholes show their class, like C3), to see its planets in orbit order with the raw materials each can have. Pick one of your plans to light up the planets and raws it needs, with a line saying whether the system has them all or which are missing. Your colony systems and any system you pin sit under the search.
- One colour for "needs attention" across Planetary Interaction: idle factories, finished extractors, full storage and missing raw materials all use the same terracotta as a lapsed login.
- Industry Planner and Planetary Interaction work together. PI items in a plan have a faint gold edge on the tree: click one to choose Buy or Build. Building moves it out of the Shopping list (and out of Copy list) into a Planetary Interaction section, and Buy moves it back. Each shows roughly how much your colonies make a day, and a green "Producing now" when one of your PI plans for it is running. PI Planner › opens Planetary Interaction with the product ready to plan, sized to make what you need in about a week, with a button back to your industry plan.
- Industry Planner: every input you could build now looks the same, with a solid edge and a +. The edge is gold if you own the blueprint and blue if the tree is simulating it, and the Shopping list drops its tags.
- The hub now flags characters that need logging in again. A lapsed login shows a pulsing "!" and "Log in again"; a character that logged in before Tetherworks asked for newer permissions shows a gold "!" and "Outdated scope". The EVE CHARACTERS heading counts how many need it, and clicking a flagged character starts the login.
- Hover any character for details: when it last synced, or exactly which permissions are missing and which tool needs each one.
- Character chips are now all the same size, like the link buttons; long names fade at the edge and scroll on hover.

## 0.7.2
- Safer game data updates: if a new download looks incomplete (far fewer blueprints or recipes than you have now, which happens when CCP changes the data format), your existing game data is kept and Tetherworks tells you why.
- Your plans, settings, EVE logins and collection can't be lost to a damaged file any more: a file that can't be read is copied aside in your data folder (as name.corrupt-date-time.json) and you're told which ones, instead of it being silently replaced.
- No more endless spinners: logging in, syncing, checking for updates and downloading now give up after a sensible wait and tell you plainly, instead of hanging when a server doesn't answer.
- Syncing plays nicely with EVE's API limits: short waits are handled for you, a brief ESI hiccup is retried once, and if EVE asks Tetherworks to slow down the sync stops and tells you when to try again.
- Character skills: Tetherworks now reads each character's skills when it syncs, ready for tools that need them (starting with Planetary Interaction). It asks for two more permissions at the EVE login, skills and Planetary Interaction, so log your characters in again once.
- Planetary Interaction is on its way: its hub tile now shows as Under construction while it's being built. Updating game data also reads EVE's PI schematics and planet types, ready for it.

## 0.7.1
- The app file now renames itself from Slipway.exe to Tetherworks.exe the first time it starts. A one-off note on the hub reminds you to re-pin it or remake any shortcut.

## 0.7.0
- Slipway is now Tetherworks. Same app and tools, new name. Your blueprints, plans, characters and settings move over automatically on first run.
- New downloads are Tetherworks.exe. If you update from inside the app, it keeps working as before and switches to the new file name at a later update, so you may need to update any shortcuts then.

## 0.6.6
- Fixed: hub links now open in your browser. Clicking one did nothing before.

## 0.6.5
- Industry Planner: new My blueprints tab lists every blueprint you own, originals and copies, with ME/TE, runs left and any job running on it. Filter by originals or copies, character or busy blueprints, and sort by name, research or runs.
- Search My blueprints by name or by group: try "ships", "mining", "frigate", or several words like "mining frigate".
- Start a plan straight from any blueprint in My blueprints, with that exact original or copy already chosen. "In N plans" jumps to the plans that use it.
- Hub link icons now show in Solus Gold, so every site's icon is easy to see. Untick the option in a link's Edit dialog to show the site's real colours.

## 0.6.4
- Copy list: one click copies the Industry Planner's shopping list, ready to paste into EVE's multibuy, Janice and similar tools.
- New Links section on the hub: buttons for websites you use, opening in your browser. Janice is there to start with; add your own with a title and link, right-click to edit or remove, and drag to reorder. Each button shows the site's icon when it has one.
- Closing Slipway on the hub now opens the hub next time.
- Tools still being built can now show on the hub as "Under construction" until they're ready.

## 0.6.3
- Choose which blueprint each stage is built with. The stage pop-up lists every original and copy you own, with who holds it and its ME/TE, and locks ME/TE to the one you pick. Pick Sim to try any ME/TE yourself, with a Max button for ME 10 / TE 20.
- A copy without enough runs left for the stage is flagged in red, and its card's BPC badge gets a "!".
- Stages built without a blueprint you own (simulated, or a reaction formula you don't have) are marked Sim and have a pale blue edge.
- Stage cards show when one of your blueprints is busy in EVE: the same turning cog, rings or chevrons as in Blueprint Collection, a gold sweep, and a line saying what's running and how long is left.
- Extend a plan upwards: the + box after the final product lists what it's used in. Pick one to make it the new final product, with your chain built underneath and enough made to use up what you were making.
- Make this the final output: any stage can become the plan's final product, keeping just its own branch.
- Undo and Redo in the worktree (Ctrl+Z / Ctrl+Y), for every change to a plan.
- Compact cards use short activity names (Manu, Reac) so the blueprint tag always fits.
- A small note at the bottom of the hub: if you find Slipway helpful, ISK donations to Unanimus in game are appreciated.

## 0.6.2
- Start a plan straight from Blueprint Collection: select a blueprint and press Start a plan at the bottom of the inspector to open it in the Industry Planner.
- The inspector also lists every saved plan that uses the blueprint, either as the final product (Final) or as a built stage (Stage). Click one to open it. Hover a long plan name to see all of it.
- Arriving from Blueprint Collection, the planner's back button (or the mouse back button) takes you straight back to the same blueprint.
- Notes in the inspector are now collapsed by default, with a marker when a blueprint has some.

## 0.6.1
- The Industry Planner is here. Pick any blueprint, owned or not, and see its full build chain, with the final product on the right and inputs flowing in from the left.
- Click a gold-edged input to build it too, all the way down to raw materials. Set the quantity to make and every input down the chain updates.
- Click a stage to change its ME and TE, see its runs, leftovers and job time, or press As Input to buy it instead of building it.
- Two views: Detailed shows full cards with every figure, Compact fits big chains on screen. Merge duplicates shows each item once, with amounts added up across the plan.
- The shopping list adds up everything you need to buy, with the number of jobs and total job time.
- Plans are saved, and the New plan picker shows your favourite blueprints first. BPO and BPC badges show which blueprints you own, including copies synced from EVE.
- Help › What's new shows what changed in each version.

## 0.6.0
- New hub screen: Slipway is now a set of tools behind a home screen. Blueprint Collection is the first, with Industry Planner, Planetary Interaction and Fleet Planner coming later.
- The Blueprint Collection tile shows your progress dial, owned and fully researched counts, and running jobs.
- Your EVE characters are on the hub too, with their sync status. Click one that needs it to log in again, or add a new character.
- Slipway reopens the tool you used last. Get back to the hub with the Slipway button at the top left, Ctrl+H, File › Home, or the mouse back button.
- Each tool has its own menu after File, Characters and Help. Export, backup and restore now live under Blueprint Collection.

## 0.5.7
- Opening Slipway while it's already running now brings the open window to the front instead of starting a second copy.
- Blueprint cards show a faint animated motif in the corner while a job runs: a cog for manufacturing and reactions, counter-rotating rings for copying, and chevrons for research (clockwise for ME, anticlockwise for TE).

## 0.5.6
- Updates now tidy up the old version's file after restarting.
- Updating a copy still called EVE-BPO-Tracker.exe renames it to Slipway.exe. Re-pin it to the taskbar or Start menu once.

## 0.5.5
- New Preferences window (File › Preferences, Ctrl+,) with four card styles: Rounded, Chamfered, Clipped and Machined.
- Animations setting to turn off the gold sweep on cards with running jobs.
- Group cards sweep too while one of their blueprints is being researched.
- Clicking a group can now open it on its own page, with a Back button, or expand it in place.
- Hide unobtainable replaces the Tech II / Tech III filters: missing blueprints that normally only exist as copies are hidden, while ones you own always show.

## 0.5.0
- EVE BPO Tracker is now Slipway: Industry & Blueprint Suite.
- Your data moves to the Slipway folder automatically.
