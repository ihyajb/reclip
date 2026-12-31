# Known games

Reclip includes [346 entries](../crates/core/src/games.rs) with 310 distinct display labels. Reclip keeps this list locally. It does not send your running processes or window titles to a game database.

If your old list contains exactly the 34 original entries, the upgrade expands it. A list that still matches the 279 entries of 0.4.0 or the 344 of 0.5.0 also gets the newer ones. An edited or empty list stays as you left it. **Settings → Known games → Add missing games** adds absent defaults, including any you previously removed, and keeps your custom entries.

Both `ReadyOrNot-Win64-Shipping.exe` and `ReadyOrNotSteam-Win64-Shipping.exe` now map to **Ready or Not**. If you already saved a Preview 7 or 8 list, use **Add missing games** to include the Steam variant or add its executable on its own. Older clips named after either file show **Ready or Not** in the gallery. The files keep their names.

## When a game is missing

1. Start the game and get past its launcher. In **Settings → Open windows**, find the window that shows gameplay.
2. Use **Record** for this session. Press **F8** after a few seconds and check the saved clip.
3. Use **+** to remember it. Reclip suggests the window title as the name for its clips, and you can change it before you add the game. You can also type the filename or choose **Browse** under **Known games**.

## Name a game

Many games run as something like `Postal4-Win64-Shipping.exe`. If a game isn't in the built-in list, click the pencil beside it under **Known games** to choose the name for its new clips. An empty name goes back to the filename. Clips you already saved keep theirs. Built-in games keep their names.

Reclip can't tell two games apart if both run as `Game.exe`, so both would get the same name. Add the second one with its window title, such as `Game.exe|Second Game*`, and name that entry.

## Names that change

Some games put a build number in the filename. FiveM runs as `FiveM_b3258_GTAProcess.exe` one month and with another number the next. In **Known games**, `*` stands for any text, including none. The built-in `FiveM_*GTAProcess.exe` covers every build and leaves out FiveM's launcher and helper programs. RedM works the same way with `RedM_*GTAProcess.exe`.

Add your own the same way, such as `Game_*.exe`. Keep the part that never changes as long as you can. A pattern needs at least three letters or digits besides the `*`, so `*.exe` can't record every program on your PC. Clips from your own patterns are named after the file that was running, unless you [name the game](#name-a-game).

Upgrading replaces a saved `FiveM_GTAProcess.exe` with the pattern. If you removed FiveM, it stays removed. RedM isn't added to a saved list on its own. **Add missing games** adds it.

Call of Duty adds a program for each release, such as `cod25-cod.exe`. The built-in `cod*-cod.exe`, `sp*-cod.exe` and `mp*-cod.exe` cover them.

## Programs that games share

Minecraft Java Edition runs in `javaw.exe`, like many other Java apps. An entry can name a window title after `|`, so `java*.exe|Minecraft*` only matches a Java window whose title starts with "Minecraft". Titles use `*` and ignore ASCII capitalization like filenames do.

| Game | Entries |
| --- | --- |
| Minecraft Java Edition, Lunar Client, Badlion | `java*.exe` with their titles |
| tModLoader | `dotnet.exe` with "Terraria" or "tModLoader" |
| Half-Life 2, Portal | `hl2.exe` with their titles |
| Wuthering Waves | `Client-Win64-Shipping.exe` with its title |
| ARK Survival Evolved | `ShooterGame.exe` with its title |

These clips use the game's name. For another game in one of these programs, **+** under **Open windows** adds the title too, so the others keep their names. A window title never becomes part of a filename unless you add it as the game's name. A recording continues if the title changes while you play. A modpack that starts with its own title needs an entry such as `javaw.exe|My Pack*`, or **Record**. Java's own desktop windows, such as the Minecraft server, don't match by title.

Mod loaders such as BepInEx and SMAPI can open a text console that belongs to the game's process. Automatic detection ignores consoles. You can still pick one with **Record**.

## How matching works

The recorder compares the entire filename, ignoring ASCII capitalization and folder location. Any window using the same executable name can match. Adding a shared runtime such as `javaw.exe` without a title makes unrelated Java apps eligible for automatic recording. Disable automatic detection or remove an entry in **Known games** if it captures the wrong window.

Different editions can share one label. For instance, the Steam versions of [Path of Exile](https://steamdb.info/app/238960/config/) and [Path of Exile 2](https://steamdb.info/app/2694490/config/) both list `PathOfExileSteam.exe`. Reclip uses the series name for that file. A game can also have several entries, as with the [two graphics modes of Civilization VI](https://steamdb.info/app/289070/config/).

## Maintaining the list

When suggesting a game, include its title, storefront and gameplay executable. Omit personal folder paths and window titles. Confirm the selection on a Windows PC when possible. Launch metadata and community lists can include wrappers, editors, test builds and anti-cheat helpers.

The catalog is a hand-selected list of filenames and short labels. [GameProcessesDB](https://github.com/nino-exe/GameProcessesDB) provided a community reference for checking names. We also checked Windows process metadata from [Discord’s detectable applications](https://discord.com/api/v10/applications/detectable), as illustrated by [Vencord’s detection project](https://github.com/Vencord/GameDetection), and launch settings from the [SteamCMD app info service](https://github.com/steamcmd/api). These are research references. Reclip bundles no third-party executable database or detection code and makes no requests to those services.

Examples of verifiable mappings include [Team Fortress 2](https://steamdb.info/app/440/config/) with `tf_win64.exe`, [ARC Raiders](https://steamdb.info/app/1808500/config/) with `PioneerGame.exe` and [iRacing](https://support.iracing.com/support/solutions/articles/31000178953-iracingsim64dx11-exe-application-error-0xc0000005-) with `iRacingSim64DX11.exe`. Metadata checks cannot establish that every storefront or graphics mode works on a physical PC.

Add entries to `DEFAULT_GAMES` in case-insensitive filename order. After a release, list new ones so that unedited lists get them, as `ADDED_IN_3` does. Use short labels suitable for MP4 filenames. Keep `PREVIEW_6` unchanged for migration. Run `cargo test --locked -p reclip-core games::` to check sorting, duplicate names, unsafe characters, some common shared processes and upgrades from older settings.
