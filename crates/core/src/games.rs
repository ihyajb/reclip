//! Local Windows game catalog. For selection criteria and sources, see docs/games.md.
use std::collections::BTreeMap;

/// Process image filenames sorted by ASCII case-insensitive name. `*` stands
/// for any text. A running game can have several images depending on the store
/// or graphics API. Programs that many games or apps share also need a window
/// title, after `|`.
pub const DEFAULT_GAMES: &[(&str, &str)] = &[
    ("7DaysToDie.exe", "7 Days to Die"),
    ("AbioticFactor-Win64-Shipping.exe", "Abiotic Factor"),
    ("aces.exe", "War Thunder"),
    ("ACMirage.exe", "Assassin's Creed Mirage"),
    ("ACOdyssey.exe", "Assassin's Creed Odyssey"),
    ("ACOrigins.exe", "Assassin's Creed Origins"),
    ("ACShadows.exe", "Assassin's Creed Shadows"),
    ("ACValhalla.exe", "Assassin's Creed Valhalla"),
    ("Albion-Online.exe", "Albion Online"),
    ("Among Us.exe", "Among Us"),
    ("amtrucks.exe", "American Truck Simulator"),
    ("AoE2DE_s.exe", "Age of Empires II Definitive Edition"),
    ("AoE3DE_s.exe", "Age of Empires III Definitive Edition"),
    ("ArkAscended.exe", "ARK Survival Ascended"),
    ("arma3_x64.exe", "Arma 3"),
    ("ArmaReforgerSteam.exe", "Arma Reforger"),
    ("armoredcore6.exe", "Armored Core VI"),
    ("Astro-Win64-Shipping.exe", "Astroneer"),
    ("B1-Win64-Shipping.exe", "Black Myth Wukong"),
    ("Back4Blood.exe", "Back 4 Blood"),
    ("Backrooms-Win64-Shipping.exe", "Escape the Backrooms"),
    ("Balatro.exe", "Balatro"),
    ("Bannerlord.exe", "Mount & Blade II Bannerlord"),
    ("BattleBit.exe", "BattleBit Remastered"),
    ("BeamNG.drive.x64.exe", "BeamNG.drive"),
    ("bf1.exe", "Battlefield 1"),
    ("BF2042.exe", "Battlefield 2042"),
    ("bf3.exe", "Battlefield 3"),
    ("bf4.exe", "Battlefield 4"),
    ("bf6.exe", "Battlefield 6"),
    ("bfv.exe", "Battlefield V"),
    ("bg3.exe", "Baldur's Gate 3"),
    ("bg3_dx11.exe", "Baldur's Gate 3"),
    ("BlackDesert64.exe", "Black Desert"),
    ("BlackOps3.exe", "Black Ops III"),
    ("BlackOps4.exe", "Black Ops 4"),
    ("BlackOpsColdWar.exe", "Black Ops Cold War"),
    ("BlackOpsMP.exe", "Black Ops"),
    ("BloonsTD6.exe", "Bloons TD 6"),
    ("Borderlands2.exe", "Borderlands 2"),
    ("Borderlands3.exe", "Borderlands 3"),
    ("Borderlands4.exe", "Borderlands 4"),
    ("Brawlhalla.exe", "Brawlhalla"),
    ("BrawlhallaGame.exe", "Brawlhalla"),
    ("Celeste.exe", "Celeste"),
    ("Chivalry2-Win64-Shipping.exe", "Chivalry 2"),
    ("Cities2.exe", "Cities Skylines II"),
    ("Civ7_win64_dx12_finalrelease.exe", "Civilization VII"),
    ("CivilizationVI.exe", "Civilization VI"),
    ("CivilizationVI_DX12.exe", "Civilization VI"),
    ("ck3.exe", "Crusader Kings III"),
    (
        "Client-Win64-Shipping.exe|Wuthering Waves*",
        "Wuthering Waves",
    ),
    ("cod*-cod.exe", "Call of Duty"),
    ("cod.exe", "Call of Duty"),
    ("Content Warning.exe", "Content Warning"),
    ("CoreKeeper.exe", "Core Keeper"),
    ("cs2.exe", "Counter-Strike 2"),
    ("csgo.exe", "Counter-Strike Global Offensive"),
    ("cstrike.exe", "Counter-Strike Source"),
    ("cstrike_win64.exe", "Counter-Strike Source"),
    ("Cult Of The Lamb.exe", "Cult of the Lamb"),
    ("Cuphead.exe", "Cuphead"),
    ("Cyberpunk2077.exe", "Cyberpunk 2077"),
    ("D2R.exe", "Diablo II Resurrected"),
    ("DarkSoulsII.exe", "Dark Souls II"),
    ("DarkSoulsIII.exe", "Dark Souls III"),
    ("DarkSoulsRemastered.exe", "Dark Souls Remastered"),
    ("Darktide.exe", "Warhammer 40,000 Darktide"),
    ("DayZ_x64.exe", "DayZ"),
    ("DeadByDaylight-EGS-Shipping.exe", "Dead by Daylight"),
    ("DeadByDaylight-Win64-Shipping.exe", "Dead by Daylight"),
    ("deadcells.exe", "Dead Cells"),
    ("DeadIsland-Win64-Shipping.exe", "Dead Island 2"),
    ("deadlock.exe", "Deadlock"),
    ("DeltaForceClient-Win64-Shipping.exe", "Delta Force"),
    ("DELTARUNE.exe", "Deltarune"),
    ("Destiny2.exe", "Destiny 2"),
    ("Diablo III64.exe", "Diablo III"),
    ("Diablo IV.exe", "Diablo IV"),
    ("Discovery-d.exe", "THE FINALS"),
    ("Discovery-e.exe", "THE FINALS"),
    ("dod.exe", "Day of Defeat Source"),
    ("dod_win64.exe", "Day of Defeat Source"),
    ("dontstarve_steam.exe", "Don't Starve"),
    ("DOOMEternalx64vk.exe", "DOOM Eternal"),
    ("DOOMx64.exe", "DOOM"),
    ("dota2.exe", "Dota 2"),
    ("dotnet.exe|Terraria*", "Terraria"),
    ("dotnet.exe|tModLoader*", "Terraria"),
    ("DragonAgeInquisition.exe", "Dragon Age Inquisition"),
    ("DuneSandbox-Win64-Shipping.exe", "Dune Awakening"),
    ("Dungeons-Win64-Shipping.exe", "Minecraft Dungeons"),
    ("DyingLightGame.exe", "Dying Light"),
    (
        "DyingLightGame_TheBeast_x64_rwdi.exe",
        "Dying Light The Beast",
    ),
    ("DyingLightGame_x64_rwdi.exe", "Dying Light 2"),
    ("eFootball.exe", "eFootball"),
    ("eldenring.exe", "Elden Ring"),
    ("Endfield.exe", "Arknights Endfield"),
    ("Enlisted.exe", "Enlisted"),
    ("Enshrouded.exe", "Enshrouded"),
    ("EscapeFromTarkov.exe", "Escape from Tarkov"),
    ("EscapeFromTarkovArena.exe", "Escape from Tarkov Arena"),
    ("eso64.exe", "The Elder Scrolls Online"),
    ("eu4.exe", "Europa Universalis IV"),
    ("eurotrucks2.exe", "Euro Truck Simulator 2"),
    ("F1_24.exe", "F1 24"),
    ("F1_25.exe", "F1 25"),
    ("factorio.exe", "Factorio"),
    ("FactoryGame-Win64-Shipping.exe", "Satisfactory"),
    ("FactoryGameEGS-Win64-Shipping.exe", "Satisfactory"),
    ("FactoryGameSteam-Win64-Shipping.exe", "Satisfactory"),
    ("FallGuys_client_game.exe", "Fall Guys"),
    ("Fallout3.exe", "Fallout 3"),
    ("Fallout4.exe", "Fallout 4"),
    ("Fallout76.exe", "Fallout 76"),
    ("FalloutNV.exe", "Fallout New Vegas"),
    ("FarCry5.exe", "Far Cry 5"),
    ("FarCry6.exe", "Far Cry 6"),
    ("FarmingSimulator2025Game.exe", "Farming Simulator 25"),
    ("FC24.exe", "EA Sports FC 24"),
    ("FC25.exe", "EA Sports FC 25"),
    ("FC26.exe", "EA Sports FC 26"),
    ("ff7rebirth_.exe", "Final Fantasy VII Rebirth"),
    ("ff7remake_.exe", "Final Fantasy VII Remake"),
    ("ffxiv_dx11.exe", "Final Fantasy XIV"),
    ("FiveM_*GTAProcess.exe", "FiveM"),
    ("FlightSimulator.exe", "Microsoft Flight Simulator"),
    ("FlightSimulator2024.exe", "Microsoft Flight Simulator 2024"),
    ("fm.exe", "Football Manager"),
    ("FortniteClient-Win64-Shipping.exe", "Fortnite"),
    ("ForzaHorizon4.exe", "Forza Horizon 4"),
    ("ForzaHorizon5.exe", "Forza Horizon 5"),
    ("ForzaHorizon6.exe", "Forza Horizon 6"),
    ("FragPunk.exe", "FragPunk"),
    ("FSD-Win64-Shipping.exe", "Deep Rock Galactic"),
    ("Gang Beasts.exe", "Gang Beasts"),
    ("GenshinImpact.exe", "Genshin Impact"),
    ("GeometryDash.exe", "Geometry Dash"),
    ("GhostOfTsushima.exe", "Ghost of Tsushima"),
    ("gmod.exe", "Garry's Mod"),
    ("GoW.exe", "God of War"),
    ("GoWR.exe", "God of War Ragnarök"),
    ("Grounded2-WinGDK-Shipping.exe", "Grounded 2"),
    ("GTA5.exe", "GTA V"),
    ("GTA5_Enhanced.exe", "GTA V Enhanced"),
    ("gta_sa.exe", "GTA San Andreas"),
    ("GTAIV.exe", "GTA IV"),
    ("Gw2-64.exe", "Guild Wars 2"),
    ("GZWClientSteam-Win64-Shipping.exe", "Gray Zone Warfare"),
    ("Hades.exe", "Hades"),
    ("Hades2.exe", "Hades II"),
    ("HaloInfinite.exe", "Halo Infinite"),
    ("Hearthstone.exe", "Hearthstone"),
    ("helldivers2.exe", "Helldivers 2"),
    ("HeroesOfTheStorm_x64.exe", "Heroes of the Storm"),
    ("HITMAN3.exe", "HITMAN World of Assassination"),
    ("hl.exe", "Half-Life"),
    ("hl2.exe|Half-Life 2*", "Half-Life 2"),
    ("hl2.exe|Portal*", "Portal"),
    ("hl2mp.exe", "Half-Life 2 Deathmatch"),
    ("hl2mp_win64.exe", "Half-Life 2 Deathmatch"),
    ("HLL-Win64-Shipping.exe", "Hell Let Loose"),
    ("HLLEpicGamesStore-Win64-Shipping.exe", "Hell Let Loose"),
    ("hlvr.exe", "Half-Life Alyx"),
    ("HogwartsLegacy.exe", "Hogwarts Legacy"),
    ("hoi4.exe", "Hearts of Iron IV"),
    ("Hollow Knight Silksong.exe", "Hollow Knight Silksong"),
    ("hollow_knight.exe", "Hollow Knight"),
    ("HorizonForbiddenWest.exe", "Horizon Forbidden West"),
    ("HorizonZeroDawn.exe", "Horizon Zero Dawn"),
    ("HTGame.exe", "Neverness to Everness"),
    ("HuntGame.exe", "Hunt Showdown 1896"),
    ("HytaleClient.exe", "Hytale"),
    (
        "InsurgencyClient-Win64-Shipping.exe",
        "Insurgency Sandstorm",
    ),
    ("inZOI-Win64-Shipping.exe", "inZOI"),
    ("iRacingSim64.exe", "iRacing"),
    ("iRacingSim64DX11.exe", "iRacing"),
    ("isaac-ng.exe", "The Binding of Isaac Rebirth"),
    ("ItTakesTwo.exe", "It Takes Two"),
    ("iw3mp.exe", "Call of Duty 4"),
    ("iw4mp.exe", "Modern Warfare 2"),
    ("iw5mp.exe", "Modern Warfare 3"),
    ("java*.exe|Badlion*", "Minecraft"),
    ("java*.exe|Lunar Client*", "Minecraft"),
    ("java*.exe|Minecraft*", "Minecraft"),
    ("KFGame.exe", "Killing Floor 2"),
    ("KingdomCome.exe", "Kingdom Come Deliverance"),
    ("KSP_x64.exe", "Kerbal Space Program"),
    ("League of Legends.exe", "League of Legends"),
    ("left4dead.exe", "Left 4 Dead"),
    ("left4dead2.exe", "Left 4 Dead 2"),
    ("Lethal Company.exe", "Lethal Company"),
    ("LimbusCompany.exe", "Limbus Company"),
    ("LOP-Win64-Shipping.exe", "Lies of P"),
    ("LOSTARK.exe", "Lost Ark"),
    ("M1-Win64-Shipping.exe", "The First Descendant"),
    ("Maine-Win64-Shipping.exe", "Grounded"),
    ("MapleStory.exe", "MapleStory"),
    ("Marvel-Win64-Shipping.exe", "Marvel Rivals"),
    ("MasterDuel.exe", "Yu-Gi-Oh! Master Duel"),
    ("MCC-Win64-Shipping.exe", "Halo The Master Chief Collection"),
    ("MechaBREAK.exe", "Mecha BREAK"),
    ("Megabonk.exe", "Megabonk"),
    ("mgsvtpp.exe", "Metal Gear Solid V"),
    ("MilesMorales.exe", "Spider-Man Miles Morales"),
    ("Minecraft.Windows.exe", "Minecraft"),
    ("MK12.exe", "Mortal Kombat 1"),
    ("ModernWarfare.exe", "Modern Warfare"),
    ("MonsterHunterRise.exe", "Monster Hunter Rise"),
    ("MonsterHunterWilds.exe", "Monster Hunter Wilds"),
    ("MonsterHunterWorld.exe", "Monster Hunter World"),
    ("Mordhau-Win64-Shipping.exe", "Mordhau"),
    ("mp*-cod.exe", "Call of Duty"),
    ("NarakaBladepoint.exe", "Naraka Bladepoint"),
    ("NBA2K25.exe", "NBA 2K25"),
    ("NBA2K26.exe", "NBA 2K26"),
    ("NewWorld.exe", "New World"),
    ("NieRAutomata.exe", "NieR Automata"),
    ("nightreign.exe", "Elden Ring Nightreign"),
    ("NMS.exe", "No Man's Sky"),
    (
        "OblivionRemastered-Win64-Shipping.exe",
        "Oblivion Remastered",
    ),
    (
        "OblivionRemastered-WinGDK-Shipping.exe",
        "Oblivion Remastered",
    ),
    ("Once_Human.exe", "Once Human"),
    ("osclient.exe", "Old School RuneScape"),
    ("osu!.exe", "osu!"),
    ("OuterWilds.exe", "Outer Wilds"),
    ("Overwatch.exe", "Overwatch"),
    ("OxygenNotIncluded.exe", "Oxygen Not Included"),
    ("P5R.exe", "Persona 5 Royal"),
    ("Palworld-Win64-Shipping.exe", "Palworld"),
    ("Palworld-WinGDK-Shipping.exe", "Palworld"),
    ("PathOfExile.exe", "Path of Exile"),
    ("PathOfExile_x64.exe", "Path of Exile"),
    ("PathOfExile_x64Steam.exe", "Path of Exile"),
    ("PathOfExileEGS.exe", "Path of Exile"),
    ("PathOfExileSteam.exe", "Path of Exile"),
    ("payday2_win32_release.exe", "PAYDAY 2"),
    ("PAYDAY3Client-Win64-Shipping.exe", "PAYDAY 3"),
    ("PEAK.exe", "PEAK"),
    ("Phasmophobia.exe", "Phasmophobia"),
    ("PioneerGame.exe", "ARC Raiders"),
    ("Polaris-Win64-Shipping.exe", "Tekken 8"),
    ("portal2.exe", "Portal 2"),
    ("PortalWars2Client-Win64-Shipping.exe", "Splitgate 2"),
    ("ProjectZomboid64.exe", "Project Zomboid"),
    ("r5apex.exe", "Apex Legends"),
    ("r5apex_dx12.exe", "Apex Legends"),
    ("Raft.exe", "Raft"),
    ("RainbowSix.exe", "Rainbow Six Siege"),
    ("RainbowSix_Vulkan.exe", "Rainbow Six Siege"),
    ("RainbowSixGame.exe", "Rainbow Six Siege"),
    ("RDR2.exe", "Red Dead Redemption 2"),
    ("re2.exe", "Resident Evil 2"),
    ("re3.exe", "Resident Evil 3"),
    ("re4.exe", "Resident Evil 4"),
    ("re7.exe", "Resident Evil 7"),
    ("re8.exe", "Resident Evil Village"),
    ("re9.exe", "Resident Evil Requiem"),
    ("ReadyOrNot-Win64-Shipping.exe", "Ready or Not"),
    ("ReadyOrNotSteam-Win64-Shipping.exe", "Ready or Not"),
    ("RedM_*GTAProcess.exe", "RedM"),
    ("RelicCardinal.exe", "Age of Empires IV"),
    ("Remnant2-Win64-Shipping.exe", "Remnant II"),
    ("REPO.exe", "REPO"),
    ("RimWorldWin.exe", "RimWorld"),
    ("RimWorldWin64.exe", "RimWorld"),
    ("Risk of Rain 2.exe", "Risk of Rain 2"),
    ("RobloxPlayerBeta.exe", "Roblox"),
    ("RocketLeague.exe", "Rocket League"),
    ("RuneLite.exe", "Old School RuneScape"),
    ("RuneScape.exe", "RuneScape"),
    ("RuntimeClient-Win64-Shipping.exe", "Rematch"),
    ("RuntimeClient-WinGDK-Shipping.exe", "Rematch"),
    ("RustClient.exe", "Rust"),
    ("SandFall-Win64-Shipping.exe", "Clair Obscur Expedition 33"),
    ("SandFall-WinGDK-Shipping.exe", "Clair Obscur Expedition 33"),
    ("SB-Win64-Shipping.exe", "Stellar Blade"),
    ("SC2_x64.exe", "StarCraft II"),
    ("Schedule I.exe", "Schedule I"),
    ("ScrapMechanic.exe", "Scrap Mechanic"),
    ("sekiro.exe", "Sekiro"),
    ("ShooterGame.exe|ARK*", "ARK Survival Evolved"),
    ("skate.exe", "skate"),
    ("SkyrimSE.exe", "Skyrim Special Edition"),
    ("SkyrimVR.exe", "Skyrim VR"),
    ("SlayTheSpire.exe", "Slay the Spire"),
    ("SlayTheSpire2.exe", "Slay the Spire 2"),
    ("SlimeRancher2.exe", "Slime Rancher 2"),
    ("Smite.exe", "SMITE"),
    ("SonsOfTheForest.exe", "Sons of the Forest"),
    ("SoTGame.exe", "Sea of Thieves"),
    ("sp*-cod.exe", "Call of Duty"),
    ("SpaceEngineers.exe", "Space Engineers"),
    ("Spider-Man.exe", "Spider-Man Remastered"),
    ("Spider-Man2.exe", "Spider-Man 2"),
    ("SplitFiction.exe", "Split Fiction"),
    ("SquadGame.exe", "Squad"),
    ("Stalker2-Win64-Shipping.exe", "STALKER 2"),
    ("starbound.exe", "Starbound"),
    ("StarCitizen.exe", "Star Citizen"),
    ("Stardew Valley.exe", "Stardew Valley"),
    ("StardewModdingAPI.exe", "Stardew Valley"),
    ("Starfield.exe", "Starfield"),
    ("StarRail.exe", "Honkai Star Rail"),
    ("starwarsbattlefrontii.exe", "Star Wars Battlefront II"),
    ("stellaris.exe", "Stellaris"),
    ("StreetFighter6.exe", "Street Fighter 6"),
    ("Subnautica.exe", "Subnautica"),
    ("SubnauticaZero.exe", "Subnautica Below Zero"),
    ("t6mp.exe", "Black Ops II"),
    ("t6zm.exe", "Black Ops II Zombies"),
    ("Teardown.exe", "Teardown"),
    ("Terraria.exe", "Terraria"),
    ("TESV.exe", "Skyrim"),
    ("tf_win64.exe", "Team Fortress 2"),
    ("TheDivision2.exe", "The Division 2"),
    ("TheForest.exe", "The Forest"),
    ("TheIsleClient-Win64-Shipping.exe", "The Isle"),
    ("Titanfall2.exe", "Titanfall 2"),
    ("TL.exe", "Throne and Liberty"),
    ("tlou-i.exe", "The Last of Us Part I"),
    ("tlou-ii.exe", "The Last of Us Part II"),
    ("TOTClient-Win64-Shipping.exe", "The Outlast Trials"),
    ("Trackmania.exe", "Trackmania"),
    ("TS4_DX9_x64.exe", "The Sims 4"),
    ("TS4_x64.exe", "The Sims 4"),
    ("TslGame.exe", "PUBG"),
    ("ULTRAKILL.exe", "ULTRAKILL"),
    ("UmamusumePrettyDerby.exe", "Umamusume Pretty Derby"),
    ("UNDERTALE.exe", "Undertale"),
    ("Unturned.exe", "Unturned"),
    ("valheim.exe", "Valheim"),
    ("VALORANT-Win64-Shipping.exe", "VALORANT"),
    ("VampireSurvivors.exe", "Vampire Survivors"),
    ("VRChat.exe", "VRChat"),
    ("VRising.exe", "V Rising"),
    ("Warframe.x64.exe", "Warframe"),
    (
        "Warhammer 40000 Space Marine 2 - Retail.exe",
        "Space Marine 2",
    ),
    ("Warhammer3.exe", "Total War Warhammer III"),
    ("Witcher3.exe", "The Witcher 3"),
    ("WorldOfTanks.exe", "World of Tanks"),
    ("WorldOfWarships.exe", "World of Warships"),
    ("Wow.exe", "World of Warcraft"),
    ("WowClassic.exe", "World of Warcraft Classic"),
    ("wwm.exe", "Where Winds Meet"),
    ("ZenlessZoneZero.exe", "Zenless Zone Zero"),
];

