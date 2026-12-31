# Reclip performance and clip quality

This is the engineering record for [Reclip](../README.md). The [Windows test plan](testing.md) includes a recording check, a local performance sampler and a way to compare exports with the installed codecs. All measurements below were made locally. **There are no measurements of game frame times or GPU utilization on physical Windows hardware yet.**

## What to use

- Start with **Balanced** and keep the replay at 30 seconds. Close the gallery during a game. The recorder stays available in the tray. For a machine struggling to keep up, try **Performance** first.
- For a fast game and a 20 MB allowance, **20 MB limit** keeps motion smoother. For small text or a map, **20 MB detail** trades some of that motion for sharper individual frames. For a lower cap, select **10 MB limit**. Trimming idle seconds first gives each remaining second more bits.
- Keep **H.264** for ordinary sharing. AV1 was much smaller in these trials, with a substantial CPU cost and uneven results between games. Directly copying a complete recording that already fits avoids another generation of compression.

## What does the Windows Media Feature Pack do?

Regular Windows 11 normally includes the media stack. [Microsoft explains which components Windows N omits](https://support.microsoft.com/en-us/windows/experience/platform-variants/media-feature-pack-for-windows-n), including Media Foundation. On Windows 11 N, add **Media Feature Pack** through Optional features and restart. Its role is to restore missing functionality. Installing it offers no general performance benefit to a machine that already has the components.

[Medal's support guide](https://support.medal.tv/support/solutions/articles/48001157311-windows-is-missing-media-pack) describes recording failures when media components are missing or disabled on Windows 10, including N. [Overwolf documents a similar dependency](https://support.overwolf.com/support/solutions/articles/9000178058-missing-mf-dll-on-windows-n-versions). Both are evidence of a real Windows dependency. They do not establish how each app implements every recorder or player.

Reclip uses [Windows Graphics Capture](../crates/video/src/win/capture.rs) for window frames, Media Foundation for **both** hardware and software H.264 encoding, WASAPI for sound and [Windows media APIs](../crates/media/src/windows) for playback and rendering. CPU fallback still needs the platform. These choices keep a second multimedia distribution out of the zip. The Linux development backend uses FFmpeg separately.

Other architectures can avoid this dependency for some tasks. [ShareX's recording options](https://github.com/ShareX/ShareX/blob/develop/ShareX.ScreenCaptureLib/ScreenRecording/FFmpegOptions.cs) include FFmpeg's GDI capture and libx264 path. Those operations can be performed outside Media Foundation. This says nothing about other features of the application on N editions. Supporting N without the pack in Reclip would require equivalent recording, decoding, A/V sync, thumbnail and editing paths, plus distribution and maintenance of those codecs.

The recorder now delay-loads `mfplat.dll`, loads it from System32 and checks every imported media function before attempting capture. With the module disabled in Wine, the program showed installation guidance before exiting. The normal tray launch and exit also worked. This test covers a missing library. A present library does not guarantee a usable graphics driver or codec. [Microsoft's codec table](https://learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/supported-codecs) lists optional H.265 encoding and decoding for MP4, but only decoding for AV1. Installing the AV1 playback extension alone cannot establish that the PC can encode it. The gallery [queries both encoder and decoder registrations](https://learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/codec-query) on first opening the export menu and checks the rendered codec and a decoded frame for HEVC and AV1.

## How small can the sharing copy be?

The source was a **45,050,308-byte**, 30-second 1080p60 H.264 recording with stereo AAC. The gameplay mix uses 5 seconds each from CS:GO, Dota 2 and The Witcher 3, repeated once. Each result below came through the Rust export path on Linux. File sizes are decimal MB including audio and the MP4 container. CPU seconds sum user and kernel work across all threads. They can exceed elapsed time. Peak MiB comes from GNU time. Each timing is one observation on a shared machine.

| Preset | Encoded video | MB | CPU s | Peak MiB | Mean VMAF | 5th percentile |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 10 MB limit | H.264 720p30 | 9.26 | 42.10 | 173 | 70.19 | 59.88 |
| Compact | H.264 720p30 | 11.62 | 46.36 | 176 | 74.55 | 65.31 |
| 20 MB limit | H.264 720p60 | 18.73 | 69.54 | 176 | 77.39 | 67.80 |
| 20 MB detail | H.264 1080p30 | 18.86 | 70.86 | 278 | 85.00 | 75.43 |
| HEVC | HEVC 720p30 | 6.90 | 148.25 | 262 | 71.42 | 62.40 |
| AV1 | AV1 720p30 | 6.53 | 163.60 | 442 | 74.74 | 58.60 |

[Full export results](measurements/exports.csv) include per-game scores. Compared with Compact, AV1 saved 44% of the bytes but used 3.5 times the CPU time here. Their mean scores were close. CS:GO fell from 78.03 to 69.03 while Dota 2 rose from 72.60 to 81.97. The 5th percentile also fell. Averages hide what happens to the hardest frames.

I repeated the six presets on a [second 43.41 MB source](measurements/exports-holdout.csv) containing GTA V, StarCraft and Minecraft. AV1 used 6.35 MB compared with Compact's 11.88 MB and cost 3.9 times the CPU. Its mean score was 71.21 against 70.67 for Compact. Minecraft lost 11.89 points while StarCraft gained 8.10. HEVC saved fewer bytes in both groups, yet beat AV1 by over three points on CS:GO and Minecraft. The 10 MB limit produced 9.52 MB. At 20 MB, the motion and detail options produced 19.04 and 19.11 MB and scored 73.99 and 82.61 respectively on matching timestamps.

At a **10 MB** cap, encoding the same source at 1080p30 scored 67.85 and used 63.17 CPU seconds. At 720p60 it scored 62.54 and used 60.13 CPU seconds. The selected 720p30 balance won on matched frames. At **20 MB**, forcing 1080p60 gained just one mean point over 720p60, took about 46% more CPU work and reduced the CS:GO score. The alternate encodes time FFmpeg only. See the [resolution trials](measurements/resolutions.csv).

### Why the highest score can look worse in motion

[Netflix VMAF](https://github.com/Netflix/vmaf) v0.6.1 compared both videos at the same 900 timestamps, using FFmpeg's `fps=30:eof_action=pass` and bicubic scaling to 1920 × 1080. This compares image fidelity at 30 fps. It misses the extra temporal detail in a 60 fps recording.

A second check sampled six pairs of adjacent frames per second at 60 Hz, holding each 30 fps frame for two display times. In CS:GO, mean absolute luma error was **2.66** for 720p60 and **6.75** for 1080p30 at 20 MB. Lower is better. In Dota 2 those numbers were 2.76 and 2.67. Conversely the 1080p30 copy preserved 94% of stationary edge contrast around the margins, versus 53% for 720p60. This proxy can include scenery. It does not measure reading accuracy. That split is why a separate detail choice appears only where there is an actual tradeoff.

Two synthetic controls illustrate the risk of testing only clean graphics. The original Sunset Run animation repeated to about 30 seconds scored 98.64 for Compact and 97.07 for AV1. A 30-second scrolling pattern with noise and a small text overlay scored 90.94 and 92.39 respectively. The gameplay mix was much more demanding.

### Two minutes under an attachment limit

I joined all six five-second scenes and repeated them four times with stereo AAC for a 179.18 MB, 120-second recording. Both [full-length exports](measurements/long.csv) decoded cleanly with 3,600 frames at 540p30 and 120 seconds of audio. The 10 MB limit produced **9.58 MB**. The 20 MB limit produced **19.04 MB**. Quality took a substantial hit. The first 30 seconds covering all six games scored 33.81 and 50.81 respectively against the recording at matching times.

I also encoded just those 30 seconds at each two-minute video budget, using 360p, 540p and 720p. At 10 MB, reducing the height to 360p lowered the mean from 33.81 to 29.87. At 20 MB, increasing it to 720p gained 1.06 points but lowered the fifth percentile and used 30% more CPU. Reclip keeps the 540p plan here. To get more out of a fixed limit, hover the size or preset. For 1080p footage the hint suggests trimming to **44 seconds at 10 MB** or **88 seconds at 20 MB** to reach the 720p budget with audio. Removing audio extends these to 47 and 94 seconds. Those are planning thresholds. The finished file still has to pass the size check.

### File budgets and privacy

[HandBrake's rate control guide](https://github.com/HandBrake/HandBrake-docs/blob/master/source/docs/en/latest/technical/video-cq-vs-abr.markdown) describes the distinction between choosing quality and targeting size. [OBS also documents quality-based recording](https://obsproject.com/kb/advanced-recording-settings-guide). Those modes are useful when size can vary. For [attachment limits](https://support.discord.com/hc/en-us/articles/25444343291031-File-Attachments-FAQ), Reclip offers explicit byte budgets that do not depend on a particular chat service or plan.

[The planner](../crates/media/src/export.rs) gives the encoder 94% of the cap, reserves 96 kbps when audio is present and divides the remainder across the selected duration. Video thresholds of 8, 4, 1.6 and 0.5 Mbps select up to 1080p60, 720p60 or 1080p30, 720p30 and 540p30. Below that it uses 360p30 down to a 350 kbps floor. It respects smaller input dimensions. If the staged MP4 overshoots, it adjusts the video budget from the measured size and retries once. An oversized file never reaches the gallery.

[LosslessCut explains keyframe constraints](https://github.com/mifi/lossless-cut/blob/master/docs/troubleshooting.md) and [FFmpeg documents seek preroll](https://ffmpeg.org/ffmpeg.html#Main-options). A stream-copy experiment made a 400 ms clip that played 12 blue frames. Decoding the file with MP4 edit lists ignored recovered all 30 excluded red frames. Reclip keeps direct copies for complete files. Partial cuts use [precise Windows trimming](https://learn.microsoft.com/en-us/uwp/api/windows.media.editing.mediatrimmingpreference). Explicit audio removal disables direct copying and rejects an audio track left in the result. The [integration tests](../crates/media/tests/mp4.rs) decode through edit lists both ways and check a two-track source. They have run on Linux. Repeat them on Windows.

Imported MP4s can include separate game and mic tracks. Full copies preserve them both. Re-encoding explicitly selects [the first embedded track on Windows](https://learn.microsoft.com/en-us/uwp/api/windows.media.editing.mediaclip.selectedembeddedaudiotrackindex) and maps the first audio stream in FFmpeg. A new notice makes that choice visible, since a player can default to another track. The test file has a silent first track and a default second track with an audible marker. Full files matched byte for byte. The decoded re-encodes kept just the silent first track. Removing audio left zero tracks in both full and trimmed outputs on Linux. Some later Windows 11 builds list embedded tracks in reverse, so the first one there can be the last in the file. Reclip identifies its own tracks by format. For imports, the notice asks you to check the result.

Cancellation uses a single atomic decision between cancel and publish. The gallery requests [WinRT cancellation](https://learn.microsoft.com/en-us/uwp/api/windows.foundation.iasyncinfo.cancel) and waits for completion before removing the staged file. A late cancel cannot undo a published file. Export-and-copy checks the [clipboard sequence number](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getclipboardsequencenumber) before replacing the clipboard. This protects newer content on a best-effort basis.

## Where recording bytes go

### Avoiding waste without another encode

Some drivers pad the H.264 stream to a constant rate. [NVIDIA documents filler insertion](https://docs.nvidia.com/video-technologies/video-codec-sdk/13.0/nvenc-video-encoder-api-prog-guide/index.html) and [FFmpeg can remove H.264 filler](https://ffmpeg.org/ffmpeg-bitstream-filters.html#h264_005fmetadata). Reclip's [packet parser](../crates/video/src/bitstream.rs) discards only valid type-12 filler before it enters the replay. It keeps supplemental metadata, timing messages and malformed or ambiguous units. MP4 use here is local file playback. A transport requiring a padded constant-rate stream has different requirements.

In 48-frame 320 × 180 x264 tests with strict 2 Mbps padding, static video payload fell from 475,000 to 3,029 bytes and moving video from 475,000 to 297,378. The unpadded moving control stayed byte-identical at 296,970 bytes. The decoded frames and timestamps matched each input. The [interoperability test](../crates/video/src/bitstream/interop.rs) checks these properties. **An encoder that adds no filler saves zero bytes this way.**

Small windows no longer get the entire bitrate of a much larger canvas. [Format selection](../crates/video/src/timing.rs) limits the requested rate to 0.5 bits per output pixel per frame with a 100 kbps floor. All full-size presets keep their rates. In [22 synthetic trials](measurements/small-windows.csv), an eight-second 640 × 360, 60 fps video at the Balanced target went from 12.31 to 7.11 MB. The mean absolute error at letter strokes increased by 0.44 on an 8-bit scale. Further reductions to 4.61 and 3.46 Mbps cost 1.01 and 1.54 extra levels respectively. The test uses a scrolling pattern, added noise and a text strip. It compares each encode with a lossless downscale of that same scene. It cannot establish text quality in all games.

The encoder keeps the canvas chosen at capture start. A small splash screen that later expands into a game can leave a small recording until a pause and resume. Changing size inside the same replay would invalidate the MP4 track configuration.

### Can Balanced use 11 Mbps?

These tests encode raw 1080p60 game frames directly to H.264. They are separate from the sharing tests above. [All 15 trials](measurements/recording.csv) include per-game results. The 11 Mbps candidates were chosen after looking at the initial three games. The second set checks that choice on three different games, using the same procedure.

| Games | x264 profile | Target Mbps | Video-only MP4, MB | CPU s | Mean VMAF | 5th percentile |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| CS:GO, Dota 2, The Witcher 3 | Constrained Baseline | 12 | 22.60 | 33.63 | 83.04 | 66.16 |
| Same | Main | 11 | 20.78 | 36.80 | 83.38 | 67.77 |
| Same | High | 11 | 20.78 | 38.66 | 83.47 | 68.20 |
| GTA V, StarCraft, Minecraft | Constrained Baseline | 12 | 21.58 | 31.86 | 77.21 | 55.64 |
| Same | Main | 11 | 19.60 | 34.02 | 77.67 | 57.24 |
| Same | High | 11 | 19.63 | 34.20 | 77.64 | 57.23 |

**Main at 11 Mbps is the next hardware experiment.** It saved 8.0% and 9.2% in these two mixes. Both mean and low-percentile scores rose slightly, although StarCraft lost 0.11 mean points and individual frames could be worse. CPU time rose 9.4% and 6.8% on this software path. There was little additional benefit from High. Going all the way to High at 8 Mbps reduced CS:GO from 81.27 to 73.73 on the first mix.

Checking the actual stream matters. In x264 the switch to Main also enabled CABAC entropy coding and weighted prediction. High additionally enabled 8 × 8 transforms. At 10 Mbps, High scored 81.94 with CABAC and 79.52 without it. Baseline scored 79.86 at that rate. The [Windows H.264 encoder](https://learn.microsoft.com/en-us/windows/win32/medfound/h-264-video-encoder) treats [CABAC](https://learn.microsoft.com/en-us/windows/win32/medfound/codecapi-avench264cabacenable) as a separate control, with variable support in hardware. [FFmpeg's Media Foundation implementation](https://ffmpeg.org/doxygen/trunk/mfenc_8c_source.html#l00901) sets it separately as well.

**Preview 3 keeps the 12 Mbps Balanced target** and existing Baseline, Main, High negotiation order. The [muxer](../crates/recorder/src/mux.rs) assumes decode and presentation order match. The encoder requests zero B pictures. [Low latency alone](https://learn.microsoft.com/en-us/windows/win32/medfound/codecapi-avlowlatencymode) does not guarantee their absence. [Chromium's Windows encoder](https://chromium.googlesource.com/chromium/src/+/refs/heads/main/media/gpu/windows/media_foundation_video_encode_accelerator_win.cc#2180) has device-specific checks for reordering. A safe hardware trial needs to check the results of property writes, inspect the parameter sets and verify timestamps before any FIFO fallback. It also needs to compare frame loss, decode compatibility, GPU load and game frame times on real adapters.

The built-in **Test recording** now reports the actual H.264 profile, entropy mode and average video payload rate from the MP4 it saves. It reads the [SPS and PPS](https://ffmpeg.org/doxygen/trunk/cbs__h264__syntax__template_8c_source.html) in the track header. I compared [these calculations](../crates/recorder/src/check_stats.rs) with FFprobe packet statistics and FFmpeg header traces for all 15 files. They agreed. The simple moving test window is useful for checking configuration and timing. Detailed games can put very different demands on the encoder.

### Test sources and method

- The [Xiph test collection](https://media.xiph.org/video/derf/) includes the [Twitch sequences](https://media.xiph.org/video/derf/twitch/y4m/) used in [Intel's codec quality examples](https://github.com/intel/media-delivery/blob/master/doc/quality.rst). Each game contributed zero-based frames 300 through 599 at 1920 × 1080, 60 Hz, 8-bit planar 4:2:0. Each group joined its three segments in the listed order. See the [source notice](https://media.xiph.org/video/derf/twitch/copyright.txt). Only measurements from this footage are included here.
- The recorder experiments used FFmpeg 6.1.1 and x264 core 164 on Linux. Each 15-second run used veryfast, zerolatency, two threads, one reference frame, a fixed 60-frame GOP, no B frames, no scene cuts and a one-second VBV at the target rate. Each result had 900 pictures, 15 IDRs, no filler and no reordered samples. Each decoded frame was scored against its raw counterpart at 60 Hz. CPU time covers input, encoding and muxing. Each timing is a single run.
- Sharing tests repeated each 15-second input once before encoding at 12 Mbps Constrained Baseline with 48 kHz, 160 kbps stereo AAC from seeded low-level noise. The resulting 30-second MP4 approximates a saved clip. The exports used [Reclip's FFmpeg backend](../crates/media/src/ffmpeg.rs) with x264 veryfast, x265 fast or SVT-AV1 preset 8. The reference for these scores is the already compressed recording. VMAF used libvmaf 3.0.0, model v0.6.1, with the 5th percentile taken at zero-based index floor(N / 20) of sorted frame scores. Short scenes and one operating point per preset cannot rank codecs in general.
- The 60 Hz comparison sampled one position per 4 × 4 block, changing position between frame pairs. Stationary edge masks used the outer fifth of the screen and a luma difference of at least 32 in the same direction in at least 27 of 30 time samples in a five-second scene. Output contrast was capped at the corresponding reference contrast. This prevents oversharpening elsewhere from masking lost edges.

## What changes while playing a game?

### Replay storage and saving

[Medal offers memory or disk buffering](https://support.medal.tv/support/solutions/articles/48001165759-what-is-the-recording-buffer-) for clips. [Steam records to a drive with time and space limits](https://store.steampowered.com/gamerecording). Disk suits long sessions. For Reclip's short replays, keeping packets in RAM avoids about 5.4 GB of continuous video writes per hour at 12 Mbps. Two minutes of 20 Mbps video plus stereo playback require about 323 MB before overhead. Including mono microphone audio brings that to about 335 MB. The [replay slider](../crates/core/src/lib.rs) makes that tradeoff visible before changing the length.

[OBS groups the replay around keyframes](https://github.com/obsproject/obs-studio/blob/master/plugins/obs-ffmpeg/obs-ffmpeg-mux.c) and [estimates replay memory in settings](https://github.com/obsproject/obs-studio/blob/master/frontend/settings/OBSBasicSettings.cpp#L4806-L4826). Reclip also keeps whole decodable groups, with time, count and byte limits. F8 snapshots shared references. Saves hold on to those packets until the writer finishes. The memory estimate excludes these pending saves. Expired history from a stalled capture now leaves the replay lock before its buffers are freed. Audio history stays short until the first keyframe.

**Packet capacity.** A three-byte start code expands by a byte when repairing a keyframe with missing headers. A two-byte length field expands by two during conversion. Either could previously double a retained allocation. The [parser](../crates/video/src/bitstream.rs) now counts replacement bytes before allocating. The [replay limits](../crates/recorder/src/replay.rs) count the actual vector capacity, including any remaining unused space.

For a [900-frame test](measurements/packet-memory.csv), x264 encoded the first mix with access unit delimiters and a 50,000-byte maximum slice size. I repackaged those same slices in six layouts. Compared with the parser just before this fix, retained video capacity went from 45.17 to 22.59 MB with two-byte length fields, and from 25.22 to 22.59 MB for three-byte start codes with missing keyframe headers. Four-byte layouts were unchanged. Every resulting packet matched the earlier output byte for byte. These figures describe allocated payload capacity, excluding indexes and other processes. The size benefit depends on the driver's framing. Times are medians of 15 alternating trials per version on one logical CPU, excluding input preparation.

**Digital silence.** [Windows process loopback](https://github.com/microsoft/Windows-classic-samples/blob/main/Samples/ApplicationLoopback/README.md) can provide silence when there are no rendering streams. Reclip already skipped packets flagged silent. The [audio worker](../crates/recorder/src/platform/audio_clock.rs) now also reuses the buffer for unflagged packets longer than four milliseconds that contain only zeroes. Shorter packets stay intact to avoid smoothing over a real gap during timestamp correction. No amplitude threshold is used. A single nonzero byte keeps the entire packet. The batch includes the frame counts of omitted packets so a late wake still backdates sound correctly.

In a [simulated 120-second stream](measurements/silence.csv) with alternating silent and active 10 ms packets, retained PCM dropped from 23.04 to 11.52 MB and median CPU time in the packet test fell from 18.31 to 10.00 ms. On continuously nonzero data the difference was 18.44 to 18.84 ms, with identical storage. Putting the only set bit at the last sample cost 1.69 ms extra across two minutes. Already-flagged silence needed no retained PCM in either version. The benchmark fed 12,000 stereo 48 kHz packets in groups of four to the clock and collected the output in shared references. It rotated the prior, scalar and 64-byte comparison implementations over 24 rounds on a single Linux CPU. It excludes the device, replay lock, queue overhead and final AAC encode. A game or driver that adds dither instead of literal zeroes will see no memory saving.

**Saving a replay.** The [MP4 writer](../crates/recorder/src/mux.rs) now reads borrowed PCM in 1,024-sample blocks, streams AAC into the muxer and reuses scratch memory for video and audio. The previous writer held all encoded audio until muxing. This comparison used compressed video and stereo PCM, with no microphone.

| Buffered duration | Previous extra peak heap | Streaming extra peak heap | Previous CPU ms | Streaming CPU ms |
| --- | ---: | ---: | ---: | ---: |
| 1 second | 1.85 MB | 2.11 MB | — | — |
| 30 seconds | 2.53 MB | 2.13 MB | 317 | 322 |
| 120 seconds | 4.57 MB | 2.21 MB | 1,280 | 1,303 |

The [allocation measurements](measurements/save-heap.csv) exclude the replay and an already allocated output buffer. The test repeated one second of 1080p60 H.264 with 48 kHz stereo PCM to reach 7,200 pictures and 12,001 audio packets at 120 seconds. Cumulative allocations in that long save fell from 192.3 to 7.3 MB. The cumulative total counts every new allocation over the course of the save. The streaming encoder overlaps with the MP4 writer, so short saves need slightly more memory. [Process CPU measurements](measurements/save-cpu.csv) are medians of nine optimized, alternating trials after warm-up on one logical core. Streaming cost about 2% extra CPU during a save in this run. Disk time and live encoding were excluded. These comparisons isolated the streaming change before the final audio boundary fix.

**Audio boundaries.** A loopback packet can straddle the replay's end. A marker placed only after the last selected sample affected seven of eight test outputs before the fix. Reclip now fills the unused part of the last AAC input block with silence. All eight paired outputs matched byte for byte with and without the out-of-range marker, and decoded tails were silent. The [regression tests](../crates/recorder/src/mux/tests.rs) cover packet overlap, priming, gaps and the last partial block.

### Microphone recording

The default microphone adds 96,000 bytes of PCM per second of continuous input at 48 kHz, 16 bits and one channel. That works out to 2.88 MB for 30 seconds and 11.52 MB for 120 seconds, before packet overhead and keyframe alignment. The recorder skips long packets of digital silence. Muting discards the live microphone queue. Saves already in progress keep their own references.

The [Preview 6 save measurements](measurements/microphone-save.csv) compare stereo playback alone with the same input plus microphone. The median extra writer CPU time was **6.45 ms per 30-second save** and **24.21 ms per 120-second save**. Timing includes aligning the samples, mixing, AAC encoding and writing the MP4 to a local temporary file. It excludes capture, video encoding, full-size video I/O and the final disk sync.

Each duration used one warm-up pair (trial 0) and eight alternating pairs on a shared Linux VM. The inputs were synthetic 10 ms audio packets and minimal H.264 sample headers. The figures above are medians of the paired differences in thread CPU time. Individual differences ranged from −6.50 to +15.66 ms at 30 seconds and from −103.17 to +80.34 ms at 120 seconds. Use these figures to gauge the amount of work in the writer. They cannot predict frame times in a Windows game.

### Fan noise and editable audio

[Noise suppression and the gate](../crates/recorder/src/mic_filter.rs) run only on save. The suppressor tracks the noise floor in four frequency bands. The optional gate works on the filtered level before the volume slider and holds for 160 ms before fading over 85 ms. The original input meters run only with Audio open. The gallery receives level readings up to ten times a second, without any audio samples.

In [filter-only measurements](measurements/microphone-filter.csv), suppression required a median 14.45 ms of thread CPU time for 30 seconds of mono audio. With the gate at −45 dBFS it took 16.20 ms, or 64.82 ms for two minutes. This includes filter initialization and 1,024-sample blocks of synthetic speech and fan noise. We rotated the order over nine timed trials after warm-up on a shared Linux x64 VM with Rust 1.101.0. The filter used 96 bytes of state and a fixed 4 KiB band array on the stack.

We decoded the saved AAC from a ten-second fixture. A fan-only interval went from −42.1 to −56.3 dBFS with suppression. The spoken phrase went from −24.0 to −24.7 dBFS. Adding the gate silenced the fan-only intervals. A quieter synthetic speaker lost some soft sounds at this threshold, so the gate starts off. A real fan can remain audible during speech.

| Save profile | CPU for 30 s | Writer heap for 30 s | CPU for 120 s | Writer heap for 120 s |
| --- | ---: | ---: | ---: | ---: |
| Both filters off | 287 ms | 0.54 MB | 1,176 ms | 0.59 MB |
| Suppression, the default | 294 ms | 0.54 MB | 1,271 ms | 0.59 MB |
| Suppression and gate | 298 ms | 0.54 MB | 1,280 ms | 0.59 MB |
| Both filters and separate tracks | 703 ms | 0.79 MB | 3,022 ms | 0.93 MB |

The [save tests](measurements/preview7-save.csv) used six timed runs per profile and length after one warm-up, rotating the order. They measured the entire release-mode save call, including AAC encoding, file staging and publication on a local disk. The input combined deterministic 48 kHz stereo game audio and a mono microphone signal with minimal 60 fps H.264 sample headers. The table gives median thread CPU time and median peak additional live bytes requested from the Rust allocator. It excludes the replay itself, stack and graphics allocations, full-size video I/O and the cost of playing a game. Shared host load affected elapsed times, especially during the 120-second runs.

**Keep separate audio tracks** uses the same buffered samples and a single filtering pass. It adds two AAC encodes and about 0.92 MB to a 30-second file in this test. The extra CPU work happens on the writer thread. Playback defaults to the combined mix. Before exposing per-source controls the gallery [verifies the track headers](../crates/media/src/split.rs), including the two stereo labels and their order.

### Rolling replay tests

A 30-second replay slides forward as new video arrives. The [buffer](../crates/recorder/src/replay.rs) snapshots references to compressed packets. Saving leaves those packets in the live buffer. Two snapshots taken four seconds apart normally share about 26 seconds of data.

The troublesome case is an H.264 encoder that spaces its keyframes by the number of input pictures. Reclip requests a keyframe about once a second using [the encoder control](https://learn.microsoft.com/en-us/windows/win32/medfound/codecapi-avencvideoforcekeyframe). In a synthetic test with two pictures per second and one keyframe every 60 pictures, the next independent picture arrived 30 seconds later. At 34 seconds the old three-second alignment limit had already evicted the entire first group. Only **4.016 seconds** remained, even though capture never stopped.

Reclip now keeps the preceding keyframe under the existing 352 MiB video and 16,000-picture limits, with a maximum of 60 seconds of extra video for decoding. Audio stays separately bounded. Up to three seconds of alignment uses the usual direct MP4 packaging path. A longer lead triggers a precise cut on the writer thread. This case costs a second encode and temporary disk space on save. Using the nominal capture rate for this cut preserved a 16 ms final picture that resampling at the average rate had dropped. The [regression test](../crates/recorder/src/mux/tests.rs) checks the decoded picture colors while ignoring MP4 edit lists, two audio cues and the absence of earlier excluded footage.

| Local test | Result |
| --- | --- |
| 30 fps, saves at 30, 34, 60, 64, 90 and 94 seconds | All six MP4s contained 900 frames and decoded successfully |
| Two updates per second, 60 pictures between keyframes, 60 Hz capture clock, saved at 34 seconds | 30.000 seconds after the cut, with the final green picture retained |
| Gallery button, 30 fps, first write delayed eight seconds | 913 and 909 decoded frames, all matched the source. The second file included 793 shared frames and 116 new frames |
| Gallery button, two updates per second, same write delay | The second file covered 30.000 seconds and ended on the source picture at 34 seconds |

These runs used synthetic H.264 on Linux with FFmpeg. For the gallery test, a separate build fed the session 28 seconds of initial footage followed by live-paced packets. The Windows release uses the system media stack for the unusual long cut. These results establish the buffer behavior and the development export path. A genuine gap of more than three seconds without usable video still invalidates the old replay, as do session and encoder changes. Hard memory limits can shorten an unusually large replay.

### Capture border and progress

For the yellow window outline, Reclip follows the Windows capture session's [border request](https://learn.microsoft.com/en-us/uwp/api/windows.graphics.capture.graphicscapturesession.isborderrequired). [OBS also sets this property](https://github.com/obsproject/obs-studio/blob/master/libobs-winrt/winrt-capture.cpp). Reclip requests access only when the user opts in or restarts with a previously granted preference. Microsoft's [Win32 guidance](https://github.com/microsoft/Windows.UI.Composition-Win32-Samples/issues/97#issuecomment-1015962518) recommends requesting consent even for unpackaged apps. Capture continues if the request fails. Changing the option uses the same capture session and leaves the replay in place.

The [Windows renderer](../crates/media/src/windows/mod.rs) consumes native media progress reports. Only a change in integer percent needs to wake the UI. The gallery runs a one-second elapsed clock during a visible export and reports when the encoder stops sending updates. A full-file copy counts actual bytes. Validation and publication have separate stages so the interface can distinguish a finished encode from a file ready to share.

### Game capture and GPU work

- [OBS's hardware encoder guide](https://obsproject.com/kb/Hardware-Encoding) recommends using a dedicated video engine to save CPU. Reclip tries available hardware paths before falling back to CPU encoding at up to 720p30. GPU capture, scaling, encoding and gaming can still compete for resources.
- [OBS's WGC implementation](https://github.com/obsproject/obs-studio/blob/master/libobs-winrt/winrt-capture.cpp#L30-L39) leaves timing headroom when limiting capture updates. [Reclip](../crates/video/src/win/capture.rs) requests a half-frame minimum interval on supported systems and selects frames by compositor timestamp. The two-frame pool favors the newest frame. At startup Reclip now waits up to two seconds for the [first asynchronous transform input request](https://learn.microsoft.com/en-us/windows/win32/medfound/asynchronous-mfts) before starting capture. A static window might supply only one frame. During play it still skips frames under backpressure.
- The preferred path scales and converts a BGRA texture into NV12 in one D3D11 video processor operation. A [Media Foundation allocator](../crates/video/src/win/samples.rs) starts with two surfaces and can grow to eight. Reclip no longer requests shared textures when the manager uses the same device. [Microsoft describes the sharing attribute](https://learn.microsoft.com/en-us/windows/win32/medfound/mf-sa-d3d11-shared). [Chromium's encoder](https://chromium.googlesource.com/chromium/src/+/main/media/gpu/windows/media_foundation_video_encode_accelerator_win.cc#2631) illustrates the additional handling required across devices. Reclip keeps the NVIDIA-specific flush and rejects unexpected keyed-mutex textures. At 1080p, each NV12 image contains 3.11 MB before driver alignment. This arithmetic does not establish a change in VRAM use.
- The [window picker](../crates/recorder/src/platform/desktop.rs) requests unrelated titles only while visible. A stable foreground and valid process and minimize state normally need a full inventory only once every six seconds. The tray keeps checking the foreground every 750 ms when watching for a game. The app skips window inventories when detection is off and there is no manual target or open picker. Save-key changes and thumbnail scheduling do not require a capture restart.
- [Windows automatic stream routing](https://learn.microsoft.com/en-us/windows/win32/coreaudio/automatic-stream-routing) informed the **All apps** loopback change. If following the default output fails at startup, Reclip can use the current device. Game-only audio always stays restricted to the selected process tree. A device switch, especially one that changes sample rate, still needs testing on physical endpoints.

### CPU conversion fallback

If the D3D11 video processor is unavailable, [the Rust fallback](../crates/video/src/cpu.rs) now processes BGRA pixels in pairs and writes the two luma rows and shared chroma row together. It uses safe slices and the same integer BT.709 math. On [four input sizes](measurements/conversion.csv) targeting 1280 × 720 NV12, median conversion time dropped 32.6–34.0%. The 1920 × 1080 case went from 3.73 to 2.47 ms per frame. A separate differential test with 10,000 seeded, padded buffers found no pixel, margin or guard differences.

This times only the conversion routine. A Linux x86-64 release harness used an aligned source pitch, reused destination storage, one pinned logical CPU, 15 alternating rounds and 25 conversions per timed round. The test excludes GPU readback, black prefill, initialization and encoding. Most drivers use the GPU video processor even when the encoder runs on the CPU.

## Release checks

Preview 5 reuses the recorder's window scan to decide when to check GitHub. Automatic checks wait for the recorder to be idle. A short-lived, lower-priority copy of **reclip.exe** handles a single Windows request, sends a small result back through a pipe and exits. The recording process keeps WinHTTP out of its own address space. The [settings and testing notes](testing.md#check-versions-and-reminders) cover the opt-out, the manual button and which releases qualify.

The first public request for the repository's release list returned **33,601 bytes** of JSON in this trial. Sending the returned entity tag on the next request yielded **HTTP 304** with an empty body. Both requests still use headers and TLS. Package downloads require a user action on GitHub.

### Tray memory before a check

These medians come from [five interleaved launches per build](measurements/release-checks.csv) of the Windows x64 recorder under Wine 11. Each launch used `--tray` with reminders off, no game and the gallery closed. The Linux host sampled `/proc/<pid>/status` after 1.8 seconds. RSS includes shared pages. The Windows working set and the cost of a real game can differ.

| Recorder | Median RSS | Median anonymous RSS | Threads |
| --- | ---: | ---: | ---: |
| Preview 4 | 25,512 KiB | 6,408 KiB | 3 |
| WinHTTP loaded at launch | 26,012 KiB | 6,512 KiB | 3 |
| WinHTTP loaded in the recorder at first check | 25,572 KiB | 6,484 KiB | 3 |
| Preview 5 with a separate process for the request | 25,564 KiB | 6,504 KiB | 3 |

With reminders off, Preview 5 loaded the same modules as Preview 4 in Wine. Loading WinHTTP at launch had also loaded `jsproxy.dll` and `ws2_32.dll`. The Preview 5 ZIP grew by **51,582 bytes** over Preview 4, about 0.69%.

### Memory after a check

A second [pair of 40-second trials](measurements/release-check-memory.csv) measured the resident recorder before and after a live GitHub request with reminders enabled. The in-process version went from 25,612 KiB at ten seconds to 35,316 KiB at 40 seconds. An extra thread and WinHTTP were still present. Preview 5 went from 25,604 KiB to 27,172 KiB and returned to three threads. This left the recorder using **about 8 MiB less RSS** at the end of these two runs.

The separate process trades some transient memory and startup work during the request for a smaller footprint afterward. The samples exclude the helper's own memory. They do not measure peak memory during the request. Recheck on a Windows PC before drawing conclusions about native memory or frame times.

### Saving while checking

An isolated Linux test fed prerecorded H.264 frames at 30 fps into the session, starting with 28 seconds buffered. It ran beyond the automatic check deadline while recording, with no release request. The test delayed the first save by ten seconds, disabled reminders, started a manual check with a four-second response delay and queued a second save. It then re-enabled reminders and saved again. The three MP4s ran **30.87, 30.67 and 30.03 seconds**. All 2,747 decoded pictures matched the source frame hashes. The first two saves shared 26.87 seconds. This exercises the session, controller and writer with simulated video input.

## Gallery playback

[The gallery](../crates/gallery/src/editor.rs) requests a preview close to the displayed physical size, including display scaling and letterboxing. It rounds the width up in 128-pixel steps and waits for 180 ms of stable size. The editor requests up to 1280 pixels across. [Fullscreen playback](../crates/gallery/src/fullscreen.rs) fits within 1920 × 1080 and uses the same player and trim. [Windows playback](../crates/media/src/windows/preview.rs) reuses surfaces, closes them on replacement and can skip a readback while the UI still has an unconsumed frame. The decoder still handles the source resolution. GPUI still receives a CPU pixel buffer. Full-size playback and exports retain the original source as input.

| Gallery window | Preview surface before → after | Pixel MB/s | Gallery + decoder CPU cores | Gallery RSS MiB |
| --- | --- | ---: | ---: | ---: |
| 1160 × 762 | 1280 × 720 → 896 × 504 | 110.53 → 54.17 | 1.42 → 1.32 | 168.1 → 161.7 |
| 948 × 510 | 1280 × 720 → 512 × 288 | 110.52 → 17.69 | 1.01 → 0.75 | 165.4 → 153.5 |

[All 24 local trials](measurements/playback.csv) compare optimized preview 2 and preview 3 playback code on the same 720p30 Sunset Run clip. Each cell reports the median of six runs, with version order reversed on alternate rounds. The player was allowed 0.7 seconds to settle. Each measurement then covered about 5.1 seconds and 32 resident memory samples. CPU cores are gallery plus FFmpeg video decoder process CPU seconds divided by elapsed time. RSS counts only the gallery. Traffic is the change in decoder bytes written per second, mainly BGRA pixels. Dividing by surface bytes gives approximately 30 delivered frames per second in all four conditions. This does not measure physical display presentation.

The smaller window moved **84% fewer pixel bytes**, used **26% less measured CPU** and reduced gallery RSS by about 12 MiB. The larger window moved 51% fewer bytes and used about 7% less CPU. One-second idle measurements were near the sampling resolution. No idle improvement is claimed. These are Linux Xvfb and Mesa software rendering measurements. On Windows the API and GPU paths differ. Use the [Windows sampling procedure](testing.md#measure-a-game-locally) before drawing conclusions about game frame times.

## Searching and previewing clips

Preview 8 builds [the search index](../crates/gallery/src/collection.rs) during the background folder scan. The results are a list of indices into the same collection. Filtering reuses visible thumbnails and waits for a 110 ms pause in typing before asking for new decodes. The recorder holds no search index when the gallery is closed.

A Linux release harness created 16,384 tiny placeholder MP4s with eight game labels and 140 recording days. A directory scan took 62 ms. Building the searchable collection, including the scan, took 87 ms and about 2.2 MiB more resident memory than the raw file list. A mixed Unicode query averaged 0.44 ms. A pasted search containing 2,048 repetitions of one word averaged 0.42 ms after duplicate terms were removed. The 32,768-file case with a full metadata file took about 287 ms to scan and index. The mixed Unicode query averaged 0.85 ms. These measurements exclude video decoding, rendering and input latency.

[Hover playback](../crates/gallery/src/hover.rs) waits 375 ms, keeps at most one active hover player and runs for at most five seconds. It starts muted. Grid frames fit within 384 × 216. List rows request 92 logical pixels of width scaled to the display. Changing clips waits for the prior hover player to release its file.

| Five seconds at 384 × 216 | Frames delivered | Pixel bytes | Process CPU time | Peak RSS |
| --- | ---: | ---: | ---: | ---: |
| Muted editor playback | 150 | 49.77 MB | 2.05 s | 73.9 MiB |
| Hover playback | 50 | 16.59 MB | 1.27 s | 65.7 MiB |

The table shows medians from three runs of each player using one 1080p60 clip on Linux with FFmpeg. A separate 72-cycle cancellation test ended each cycle at the initial file descriptor count. The decoder can still process source-resolution frames. The 10 fps cap reduces transfers to the UI. Windows MediaPlayer and the GPU driver determine costs on a gaming PC.

The [replay catalog](../crates/core/src/library/catalog.rs) stores metadata in a local per-folder file. The writer captures file identity from the staged MP4, then verifies the published file before marking it eligible for cleanup. It checks at most four older metadata entries per save for stale paths. With the limit off, indexing a save does no directory scan. The tray starts a temporary worker for cleanup and pauses it when opening the gallery. It waits for any ongoing shell move to finish before showing the folder.

## Preview caching after 0.5.1

The [preview cache](../crates/gallery/src/preview_cache.rs) stores a JPEG per card, a 4 × 3 JPEG sheet for each complete, unzoomed timeline and waveform heights for the last mix. All folders share the [limit set in Storage](guide.md#preview-cache), initially 128 MB. A count limit of 12,288 files also bounds the index. If either limit is exceeded, cleanup removes older entries until usage falls to 90% of both limits. Reads update recency in memory for that session. Reopening a gallery uses the files' write times.

A new clip still needs decoding. Windows uses one [GetThumbnailAsync call](https://learn.microsoft.com/en-us/uwp/api/windows.media.editing.mediacomposition.getthumbnailasync?view=winrt-26100) per timestamp because [batch thumbnail requests can repeat a frame](https://github.com/microsoft/WindowsAppSDK/issues/5049). The gallery fills the start, middle and end first. If you open a recent save during preparation, it keeps the finished cells. The image and waveform workers ask Windows for [below-normal thread priority](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-setthreadpriority). The recorder has no preview decoder.

### Gallery measurements

We compared gallery builds from 0.5.1 (`a77adf1`) and the 0.5.2 branch (`be7d635`). Each of seven rounds launched three fresh processes. The first visit to the branch started with an empty preview directory. The second reused that directory. The baseline ran before or after that pair in alternating rounds. We left the OS file cache alone between runs.

| Median of seven runs | 0.5.1 | First visit | Cached restart |
| --- | ---: | ---: | ---: |
| Launch to eight visible cards | 2,340 ms | 2,376 ms | 324 ms |
| Click to 12 visible timeline frames | 2,412 ms | 2,312 ms | 136 ms |
| Gallery CPU time including decoders | 3,090 ms | 3,100 ms | 400 ms |
| Gallery resident memory | 155,432 KiB | 156,040 KiB | 159,612 KiB |
| Gallery anonymous resident memory | 41,764 KiB | 41,856 KiB | 42,356 KiB |

These medians come from a 1160 × 762 Linux gallery with software rendering on Xvfb and release builds with link-time optimization disabled. The eight files were copies of a 30-second 1080p60 FFmpeg test pattern with H.264 at about 12 Mbps, one keyframe a second and mono AAC. A script checked the window pixels about every 22 ms. Gallery time starts at launch. Timeline time starts at the click and ends when all pictures are visible. CPU time includes exited decoder processes, measured 320 ms after the grid filled and before opening the editor. Resident memory covers only the gallery process and includes shared pages.

First visits took about as long as 0.5.1. A cached restart used 4.1 MiB more resident memory, including 592 KiB more anonymous memory. The initial visit made eight poster requests, 12 timeline requests and one waveform request. The next launch made zero of each. Playback still opened the original MP4. The synthetic previews occupied about 175 kB in total. Actual game footage can compress very differently.

Five round trips through Favorites caused zero extra decodes. Opening a replay after three seeks still took only 12 in total. Renaming reused all three previews. Replacing the video rebuilt all three. Corrupting a card rebuilt only that card. In a separate test the gallery cleared 11,059 previews despite the recorder connection closing during cleanup. It preserved an unrelated file in the cache directory.

### Isolated CPU and memory measurements

| Optimized Linux test | 0.5.1 | 0.5.2 branch |
| --- | ---: | ---: |
| Recording writer at 12 Mbps, peak RSS | 20,816 KiB | 17,664 KiB |
| Recording writer at 60 Mbps, peak RSS | 94,304 KiB | 65,120 KiB |
| Reading a long MP4 timing table, peak RSS | 34,932 KiB | 2,172 KiB |
| Reading that timing table, CPU time | 49.51 ms | 21.46 ms |
| Waveform for one stereo track | 15.01 ms | 1.33 ms |
| Waveform for three stereo tracks | 21.81 ms | 14.50 ms |

The writer test fed 900 synthetic video packets at 50 fps with a keyframe every second, then finalized the file. Seven alternating runs per build gave median CPU times of 131 and 113 ms at 12 Mbps, and 539 and 409 ms at 60 Mbps. Peak RSS includes the test harness. Actual game capture and encoding were outside this test.

The timing parser processed 2,097,152 alternating sample durations of 799 and 801 ticks at 48 kHz, roughly 9.7 hours at 60 fps. Results are medians of seven runs. Waveform measurements include unpacking 30 seconds of 48 kHz stereo PCM in 1,024-frame blocks and computing 4,096 peaks. The one-track test used 15 runs and the three-track test used nine. They exclude media decoding and drawing.

### Windows checks still needed

[Desktop duplication](../crates/video/src/win/monitor.rs) checks the [output identity and coordinates](https://learn.microsoft.com/en-us/windows/win32/api/dxgi/ns-dxgi-dxgi_output_desc) again before handing off a queued frame. After submitting a GPU copy, it [polls the query without flushing again](https://learn.microsoft.com/en-us/windows/win32/api/d3d11/ne-d3d11-d3d11_async_getdata_flag). We still need [tests on a Windows PC](testing.md#preview-cache) for WinRT preview latency, game frame times, GPU utilization, video memory and switching monitors. Wine can run the cache and scheduling tests. It cannot establish driver performance.

## Preview 9 gallery memory

With eight clips and one favorite, Preview 8 decoded **43 thumbnails** across five round trips between Favorites and all clips. That was eight initial reads plus seven on each return. Preview 9 decoded **eight in total**, including in a longer 1,000-round-trip run. We counted thumbnail requests at the FFmpeg process boundary on the same Linux desktop with a 1400 × 812 gallery. The first and last screenshots of each filter matched byte for byte.

[The thumbnail cache](../crates/gallery/src/workers.rs) keeps recently visible images in the gallery process. It evicts the least recently shown hidden cards above 40 entries or 16 MiB of pixel buffers. The current viewport takes priority if it needs more. This budget excludes display textures, metadata and the 12-frame editor strip. A folder scan invalidates replaced or missing clips. Closing the gallery releases the cache. The recorder never loads it.

In an instrumented Windows gallery under Wine 11, grid and list changes, Favorites, searches and refreshes reused eight GPUI texture uploads. Changing the modification time of one hidden clip released and reloaded just its image. Paging through 200 clips and back produced 302 uploads and 262 releases, leaving 40 cards. This test used synthetic frame data because WinRT playback was unavailable. It exercised the D3D11 image cache independently of the decoder.

A separate 2,000-click run saw 9,392 KiB of RSS growth between click 200 and click 2,000. Live Rust allocations changed by 672 bytes, with 13 threads, 47 descriptors and eight uploads throughout. In a repeat that inspected the Windows heap, live Rust allocations were identical at clicks 200 and 1,200 while the Wine process heap reported about 5.2 MB more busy space. Repeat this comparison on a physical Windows PC before attributing the difference to a specific allocator or graphics driver.

### Repeating the same operations

The [gallery samples](measurements/preview9-gallery.csv) come from two separate Linux development processes with X11, software graphics and real MP4s. We sampled the gallery from `/proc`. Resident memory (RSS) includes shared pages and the graphics runtime. It excludes separate FFmpeg processes. Anonymous pages include allocations the system allocator may keep for later use.

| Activity | Comparison | RSS in KiB | Anonymous in KiB | Threads | Open descriptors |
| --- | --- | ---: | ---: | ---: | ---: |
| 1,000 Favorites round trips | Loaded grid → end | 202,352 → 202,800 | 47,968 → 47,988 | 30 → 30 | 23 → 23 |
| Playing in the editor | Cycles 6–12 → 26–34 | 262,832 → 262,816 | 67,452 → 67,452 | 31–32 | 24 |
| Playing fullscreen | Cycles 6–12 → 26–34 | 270,172 → 270,172 | 71,340 → 71,340 | 31–32 | 24 |
| Back in Clips after reopening | First → 26th close | 253,964 → 254,288 | 58,548 → 58,884 | 30 → 30 | 23 → 23 |

The Favorites run sampled every 50 round trips over 314 seconds. The playback run alternated between 1600 × 900 fullscreen and the editor for 34 cycles with a looping 10-second, 720p30 clip, then opened and closed the editor 26 times. The two playing rows compare medians after warmup. In 580 seconds the gallery requested eight card decodes and read the waveform once. Closing the editor released the playback threads and descriptor. RSS remained above the initial 202,212 KiB. The high-water mark and the small rise between editor closes deserve a longer check with Windows graphics drivers.

### Waveform cost

[Waveform analysis](../crates/media/src/waveform.rs) reduces decoded audio to 4,096 peak bytes per applied mix. [The gallery](../crates/gallery/src/waveforms.rs) runs one analysis at a time and keeps up to 24 results, or 96 KiB of peak data. It drops decoded samples and readers. Moving the playhead and dragging trim handles reuse the same data. A change of clip or mix cancels the prior request. Reads use a cooperative 30–120 second time budget and skip sources longer than an hour.

A separate Windows Media Foundation test under Wine bypassed the cache and supplied metadata directly. The inputs were Reclip recordings with a 30.35-second three-track mix and a 120.95-second stereo track. In an audio-only decoder control all 4,096 default-mix peaks matched FFmpeg to within one level on a 0–255 scale. Reopening the file exclusively after each job succeeded. All 12 cancellations in the default 24-job run returned within 180 ms of the signal.

**Wine showed higher memory use during repeated reads.** Its GStreamer adapter started H.264 workers even with video deselected. After 24 jobs, 12 cancelled, the process held 487.5 MiB RSS and no open MP4s. With glibc allocator tuning and lower test priority, the same workload finished at 119.1 MiB. Disabling the adapter’s H.264 decoder in a separate test brought median read times down from 7.95 to 1.11 seconds for the short file and 34.46 to 4.47 seconds for the long one. These lab settings are absent from the app.

For the next hardware pass, repeat the [recorder tests](recorder-soak.md) and [gallery checks](testing.md#fullscreen-playback-and-waveforms) separately on Windows 11. Track private memory, handles, threads and decode activity while cycling through more than 24 distinct clips, then return to an idle grid. Check cancellation, imported audio delays and immediate exit. A small Wine process that exited immediately after decoding occasionally crashed during runtime teardown. An independent C program using Media Foundation reproduced this without Reclip. The longer worker tests completed.
