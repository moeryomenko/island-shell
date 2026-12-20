# Configuration and controls

Use the defaults or start from [the example](../config/island-shell.toml). An unknown key, invalid type or out-of-range value causes startup or `--check-config` to fail with the original file left intact. Restart after editing an app configuration. Configured calendar files reload separately.

| Section and key | Default | Meaning |
|---|---|---|
| `island.output` | `auto` | Choose the first named output in lexical order, or specify an exact name such as `DP-1`. A missing named output falls back to the automatic choice. |
| `island.layer` | `overlay` | `overlay` or `top` |
| `island.top_margin` | 8 | Visible body margin in logical pixels, 0–96 |
| `island.notch` | false | Attach the island to the screen edge with a flat top and rounded lower corners. This sets the visible top margin to zero. |
| `island.exclusive_zone` | 0 | Fixed Wayland exclusive zone, 0–120 logical pixels. The compositor includes the surface margin when reserving space. With the default body margin of 8, a zone of 56 typically reserves 52 logical pixels. |
| `island.reserve_compact` | false | Reserve only the visible clock or media height and its top margin. This takes precedence over `exclusive_zone` and keeps the expanded panel from increasing the reservation. |
| `island.clock_width`, `clock_height` | 232, 44 | Resting width and height, 120–640 by 32–96 |
| `island.media_width`, `media_height` | 360, 60 | Compact media width and height, 180–800 by 32–120. Track title and controls share a single row. |
| `island.panel_width`, `panel_max_height` | 440, 544 | Open viewport, 260–800 by 240–900 before constraining to the output |
| `island.close_on_pointer_leave` | false | Close after a 450 ms leave if the shell lacks keyboard focus |
| `appearance.font_family` | `sans-serif` | Installed font family for all island text, such as `Inter`, `Noto Sans` or `JetBrains Mono`. Pango resolves fallback glyphs. |
| `appearance.neon_text` | false | Add a cyan halo and cool tint to bright text while keeping the glyphs legible. |
| `appearance.theme` | `default` | Set to `dark` for smoky charcoal glass or `black` for a nearly opaque surface and a compact media player. In `black`, clicking the island during playback opens the player. Its Controls button opens the system overview. |
| `appearance.tint_opacity` | 0.34 for `default`, 0.83 for `dark`, 0.95 for `black` | Optional base alpha override, 0.15–0.95 |
| `appearance.bevel`, `rim` | 8, 1 | Logical pixels, 1–16 and 0.5–3 |
| `appearance.reduced_motion` | false | Snap geometry and light changes to their targets and use a static playback indicator |
| `appearance.high_contrast` | false | Increase body opacity for legibility |
| `clock.format`, `date_format`, `full_date_format` | `%H:%M`, `%a, %b %d`, `%A, %B %e` | Chrono strftime patterns. Formats that show seconds refresh at most once per second. |
| `clock.week_start` | `monday` | `monday` or `sunday` |
| `media.paused_grace_seconds` | 20 | Keep paused media visible for 0–600 seconds |
| `media.preferred_players` | `[]` | Ordered full MPRIS bus names, such as `org.mpris.MediaPlayer2.spotify` |
| `media.artwork_directories` | `[]` | Up to eight local directories, with paths relative to the config file accepted |
| `media.fetch_remote_artwork` | false | Fetch HTTPS artwork advertised by the player. Requires `curl`. |
| `media.video_thumbnail_directories` | `[]` | Up to eight local directories where mpv can use a video frame as its cover. Relative paths are accepted. Requires `ffmpeg` and `timeout` from GNU Coreutils. |
| `calendar.files` | `[]` | Up to 16 local ICS files, with paths relative to the config file accepted |
| `audio.max_volume` | 1.0 | Slider maximum, 0.2–1.5 of normal output volume |

The clock uses the system timezone and the first specified locale from LC_ALL, LC_TIME and LANG. English is the fallback locale. Service labels and controls are in English. Pango shapes metadata separately from labels, matches fallback fonts, and ellipsizes long strings.

## Calendar policy

Files are limited to 512 KiB each and 512 events per file. The view reports errors while retaining valid parsed entries. It supports DATE events, exclusive all-day DTEND, UTC and floating local times, IANA TZID, and daily through yearly RRULE, RDATE and EXDATE using the `rrule` crate. Subdaily recurrence, custom VTIMEZONE definitions, recurrence overrides, EXRULE, PERIOD-type recurrence dates and timed duration rendering are outside this subset. An ambiguous time uses its earlier occurrence. A nonexistent local DTSTART is reported as an invalid entry. The parser bounds recurrence expansion and the number of visible agenda rows. It displays timed starts using the current local timezone.

## Artwork policy

The shell uses the player's MPRIS artwork URL. PNG and JPEG artwork is limited to 1 MiB and 2048 by 2048 decoded pixels. Local files must be inside `artwork_directories`. For Firefox artwork, add the `firefox-mpris` directory from the path printed by `playerctl --player=firefox metadata mpris:artUrl` while a track is playing. With `fetch_remote_artwork = true`, the shell contacts the HTTPS server in the player's artwork URL. HTTPS downloads are limited to four seconds and three redirects.

When mpv advertises a local video through MPRIS and artwork is unavailable, the shell can use a frame from the video. Add the directory containing the video to `video_thumbnail_directories` and install the mpv MPRIS plugin if the player is missing from the island. Videos use an already-open file descriptor and the frame extraction runs for at most five seconds. Local artwork and video paths must be hostless `file:///` URIs for regular files. Symlinks beneath the configured roots and paths that traverse outside them are rejected.

The preview fits within 96 by 96 pixels. The shell uses the note icon while loading and when no cover is available. Cover results are cached while the same player owns the corresponding artwork or video URL.