/// Keep this list fixed. An older installation stored the entire watch list
/// even if the user had never edited it.
const PREVIEW_6: &[&str] = &[
    "bg3.exe",
    "bg3_dx11.exe",
    "BlackOps3.exe",
    "BlackOpsColdWar.exe",
    "cod.exe",
    "cs2.exe",
    "Cyberpunk2077.exe",
    "DeadByDaylight-Win64-Shipping.exe",
    "Destiny2.exe",
    "dota2.exe",
    "eldenring.exe",
    "EscapeFromTarkov.exe",
    "FortniteClient-Win64-Shipping.exe",
    "GTA5.exe",
    "GTA5_Enhanced.exe",
    "helldivers2.exe",
    "League of Legends.exe",
    "Marvel-Win64-Shipping.exe",
    "Minecraft.Windows.exe",
    "Overwatch.exe",
    "r5apex.exe",
    "r5apex_dx12.exe",
    "RainbowSix.exe",
    "RDR2.exe",
    "RobloxPlayerBeta.exe",
    "RocketLeague.exe",
    "RustClient.exe",
    "SoTGame.exe",
    "Stardew Valley.exe",
    "Terraria.exe",
    "TslGame.exe",
    "VALORANT-Win64-Shipping.exe",
    "Warframe.x64.exe",
    "Wow.exe",
];

