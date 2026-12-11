# Stasis

A small Windows tool that suspends Discord's raw input buffer thread (the one that calls
`GetRawInputData`; older builds host it in `discord_utils.node`) so it stops interfering with
input latency.
Thread suspension only: no DLL injection, no memory patching, no changes to Discord files.

> **Disclaimer.** Stasis is an independent project and is not affiliated with, endorsed
> by, or sponsored by Discord Inc. "Discord" is a trademark of its owner. The tool does not
> inject code, patch memory or modify Discord files, but Discord's terms of service may restrict
> third-party tools: use it at your own risk.
>
> **Compatibility.** Detection was verified against one Discord build, where the raw input
> thread owns a window of class `DiscordRawInputSink`. A Discord update may rename things; the
> tool then shows `Thread Valid : No` and does nothing.

## Usage

1. Start Discord, then run `Stasis.exe`.
2. A green-on-black console shows one block per suspended thread for `delay` seconds (default 5):

   ```
   RAWINPUT:
    Thread Valid   : Yes
    Thread ID      : 0x00001A2C
    Start RVA      : 0x00D1EABC (discord_utils.node)
    Process        : Discord.exe (PID 12345)
    State          : Suspended
   ```

   The scan repeats every 500 ms while the console is open, so a thread that appears a moment
   after Discord starts is still caught. If nothing is found by the end, a single block with
   `Thread Valid : No` is shown.
3. The console closes and the tool moves to the system tray. Tray menu: **Status**,
   **Pause/Resume watching**, **Run at startup** (HKCU Run key), **Exit**. Hovering the tray icon
   shows a one-line summary: `Suspended 1 thread (PID 12345)`, `Waiting for Discord` or `Paused`. Hovering the tray icon\r\n   shows a one-line summary, e.g. `Suspended 1 thread (PID 12345)`, `Waiting for Discord` or `Paused`.
4. When the locked Discord process exits, the tool waits for a new matching process, locks onto
   it and shows a balloon: "Locked onto Discord (PID X)".
5. Every 5 minutes the tool checks that its threads are still suspended and suspends them
   again if Discord resumed them (while not paused).
6. **Exit** resumes every thread the tool suspended.

Processes match by prefix: any exe starting with `discord` and ending in `.exe`
(Discord, DiscordPTB, DiscordCanary, DiscordDevelopment, ...). Other names (e.g. `Vesktop.exe`)
only match when listed in `extra_names`.

Detection order (first non-empty tier wins): (a) thread description containing `rawinput`;
(b) thread start address inside `discord_utils.node` (via the thread handle, else via
`NtQuerySystemInformation` extended process info); (c) the thread owning a window whose class
contains `rawinput` (ignoring case and `_`, so both `raw_input` and `DiscordRawInputSink` match).
Threads are opened with `THREAD_QUERY_INFORMATION` when allowed (needed to read start addresses),
falling back to the limited rights.

## config.toml

`config.toml` is embedded in the binary at build time, so the exe works on its own. To change
settings without rebuilding, place a `config.toml` next to the exe: it replaces the built-in one.

| Key             | Default     | Meaning                                                     |
|-----------------|-------------|-------------------------------------------------------------|
| `target_prefix` | `"discord"` | Exe-name prefix to match                                    |
| `extra_names`   | `[]`        | Extra exact exe names to match                              |
| `delay`         | `5`         | Seconds the console stays open                              |

## Known limitation

While the raw input thread is suspended, **push-to-talk and global hotkeys in Discord do not
work**. Pause does not resume suspended threads; use Exit for that.
If Stasis is killed (Task Manager, crash), threads stay suspended until Discord restarts.

## Notes

- Requested rights: `PROCESS_QUERY_LIMITED_INFORMATION`, `THREAD_SUSPEND_RESUME`,
  `THREAD_QUERY_LIMITED_INFORMATION`, plus `THREAD_QUERY_INFORMATION` (optional, see above).
  Two further additions are unavoidable and documented here:
  `SYNCHRONIZE` on the process handle (required to wait for process exit), and the ToolHelp
  module snapshot, which the OS opens internally with broader rights (works for same-user
  processes, no admin needed). If reading a thread's start address is denied with limited
  rights, detection method (b) is skipped and (a)/(c) are used.
- The WMI `Win32_ProcessStartTrace` subscription normally needs admin. Without it the tool
  silently falls back to the 500 ms snapshot poll, which is fully functional.
- **Antivirus:** suspending threads of another process is behavior some antivirus products
  flag as suspicious. The tool does nothing else, but you may need to add an exception.
- The release binary is unsigned, so Windows SmartScreen may warn when you first run it.
- There are no command-line options and no log file; the tool is console/tray only.

## Build

```
cargo build --release
```
Output: `target\release\Stasis.exe`. Pushing a `v*` tag builds and publishes a release
via GitHub Actions.

## License

Copyright (c) 2026 Vext & Dexu. **All Rights Reserved.** See [LICENSE](LICENSE).
