# Stellaris Dashboard

The Stellaris Dashboard is a program that reads your Stellaris save files while you play the game and shows detailed information and statistics about your playthrough. 

The dashboard has two main components: 
1. A graph-based **graph dashboard** and a historical map of the galaxy.
2. A text-based **event ledger** listing the events that define your game's history.

The dashboard works with Ironman games and does not affect achievements: it only reads the save files. It runs on your computer and does not send any data.

# Installation

If you experience any problems, please [open an issue](https://github.com/eliasdoehne/stellaris-dashboard/issues) on GitHub.

## Dashboard Application

1. Download the latest release of the dashboard from the [releases page](https://github.com/eliasdoehne/stellaris-dashboard/releases) for your OS.
2. Extract the zip archive to a location of your choice.
3. Run the `dashboard` application (`dashboard.exe` on Windows).
4. Open [http://localhost:28053](http://localhost:28053) in your web browser, for example on a second monitor. The `Open in browser on start` setting does this at every start. What the dashboard does (imported saves, errors and its log) is shown on its **Activity** page, see [Activity page](#activity-page).

The dashboard does not check for updates. To hear about new versions, watch the releases of this repository on GitHub (*Watch > Custom > Releases*).

The mod in the Steam Workshop that opened the dashboard inside the game is no longer maintained.

The packaged app tracks new saves as they appear while it runs. To import the saves
a game already has, open the **Import Saves** page, select the game and start the
import. It runs in the background, shows its progress and errors, can be cancelled,
and skips saves that are already imported. New saves of the same game written
during the import are imported after the others. The "Skip saves" setting applies
to the import as well. From a source checkout, the same
import is available as `uv run stellarisdashboardcli parse-saves`.

### Building from source (developer setup)

Most users should just download a prebuilt release from the [releases page](https://github.com/eliasdoehne/stellaris-dashboard/releases) — those are produced automatically by the GitHub Actions pipeline (`.github/workflows/build.yml`). The steps below are only for developing or building the dashboard yourself.

**Prerequisites** (blank machine → working checkout):
- [git](https://git-scm.com/) — the test save files live in a submodule, so clone with `git clone --recurse-submodules <url>` (or run `git submodule update --init` in an existing checkout).
- [uv](https://docs.astral.sh/uv/) — manages the virtual environment and dependencies, and fetches the right Python version automatically (you do not need to install Python separately).
- A [Rust toolchain](https://rustup.rs/) — needed to compile the `rust_parser` save-file parser.

**Setup:**
- `uv sync` — creates the virtual environment, installs all dependencies, and builds the Rust parser (via maturin).
- `uv run stellarisdashboardcli parse-saves` — read any existing save files into the database.
- `uv run stellarisdashboard` — start the dashboard.
- `uv run pytest` — run the test suite.

# Other information

## Settings

Most settings can be changed on the dashboard's **Settings** page (`localhost:28053/settings/`). Each setting has a short description; settings that differ from their default are marked *Modified* and have a *Reset* button, and *Reset all to defaults* at the bottom of the page resets every setting of the page (the settings that are only in `config.yml` are kept). Changes apply when you select *Save settings*. Settings marked *Needs restart* only apply after restarting the dashboard: after changing one, the settings page shows a reminder until you restart. While you type a game folder, the page checks whether it contains the expected files. If a value is invalid (for example a folder that does not exist, or a number out of range), the settings page shows the error at that setting and keeps the previous value. The server and logging settings (host, port, log level, writing the log to a file) and some import settings are in the *Advanced* parts of the page. `Open in browser on start` opens the dashboard in your browser when the app starts.

The settings are saved to `config.yml` in the folder the dashboard is started from, or to the file named by the `STELLARIS_DASHBOARD_CONFIG` environment variable. The file is created when you first apply settings, and it only lists the settings that differ from their default, so that improved defaults in new versions also reach you. Settings files written by older versions, which list every setting, still work.

A few settings can only be changed by editing `config.yml` (create it if it does not exist, and restart the dashboard afterwards):

- `tab_layout`: the graphs on each tab of the graph pages, see [configure_layout.md](configure_layout.md).
- `market_resources` and `market_fee`: see [Market Price Graphs](#market-price-graphs).
- `base_output_path`: the folder for the databases, failed saves and exports (default: `output` in the folder the dashboard is started from).

An invalid value in `config.yml` is reported in the dashboard output and at the top of the settings page, and the default is used instead. The dashboard rewrites `config.yml` when you apply settings on the settings page, keeping the values of these settings but not comments. The settings `polling_interval`, `include_id_in_names`, `plot_width` and `save_name_filter` were removed (use `Skip saves` instead of the save file name filter); they are ignored if your `config.yml` still contains them.

## Save File Location

If the dashboard is not showing any data, first make sure that you play the game until at least one autosave is triggered while the dashboard is running in the background. If the dashboard does not react to the new save file, the most likely explanation is that it cannot find it. 

Check that the save file location is correctly configured in the dashboard settings page, when you go to that path you should see one folder for each of your Stellaris games. By default, the dashboard assumes the values described [in the Stellaris wiki](https://stellaris.paradoxwikis.com/Save-game_editing#Location_.28Steam_Version.29). If you have enabled Steam cloud sync for your save files, you may need to change this location.

## Activity page

The **Activity** page (`localhost:28053/activity/`, in the sidebar, or the `A` key) shows what the dashboard does, so you never need its terminal window. For the whole dashboard, it shows

- whether it is watching the save files folder, and the save it is importing right now (also from the **Import Saves** page);
- saves that could not be imported, with the error, until they are imported;
- the total size of the [save backups](#save-backups), how it grows in the course of each game, and the free space on their disk, if there are any backups. In a browser on the same computer, a button opens their folder;
- where the files of the dashboard and the game are, and how long it took to prepare the graphs, galaxy map, event ledger and search of the pages you opened;
- at the bottom, the log since the dashboard started, which updates as messages are logged. Download it as a text file to attach it to a bug report. Set the log level to `DEBUG` in the settings for more detail, such as the timing of every step.

Opened from a game, **Activity** stays inside the game's sidebar and shows that game by default, with an *All games* toggle that keeps your current game selected. For a game, it also shows charts of its imported saves. Point at a save in one chart to read its values in all of them (or use the arrow keys after selecting the charts):

- the last 20 imports, with the time it took to read each save file and to update the database;
- a histogram of the import times of all saves, which shows how fast imports are overall;
- save file size, import time and database size over the in-game date. With many saves, these show the median, and the range that most saves are in.

The small chip at the top right of every page shows the latest save date and import status dot (green: up to date, amber: importing, red: last import failed, hollow: not watching) and links straight to Activity. Failed imports for the open game also show a toast.

The imports of a game are kept in its database, so its charts and log also cover those of earlier sessions (up to the most recent 5,000). Everything else is kept in memory for the current run (up to the most recent 5,000 log messages). The terminal and `log.txt` show the same messages.

## Failed Saves and Backups

Stellaris deletes old autosaves, so a save that the dashboard cannot read is normally lost for good. When the `Keep copies of failed saves` setting is enabled (the default), the dashboard copies such saves to `failed_saves/<game>/` in the output folder, next to a `.json` record of the error. This covers saves that cannot be parsed and saves whose import fails. Nothing of such a save is stored in the database. When the folder grows beyond `Failed saves folder size limit (MB)` (default 1000), the oldest copies are deleted.

After updating the dashboard, import the kept copies again from the `Import Saves` page of the dashboard, which lists them with the reason for each failure and can reprocess all of them or those of one game. Data already stored for the same in-game date is replaced, copies that can now be imported are deleted, and the records of the others are updated. Plots pick up the new data without restarting the dashboard. From a source checkout, `uv run stellarisdashboardcli reprocess-failed-saves` (optionally with `--game-name`) does the same while the dashboard is closed.

### Save backups

Stellaris keeps only a few autosaves per game, so without copies the history of a game cannot be imported again. Turn on `Back up saves` on the **Import Saves** page or in the settings (it is off by default) to copy every new save to a backup folder while the dashboard runs, whether or not the save is imported. The save folder of the game is only read, never changed.

- `Saves to back up`: every save, or one save every 3 or 6 months, 1, 5 or 10 years of the game. The newest save is always kept as well. 100 years of monthly autosaves take about 5 GB, one save per year about 0.4 GB.
- `Backup folder`: `save_backups` in the output folder by default; it can be on another disk. There is a folder per game, like in the save folder. There is no size limit, but nothing is copied when the disk is almost full. You can use a folder that already contains copies of your saves. If a different save has the same name as a backup, for example after you loaded an older save, the backup is moved to the folder `<game>_replaced`, and the Activity page shows a warning.

The **Import Saves** page uses the backups together with the saves in the save folder. When you select a game there, you can also

- *rebuild its history*: import all its saves again into a new database, for example to use what a new version of the dashboard reads from them;
- delete a part of its backups to free space, after seeing how many and how large they are. The dashboard never deletes backups you did not confirm, except the newest save of a sampled backup, which a newer one replaces.

Details are in [docs/save-backups.md](docs/save-backups.md).

## Updating the Dashboard

A new version of the dashboard may store its data differently. It then does not show the games of the older version until their saves are imported again:

- Select a game on the **Import Saves** page to import the saves in the save folder and in the [save backups](#save-backups).
- If you just continue to play a game, the dashboard does this by itself when it finds the next save.

Only saves that still exist can be imported, so turn on the save backups before you update. The old database is kept as `<game>.db.outdated1` in the `db` folder; you can delete it.

## Language

Names from the game (empires, leaders, systems, technologies, ...) are shown in the language that is set in the game when the dashboard starts, using the game's own localisation files. The `Language` setting can pick a different one. The dashboard's own text (menus, settings, graph titles and the sentences of the event ledger) uses the same language. Translations of the dashboard's text are welcome: see [docs/translating.md](docs/translating.md).

## Visibility Settings

By default, the dashboard only shows what you can know in the game. What you see of another empire depends on your intel on it, per category and date: its economic power needs Low economy intel, for example, and its pops need High. Reports of your spies count while they are valid. The same intel decides which events of the empire the ledger has. An empire that you have not met is called "Unknown empire" where it takes part in something that you know of. What the game shows at no level of intel, such as the budget and research of another empire or its espionage against you, stays hidden. You can enable some settings to show more:
- `Show spoilers`: This will show countries you have never met, and all information about every country, essentially a cheat. It also lets you choose any empire as the **Perspective** of the graphs; otherwise, detailed graphs such as budgets are only shown for your own empire. In multiplayer, other player empires will not be revealed.
- `Show non-standard countries`: This will include "pseudo-countries" such as enclaves, marauders, pre-FTL civilizations, caravaneers and space fauna. For these special countries only territory, wars and diplomacy are tracked; routine events (leaders, policies, technologies, etc.) and detailed economy and population statistics are not stored. The ledger always shows galaxy-wide crises (the end-game crises, the Great Khan, the Voidworm Plague) and the systems they take, even when this setting is off.

## Galaxy Map

Move the slider to see the galaxy at any date of your game. Icons next to the name of a system stand for colonies, the level of its starbase (one to four arrows, from starport to citadel) and megastructures. Click a system to open a panel with its stars, planets, stations, starbase and colonies at that date. Of other empires, it only shows what your intel on them reveals.

## Espionage

- The ledger page of an empire has your dossier on it: your intel per category, the reports that are still valid, your spymaster, your assets, and how your intel and your infiltration developed.
- The **Intelligence** table of the Codex compares all empires that you know.
- The ledger has your operations with their chapters and their outcome, your spy networks, assets and reports. The saves do not contain the outcome of an operation; the dashboard infers it from the infiltration that a success costs. If saves are missing in between, it can be unknown.
- The **Intelligence** tab of the graphs shows your intel on and infiltration of every empire.

## Timelapse Export

Use the controls on the **Galaxy Map** page to save a video of the galaxy map in your game. The video shows the area controlled by each country on the given date. An example can be found here: https://www.youtube.com/watch?v=OoiRCEWs00I

Your browser makes the video from the map as you see it on the page: zoom in to show only a part of the galaxy, and make the window larger for a larger video. Keep the tab open until it is done. Some browsers can only record the map while it plays, which takes as long as the video and needs the tab to stay visible; the page tells you if that is the case. The video is then saved in your downloads folder, usually as a `.webm` file. Tools like [FFmpeg](https://ffmpeg.org/) convert it to other formats, for example `ffmpeg -i timelapse.webm timelapse.mp4`.

- Start date: The in-game date where the video starts.
- End date: This will be where the video ends. It is always included as the last frame.
- Step size (days): How many in-game days pass between two frames.
- Frame time (ms): How long each frame is shown.

## Market Price Graphs

The dashboard includes graphs of market prices for each resource in the game. To get the correct values, you will need to manually configure some things in the file `config.yml` (see [Settings](#settings)), as these settings are not available in the built-in settings page. If the file does not exist yet, create it, or apply settings once on the settings page.

`config.yml` only lists settings that differ from their default, so add the whole `market_fee` or `market_resources` section as shown below. These configurations are applied only when preparing the graph, so you can adjust them at any time in the configuration without reprocessing any data. To return to the default, remove the section.

### Market fees

Currently, there is no easy way to get the market fee information from the save files. To still get the correct numbers in the graph, you can add the fee manually in the configuration by creating additional entries in the `market_fee` section. By default, a constant fee of 30% is assumed.

For example, to configure a game where the market_fee changed to 20% in 2240 and 5% in 2300, you could add this market_fee section:
```
market_fee:
- {date: 2200.01.01, fee: 0.3}
- {date: 2240.01.01, fee: 0.2}
- {date: 2300.01.01, fee: 0.05}
```

### Resources

The default resource configuration should be correct for the current vanilla Stellaris game.

When using mods that change resources in the game (or if Stellaris is updated in the future), you might need to manually adjust the resource configuration in `config.yml` to have the data collected for the additional resources.
  
These values must be configured in the correct order, for vanilla Stellaris, this is the same order in which they are defined in the game file `common/strategic_resources/00_strategic_resources.txt`. Each resource has a `name` and the `base_price` of one unit on the market; use `null` for resources that cannot be traded (they must still be listed, because the order matters). This is the default configuration, which you can copy into `config.yml` and extend:
```yaml
market_resources:
- {name: energy, base_price: 1}
- {name: minerals, base_price: 1}
- {name: food, base_price: 1}
- {name: physics_research, base_price: null}
- {name: society_research, base_price: null}
- {name: engineering_research, base_price: null}
- {name: influence, base_price: null}
- {name: unity, base_price: null}
- {name: trade, base_price: null}
- {name: consumer_goods, base_price: 2}
- {name: alloys, base_price: 4}
- {name: volatile_motes, base_price: 10}
- {name: exotic_gases, base_price: 10}
- {name: rare_crystals, base_price: 10}
- {name: sr_living_metal, base_price: 20}
- {name: sr_zro, base_price: 20}
- {name: sr_dark_matter, base_price: 20}
- {name: nanites, base_price: null}
- {name: minor_artifacts, base_price: null}
- {name: astral_threads, base_price: null}
- {name: biomass, base_price: null}
- {name: menace, base_price: null}
- {name: advanced_logic, base_price: null}
- {name: feral_insight, base_price: null}
```

### Names and Localizations

Since Stellaris 3.4, the game no longer stores names (of countries, systems, ships, ...) in the save files as they appear in-game, but instead uses a templating system where names are stored in a more abstract representation. To make names show up in the same way as they do in-game, the dashboard program will try to load the information required from your game files. 

If this system is not configured correctly, you will see some long and cryptic names like 
```
{"key": "format.gen_olig.1", "variables": [
{"key": "generic_oli_desc", "value": {"key": "Sovereign"}}, 
{"key": "generic_states", "value": {"key": "Realms"}}, 
{"key": "This.GetSpeciesName", "value": {"key": "SPEC_Klenn"}}]}
```
when using the dashboard.

If you installed Stellaris in the default location at (`C:/Program Files (x86)/Steam/steamapps/common/Stellaris/` on windows), there is a good chance that everything will work without any additional actions. If your game (or Steam library) is not in the default location, you will need to change the "Stellaris install folder" setting and restart the dashboard.

The dashboard uses the language that is set in the game, or English if it cannot find it. After changing the language in the game, restart the dashboard. The "Language" setting overrides it: it offers the languages of the game; a language added by a mod can be set in `config.yml` with its language code (like `stellaris_language: l_mylanguage`).

If you use mods that add new names, the dashboard *should* automatically find the required files. Note that if you change your mod list, any new modded names will not be loaded until you restart the dashboard. If modded names are not working at all, you might need to change your "Stellaris user data folder" setting and restart the dashboard. This should be the folder containing the `dlc_load.json` file as well as the `mod/` folder.

## How to improve performance

If you find that the dashboard is too slow to browse, you can try some of these things:

- The dashboard graphs can be rearranged into tabs with some manual editing of the configuration file. [See instructions here.](configure_layout.md) This means you can improve the performance by removing some of the graphs that you may not care about. 
- Increase the autosave interval to generate less data and/or increase the "Skip saves" parameter in the dashboard settings. Both of these mean that less data is generated that has to be handled by the dashboard.
- Decrease the `Initial graph resolution` setting. This loads less data into memory when the dashboard starts up and makes the graphs more responsive. Any newly generated data is still fully loaded.
- Saves are imported in a separate process. New saves use one CPU core for a fraction of a second each. Importing many saves at once uses up to `CPU cores for bulk imports` (the `threads` setting, 4 by default); reduce it if that slows down your game or needs too much memory.

## Game Modes

### Multiplayer

Support for Multiplayer is **experimental**. The dashboard will avoid showing information about other player controlled empires, even if the "Show all empires" checkbox is ticked in the settings. To use the dashboard in multiplayer, you must first configure your multiplayer username in the dashboard settings menu. You can disable this behavior, uncheck the "Hide other players" setting.

### Observer Mode

Pure Observer Mode games (saved without a player empire) automatically show information for all empires, galaxy borders, and ledger events without changing global settings. On the Graphs page, select an empire in the **Perspective** dropdown to populate single-empire tabs (such as Budget, Pops, and Market).

If you start a game as a regular empire, generate a save, and then switch to observer mode, the database keeps that player empire record and still applies normal visibility filtering; enable the `Show spoilers` setting in that case. The reverse is not detected: a game whose first imported save is in observer mode stays fully visible even if you take over an empire later.

## Why a separate program?
The dashboard is quite complex and to my knowledge, making a mod with these features by editing the game files would be impossible, or at least much more difficult. This is why you have to run the external program to use the dashboard.

## Mod compatibility

The dashboard may or may not work with other mods, it is developed with the vanilla game in mind. If you experience a problem with a modded game, you can still let me know: If the mod is quite popular and the problem is easily fixed, I will take a look.

---

The Python code is released under the MIT license:

MIT License

Copyright (c) 2018 Elias Doehne

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.


---

Stellaris Copyright © 2018 Paradox Interactive AB. www.paradoxplaza.com