/// Called only when upgrading an older preferences file. Preserve any
/// additions, removals or intentionally empty watch list exactly as supplied.
pub fn upgrade_default_games(games: &mut Vec<String>) -> bool {
    if games.len() != PREVIEW_6.len()
        || !PREVIEW_6
            .iter()
            .all(|old| games.iter().any(|game| game.eq_ignore_ascii_case(old)))
    {
        return false;
    }
    *games = default_games();
    true
}

/// What each version of the list added. Anyone who still has the exact list
/// from before gets the newer entries.
const ADDED: [(u8, &[&str]); 2] = [(3, ADDED_IN_3), (4, ADDED_IN_4)];

/// After 0.5.0.
const ADDED_IN_4: &[&str] = &[
    "RuntimeClient-Win64-Shipping.exe",
    "RuntimeClient-WinGDK-Shipping.exe",
];

/// After 0.4.0.
const ADDED_IN_3: &[&str] = &[
    "AbioticFactor-Win64-Shipping.exe",
    "aces.exe",
    "Backrooms-Win64-Shipping.exe",
    "Chivalry2-Win64-Shipping.exe",
    "Client-Win64-Shipping.exe|Wuthering Waves*",
    "cod*-cod.exe",
    "cstrike.exe",
    "cstrike_win64.exe",
    "Cuphead.exe",
    "DeadIsland-Win64-Shipping.exe",
    "dod.exe",
    "dod_win64.exe",
    "dotnet.exe|Terraria*",
    "dotnet.exe|tModLoader*",
    "DuneSandbox-Win64-Shipping.exe",
    "DyingLightGame.exe",
    "DyingLightGame_TheBeast_x64_rwdi.exe",
    "DyingLightGame_x64_rwdi.exe",
    "Endfield.exe",
    "Enlisted.exe",
    "fm.exe",
    "FragPunk.exe",
    "Grounded2-WinGDK-Shipping.exe",
    "gta_sa.exe",
    "GZWClientSteam-Win64-Shipping.exe",
    "hl.exe",
    "hl2.exe|Half-Life 2*",
    "hl2.exe|Portal*",
    "hl2mp.exe",
    "hl2mp_win64.exe",
    "HLLEpicGamesStore-Win64-Shipping.exe",
    "hlvr.exe",
    "HTGame.exe",
    "HytaleClient.exe",
    "inZOI-Win64-Shipping.exe",
    "iw3mp.exe",
    "java*.exe|Badlion*",
    "java*.exe|Lunar Client*",
    "java*.exe|Minecraft*",
    "M1-Win64-Shipping.exe",
    "MechaBREAK.exe",
    "Megabonk.exe",
    "Mordhau-Win64-Shipping.exe",
    "mp*-cod.exe",
    "OblivionRemastered-WinGDK-Shipping.exe",
    "Once_Human.exe",
    "osclient.exe",
    "PEAK.exe",
    "PortalWars2Client-Win64-Shipping.exe",
    "re3.exe",
    "Remnant2-Win64-Shipping.exe",
    "REPO.exe",
    "RuneLite.exe",
    "SB-Win64-Shipping.exe",
    "ShooterGame.exe|ARK*",
    "skate.exe",
    "sp*-cod.exe",
    "SplitFiction.exe",
    "StardewModdingAPI.exe",
    "TheIsleClient-Win64-Shipping.exe",
    "TL.exe",
    "TOTClient-Win64-Shipping.exe",
    "ULTRAKILL.exe",
    "UmamusumePrettyDerby.exe",
    "wwm.exe",
];

