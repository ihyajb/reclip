# Reclip guide

Everything Reclip can do, in more detail than the [README](../README.md). New here? Start with [First clip](#first-clip).

[First clip](#first-clip) · [Recording](#recording) · [Microphone and game sound](#microphone-and-game-sound) · [Browse your clips](#browse-your-clips) · [Trim and share](#trim-and-share) · [Delete a clip](#delete-a-clip) · [Manage storage](#manage-storage) · [Change the color](#change-the-color) · [Keybinds](#keybinds) · [Updates](#updates) · [Limitations and troubleshooting](#limitations-and-troubleshooting)

## First clip

1. Run **Reclip-Setup.exe** and open Reclip. With the portable ZIP, extract all of it, keep the two programs together and open **reclip.exe**. **Windows 11 N** also needs Microsoft's [Media Feature Pack](https://support.microsoft.com/en-us/windows/experience/platform-variants/media-feature-pack-for-windows-n) and a restart.
2. The empty gallery lists the few things worth setting: your **microphone**, the **save key** and **Start with Windows**. All of them are in Settings too. For a quick hardware check, choose **Test recording** there or **Test with mic** in **Settings → Recorder**. Keep the test window visible and speak for five seconds. Play the resulting clip to check your voice and a quiet test tone. **Test recording** skips the microphone when it's off. With **Audio → Off**, the test is silent.
3. Launch a game. Reclip starts buffering when it sees a [known executable](games.md). For another game, go to **Settings → Open windows**. Use **+** to remember it and name its clips, or **Record** to capture this window once.
4. Press **F8** while playing. The default replay is **30 seconds**. Pressing early saves what's available. To change F8 or add more keys, press **F1** in the gallery. To record everything instead, see [Full recordings](#full-recordings). **Save replay** also works in the gallery and tray.
5. Click a clip to play it. Press **Space** to pause and drag the timeline handles. Use the menu beside **Export MP4** to pick a size. Click **Export MP4** to save, or hold **Shift** while clicking to copy the finished file too. The original stays intact.

**Saving keeps the replay rolling.** With a full 30-second buffer, saving again four seconds later gives you about 26 seconds in common and four new seconds. **Save again** takes a second snapshot even if the previous file is still being written. One save can wait behind the active write.

**Closing the gallery leaves the recorder in the tray.** Click the tray icon or launch Reclip again to reopen it. Right-click the icon for microphone controls, **Pause**, **Open clips folder** or **Quit Reclip**.

## Recording

Click the gear or press **Ctrl+,** for settings. The page has its own menu on the left. The title bar still works there, so you can save a replay or mute your mic. **Back** or **Esc** returns to your clips, or to the clip you were editing.

### What gets recorded

- **Known games** manages automatic detection. Reclip includes [346 entries for 310 game labels](games.md). **Add missing games** restores all absent defaults. Type in the filter or press **Ctrl+F** to find a game by name or program, for example to remove it. **Open windows** has the same filter. For another game, type its filename or choose **Browse**, then use the pencil to [name its clips](games.md#name-a-game). Use `*` for a part that changes between updates, such as `Game_*.exe`. For a program that several apps share, [add the window title](games.md#programs-that-games-share), such as `javaw.exe|My Pack*`. Avoid shared launchers and browsers.
- **Window selection** follows the foreground game when several games are open. Alt-tabbing to another app keeps the same game window. A manual selection takes priority until you press **Stop**, close that window or quit Reclip. On another virtual desktop it waits, like a minimized game, and records again when you come back. Store apps are forgotten there, so pick them again. **Resume** checks that the window still belongs to the same process.
- **Audio source** starts on **Game** and includes apps the game launches. It becomes **Game + apps** once you [add Discord or another app](#add-discord-music-or-another-app). **All apps** includes calls and notifications on the default output. A game or app audio failure never switches to system sound. **Off** disables all audio, including the microphone.
- **Settings → Recorder → Hide capture border** asks Windows for permission to hide the yellow outline around the recorded window. The outline stays on by default. Changing this option keeps the replay. Use **Windows settings** beside the checkbox to inspect screenshot border permissions. [Another recorder](https://learn.microsoft.com/en-us/uwp/api/windows.graphics.capture.graphicscapturesession.isborderrequired) or [workplace policy](https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-privacy#letappsaccessgraphicscapturewithoutborder) may require the outline.

### The replay

- **Replay length** changes live, in one-second steps from **20 to 120 seconds**. Shortening evicts older footage. Lengthening lets the buffer grow from the footage it still has.
- [**Settings → Keybinds**](keybinds.png) holds up to six keys for saving, each with its own clip length. Keep **F8** for the full replay and add **Alt+F10** for the last 30 seconds, for example. Click a key, then press the new one. Letters, numbers and similar keys need Ctrl or Alt so they still work in the game.
- **Mouse and controller buttons** work too. Use the middle or side mouse buttons, or two or more buttons on an Xbox-compatible controller. PlayStation controllers need Steam Input or a similar tool. These presses also reach the game, so choose ones it doesn't use. If the game runs as administrator, Windows may hide mouse buttons from Reclip.
- **Holding Shift or Ctrl doesn't block a save.** Sprint or crouch and press **F8** as usual. A shortcut that uses Shift or Ctrl itself, such as Shift+F8, keeps its own meaning. If another program has the longer combination, that program gets it.
- **Keybinds are active only while there is something to record or save.** Changing them keeps the current replay. If another app owns a key, the row turns yellow. Choose another one or use the tray.
- **An interrupted replay stays available.** If the game freezes, minimizes or closes, **F8**, the tray and **Save replay** still save its last footage. New footage replaces it as soon as recording starts again. The same happens when you resize the game window, for example by maximizing it. After about a second, Reclip starts a new replay at the new size. Small changes keep the replay going. After a game closes or minimizes, saving that footage once also frees its memory.
- **Pause** clears the unsaved replay and persists across restarts. Changing the audio source clears it too. Save first.
- [**Settings → Recorder → On save**](settings.png) offers **Overlay**, **Sound**, **Both** or **Off**. The [save overlay](save-overlay.png) briefly shows the saved duration at the top left of your game. It lets clicks through and keeps the game focused. Exclusive fullscreen can hide it. Try borderless mode or choose **Both** for an audible cue too. When the gallery has focus, it shows **Show in folder** instead. Errors still appear.
- **Settings → Storage → Clips folder** starts at `Videos\Reclip`. Changing it switches the gallery and future saves, leaving older files in place. Use the folder icon to open it. Settings live in `%LOCALAPPDATA%\Reclip\settings.json`. If that file can't be read, Reclip starts paused and keeps a copy named `settings.invalid.json`.
- **Start with Windows** opens the recorder quietly in the tray at sign-in. It starts off. If you move the folder, turn it on again from the new location.

### Screenshots

Press **F7** during a game to save a picture of it. **Take screenshot** in the tray menu does the same. Change or remove the key under [**Settings → Keybinds**](keybinds.png). If you already used F7 to save or record before upgrading, it keeps that job and screenshots start without a key.

- **Screenshots have their own folder**, `Pictures\Reclip` at first. Choose another one under **Settings → Storage → Screenshots folder**. If OneDrive backs up your Pictures folder, it uploads them too, so pick a folder elsewhere to keep them on your PC.
- Each one is a PNG at the size of the game window, even if your clips are smaller. The overlay, notifications and other windows stay out of it, apart from the [fullscreen OpenGL games](#limitations-and-troubleshooting) that are captured from the monitor.
- The replay or recording keeps going. **On save** also decides whether you see or hear a confirmation.
- The key works while a game is being captured. A minimized game has no picture to save.

### Full recordings

Press **Alt+F8** during a game to record everything, and press it again to stop. **Record** in the title bar and the tray menu do the same. Change or remove the key under [**Settings → Keybinds**](keybinds.png). If another program already uses Alt+F8, the key turns yellow there and the buttons still work.

If you already used **Alt+F8** to save replays before upgrading, it keeps that job. Pick a different key for full recordings or use **Record** and **Stop**.

- **The replay pauses while you record.** Your save keys add a **bookmark** instead, and so does **Bookmark** in the title bar. The replay fills up again after you stop.
- **The video goes straight to your clips folder**, so its length is limited by your drive and not by memory. Balanced uses about 5.5 GB an hour. The Keybinds page shows the number for your settings. Reclip needs 2 GB of free space to start, and stops and saves when less than 1 GB is left.
- **Sound continues over a still picture.** If both picture and sound stop, Reclip keeps up to 30 seconds of the quiet gap.
- **Unfinished videos end in `.recording`.** After a crash, Reclip tries to recover the complete parts on its next start. You may lose the last few seconds. If it can't recognize a damaged recording, it leaves the file in place.
- **Minimizing the game puts the recording on hold** until you restore it. Closing the game, choosing **Pause** or quitting Reclip saves it. Recording stays with the game it started with.
- Changing the size of the game window continues the recording in a second file. New quality settings apply after you stop.
- Turning off your mic or an app also removes the last few seconds of its sound from the recording. Everything before that is already saved.
- Recordings never count toward the [storage limit](#manage-storage) and are never cleaned up automatically.

In the editor, press **B** and **Shift+B** to [jump between your bookmarks](#long-recordings).

### Quality and memory

| Preset | Maximum height | Target frame rate | Target video bitrate |
| --- | ---: | ---: | ---: |
| Performance | 720p | 30 fps | 5 Mbps |
| Balanced (default) | 1080p | 60 fps | 12 Mbps |
| High | 1440p | 60 fps | 20 Mbps |
| Custom | 480p to 2160p | 30 to 120 fps | 1 to 50 Mbps |

**Custom** starts at 720p, 60 fps and 7 Mbps, which keeps files small and motion smooth. 2160p is limited to 60 fps so other devices can play it. Changing the quality clears the unsaved replay.

These rates are ceilings for small windows. For instance, Balanced targets about 6.9 Mbps at 640 × 360. The recorder sets its output dimensions when capture starts. If a small game launcher grows to fill the screen, save any replay you want to keep, then pause and resume to pick up the larger size.

The recorder tries GPU encoding first. If needed it tries a smaller format, then a CPU encoder capped at 720p30. Check **Settings → Recorder** while recording for the active encoder and resolution. Use **Performance** if game frame times suffer.

The replay slider estimates memory for compressed video, stereo playback and mono mic audio. At target rates with both sources active, 30 seconds on Balanced uses about 54 MB and two minutes on High uses about 335 MB. The microphone adds about 2.9 MB per 30 seconds and each extra app about 5.8 MB. These estimates exclude the programs, graphics surfaces, keyframe alignment and saves in progress. Clips normally start on a nearby keyframe and can include up to three extra seconds. If the keyframe is farther back, the writer can trim the extra footage before saving. That uncommon case takes more time and temporary disk space.

## Microphone and game sound

Open [**Settings → Audio**](audio.png). **Windows default** follows your usual input. Choose a particular mic to keep using it even if the Windows default changes. If it disconnects, Reclip keeps recording the game and retries that mic. **Mic on** means ready for the next recording. **Mic live** means the input is active.

1. When idle or paused, click **Test input** and speak. It shows levels for up to 30 seconds without saving audio. During recording, both meters show incoming sound before processing.
2. **Noise suppression** is on by default to reduce steady fan noise. For a noisy room, enable **Noise gate** and start at **−45 dB**. Raise the threshold toward −35 dB if the fan is still audible in pauses. Lower it toward −55 dB if quiet words disappear. Use **Test with mic** on the Recorder tab to hear the result in a saved clip.
3. Set game and mic volumes independently from 0 to 150%. The active mix and filters apply to the whole replay when you press **F8**. At 0%, that source is omitted from the save. **Turning off the mic or switching inputs clears the old mic audio from the unsaved replay.** Video and game sound keep rolling. Earlier saves and saves already requested stay unchanged.

### Push to talk

To record your mic only while you hold a key, click the button beside **Push to talk** in [**Settings → Keybinds**](keybinds.png), then press and release that key. Any key works except Enter, Backspace, Esc and the Windows key, and so do the middle and side mouse buttons or a controller button. Use the same one as in Discord if you like. The key still reaches the game and every other app.

- **Nothing you say without the key is kept**, in replays and full recordings. Reclip keeps recording for a fifth of a second after you let go, so the last word isn't cut off.
- The title bar shows **Push to talk** while the mic is ready. Windows still shows its microphone icon, because the mic stays open to react at once.
- Choosing a key clears the mic audio that is already in the unsaved replay. It never turns on a mic that is off.
- The key applies to all games. Remove it to record your mic all the time again.
- **Test with mic** and **Test input** work without holding the key.
- If the game runs as administrator, Windows may hide the key from Reclip. Your mic then stays silent in the clip.

### Add Discord, music or another app

With **Audio source** on **Game**, click **Add app** in **Settings → Audio** and pick a program that is playing sound, or browse for its .exe. Add up to six. Each has its own tick, volume and level meter.

- Reclip records only the apps in the list. Unticking or removing one also clears its sound from the unsaved replay. Closing the app keeps what it already played.
- An app's sound includes programs it starts. If one of those is in the list too, it shows **Part of another app** and follows the first app's volume. If you untick it, the first app shows **Can't separate** and isn't recorded either.
- **Not running** means Reclip will pick the app up when it starts. **Part of the game** means the game launched it, so the game's sound already includes it. An app that launched the game also shows **Can't separate**, because recording it would record the game twice.
- For Steam voice chat, choose **Steam chat** instead of Steam.
- Untick **Game** to record only the other apps and your mic.

### Remove your voice after recording

By default, clips have one stereo mix. Turn on **Keep separate audio tracks** before saving to keep a playable mix, the game and your mic in one MP4. The apps you add share a fourth track. At least two of these need recorded audio at nonzero volume. The extra tracks add about 1 MB per 30 seconds on disk. They use the same replay buffer.

Clips with one audio track have no **Adjust audio** button. A note above the timeline explains why and links to the setting. Close the note to hide it. It returns if you turn separate tracks on again. Clips you've already saved keep their single track.

In the editor, click **Adjust audio → Game only → Apply and play**. You can also choose **Mic only** or **Apps only**, or adjust the sliders. Check the result and use **Export MP4** to share one mix. **Copying the original MP4 includes every track**, even when you have turned down the mic in the editor.

## Browse your clips

The gallery shows local MP4s, newest first, under a heading for each month and day. Each day starts on a new row. Hover over a clip for up to five seconds of silent playback. Move away to stop it. The same controls work in the grid and list. **F5** picks up files added outside Reclip and retries missing previews.

- Press **Ctrl+F** to search filenames and games. Words can match in any order. **Enter** opens the first match. **Esc** in the search box clears the query.
- Open [**Filters**](filters.png) to combine one game with a specific date or choose **Today**, **Yesterday**, **Last 7 days** or **Last 30 days**. Reclip uses the original recording date where available and the file's modified date for other MP4s. Click **Newest first** to reverse the order.
- Each game shows its own icon after Reclip has recorded it once. Until then you see a controller. Reclip copies the icon from the game's window to `%LOCALAPPDATA%\Reclip\icons` and downloads nothing.
- Point at a clip to see its buttons. Click the star or press **Ctrl+D** on the selected clip. Choose **Favorites** to show only starred clips. The filters still apply.
- Click the pencil or press **F2** to [rename the MP4](rename.png). The game, recording date and favorite stay with the clip. You can rename in the editor without losing the current trim. Reclip won't overwrite another file.

Click a thumbnail or use the arrow keys and **Enter**. The player opens with the timeline and export controls. Wide windows also show a sidebar for switching clips. Use **← Clips**, **Esc** or **Ctrl+L** to return to the collection.

### Select several clips

Point at a clip and tick the box in its corner. After the first one, clicking anywhere on a clip selects it too. **Ctrl+click** and **Shift+click** work as they do in Explorer, **Shift** with the arrow keys extends the selection and **Ctrl+A** selects every clip shown.

The [bar at the top](select.png) shows how many clips you've picked and their total size. From there you can add them to your favorites, copy the original MP4s to paste somewhere else, or [delete them](#delete-a-clip). **Esc** clears the selection. Clips that a filter hides are never part of it.

### Watch fullscreen

Click the video once to play or pause immediately. Double-click to switch fullscreen and restore the previous play state. If you want to keep a paused clip silent between clicks, use **F**, **F11** or the [fullscreen button](editor.png). Move the pointer to show the [playback controls](fullscreen.png). They hide after about two seconds of playback with the pointer away from the bar.

Press **Esc** to return to the editor or **Ctrl+L** to go straight to Clips. If F11 is your replay hotkey, use **F** during capture.

## Trim and share

The timeline shows 12 pictures, each from the middle of its interval. On the first visit, the start, middle and end fill in first. When you zoom, the old pictures stay at their original times until the new ones arrive. The [preview cache](#preview-cache) lets Reclip show the whole strip together on later visits.

Click the time ruler or drag the orange playhead to inspect any part of a clip. Press **I** to mark the start and **O** to mark the end. You can scrub past either handle to extend a cut. Playback and export use only the selection.

For clips with audio, the [waveform below the pictures](editor.png) helps you find a sound or a quiet gap. Click or drag anywhere on the waveform to scrub. **Adjust audio** updates it to match the applied mix. Muting the player or removing audio from exports leaves the waveform visible. Imported clips without an editable mix show one audio track.

Peaks load in the background. If you see **Waveform unavailable**, you can keep editing or press **F5** to retry. Reclip stops slow reads after a time limit.

### Long recordings

[Bookmarks](long-recording.png) show as small green flags above the timeline. Press **B** for the next one and **Shift+B** for the previous one, or click a flag. Other players that support chapters list them too.

**Scroll over the timeline to zoom in** around the pointer, or press **+** and **−** to zoom around the playhead. Hold **Shift** while scrolling to move sideways. The line below the pictures shows which part you are looking at. Press **0** to see the whole clip again. To cut out one moment, jump to its bookmark, zoom in and drag the handles or press **I** and **O**.

**Ctrl+Z** undoes a trim. **Ctrl+Y** or **Ctrl+Shift+Z** restores it. A drag counts as one change. While the gallery stays open, Reclip remembers the selection, playhead, loop setting and up to 20 changes for the last 32 edited clips. Reopening an edit starts paused. Export the result before closing the gallery or changing folders to keep it.

| Export | When to use it |
| --- | --- |
| **Source** | Keep the original dimensions. An ordinary full clip copies directly. Cuts and editable audio mixes are encoded again. |
| **Compact** | Share a smaller H.264 MP4 at up to 720p30, 3 Mbps video and 128 kbps AAC. |
| **10 MB limit** or **20 MB limit** | Meet an attachment limit. Reclip budgets for the selection, checks the finished size and retries once if needed. It never publishes an oversized result. |
| **10 MB detail** or **20 MB detail** | Keep text and fine detail at up to 1080p30. Appears only when the regular limit would favor smoother motion at a lower resolution. |
| **HEVC** or **AV1** | Try a smaller file if both computers support the format. These can be slow. Reclip checks for both encoding and playback support. An AV1 playback extension alone may leave export unavailable. Hover for the reason. |

**Source** follows the smoothest part of the recording, so a loading screen doesn't lower the frame rate of the action. The menu shows the planned height, frame rate and size. **~** marks an estimate. See the [export menu](export.png). Hover the size beside Export to compare it with the whole original file, including the effect of trimming. For long clips, the hint shows how much to trim for a sharper picture. For example, a 1080p recording with sound can keep 720p at 10 MB by trimming to 44 seconds or less.

A full clip already under a size limit normally copies unchanged, including its original codec and tracks. Reclip clips with editable audio always export with just the chosen mix or silence. Limits count decimal MB. If a file cannot fit, trim it shorter or pick a larger limit.

**Remove audio from exports** strips audio from every new export while checked, even when the whole original would fit. The setting lasts until unchecked or the gallery closes. **M** affects preview sound only. Copying an original MP4 from **Clips** always copies that file as it is.

For imported clips with multiple audio tracks, a notice above the timeline tells you what will be shared. A complete file copy includes every track, even a separate mic recording you might not hear in preview. Re-encoding keeps one track, usually the first, so listen to the result before you send it. Choose **Remove all audio** there to share a silent copy.

**Ctrl+Shift+E** exports and puts the finished file on the Windows clipboard. If you copy something else while it runs, Reclip checks for that change and offers **Copy file** instead. Press **Ctrl+V** in a chat app that accepts pasted files. **Show in folder** lets you drag the MP4 into chat.

The [export progress bar](progress.png) replaces the export controls until the job finishes. It shows the stage, elapsed time, **Cancel** and a percentage when available. If an encoder goes quiet, the clock keeps running and a message explains the delay. You can browse other clips. Closing the window lets the export finish. Files stay local.

## Delete a clip

**Deleting a clip is permanent.** Click the trash icon on a thumbnail or beside the playback controls, or press **Delete** on a selected or open clip. Check the [filename and size](delete.png). **Esc** cancels. **Delete permanently** skips the Recycle Bin and deletes the entire MP4, including footage outside the trim. Separate exports stay in place.

To clear out several at once, [select them](#select-several-clips) first. Reclip shows the names, the total size and whether any are favorites before you confirm. If one of them is in use or read-only, it stays and the others are deleted.

Wait for an export to finish or cancel it first. Reclip checks the identity of the file again before deleting it. If another app has replaced or locked the file, refresh the gallery with **F5** or close the other player and try again.

[Automatic storage cleanup](#manage-storage) still uses the Recycle Bin.

## Manage storage

**Settings → Storage** shows the entire clips folder, even when filters are active. **Automatic cleanup starts off.** To set a limit for this folder, enter a whole number of GB, select **Review limit** and check the list of files before choosing **Enable limit**. Use **Turn off** to stop cleanup.

Only unstarred, unrenamed replays saved by Reclip count. Full recordings don't. The recorder moves the oldest of these to the Recycle Bin as needed while the gallery is closed. It keeps the newest replay even if that one file exceeds the limit. Star clips you want to keep before closing the gallery.

**The folder can exceed the limit.** Favorites, renamed files, imports, exports, recording checks and clips from early builds stay outside the budget. Files in the Recycle Bin still take up disk space until you empty it. Reclip never empties the bin.

Use a local NTFS folder without links or junctions. Reclip keeps favorites, game labels and storage settings per folder under `%LOCALAPPDATA%\Reclip\libraries`. Renaming or moving files outside Reclip can break those associations. If the folder is deleted and made again, a limit set for the old one stays paused until you turn it off and choose it again.

### Preview cache

The first time you browse a clip, the gallery saves its thumbnail on this PC. Opening the clip also saves its timeline pictures and the waveform for the current audio mix. Renaming a clip in Reclip keeps its previews. While the gallery has focus and the visible thumbnails are ready, it can prepare the newest replay's timeline in advance. Closing the gallery stops that work.

**Settings → Storage → Preview cache** shows the space used across all clip folders. The default limit is **128 MB**. Choose **64**, **128**, **256** or **512 MB**, or **Off** to stop saving previews. This limit is separate from the replay storage limit.

**Clear cache** removes saved previews for every folder and keeps the limit you chose. Turning the cache off also clears it. Both leave your videos, favorites and edits alone. Pictures already in memory can stay visible until the gallery closes. If caching is on, previews build up again as you browse.

The files under `%LOCALAPPDATA%\Reclip\previews` contain small images and waveform heights. They can show what's in a video. Reclip removes the matching previews when you delete a clip in the app. If you delete files elsewhere, reopen that folder in Reclip to refresh it. Clear the cache before uninstalling if you want those previews removed.

## Change the color

[**Settings → Appearance**](appearance.png) sets the primary color for the main buttons, checkboxes, sliders and whatever is selected. Pick a ready-made color, drag **Hue**, **Saturation** and **Brightness**, or type a code such as `#5B9DFF`. **White** is the default.

The change applies right away and keeps the replay. Text on the buttons switches between dark and light to stay readable. If a color is too dark to see on the dark background, Reclip shows a lighter version of it.

## Keybinds

| Key | Action |
| --- | --- |
| F8 by default | Save the replay, or add a bookmark during a full recording. Add more keys, buttons and lengths in Settings |
| Alt+F8 by default | Start or stop a full recording |
| F7 by default | Take a screenshot |
| No key by default | Hold to record your mic, once you choose a [push to talk](#push-to-talk) key |
| F1 | View and change keybinds |
| Ctrl+F | Search by game or filename in Clips, or filter Known games and Open windows |
| Ctrl+D | Toggle favorite on the selected or open clips |
| Ctrl+click / Shift+click | Select several clips, or everything in between |
| Ctrl+A | Select every clip shown |
| Ctrl+C | Copy the selected MP4s |
| F2 | Rename the selected or open MP4 |
| Arrows / Enter | Select a clip in the grid or list and open it |
| Page Up / Page Down | Move through the collection one page at a time |
| Space | Open a selected clip, or play or pause in the editor |
| F / F11 | Toggle fullscreen playback |
| Left / Right | Move by one frame, or hold Shift to move a second |
| I / O | Mark the selection start or end |
| Home / End | Jump to the first or last clip, or to an edge of the selection |
| B / Shift+B | Jump to the next or previous bookmark |
| + / − / 0 | Zoom the timeline in or out, or show the whole clip |
| L / R | Toggle looping or reset the selection |
| M | Mute preview audio |
| Ctrl+Z / Ctrl+Y | Undo or redo a trim |
| Ctrl+L | Return to the clip collection |
| Delete | Open the permanent deletion confirmation for the selected or open clips |
| Ctrl+E | Export a new MP4 |
| Ctrl+Shift+E | Export and copy the file on Windows |
| Ctrl+O | Open the clips folder |
| Ctrl+, | Open recording settings |
| F5 | Refresh the gallery or open window list |
| Esc | Clear the selection, exit fullscreen, close the current panel or return from the editor to Clips |

## Updates

Reclip checks GitHub once a day while the recorder is idle. A small banner and the tray menu let you know about a newer release. Close the banner to skip that version. Checks request the public release list and compare versions on your PC. Your clips, game names and settings stay local.

**Click Update to install it.** Reclip downloads the new setup, then closes and reopens by itself. **This stops the app even if it's recording**, so save any replay you want to keep first. A save that is already being written finishes, and so does a full recording. If the new version doesn't start, the earlier one comes back and tells you. Your settings and clips stay in place.

Turn on **Update when Reclip opens** to skip the click. Reclip then looks for a newer release each time it opens and installs it before anything records. It waits about 12 seconds for the check and 90 seconds for the download at most, then starts recording and tries again next time. **Skip and record** ends the wait early. Reclip never closes by itself later on. This is off by default.

Every setup is signed with a key that only the developer has. Reclip refuses a download that doesn't match, even one from the right GitHub page.

**The portable ZIP can't update itself.** Select **View on GitHub**, download the ZIP, quit Reclip from the tray and replace both programs together. To switch to the installed version, run **Reclip-Setup.exe**. It finds your settings and clips, and you can delete the old folder. If Reclip started with Windows, the installed one does from then on. To uninstall, use **Settings → Apps → Installed apps** in Windows. That also leaves your settings and clips.

Open **Settings → Updates** for the installed version, the last check and **Check now**. Turn off **Update reminders** to hide both reminders. That also stops the daily check, unless **Update when Reclip opens** is on. **Check now** still works.

## Limitations and troubleshooting

- Reclip records one capturable window at a time, in SDR. Protected content and some exclusive fullscreen games may show black frames or block capture. Try borderless windowed mode.
- Windows hides the mouse in some fullscreen OpenGL games while their window is captured. On NVIDIA cards, Reclip records the monitor instead while such a game has focus and fills the screen. Notifications that appear over the game can then end up in the clip, and the save overlay may stay hidden, so choose **Sound** or **Both** under **On save**.
- On Windows 11 24H2 and newer, clips of fullscreen OpenGL games such as Minecraft Java can freeze on one picture. On NVIDIA cards, set **Vulkan/OpenGL present method** to **Prefer layered on DXGI Swapchain** and restart the game. It is under **Graphics → Global Settings** in the NVIDIA App, or **Manage 3D settings** in NVIDIA Control Panel. Running the game in a window also helps.
- When switching games, allow a moment for the old encoder to close. Reclip waits an extra 250 ms to reduce [a crash reported on NVIDIA hardware](https://github.com/ihyajb/reclip/pull/2).
- Something went wrong? Look for `recorder.log` and `gallery.log` in `%TEMP%\Reclip`. They list versions, encoder details, errors and crashes, and can include game names and file paths. They stay on your PC, never grow beyond about 1 MB each and may be cleaned up by Windows. Then [open an issue](https://github.com/ihyajb/reclip/issues/new/choose).
- If a crash interrupts a save, Reclip removes the unfinished file from your clips folder on a later start, once it is at least an hour old. An interrupted [full recording](#full-recordings) is repaired instead.
