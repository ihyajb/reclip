# Building and testing Reclip

## Run Reclip

Extract the ZIP and keep both executables together. Double-click `reclip.exe`. It starts the tray process and opens the gallery. A second launch reopens the existing instance. No installer, browser runtime, FFmpeg download or administrator rights are required for the Windows app. Windows 11 N needs the [Media Feature Pack](https://support.microsoft.com/en-us/windows/experience/platform-variants/media-feature-pack-for-windows-n) and a restart. Quit older copies in the tray before updating both executables.

| PowerShell command | Effect |
| --- | --- |
| `.\reclip.exe` | Open the gallery |
| `.\reclip.exe --tray` | Start quietly in the tray |
| `.\reclip.exe --check` | Record the test window and process tone without the microphone |
| `.\reclip.exe --check --with-mic` | Include your selected microphone when enabled |
| `.\reclip.exe --exit` | Quit the recorder and finish any pending saves |

Open **Settings → Recorder** while idle or paused. **Test with mic** saves five seconds of your voice, the moving test window and a quiet tone. With the mic disabled, **Test recording** skips your voice. **Audio → Off** skips the tone too. This diagnostic always limits playback capture to its own process. It saves into your configured clips folder. Close its window early to cancel. See [the compact Windows controls](mic-check.png).

## Check versions and reminders

Open **Settings → Updates**. Compare the installed version with the one beside **Reclip** in the title bar and **Properties → Details → Product version** for each executable. To read both versions in PowerShell without opening the gallery or starting the recorder, pipe the output from these Windows GUI programs.

```powershell
.\reclip.exe --version | Out-String
.\reclip-gallery.exe --version | Out-String
```

1. Press **Check now**. A current build should show the check time and **No newer release found**. With an older installed build, **Update** should appear, and **What's new** should open the matching release page. A portable copy should show **View on GitHub** instead. Nothing should download until you choose it.
2. Close the banner and reopen Reclip. The same version stays quiet, even after another check. The release is still accessible from **Settings → Updates**. A new version can show a fresh reminder.
3. Turn off **Update reminders** and restart. Check that the box stays unchecked, the tray and gallery stay quiet and no automatic request goes to `api.github.com`. **Check now** should still work. Try it offline to verify the error message. A failed check preserves the last successful check time.
4. While recording, switch the setting on or off and try a manual check. Confirm the active encoder and replay length stay intact. Automatic checks wait for recording, shutdown of the capture session and replay writes to finish.

### Test an update

An installed copy updates in three steps. A [helper](../crates/recorder/src/updates/download.rs) downloads the setup and its signed description, and checks the [signature, version, size and hash](../crates/recorder/src/updates/package.rs). The recorder then starts a copy of itself from `%LOCALAPPDATA%\Reclip\update` and closes. That [updater](../crates/recorder/src/updates/apply.rs) keeps both old programs, runs the setup silently and starts the new version with `--after-update`. If it doesn't print `ready` within a minute, the old programs return. `updater.log` and `setup.log` in `%TEMP%\Reclip` record each step.

Test builds can use a local server and a throwaway key, so nothing has to be published. Set both variables only for the build. `Release.ps1` refuses to run with either one.

```powershell
$env:RECLIP_TEST_SERVER = '127.0.0.1:8765'
$env:RECLIP_TEST_KEY = '<128 hexadecimal digits of a test public key>'
cargo build --locked --workspace
```

Serve the release list at `/repos/ihyajb/reclip/releases` and the files at `/ihyajb/reclip/releases/download/<tag>/`. Try these cases with an installed copy:

1. Update from the gallery and from the tray. The new version should open the same way. Update while recording and right after pressing **F8**. The clip should be complete.
2. Turn on **Update when Reclip opens**. Start a known game first, then Reclip. It should restart before it records. Repeat offline and with a slow server. Recording should begin after the wait, or at once with **Skip and record**.
3. Change one byte of the setup, reuse an older signed description or remove a file from the server. Nothing should be installed.
4. Offer a build that exits or hangs with `--after-update`. The earlier version should return, say so and leave that release alone at the next start.

### Preparing a version

Run the [release script](../tools/Release.ps1) twice, with a real game test in between.

```powershell
.\tools\Release.ps1
.\tools\Release.ps1 -Draft
```

The first run raises the version if the current one is already released and commits that change. Use `-Version 0.1.0` to choose one yourself. The [Windows resources](../assets/windows/build.rs), command line, gallery and recorder use that same version. Publishing the draft creates the matching tag, such as `v0.1.0-preview.9` for `0.1.0-preview.9`. A Git tag alone won't trigger a reminder.

The script needs a clean checkout, the MSVC toolchain, [Inno Setup 6](https://jrsoftware.org/isinfo.php) and the private update key. It runs the format, lint and test checks, builds both programs and writes the [setup](../packaging/setup.iss), its signed description, the ZIP, source, checksums and draft notes to `dist`. It stops if a program has the wrong version, contains local folder names or needs the Visual C++ runtime, or if the [notices](../packaging/THIRD-PARTY-NOTICES.txt) miss a crate.

[New-UpdateKey.ps1](../tools/New-UpdateKey.ps1) made that key once. It lives in `.reclip` in the maintainer's user folder, never in the repository, and needs a backup. The [public half](../packaging/update-key.txt) is built into Reclip. **Without the private key, installed copies can't accept another update** and everyone has to run a new setup by hand.

Test the setup and the ZIP, then edit `NOTES.md` beside them. **-Draft** needs the [GitHub CLI](https://cli.github.com/). It pushes `main` and uploads the same files as a draft. Review and publish the draft on GitHub soon after, since the README already describes the new version. Its download links always point to the latest published release.

The [checker](../crates/recorder/src/updates.rs) compares [semantic versions](https://semver.org/) in the first 100 public [GitHub releases](https://docs.github.com/en/rest/releases/releases#list-releases). It skips drafts and invalid tags. A preview accepts stable and prerelease versions. A stable build skips both prerelease tags and releases marked as prereleases on GitHub. The highest eligible version wins regardless of publication order. The [release link](../crates/core/src/updates.rs) is built from the validated tag and a fixed repository URL.

On Windows, a short-lived [copy of the recorder](../crates/recorder/src/updates/query.rs) uses [WinHTTP](../crates/recorder/src/updates/winhttp.rs). It runs at lower priority and exits after returning a small comparison result through a private pipe. The recorder stops that copy on cancellation, shutdown or a 25-second timeout. Linux development builds use `curl`. Automatic checks are on by default. The first eligible check waits at least 15 seconds after launch. Later attempts wait 24 hours, including across restarts. Reclip caches the result, dismissal and [conditional request](https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api#use-conditional-requests-if-appropriate) tag separately from preferences in `%LOCALAPPDATA%\Reclip\updates.json`. An installed version change invalidates that comparison. No sign-in or GitHub token is needed.

The default tests use local data. Run the optional live test separately when online. It makes two requests to the public repository and expects GitHub to confirm that the release list hasn't changed.

```powershell
cargo test --locked -p reclip-recorder github_conditional_check -- --ignored
```

## Logs

The recorder and gallery write `recorder.log` and `gallery.log` to `%TEMP%\Reclip`, with one older file each after 512 KB. The [log](../crates/core/src/log.rs) covers starts, state changes, the encoder, saves, warnings and panics. A native crash inside Windows or a driver leaves no line of its own. A start without a preceding **Quitting** points to one, or to Windows shutting down. Check Windows Event Viewer for the module. Logs can include game names and file paths. Review them before attaching one to a public issue.

With Reclip closed and **F8** free, this test records a temporary window with the real encoder, freezes, minimizes, restores and closes it, and checks what stays savable.

```powershell
cargo test --locked -p reclip-recorder interrupted_footage -- --ignored
```

It also makes a short full recording across a minimize. For a longer one, this test records a window that plays a quiet note, without the microphone, and checks the length and that the sound has no gaps. It takes a minute. Set `RECLIP_RECORD_SECONDS` for more and watch the process meanwhile.

```powershell
$env:RECLIP_RECORD_SECONDS = '600'
cargo test --locked --release -p reclip-recorder a_long_recording -- --ignored --nocapture
```

## First run on a gaming PC

1. Choose an empty clips folder. Change the microphone, save key and **Start with Windows** on the empty page and check that Settings shows the same. Run **Test with mic** and say a few words. Check that the stripe moves in the saved video. Listen for your voice and a short tone. The result reports mic and playback sound separately, along with the encoder, H.264 profile, compression mode, bitrate and frame timing. These measurements describe the small test window. Game recording can behave differently.
2. Open a game in borderless mode. Confirm **Settings → Recorder** names the correct game and shows an encoder. If needed, add its executable under **Open windows**. Check that closing the gallery leaves the tray icon active. On an NVIDIA PC, also try a borderless OpenGL game such as Balatro. The mouse should stay visible while recording, in the game and in the clip. Switch away and back and check that no other window ends up in the clip.
3. With the replay set to 20 seconds, press **F8** after a few seconds and again after 25 seconds. Right-click the tray icon and choose **Open clips folder**. The second file should be selected. Open both files. Expect a short first clip and roughly 20 seconds in the second. Listen for sync on a visible sound cue.
4. Alt-tab to another app, minimize the game, restore it, then close it. Reclip should keep the game as its source across an ordinary alt-tab, suspend on minimize, refill after restore, and return to idle when the last known game closes. While minimized and after closing, the status should say the last replay is ready. Press **F8** once each time and check the saved footage. A second press should do nothing until new footage arrives. Test **Pause** and **Resume** in the tray. Pick a window by hand under **Open windows**, switch to another virtual desktop and back. The status should say the last replay is ready, then recording should resume by itself.
5. Open **Keybinds** with **F1**, click **F8**, press another free key and check that the replay stays full. Add **Alt+F10** with 30 s and a side mouse button. Save with each and compare the lengths. With an Xbox-compatible controller, record a two-button combo too. Remove every save key and confirm the tray can still save. If another app owns F8, check the warning, try F9 and verify the selected key after restarting.
6. With **Game** selected and **Record microphone** unchecked, play a separate sound in another process. Only the game and its children should be audible. With **All apps**, repeat the check, then switch the default output from speakers to a headset during play. Test a 44.1 to 48 kHz change if possible. Check for silence, gaps or drift. A PC that requires the fixed-device fallback may need pause and resume after switching.
7. Compare the same in-game scene with recording paused, then with **Performance** and **Balanced**. Keep the gallery closed for all three runs. Check frame times, GPU video encode load, CPU load and memory once the buffer is full. Include a game without a frame cap that uses the whole GPU. Its clip should stay smooth, and `recorder.log` should say **GPU priority: Realtime**. Repeat at 120 seconds and press F8 during play.

If the game fails to record, check whether the built-in test works, whether Windows can capture the game in windowed mode, and which encoder Reclip selected. Note the exact message, Windows edition, GPU and driver version, resolution and preset. Keep personal paths and unrelated window titles out of bug reports.

## Check the rolling replay and capture border

1. Set **Replay length** to 30 seconds. Record a window with a visible running clock and continuous motion. Use **Save replay** or **F8** at 30, 34, 60 and 64 seconds. All four files should cover about 30 seconds, allowing a little extra time at a keyframe. Check that the second file includes the first clip's final 26 seconds and the next four. A save takes its snapshot at the time of the request, even when another file is still being written.
2. Repeat with a window which changes only a couple of times a second. With a driver that spaces out keyframes, saving may take longer. Use **Save again** or **F8** while the first file is being written. Check both results. A third save must wait for one to finish. A genuine interruption of more than three seconds, a minimized target, a new encoder or another game begins a new replay. Until its first keyframe arrives, saving returns the earlier footage. **Pause** and a change of audio source discard it.
3. With a window you have permission to record, select **Settings → Recorder → Hide capture border**. Accept or deny the Windows request if prompted. Verify the live replay time continues. If allowed and no other recorder requires the border, check the outline clears, then disable the option and check the outline returns. Denial should leave capture running. Use **Windows settings** next to the checkbox to check the machine's screenshot border permissions. On a managed PC, leave policy in place.
4. On NVIDIA, use a fullscreen OpenGL game that switches to desktop duplication. Put distinct, harmless markers on two equal-resolution displays. Move the focused game with **Win+Shift+←** or **Win+Shift+→** without first switching apps. Save before and after. The old desktop should never appear in the clip. Repeat with different display scales, an Alt+Tab, and a return to windowed mode.

## Check a full recording

1. In a game, press **Alt+F8**, press **F8** twice at moments you can recognize and stop with **Alt+F8** after a few minutes. The overlay should confirm each press. Play the file and check that picture and sound match at the start and the end. In the editor, **B** should land on both moments.
2. Record again, minimize the game for ten seconds, restore it and stop. The file should continue where it left off. Resize the game window during another recording and expect two files.
3. Record again and end **reclip.exe** in Task Manager. Start Reclip. The `.recording` file should turn into an MP4 that plays up to the last few seconds.
4. Mute the mic while talking during a recording. Your voice should stop a few seconds before the click at most, and never continue after it. Close the game during a recording. The file should be saved by itself.
5. Record with a game that uses the whole GPU and compare its frame times with the normal replay. `recorder.log` shows any change of GPU priority.
6. Keep the picture still for over 35 seconds with continuous game sound and microphone input. Drop a bookmark, mute the mic, resume motion and stop. Check playback, timestamps and the separate tracks. Repeat with a minimize and restore. The minimized interval should be absent.

## Check the microphone

1. Use headphones to isolate your voice from the output. Enable **Record microphone** and start a recording with a window you have permission to capture. The title bar should change from **Mic on** to **Mic live**. Say a word while making a visible gesture. Press **F8** and check both the game and voice for sync.
2. Turn the mic off in the title bar or tray while recording and save again immediately. The second replay should retain the picture and game sound for the full interval. The microphone signal should be absent throughout. The first file should be intact. Turn the mic on again, speak and save. Only the new portion should contain mic input.
3. Unplug the mic, switch default inputs or temporarily deny desktop microphone access. A lost input should leave video and playback capture running. Check the mic status, restore access and wait for a retry. Confirm a quiet mic stays connected. Set **Audio → Off** and confirm silent files. Check mute persistence by quitting from the tray and launching again.
4. In [**Settings → Audio**](audio.png), pin a headset and change the Windows default to a different input. **Test input** should show only the headset. During the test, change tabs, minimize the gallery or open the input picker. Check that the test stops. Try again and wait for automatic shutoff after 30 seconds. No file should appear.
5. Try **Test with mic** in the Recorder tab with a steady fan. Include a pause, a soft first syllable and normal speech. Compare suppression off and on. Add a gate at −45 dB, raise it until the pauses sound clean and lower it again if words cut out. The meters show the raw input. Listen to saved clips for the result of the filters.
6. Save with both sources audible and **Keep separate audio tracks** on. Verify that the original opens on its combined track in your normal player. In Reclip choose **Adjust audio → Game only**, check the preview and export both a full clip and a cut. Both copies should contain just game audio, including when you choose **Source** or a size limit. Try **Mic only**, a custom mix, both sliders at 0% and **Remove audio from exports**. The last two should have no audio streams.
7. Change the recording volumes in an active session and verify that the new settings apply to the entire next save. Check that 0% mic volume omits the mic track even if separate tracks are on. Restoring the level can bring back buffered input. **Mic off** discards that input instead.
8. Open a clip with one audio track. The note above the timeline should match your settings: separate tracks off, on with one source, or on with two. Close it and restart Reclip. It should stay hidden until you turn separate tracks off and on. Silent clips should never show it.

### Check push to talk

1. Choose a key under **Settings → Keybinds → Push to talk**. Try a letter, **Left Alt**, **Caps Lock**, a side mouse button and a controller button. Each should appear after you let go. A key that saves, records or takes screenshots should be refused.
2. Record a game. Say one sentence without the key and one while holding it, then press **F8**. Only the second should be in the clip, without a click at either end and with its last word complete. Check that the game and voice chat still react to the key. Repeat during a full recording.
3. Talk without a key set, then choose one and save. The earlier words should be gone. Remove the key and check that the mic records all the time again. Turn the mic off and check that holding the key records nothing.
4. Run **Test with mic** with a key set. Your voice should be audible without holding it.

## Check screenshots

1. Press **F7** in a game larger than your clip quality. Check the confirmation and the picture, its size, colors and folder. Repeat during a full recording, in a paused game that stands still and in a fullscreen OpenGL game.
2. Press it several times quickly. Each file should be complete and have its own name. The replay should have no gap.
3. Choose another folder while recording and take one more. Minimize the game and press **F7** in another program. That program should get the key.

These tests need a desktop. They open small windows and check the size, folder and unbroken replay.

```powershell
cargo test --locked -p reclip-video -- --ignored --test-threads 1 a_screenshot
cargo test --locked -p reclip-recorder -- --ignored --test-threads 1 a_screenshot
```

## Check detection, startup and feedback

- Try an [included game](games.md) and one you add yourself. Verify that an edited Preview 6 list survives the upgrade. **Add missing games** should restore the defaults without duplicating the existing names.
- Open Minecraft Java Edition or another game in a small window and let it record. Maximize it. After about a second **Settings → Recorder** should show the larger size and the replay should fill again. Save and check that the clip is sharp.
- In **Settings → Recorder**, choose **On save → Overlay**. Focus a windowed or borderless game. Save with the gallery closed, then minimized. Check for the [Reclip logo, Clip saved and the saved duration](save-overlay.png) near the top left of the game. Keep playing and click through it. The game should retain focus. Save again before it disappears and check for a single updated popup. Repeat on a second display at another scale. Check that both lines are clear and the duration fits even on a 120-second save. Check that a subsequent recording of the game excludes the popup.
- With the gallery in front, the interactive **Show in folder** toast takes its place. **Sound** should play a tone alone, **Both** should include both cues and **Off** should suppress both. A failed write should still show an error without a success cue.
- **Start with Windows** is optional. Enable it, sign out and sign back in. Only the tray should open. Turn it off and check the next login. The [startup entry](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys) uses the current user's Run key. Disable it before moving the portable folder.

## Check the gallery

1. Open a folder with enough clips to scroll. Confirm the grid starts newest first with no active player, that each month and day starts a new row under its own heading. Try mouse wheel, scrollbar, arrows, **Enter**, **Home**, **End**, list view and reversed sort. Open a clip near the end. Resize from four columns to two while in the player. Press **Esc** or **Ctrl+L** and check the same file remains visible.
2. Drag both handles, then click the ruler just outside the selection. Press **I** or **O** to extend the cut. **Space** should play only the selection. Switch clips and return to the original after a new save. Its trim, loop state, playhead and undo history should return paused. Start an export and go back to Clips. Confirm the progress row and Cancel stay available, and that the original file is unchanged.
3. In **Settings → Recorder**, drag the replay slider to 120 seconds and press the left arrow once. Check for 119 seconds. Try the 20-second preset and confirm all controls remain reachable at minimum window size.
4. Disable automatic detection and select a window manually. Pause and resume with that window open. Pause again and close the window. Resuming should leave Reclip idle. Restore automatic detection if desired.
5. Drag the title bar and double-click its empty space. Try minimize, maximize, restore and close with the editor and with settings visible. On Windows 11 try snapping, then restoring across displays at different scales. Pressing the title bar buttons should leave the trim unchanged. Closing the gallery leaves the recorder in the tray.
6. Use a clip with motion across the whole recording. Compare the middle of each of the 12 timeline cells with the picture at the playhead. Switch clips, minimize the window and try a rename while thumbnails are still loading. Frames from a previous clip must never fill the new strip. A scene that actually stays still can have matching thumbnails. The optional `all_twelve_timeline_cells_seek_independently_between_keyframes` test exercises 12 different pictures in one long group of frames. Windows uses individual frame requests to avoid [a reported problem with repeated batch thumbnails](https://github.com/microsoft/WindowsAppSDK/issues/5049).

7. Record a game that has no icon yet, then refresh. Check that its own icon replaces the controller on clips, headings and [**Filters**](filters.png). Pick a game by pattern in **Settings → Known games**, such as `Game_*.exe`, and confirm it starts buffering. Open Minecraft Java Edition next to another Java app and check that only Minecraft records and that its clip is named Minecraft.

### Preview cache

Use a disposable library with eight moving clips and one favorite. **Clear cache** affects every folder for the current account, so use a separate test account if you want to keep existing previews.

1. In **Settings → Storage**, clear the cache and choose 128 MB. Close and reopen the gallery. Let the cards finish and open a clip with audio. Wait for all 12 timeline images and its waveform. Record the time from launch to the last thumbnail and from clicking the clip to the last timeline image.
2. Close just the gallery, reopen it, toggle Favorites five times and open the same clip. Compare the same intervals. Look under `%LOCALAPPDATA%\Reclip\previews` for eight `.card` files plus a `.strip` and `.peaks` for the clip. A recently saved replay may have a strip too. Check that unchanged hits keep their modification times.
3. Save while the grid is active, then open that replay partway through preparation. Early frames should appear without starting over. Zoom, pan, switch clips quickly, enter fullscreen and open Settings. Return to the editor and check the timestamps and waveform. Change the applied audio mix and check that the peaks change with it.
4. Use a disposable clip to test renaming, replacing and deleting it. A successful in-app rename should reuse the images and keep the usage total unchanged. A replacement with the old name should get its own images. Corrupt one test preview with the gallery closed. It should rebuild from the MP4. Neither operation should affect a different folder's cache.
5. Choose **Off**, close immediately, then reopen. Check that Off persists and that browsing creates no new preview files. Return to 128 MB, browse again, then try **Clear cache**. The choice should persist and the original videos should stay intact.

### Fullscreen playback and waveforms

Click the picture once in the editor and in fullscreen. Compare its response with the play button and **Space**. Follow a single click immediately with **Space** and check that no late toggle arrives. Double-click at different speeds while playing, paused and paused at the end of a trim. The first click may briefly change playback. The second should bring back the original play state and exact paused position.

1. Pause inside a non-default trim. Enter [fullscreen](fullscreen.png) with the button, **F** and **F11**. Check that the playhead stays still. Use **Esc** to return to the same edit. Try restored and maximized windows, mixed display scales, then **Ctrl+L** to go directly to Clips. Use **F** if the recorder has registered F11.
2. Play a loop. The controls and pointer should hide after about two seconds. Move the pointer, hover over the controls, mute and adjust volume. Scrub inside the selection while playing, then again while paused. Check that playback resumes only for the first drag. Pressing **Delete** in fullscreen should leave the clip alone.
3. Record distinct game and microphone sounds in an editable clip. Compare the [waveform](editor.png) for **Recorded mix**, **Game only**, **Mic only** and a custom balance after applying each. Seek to a peak and listen. Change preview volume or mute and confirm the peaks stay put. Trim around one sound, export and listen to the output.
4. Try a video without audio, a silent audio track, a very short sound, an imported track with a delayed start and an unsupported audio stream. Expect no lane for a video without audio, a flat line for silence and usable trim controls if analysis fails. Reclip skips waveforms over an hour. Switch clips, minimize, rename a disposable clip and quit while analysis is busy. Check for stuck threads, locked files and peaks from a previous mix.

### Find, favorite and rename

1. Try [**Filters**](filters.png) on both grid and list. Pick a game and a recording day, then press **Ctrl+F** and enter words from both a game and a filename. Try reversing the order, removing just the date and clearing all filters. A zero count should keep the search box and clear action reachable.
2. Leave the pointer over a thumbnail. Expect a short muted preview that stops after five seconds. Move quickly across a row, leave the window, open Settings or minimize. Playback should stop each time. Check that only the selected clip plays sound when opened.
3. Star two clips in quick succession using **Ctrl+D**, close the gallery immediately, then reopen it. Verify both in **Favorites**. Open one, remove the star and make sure the editor stays open. Returning to Clips should leave just the other favorite.
4. Make a trim, then press **F2**. Try an existing filename, a reserved Windows name such as `CON` and a valid Unicode name. Confirm the successful rename changes only the filename, keeps the current trim and leaves the clip under the original game and date. Search for the new name and verify the existing star after restart. Test a file open in a second player and try again after releasing its lock.
5. Open a folder with eight clips and star one. Let all eight thumbnails load. Toggle Favorites on and off, search, switch views and refresh. The same eight pictures should reappear immediately. Replace one hidden video with a different-size MP4 at the same path, refresh with **F5** and check only its thumbnail changes. Scroll through a much larger folder and expect older thumbnails to load again as the cache fills.

### Replay storage limit

Use a separate local NTFS folder with disposable clips. Keep the Recycle Bin enabled on that drive.

1. Save enough new replays to exceed 1 GB. Add a copy through Explorer, create an export, rename one original and star another. Check **Settings → Storage** with a filter applied. The total should include the whole folder. **Off** should leave every file in place.
2. Enter **1 GB** and review the plan. It should list only older unstarred, unrenamed original replays. Select **Back** and confirm the limit is still off. Then enable it. The files should remain while the gallery is open. Try starring a planned clip to protect it and review again.
3. Close just the gallery. Check for the planned files in the Recycle Bin. Reopen the gallery and verify that protected files and the newest original are still playable. Restore a file from the bin, press **F5** and turn the limit off. Reclip never empties the bin.
4. Try two different clips folders. Their stars and limits should stay independent. Try opening the same folder through a junction. Automatic cleanup should be unavailable on that route. If a drive goes offline, reconnect it and refresh before testing a new limit.

### Manual deletion

**Use disposable copies only.** Starting with Preview 9, manual deletion is permanent. Preview 8 moved the clip to the Recycle Bin.

1. Put two sample MP4s and a separate export in a local NTFS clips folder. Star one sample and trim it in the editor. Press **Delete** and check the [filename, size and warning](delete.png). Cancel with **Esc**. Both the MP4 and the trim should be intact.
2. Reopen the dialog. Choose **Delete permanently**. The complete selected MP4 and its star should disappear, even after a refresh or restart. Check that the file never reached the Recycle Bin. The other sample and export should remain unchanged. Repeat from the grid and list with fresh copies.
3. Replace a sample in Explorer while its confirmation is open. The [manual delete operation](../crates/core/src/library/delete.rs) should refuse to delete the replacement. Check read-only files, a locked clip and a junction too. Release the lock, refresh the gallery and try again.

4. Tick three copies in the grid, then try **Ctrl+click**, **Shift+click**, **Shift** with the arrow keys and **Ctrl+A**. Check the count and total size. Change a filter and confirm that hidden clips leave the selection. **Ctrl+D** should star them all, then remove every star. **Ctrl+C** should paste each MP4 in Explorer.
5. Select a favorite, a read-only copy and one that another player has open, then press **Delete**. The dialog should mention the favorite and the read-only file. After you confirm, only the files that could be deleted should be gone. The rest stay selected.

### Recover a file from automatic cleanup

Only the storage limit uses the [Recycle Bin operation](../crates/core/src/library/recycle.rs). Restore the MP4 in Explorer, press **F5** and star it before closing the gallery to protect it from the next cleanup. Reclip keeps a temporary hard link while waiting for the [Windows shell to confirm the move](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperationprogresssink-postdeleteitem).

After a forced shutdown during an automatic move, check the clips folder for a file named `.reclip-restore-*.mp4`. Reclip omits these recovery links from the gallery. If the original is missing, give the recovery link a new filename without the leading dot, then press **F5**. Keep it until you verify the original or a restored copy plays.

## Check sharing

Use a saved clip to check playback and timeline controls without opening a game. Copy any MP4 to the active clips folder and press **F5**. Use a longer, high-motion recording for size tests.

1. Set **I** and **O** between keyframes. Try a drag and several keyboard edits. Check **Ctrl+Z**, **Ctrl+Y** and **Ctrl+Shift+Z**. An entire drag takes one undo. Confirm **R** is also undoable.
2. Export **Source**, **Compact**, **10 MB limit** and **20 MB limit**. Hover the size beside Export to see the estimated change from the original file. On a 120-second 1080p clip with audio, check for a hint to trim to 44 seconds for 720p at 10 MB, or 88 seconds at 20 MB. Removing audio should raise the thresholds to 47 and 94 seconds. Compare the displayed sizes with file properties. The hard limits are 10,000,000 and 20,000,000 bytes. A complete, already-small source should copy unchanged unless it has editable Reclip tracks or you remove audio. Check a sharp motion cue at the cut and listen for sync.
3. Use about 30 seconds of 1080p60 footage larger than 20 MB. Compare **20 MB limit** with **20 MB detail** in motion and on text. The detail choice disappears when the two plans would be the same. Open the optional codec rows to see availability. If available, check the result on the intended recipient's player.
4. Toggle **M** and verify that the next export still has sound. Check **Remove audio from exports**, export again and confirm it contains no audio track. Uncheck it when finished. With an imported MP4 containing several audio tracks, compare a full **Source** copy with a cut. Expect all tracks on the copy and only the first on the cut. Test **Remove all audio** in the notice above the timeline. The clip library's file copy action always copies the file as stored.
5. Start a long encode, open another clip and check the progress row by the export controls. Look for the codec, elapsed time, progress when available and a waiting message after eight seconds without an encoder update. A size retry has its own label. Click **Cancel**. Check the source, destination folder and clipboard. No partial MP4 should appear. A busy driver can take time to stop. Start a second export and close the gallery. This time the export should finish.
6. Press **Ctrl+Shift+E** and paste into an empty Explorer folder. Repeat, but copy other text before the encode finishes. The newer clipboard content should remain. Switch the clips folder and confirm the change survives restart.

## Measure a game locally

The optional [PowerShell script](../tools/Measure-Reclip.ps1) samples one running process once per second by default. Start Reclip first and close any recording check. Run from the repository root. Keep the scene, display settings, frame cap and game version fixed. Use new CSV filenames on each run.

```powershell
.\tools\Measure-Reclip.ps1 -Seconds 30 -Gpu -PrivateWorkingSet -Csv .\paused.csv
.\tools\Measure-Reclip.ps1 -Seconds 30 -Gpu -PrivateWorkingSet -Csv .\balanced.csv
.\tools\Measure-Reclip.ps1 -Gallery -Seconds 15 -Gpu -PrivateWorkingSet -Csv .\playback.csv
.\tools\Measure-Reclip.ps1 -Seconds 7200 -IntervalSeconds 10 -PrivateWorkingSet -Csv .\session.csv | Out-Null
```

Pause recording for the first sample. For the second, resume on Balanced, close the gallery and wait for the replay to fill. For the third, reopen the gallery and play a clip. Repeat each condition and compare the same scene with Reclip fully quit using your game's frame-time graph. This script records **Reclip's process cost**, so the game itself, drivers, other processes and frame-time impact need separate measurement.

Use the last command for a two-hour [recorder session](recorder-soak.md). `-Seconds` accepts up to 86,400 seconds and `-IntervalSeconds` accepts 1–600. The CSV gets each row immediately, including process ID, thread count and handle count. Ctrl+C preserves completed samples. Compare several minutes after the replay has filled to the same scene near the end, separating active saves from idle periods. Sample the gallery in a second terminal with `-Gallery` and a different CSV.

- `CpuOneCorePct` measures CPU time as a percentage of one logical processor. It can exceed 100% when threads run concurrently. `CpuMachinePct` divides that figure by the number of logical processors available to PowerShell.
- **-PrivateWorkingSet** adds `PrivateWorkingSetMiB`, the RAM currently resident for this process alone. `WorkingSetMiB` includes shared pages. `PrivateMiB` measures committed private memory, which can include pages outside RAM. See [Windows memory counters](https://learn.microsoft.com/en-us/windows/win32/memory/memory-performance-information). Memory readings use MiB (1,048,576 bytes). Blank readings mean unavailable.
- **-Gpu** queries Windows [GPU engine counters](https://devblogs.microsoft.com/directx/gpus-in-the-task-manager/) for the selected PID. Columns report the highest utilization in each category. Engines overlap, so do not sum their percentages. Blank means unavailable or absent. Omit optional counters if the providers are slow. This script measures engine activity only. For VRAM comparisons, see Microsoft's [notes on inaccurate per-process GPU memory readings](https://learn.microsoft.com/en-us/troubleshoot/windows-client/performance/gpu-process-memory-counters-report-wrong-value).
- The script writes no process names, game titles or recording paths into the CSV. It never uploads results. Choose an unused destination to avoid overwriting an earlier run.

## Build from source on Windows

Use current stable x64 Rust with the MSVC toolchain, the Visual Studio C++ desktop build tools and a Windows SDK with `fxc.exe`. These commands run locally from the repository root in a Developer PowerShell.

```powershell
cargo build --locked --release --workspace
.\target\release\reclip.exe
```

Build both binaries together so the recorder can find the gallery beside it. The MSVC build uses the SDK's delay-load support for Media Foundation and WinHTTP. For a GNU cross-build, the [target configuration](../.cargo/config.toml) needs LLVM's `llvm-dlltool` and LLD alongside the MinGW compiler. If GPUI cannot find the SDK shader compiler, set `GPUI_FXC_PATH` to the full path to `fxc.exe` and rebuild. The release profile uses thin link-time optimization, which makes the first build slower and the executables smaller.

```powershell
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

Run the Windows-only device checks on an interactive desktop with Reclip closed and F8, F9 and Alt+F9 free. The video tests include real hardware and software H.264 negotiation. A missing encoder can fail its corresponding test even if the other path works.

```powershell
cargo test --locked -p reclip-video win:: -- --ignored --test-threads=1
cargo test --locked -p reclip-recorder tray_hotkey_lifecycle -- --ignored
cargo test --locked -p reclip-recorder save_overlay_replaces_the_previous_popup_and_expires -- --ignored
cargo test --locked -p reclip-recorder restore_invalidates_cached_window -- --ignored
cargo test --locked -p reclip-recorder lists_running_apps -- --ignored
cargo test --locked -p reclip-recorder chosen_apps -- --ignored
```

The last one plays three quiet notes from separate programs: a test game, a chosen app and another app. It checks that each recording contains only its own note, then saves, plays back and exports three-track and four-track clips. It includes the 0.1 layout, whose mix and game tracks look alike to Windows.

The separate ignored test `copied_file_survives_worker_exit` replaces the Windows clipboard. Run it only on an isolated test desktop.

The media fixtures require `ffmpeg` with libx264 and `ffprobe` on PATH. They create short synthetic videos, cut between keyframes, check timestamps and audio, and independently decode the MP4s.

```powershell
cargo test --locked -p reclip-media --test mp4 -- --ignored --test-threads=1
cargo test --locked -p reclip-gallery a_real_saved_replay -- --ignored
cargo test --locked -p reclip-recorder sound_continues_across_a_still_picture -- --ignored
cargo test --locked -p reclip-recorder mp4_roundtrip -- --ignored
cargo test --locked -p reclip-recorder mic_only_and_mixed -- --ignored
cargo test --locked -p reclip-video cuts_decode -- --ignored
```

### Compare exports with the local Windows codecs

```powershell
cargo run --locked --release -p reclip-media --example compare -- --codecs
cargo run --locked --release -p reclip-media --example compare -- --codecs .\game.mp4 .\copies
```

The first command lists optional codec support. The second reports dimensions, fps, duration, audio, size and elapsed time for each applicable choice. It includes a detail variant when the selection supports it. Omit **--codecs** to skip HEVC and AV1, or omit the output directory to discard temporary copies. Use a local clip you are comfortable testing. Results depend on the installed drivers and codecs.

### Linux development

Non-Windows builds are a development environment for the gallery, media and replay tests. The Linux gallery uses X11, FFmpeg and SDL2. It does not capture games. Run the offline Linux suite, including FFmpeg integrations, with `SDL_AUDIODRIVER=dummy cargo test --locked --workspace -- --include-ignored --skip github_conditional_check`.

## How the recorder works

- [Window selection](../crates/recorder/src/selection.rs) matches executable names and rechecks the process ID and window handle. While idle in the tray, the recorder compares the foreground handle every 750 ms and checks for background launches every six seconds. The active capture cache also checks minimization and PID. Only the visible Open windows picker requests other window titles. The recorder skips the capture pipeline when there's no target.
- [Video](../crates/video/src/win) binds [Windows Graphics Capture to a window](https://learn.microsoft.com/en-us/windows/win32/api/windows.graphics.capture.interop/nf-windows-graphics-capture-interop-igraphicscaptureiteminterop-createforwindow). The preferred path scales the D3D11 texture into an NV12 surface for a hardware Media Foundation H.264 encoder. If the encoder falls behind, it skips frames to bound latency.
- [Audio](../crates/recorder/src/platform/audio.rs) captures WASAPI [process loopback](https://learn.microsoft.com/en-us/windows/win32/api/audioclientactivationparams/ns-audioclientactivationparams-audioclient_process_loopback_params) or the default output, plus a separate mono stream from the selected input when enabled. The two streams use independent [packet timestamps](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer) aligned with the video clock. A missing microphone never changes the playback source. When a device reports invalid timestamps, the [fallback clock](../crates/recorder/src/platform/audio_clock.rs) uses consecutive audio frame positions. A discontinuity, a gap or more than 20 ms of skew resets the estimate. A [manual-reset event](https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-createeventw) also forwards mute to the separate recording check.
- [Replay](../crates/recorder/src/replay.rs) groups video packets by keyframe and bounds retained media by time, count and bytes. F8 takes a snapshot of shared packet references. A lower-priority [writer](../crates/recorder/src/mux.rs) mixes the centered microphone with stereo playback one block at a time, encodes the result as one stereo AAC track and normally packages the existing H.264 stream. [Mic processing](../crates/recorder/src/mic_filter.rs) runs before volume and mixing. Optional [editable audio](../crates/recorder/src/mux/split.rs) reuses the same PCM blocks for the two additional AAC tracks. The gallery [checks the layout](../crates/media/src/split.rs) before using [Windows media compositions](https://learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/media-compositions-and-editing) to preview and export a chosen mix. When a keyframe is too far back, it decodes from a temporary input, cuts away the excess and stages the result on the destination drive. Temporary files are removed on normal completion and handled errors. A forced process kill can leave a temporary file behind. Publication never overwrites an existing file. One additional save may wait behind the active write.
- [The GPUI gallery](../crates/gallery/src) lives in its own process. It exchanges state and commands with the recorder over standard pipes. [Windows playback and editing](../crates/media/src/windows) use native media APIs. The grid and lists only render visible rows. Opening a clip starts its player and timeline. Going back drops the player and strip while keeping recently used thumbnails, peak arrays and edits in memory. See the [gallery measurements](research.md#preview-9-gallery-memory).

## Preview verification

### Preview 9

The local offline suites passed **240 tests on Linux** and **232 Windows x64 tests under Wine 11**, including five separate graphics and desktop checks. The live GitHub conditional request test also passed on each platform. Formatting, Linux Clippy and Windows MSVC Clippy passed. The Windows ZIP used the GNU toolchain and LLD. Both programs reported `0.1.0-preview.9` in their resources and command output. We verified imports, behavior with missing media components, tray startup and shutdown, archive contents and sample decoding. The gallery version check used Wine with replacement ICU support.

- The [recorder runs](recorder-soak.md) cover 24 simulated hours per replay length on each platform, continuous recording with virtual sources, repeated saves and 100 short sessions. The [gallery measurements](research.md#preview-9-gallery-memory) include 1,000 Favorites round trips, 34 fullscreen cycles and 26 editor reopens. The PowerShell sampler wrote each row while running and reported missing counters while testing with real Linux processes and simulated Windows counters.
- In the Linux development gallery, a three-track recording produced different peaks for game, mic and recorded mix. Returning to the recorded mix reused its peaks. Trimming at two waveform positions exported one audio track with 5.27 seconds of video. The original bytes were unchanged. A blocked development decoder was cancelled before renaming and permanently deleting a disposable file.
- The Windows gallery under Wine used test-only compatibility changes and substitute frames. Checks included 100% and 150% scaling, restoring a maximized window, cursor hiding, fast and slow double-clicks, seeking and repeated entry and exit. We tested the Windows waveform reader separately against real recordings.

Preview 9 also includes the fixes made after Preview 8. The following checks were performed on that earlier build.

- The Linux gallery showed all 12 numbered intervals of a 30.92-second, 58 fps clip with a single keyframe. Delaying each seek also exercised switching, renaming and permanently deleting a clip while its timeline was loading.
- Under Wine, the Windows recorder saved prerecorded H.264 with the replay hotkey. The overlay stayed over the test game at 100% and 150% display scaling, let clicks through and disappeared after 2.7 seconds. A failed save produced no success message.
- The Windows gallery used the same test-only compatibility changes as Preview 8. Cancelling a delete, replacing a file during confirmation and holding a lock that prevented deletion all left the file intact. Native Windows thumbnail decoding, exclusive fullscreen and capture exclusion still need a Windows PC.

The next hardware pass should check real game capture and frame times, GPU and codec behavior, audio timing, longer sessions, hardware video playback, and switching monitors at different scales.

### Preview 8

The Windows x64 build used the GNU toolchain and LLD. Formatting and Clippy passed locally on Linux, along with Clippy for Windows MSVC. The offline suites passed 217 Linux tests and 208 Windows tests under Wine 11, including the four separate graphics and desktop checks. The live GitHub conditional request test also passed on both. The packaged programs reported `0.1.0-preview.8` in their version resources and command output. We checked imports, missing media components, tray startup and shutdown, ZIP contents and sample playback with FFmpeg. The gallery version check used a separate Wine setup with replacement ICU support.

- Two Windows recorder tests used prerecorded H.264 at 320 × 180 and 30 fps in place of screen capture, plus virtual WASAPI playback and mic inputs. All eight MP4s decoded. The first two saves in each run were four seconds apart, each 30.267 seconds long with 788 identical video samples in common. An independent Win32 check matched all file IDs, sizes and timestamps to the saved catalog. The Linux media backend exported game-only, mic-only, silent and custom mixes from these recordings.
- The Windows gallery used test-only GPUI compatibility changes under Wine. Checks included a 10,012-file folder, search, combined filters, Unicode input, pending stars during a lock, retry after a sharing violation and refusing a replacement with the same size and timestamp. Six spellings of a Windows folder shared one catalog. The distributed programs use the standard dependencies.
- In the Linux development gallery, 240 searches and 20 hover previews ended at the initial 31 threads and 23 open file descriptors. A trim from a renamed three-track MP4 kept the game and date, exported one mixed track and left the original bytes unchanged. See [gallery measurements](research.md#searching-and-previewing-clips) for separate indexing and playback tests. The [measurement script](../tools/Measure-Reclip.ps1) was exercised against real Linux processes with simulated Windows counters, including missing and zero readings.
- In an isolated Linux folder with eight test clips, the 1 GB review listed three of the five eligible replays. After closing the gallery, only those three appeared in the test trash. The remaining two eligible replays used 768 MB. The whole folder still held 1.528 GB with protected files included.
- On Windows the recorder requires [confirmation from the Shell](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperationprogresssink-postdeleteitem). [Wine 11’s implementation](https://github.com/wine-mirror/wine/blob/wine-11.0/dlls/shell32/shlfileop.c#L2092-L2098) returned `E_NOTIMPL` for the recycle operation. The files stayed intact. Verify successful recycling and restoration on a local NTFS volume in Windows 11. Physical capture, driver performance, real headset sync, sign-in, native playback and encoding also need a Windows PC.

### Preview 7

The Windows x64 preview was cross-compiled with the GNU toolchain and LLD. The workspace passed formatting and Clippy on Linux and Clippy for Windows MSVC. The offline suites passed 177 Linux tests and 169 Windows tests under Wine 11, including four separate graphics and desktop checks. The optional live GitHub test also passed on both platforms. Builds and tests ran locally.

- Both packaged programs reported `0.1.0-preview.7` in their version resources and command output. The ZIP passed checks for imports, checksums, notices, tray startup and shutdown, and the missing Media Foundation prompt. The gallery version check used a separate Wine setup with replacement ICU support.
- A test harness supplied prerecorded H.264 frames in place of Windows Graphics Capture and virtual 1,000 Hz playback and 500 Hz and 880 Hz microphone inputs through WASAPI. FFmpeg decoded [25 saved MP4s and 45 AAC tracks](measurements/preview7-replays.csv). Two 30.267-second saves four seconds apart shared 788 identical video samples, about 26.27 seconds. Changing or muting a mic cleared the previous mic interval and kept the game and video. A 0% source was omitted.
- The Windows gallery used a test-only GPUI compatibility build under Wine. We checked input selection, switching Windows defaults, disconnects, locked preferences, 112 rapid volume keypresses, timeouts and releasing the input on close or minimize. The startup switch created a quoted per-user command, removed its own entry and refused to overwrite an unrelated one. The shipped gallery uses the unmodified backend.
- The Linux editor tests covered game-only, mic-only and custom balances, a silent export, all six export presets and a precise trim with a distant keyframe. Changing unused microphone audio made no difference to game-only exports. Swapped stereo tracks and altered labels failed validation. The [save benchmarks and fan test](research.md#fan-noise-and-editable-audio) use synthetic input.
- Verification on Windows 11 hardware is still needed for capture, driver performance, physical headset quality and sync, native preview and export and actual startup at sign-in.

### Preview 6

The Windows x64 build uses the GNU cross-toolchain and LLD. The workspace passed formatting and Clippy on Linux, plus Windows MSVC Clippy. The offline suites passed 149 tests on Linux and 142 Windows tests under Wine 11, including the four graphics and desktop checks described for Preview 4. The optional live GitHub test passed on both platforms. Builds and tests ran locally.

- Both extracted executables reported `0.1.0-preview.6` through their Windows version resources and command lines. The gallery command used a separate Wine setup with a replacement for [Windows ICU](https://learn.microsoft.com/en-us/windows/win32/intl/international-components-for-unicode--icu-). The ZIP passed checksum, import and license checks. The recorder started and quit from the tray and showed the expected prompt when Media Foundation was unavailable.
- In a Windows recorder test, prerecorded H.264 frames stood in for Windows Graphics Capture. WASAPI captured two virtual inputs under Wine, a 1,000 Hz playback tone and a 500 Hz mic tone. Two saves four seconds apart lasted 30.3 seconds each and shared 789 identical frames (26.3 seconds). Decoding the MP4s confirmed both tones in both channels. Muting removed the mic from the full unsaved interval, then unmuting let it return only in new footage. **Audio → Off** produced three video-only files.
- The microphone recovered from a failed stream and followed changes between 48 kHz mono and 44.1 kHz stereo virtual devices. Six seconds of digital silence kept the same stream active. Tests also covered 100 rapid toggles, stale callbacks and tray mute before a diagnostic starts with the settings file locked. See the [memory and save measurements](research.md#microphone-recording).
- The Linux gallery opened 1,505 entries and requested nine visible thumbnails. A second run exercised 700 wheel steps. The player preserved a trim across refresh, resizing and new saves. Returning to Clips restored keyboard selection. An explicit refresh retried a failed thumbnail and kept the other eight. A separate run trimmed a 30.3-second test replay to 15 seconds, exported it while browsing and moved disposable files to the trash from both views.
- [PR #1](https://github.com/ihyajb/reclip/pull/1) keeps the COM multithreaded apartment alive across capture sessions. [PR #2](https://github.com/ihyajb/reclip/pull/2) gives a late NVIDIA worker time to finish before releasing the encoder. The author reported zero crashes in 300 close attempts on one RTX 4080 SUPER. Preview 6 waits 250 ms for an asynchronous encoder that began streaming and skips that delay for formats rejected earlier. A test with simulated COM objects confirmed the shutdown order. A worker that takes longer can still outlast the delay.
- Wine needed a test-only GPUI compatibility build for the [compact Windows UI check](mic-check.png). The distributed binaries use the standard backend. A physical Windows 11 PC is still needed to verify game capture, GPU driver shutdown, native playback, microphone levels and audio sync. On an affected GPU, repeat the window close and reopen sequence and check that each new recording saves correctly.

### Preview 5

The Windows x64 ZIP was cross-compiled on Linux with the GNU toolchain and LLD. The Rust workspace passed formatting and Clippy, including a Windows MSVC Clippy pass. The offline suites passed 140 tests on Linux and 133 Windows tests under Wine 11, including the four desktop and graphics checks described for Preview 4. The optional live GitHub test also passed on both platforms. All builds and tests ran locally.

- Both executables reported `0.1.0-preview.5` through the command line and Windows version APIs. The ZIP passed integrity, import table, license, startup and shutdown checks. With WinHTTP unavailable, the recorder stayed running and reported a failed release check. The missing Media Foundation test still produced the installation prompt.
- An isolated build with its version set to `0.1.0-preview.3` detected the public `v0.1.0-preview.4` release. The Preview 5 build correctly found no newer version on the same list. Repeating the check with GitHub's entity tag returned a 304 response.
- The development gallery exercised the reminder link, dismissal across restarts and a newer release after dismissal. Simulated failures covered offline operation, request limits, duplicate clicks during a slow request and turning reminders off before it finished. The Windows recorder paired with the test-only Wine gallery also kept the off switch on restart, skipped its automatic check and completed a manual one.
- An isolated Windows build delayed the request for 70 seconds. Disabling reminders stopped the child process and kept the previous check time. Quitting ended both processes. A third trial timed out at about 25 seconds and the recorder stayed available.
- A [simulated recording](research.md#release-checks) exercised overlapping saves during a slow manual check. Use [the Windows checks above](#check-versions-and-reminders) to verify the unmodified gallery, real capture and browser handoff on a physical PC.

### Preview 4

Preview 4 was cross-compiled for Windows x64 on Linux. The Windows ZIP uses the GNU toolchain with LLD and the standard GPUI Windows backend. The MSVC target was type-checked. All builds and tests ran locally.

- Formatting and Clippy ran on the Rust workspace, including a Windows MSVC Clippy pass. There were 127 Linux tests including the optional integrations. Wine ran 115 ordinary Windows tests plus four checks covering D3D11 color conversion, hotkey conflicts and queue availability, restoring a minimized window and file clipboard transfer.
- A separate test build fed prerecorded H.264 packets through the recording session, rolling buffer, gallery button and MP4 writer. The writer was delayed eight seconds and the button was clicked about four seconds apart. Both normal saves decoded and matched the expected source frames. With two source updates per second, the second save covered 30 seconds and retained the final picture. The [research notes](research.md#rolling-replay-tests) include the method.
- The development gallery exported AV1 with an 11-second delay before the first progress report. The clock advanced, the waiting message appeared and the completed MP4 decoded with audio. A cancellation test left the source intact. Three disposable clips moved to Linux Trash through the editor and the expanded library with matching SHA-256 hashes.
- A separate **test-only Windows build** in Wine 11 exercised dragging, maximizing, restoring, minimizing, closing and reopening from the tray. The build substituted font lookup and a missing ICU string function and disabled touch gestures and DirectComposition. None of those substitutions ship. Wine's unsupported border permission and Recycle Bin APIs exercised the failure paths. The sample stayed intact. Windows tests also simulated a confirmed recycle, a failed move, a replacement file and restoring a recovery link.
- The release checks verify ZIP contents, executable imports, sample playback and the tray startup and exit commands. With Media Foundation disabled in Wine, the recorder reports the missing component.

On Windows hardware, verify capture and the live border permission prompt, a real Recycle Bin move and restore, native codec progress and the GPU and audio checks above. Wine cannot establish these results.

A synthetic stress run fed 150 seconds of 1440p60 H.264 and stereo PCM through the buffer and writer. The last 120 seconds decoded successfully with 7,200 frames. This exercises storage and timing. It cannot establish the cost of live encoding or predict in-game frame rates. Wine lacks the Windows Graphics Capture, encoder and WinRT media behavior needed for a complete gaming test. The interactive checks above remain important.