/// Bring a list nobody edited up to date. Leave every other list alone.
/// `version` is the one that saved it.
pub fn add_new_defaults(games: &mut Vec<String>, version: u8) -> bool {
    let newer = |entry: &str| {
        ADDED
            .iter()
            .any(|(added, list)| *added > version && list.contains(&entry))
    };
    let before: Vec<_> = DEFAULT_GAMES
        .iter()
        .map(|(entry, _)| *entry)
        .filter(|entry| !newer(entry))
        .collect();
    if games.len() != before.len()
        || !before
            .iter()
            .all(|old| games.iter().any(|game| game.eq_ignore_ascii_case(old)))
    {
        return false;
    }
    *games = default_games();
    true
}

fn default_games() -> Vec<String> {
    DEFAULT_GAMES
        .iter()
        .map(|(entry, _)| (*entry).to_owned())
        .collect()
}

// Compare the original bytes without allocating lowercase strings.
fn compare(left: &str, right: &str) -> std::cmp::Ordering {
    fn folded(s: &str) -> impl Iterator<Item = u8> + '_ {
        s.bytes().map(|c| c.to_ascii_lowercase())
    }
    folded(left).cmp(folded(right))
}

/// Older lists have only the plain name. Keep the user's choice to include or
/// remove FiveM, but let the entry cover every build.
pub fn replace_fivem_entry(games: &mut Vec<String>) {
    const PATTERN: &str = "FiveM_*GTAProcess.exe";
    let listed = games.iter().any(|game| game == PATTERN);
    let old = |game: &String| game.eq_ignore_ascii_case("FiveM_GTAProcess.exe");
    if let Some(at) = games.iter().position(old) {
        if listed {
            games.remove(at);
        } else {
            games[at] = PATTERN.into();
        }
    }
}

/// `*` matches any run of characters, including none. Ignore ASCII case, like
/// the exact names.
fn matches(pattern: &str, exe: &str) -> bool {
    let (pattern, exe) = (pattern.as_bytes(), exe.as_bytes());
    let (mut p, mut e) = (0, 0);
    let mut retry = None;
    while e < exe.len() {
        if pattern.get(p) == Some(&b'*') {
            retry = Some((p + 1, e));
            p += 1;
        } else if pattern
            .get(p)
            .is_some_and(|c| c.eq_ignore_ascii_case(&exe[e]))
        {
            p += 1;
            e += 1;
        } else if let Some((after, start)) = retry {
            // Let the last star take one more character and try again.
            retry = Some((after, start + 1));
            (p, e) = (after, start + 1);
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == b'*')
}

/// Most lists are already in catalog order. Check once per desktop scan
/// so manually ordered preferences still match without sorting on every poll.
pub fn game_lookup(games: &[String]) -> impl Fn(&str) -> bool + '_ {
    let sorted = games.is_sorted_by(|a, b| compare(a, b).is_le());
    let patterns: Vec<_> = games
        .iter()
        .filter(|game| game.contains('*') && titled(game).is_none())
        .collect();
    move |exe| {
        let listed = match games {
            [only] => only.eq_ignore_ascii_case(exe),
            _ if sorted => games.binary_search_by(|file| compare(file, exe)).is_ok(),
            _ => games.iter().any(|game| game.eq_ignore_ascii_case(exe)),
        };
        listed || patterns.iter().any(|pattern| matches(pattern, exe))
    }
}

/// An entry such as `java*.exe|Minecraft*` is a program and a window title.
/// Windows filenames can't contain the separator.
fn titled(entry: &str) -> Option<(&str, &str)> {
    entry.split_once('|')
}

/// Whether any window of this program could count, so the others can be skipped
/// without reading their titles.
pub fn program_lookup(games: &[String]) -> impl Fn(&str) -> bool + '_ {
    let listed = game_lookup(games);
    let programs: Vec<_> = games.iter().filter_map(|game| titled(game)).collect();
    move |exe| listed(exe) || programs.iter().any(|(program, _)| matches(program, exe))
}

/// Whether a window with this program and title belongs to a listed game.
pub fn window_lookup(games: &[String]) -> impl Fn(&str, &str) -> bool + '_ {
    let listed = game_lookup(games);
    let windows: Vec<_> = games.iter().filter_map(|game| titled(game)).collect();
    move |exe, title| {
        listed(exe)
            || windows
                .iter()
                .any(|(program, name)| matches(program, exe) && matches(name, title))
    }
}

/// Names the user gave to entries of the game list that have no built-in one.
pub type GameNames = BTreeMap<String, String>;

/// Name a window's game. The title only picks a name and is never part of the
/// result, unless the user added it as the game's name.
///
/// Several games can share a program. An entry with a title is the most
/// specific, and a name for the whole program never replaces a built-in one.
pub fn window_label<'a>(names: &'a GameNames, exe: &'a str, title: &str) -> &'a str {
    let with_title = |entry: &str| {
        titled(entry).is_some_and(|(program, name)| matches(program, exe) && matches(name, title))
    };
    let given = |found: &dyn Fn(&str) -> bool| {
        let mut names = names.iter();
        names.find_map(|(entry, name)| found(entry).then_some(name.as_str()))
    };
    let built_in = || DEFAULT_GAMES.iter().find(|(entry, _)| with_title(entry));
    given(&with_title)
        .or_else(|| built_in().map(|(_, label)| *label))
        .or_else(|| catalog_label(exe))
        .or_else(|| given(&|entry| entry.eq_ignore_ascii_case(exe)))
        .or_else(|| given(&|entry| titled(entry).is_none() && matches(entry, exe)))
        .unwrap_or_else(|| game_label(exe))
}

/// The entry that remembers this window's game. Programs that are known to run
/// several games also need the title, or all of them would count as this one.
pub fn window_entry(exe: &str, title: &str) -> String {
    let shared = DEFAULT_GAMES
        .iter()
        .any(|(entry, _)| titled(entry).is_some_and(|(program, _)| matches(program, exe)));
    let title: String = title
        .chars()
        .map(|c| if c.is_control() || c == '|' { '*' } else { c })
        .take(120)
        .collect();
    if shared && title.chars().filter(|c| c.is_alphanumeric()).count() >= 3 {
        format!("{exe}|{}*", title.trim().trim_end_matches('*'))
    } else {
        exe.to_owned()
    }
}

/// Show the same title in game detection, live status and clip filenames.
pub fn game_label(exe: &str) -> &str {
    if let Some(label) = catalog_label(exe) {
        return label;
    }
    match exe.rsplit_once('.') {
        Some((name, extension)) if extension.eq_ignore_ascii_case("exe") => name,
        _ => exe,
    }
}

/// Built-in games keep their name. Clips and filters rely on it.
pub fn can_name(entry: &str) -> bool {
    catalog_label(entry).is_none()
}

/// The part of a window title or typed name that a clip's filename can hold.
pub fn clean_name(text: &str) -> String {
    let allowed: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| !"<>:\"/\\|?*".contains(*c))
        .collect();
    let words = allowed.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = words.trim_matches([' ', '.']).chars().take(64).collect();
    short.trim_end_matches([' ', '.']).to_owned()
}

fn catalog_label(exe: &str) -> Option<&'static str> {
    if let Ok(index) = DEFAULT_GAMES.binary_search_by(|(file, _)| compare(file, exe)) {
        return Some(DEFAULT_GAMES[index].1);
    }
    DEFAULT_GAMES
        .iter()
        .find(|(file, _)| file.contains('*') && matches(file, exe))
        .map(|(_, label)| *label)
}

/// Clips saved before a game joined the catalog carry its executable name
/// without the extension. Find the title it would have today.
pub fn known_label(name: &str) -> Option<&'static str> {
    catalog_label(&format!("{name}.exe")).filter(|label| *label != name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_sorted_unique_and_safe_for_clip_names() {
        let mut previous = String::new();
        for &(exe, label) in DEFAULT_GAMES {
            let folded = exe.to_ascii_lowercase();
            assert!(folded > previous, "duplicate or unsorted image {exe}");
            assert_eq!(game_label(&exe.to_ascii_uppercase()), label);
            let (exe, title) = titled(exe).unwrap_or((exe, "Any title"));
            assert!(exe.to_ascii_lowercase().ends_with(".exe") && exe.len() > 4);
            assert!(exe.is_ascii() && exe.len() <= 255);
            assert!(title.chars().filter(|c| c.is_alphanumeric()).count() >= 3);
            assert!(!label.is_empty() && label.chars().count() <= 64);
            for value in [exe, label] {
                assert_eq!(value.trim_matches([' ', '.']), value);
                // Only a filename can be a pattern. Labels name clips.
                assert!(
                    !value
                        .replace('*', if value == exe { "" } else { "*" })
                        .chars()
                        .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
                );
            }
            previous = folded;
        }
        for previous in PREVIEW_6 {
            assert!(DEFAULT_GAMES.iter().any(|(exe, _)| exe == previous));
        }
    }

    #[test]
    fn desktop_matching_works_for_pinned_sorted_and_custom_lists() {
        let mut games = crate::Settings::default().games;
        assert!(!game_lookup(&[])("cs2.exe"));
        assert!(game_lookup(&games[..1])(&games[0].to_ascii_uppercase()));
        assert!(!game_lookup(&games[..1])(&games[1]));
        for _ in 0..2 {
            for &(image, _) in DEFAULT_GAMES {
                assert!(game_lookup(&games)(&image.to_ascii_uppercase()));
            }
            assert!(!game_lookup(&games)("cs2.exe.bak"));
            assert!(!game_lookup(&games)("game.exe"));
            games.reverse();
        }
    }

    #[test]
    fn patterns_match_every_build_of_a_game() {
        for (pattern, exe, expected) in [
            ("Game_*.exe", "game_DX12.EXE", true),
            ("Game_*.exe", "Game_.exe", true),
            ("Game_*.exe", "Game.exe", false),
            ("Game_*.exe", "MyGame_1.exe", false),
            ("Game_*.exe", "Game_1.exe.bak", false),
            ("*-Win64-*.exe", "Pal-Win64-Win64-Shipping.exe", true),
            ("a*b*c.exe", "abbbcbc.exe", true),
            ("a*b*c.exe", "acb.exe", false),
        ] {
            assert_eq!(matches(pattern, exe), expected, "{pattern} {exe}");
        }
        let mut games = crate::Settings::default().games;
        let builds = [
            "FiveM_GTAProcess.exe",
            "FiveM_b3258_GTAProcess.exe",
            "fivem_B3889_gtaprocess.EXE",
            "FiveM_cl2_b3258_GTAProcess.exe",
        ];
        let others = [
            "FiveM.exe",
            "FiveM_b3258_DumpServer.exe",
            "FiveM_ChromeBrowser.exe",
        ];
        for _ in 0..2 {
            for exe in builds {
                assert!(game_lookup(&games)(exe), "{exe}");
                assert_eq!(game_label(exe), "FiveM");
            }
            for exe in ["RedM_GTAProcess.exe", "RedM_b1491_GTAProcess.exe"] {
                assert!(game_lookup(&games)(exe), "{exe}");
                assert_eq!(game_label(exe), "RedM");
            }
            for exe in others {
                assert!(!game_lookup(&games)(exe), "{exe}");
                assert_eq!(catalog_label(exe), None);
            }
            games.reverse();
        }
        // The upgrade keeps an opt-out, other entries and their order.
        let mut old = vec![
            "b.exe".into(),
            "fivem_gtaprocess.exe".into(),
            "a.exe".into(),
        ];
        for _ in 0..2 {
            replace_fivem_entry(&mut old);
            assert_eq!(old, ["b.exe", "FiveM_*GTAProcess.exe", "a.exe"]);
        }
        assert!(game_lookup(&old)(builds[1]));
        old.remove(1);
        replace_fivem_entry(&mut old);
        assert_eq!(old, ["b.exe", "a.exe"]);
    }

    #[test]
    fn shared_programs_need_the_games_window_title() {
        let names = GameNames::new();
        let mut games = crate::Settings::default().games;
        for _ in 0..2 {
            for (exe, title, label) in [
                ("javaw.exe", "Minecraft 1.21.4", "Minecraft"),
                ("java.exe", "Minecraft* 1.20.1 - Singleplayer", "Minecraft"),
                ("javaw.exe", "Lunar Client 1.21.11 (v26.108)", "Minecraft"),
                ("JAVAW.EXE", "Badlion Minecraft Client", "Minecraft"),
                ("dotnet.exe", "Terraria: Dig Peon, Dig!", "Terraria"),
                ("hl2.exe", "HALF-LIFE 2 - Direct3D 9", "Half-Life 2"),
                (
                    "Client-Win64-Shipping.exe",
                    "Wuthering Waves  ",
                    "Wuthering Waves",
                ),
                ("cs2.exe", "Any title", "Counter-Strike 2"),
            ] {
                assert!(program_lookup(&games)(exe), "{exe}");
                assert!(window_lookup(&games)(exe, title), "{exe} {title}");
                assert_eq!(window_label(&names, exe, title), label);
            }
            for (exe, title) in [
                ("javaw.exe", "IntelliJ IDEA"),
                ("javaw.exe", "Notes about Minecraft"),
                ("javaw.exe", ""),
                ("dotnet.exe", "My tool"),
                ("chrome.exe", "Minecraft 1.21.4"),
            ] {
                assert!(!window_lookup(&games)(exe, title), "{exe} {title}");
                assert_eq!(window_label(&names, exe, title), game_label(exe));
            }
            assert!(!program_lookup(&games)("chrome.exe"));
            assert!(!game_lookup(&games)("javaw.exe"));
            games.reverse();
        }
        // Removing the entry opts out. Listing only the program takes any title.
        games.retain(|game| !game.starts_with("java"));
        assert!(!window_lookup(&games)("javaw.exe", "Minecraft 1.21.4"));
        games.push("javaw.exe".into());
        assert!(window_lookup(&games)("javaw.exe", "Anything"));
    }

    #[test]
    fn every_call_of_duty_program_has_a_name() {
        let games = crate::Settings::default().games;
        for exe in ["cod.exe", "cod25-cod.exe", "sp25-cod.exe", "mp24-cod.exe"] {
            assert!(game_lookup(&games)(exe), "{exe}");
            assert_eq!(game_label(exe), "Call of Duty");
        }
    }

    #[test]
    fn new_defaults_reach_only_an_unedited_list() {
        let mut old = default_games();
        for (version, list) in ADDED.into_iter().rev() {
            for entry in list {
                assert!(DEFAULT_GAMES.iter().any(|(exe, _)| exe == entry), "{entry}");
            }
            old.retain(|game| !list.contains(&game.as_str()));
            old.reverse();
            let mut upgraded = old.clone();
            assert!(add_new_defaults(&mut upgraded, version - 1));
            assert_eq!(upgraded, default_games());
            assert!(!add_new_defaults(&mut upgraded, version - 1));
        }
        let mut added = old.clone();
        added.push("Custom.exe".into());
        let mut swapped = old.clone();
        swapped[0] = "Custom.exe".into();
        for mut edited in [Vec::new(), old[1..].to_vec(), added, swapped] {
            let before = edited.clone();
            assert!(!add_new_defaults(&mut edited, 2));
            assert_eq!(edited, before);
        }
    }

    #[test]
    fn older_clips_get_todays_title() {
        assert_eq!(
            known_label("ReadyOrNotSteam-Win64-Shipping"),
            Some("Ready or Not")
        );
        assert_eq!(known_label("FiveM_b3258_GTAProcess"), Some("FiveM"));
        for name in ["Discord", "Ready or Not", "Terraria", ""] {
            assert_eq!(known_label(name), None, "{name}");
        }
    }

    #[test]
    fn given_names_follow_the_most_specific_entry() {
        let names: GameNames = [
            ("Studio*.exe", "Any studio game"),
            ("StudioTwo.exe", "Second"),
            ("javaw.exe|My Pack*", "My Pack"),
        ]
        .map(|(entry, name)| (entry.into(), name.into()))
        .into();
        for (exe, title, label) in [
            ("StudioOne.exe", "Private title", "Any studio game"),
            ("studiotwo.EXE", "Private title", "Second"),
            ("javaw.exe", "My Pack 1.2", "My Pack"),
            ("javaw.exe", "Minecraft 1.21", "Minecraft"),
            ("javaw.exe", "Private title", "javaw"),
            ("Other.exe", "Private title", "Other"),
        ] {
            assert_eq!(window_label(&names, exe, title), label, "{exe} {title}");
        }
        // One program can run many games. Naming it leaves the others alone.
        let mut names = GameNames::new();
        names.insert("hl2.exe".into(), "Any mod".into());
        let entry = window_entry("hl2.exe", "Garry's Mod | x64");
        assert_eq!(entry, "hl2.exe|Garry's Mod * x64*");
        assert!(window_lookup(std::slice::from_ref(&entry))(
            "hl2.exe",
            "Garry's Mod | x64"
        ));
        names.insert(entry, "Garry's Mod".into());
        for (title, label) in [
            ("Garry's Mod | x64", "Garry's Mod"),
            ("HALF-LIFE 2 - Direct3D 9", "Half-Life 2"),
            ("Portal", "Portal"),
            ("Black Mesa", "Any mod"),
        ] {
            assert_eq!(window_label(&names, "hl2.exe", title), label);
        }
        assert_eq!(window_entry("Mine.exe", "Level 1"), "Mine.exe");
        assert_eq!(window_entry("hl2.exe", "?"), "hl2.exe");
        assert!(can_name("StudioTwo.exe") && can_name("javaw.exe|My Pack*"));
        assert!(!can_name("CS2.exe") && !can_name("java*.exe|Minecraft*"));
    }

    #[test]
    fn a_window_title_becomes_a_name_that_fits_a_filename() {
        for (title, name) in [
            ("Rematch  ", "Rematch"),
            ("Half-Life: Alyx", "Half-Life Alyx"),
            ("S.T.A.L.K.E.R. 2", "S.T.A.L.K.E.R. 2"),
            ("Game\t|\u{7} v1.0 <beta>.", "Game v1.0 beta"),
            ("ポケモン", "ポケモン"),
            (" . ? ", ""),
        ] {
            assert_eq!(clean_name(title), name, "{title}");
        }
        let long = clean_name(&format!("{} tail", "é".repeat(63)));
        assert_eq!(long, "é".repeat(63));
    }

    #[test]
    fn only_game_images_get_default_labels() {
        assert_eq!(game_label("TF_WIN64.Exe"), "Team Fortress 2");
        assert_eq!(
            game_label("ReadyOrNotSteam-Win64-Shipping.exe"),
            "Ready or Not"
        );
        assert_eq!(game_label("Palworld-WinGDK-Shipping.exe"), "Palworld");
        assert_eq!(
            game_label("NotPalworld-WinGDK-Shipping.exe"),
            "NotPalworld-WinGDK-Shipping"
        );
        assert_eq!(game_label("Custom.Build.EXE"), "Custom.Build");
        assert_eq!(game_label("Custom.Build"), "Custom.Build");
        for &(exe, _) in DEFAULT_GAMES {
            let name = exe.to_ascii_lowercase();
            assert!(
                ![
                    "client.exe",
                    "game.exe",
                    "java.exe",
                    "javaw.exe",
                    "dotnet.exe",
                    "hl2.exe",
                    "tf.exe",
                    "launcher.exe",
                    "chrome.exe",
                    "msedge.exe",
                    "steam.exe",
                    "discord.exe",
                    "python.exe",
                    "electron.exe",
                    "dosbox.exe",
                    "start_protected_game.exe",
                    "client-win64-shipping.exe",
                    "shootergame.exe"
                ]
                .contains(&name.as_str()),
                "shared executable {exe}"
            );
            for part in [
                "launcher",
                "anticheat",
                "_be.exe",
                "_eac.exe",
                "server.exe",
                "editor.exe",
            ] {
                assert!(!name.contains(part), "helper process {exe}");
            }
        }
    }

    #[test]
    fn migrate_only_an_unmodified_legacy_catalog() {
        let old: Vec<_> = PREVIEW_6
            .iter()
            .rev()
            .map(|s| s.to_ascii_uppercase())
            .collect();
        let mut migrated = old.clone();
        assert!(upgrade_default_games(&mut migrated));
        assert!(
            migrated
                .iter()
                .map(String::as_str)
                .eq(DEFAULT_GAMES.iter().map(|e| e.0))
        );
        assert!(!upgrade_default_games(&mut migrated));

        let mut added = old.clone();
        added.push("Custom.exe".into());
        let mut swapped = old.clone();
        swapped[0] = "Custom.exe".into();
        let mut duplicate = old.clone();
        duplicate[1] = duplicate[0].clone();
        for mut custom in [Vec::new(), old[1..].to_vec(), added, swapped, duplicate] {
            let before = custom.clone();
            assert!(!upgrade_default_games(&mut custom));
            assert_eq!(custom, before);
        }
    }
}
