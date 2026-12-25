<p align="center">
  <img src="assets/icon.png" width="112" alt="AutoKey icon">
</p>

<h1 align="center">AutoKey</h1>

<p align="center">
  A lightweight auto typer that types your text like a real person.<br>
  Windows · macOS (Apple Silicon &amp; Intel) — one small file, no installer.
</p>

## Features

- **Human-like typing** – realistic speed and spacing, natural pauses, typos that get
  noticed and corrected, bursts and slow-downs in rhythm, varying key-hold times
  ([details below](#how-the-human-typing-works)).
- **Presets** – Relaxed, Natural, Fast, Expert and Robotic, or fine-tune speed (10–250 WPM),
  typos, pauses, rhythm and variation yourself.
- **Safe to use** – a countdown before typing, AutoKey hides itself so focus returns to your
  window, and typing pauses automatically if you click somewhere else.
- **Floating status panel** – while AutoKey types, a small always-on-top panel shows which
  app it is typing into ("Typing into “Google Chrome”"), the progress and time left, the
  hotkeys, and Pause / Resume and Stop buttons. It never takes the keyboard
  away from the window being typed into; drag it anywhere and AutoKey remembers the spot.
  It can be turned off in Settings.
- **Lives in the system tray** – closing the window keeps AutoKey running in the tray (menu bar
  on macOS), so the hotkeys keep working. Click the tray icon to bring the window back, or
  right-click it for AutoKey's menu – in the app's own theme and accent colour, with what
  AutoKey is doing right now, **Show** and **Exit**.
  Starting AutoKey again also just shows the window.
- **Global hotkeys** – start / pause / resume (F8), stop (F9 or Esc) from any app. If another
  app already uses a default key, AutoKey picks a free one and tells you.
- **Appearance settings** – theme (System, Light, Dark), accent colour (12 presets or any
  custom colour) and font size (11–24 pt), all in the Settings window.
- **Code editors** – code comes out exactly as written, although editors indent lines and close
  brackets by themselves ([details below](#typing-into-code-editors)).
- **Practical options** – line breaks with Enter, Shift+Enter (chat apps), Alt+Enter or Ctrl+Enter
  (spreadsheet cells) or any other combination, Unicode or real key codes (for remote desktops, VMs
  and games on Windows), drag & drop text files, paste from the clipboard, any language and emoji.
- **Hide from screen sharing** – an option in Settings, or a hotkey you pick for it, keeps AutoKey
  out of screenshots, screen recordings, screen sharing and remote access apps, while it stays
  visible on your own screen.
  Microsoft Remote Desktop still shows it, and on macOS 15.4 and later many screen sharing apps
  ignore the option.
- **Small and light** – a single ~5 MB executable, starts instantly and uses no CPU while idle.

## Download and run

AutoKey is a single file. There is nothing to install.

| Platform | File | First run |
|---|---|---|
| **Windows 10/11** (x64; Windows 11 on ARM runs it too) | `AutoKey_windows_v<version>.exe` | Double-click it. Windows SmartScreen may warn about an unknown publisher: choose **More info → Run anyway**. |
| **macOS 10.15+** (Apple Silicon and Intel, universal) | `AutoKey_macos_v<version>.zip` | Unzip, move **AutoKey.app** to *Applications*, then right-click it → **Open** (the app is not notarised). Allow AutoKey under **System Settings → Privacy & Security → Accessibility** – macOS requires this for any app that types. |

Settings are stored in `%APPDATA%\AutoKey` (Windows) or `~/Library/Application Support/AutoKey`
(macOS). AutoKey never connects to the internet.

## How to use

1. Paste or write the text in the editor (or drop a text file onto the window).
2. Pick a typing style – a preset or your own settings.
3. Click **Start typing**. AutoKey hides itself and, after the countdown, types into the
   window you were using before. Or click into any text field and press **F8**.
4. Follow along on the floating status panel, or use the hotkeys: **F8** pauses and resumes,
   **F9** or **Esc** stops. When typing finishes, AutoKey flashes in the taskbar (Dock on macOS).
5. Closing the window hides AutoKey in the tray. Click the tray icon to bring it back; to
   quit, right-click the tray icon and choose **Exit**.

If you click into another window while AutoKey types, typing pauses so no text lands in the
wrong place. Click back into your text and press **Resume** on the panel (or **F8**).

Right-click the tray icon for AutoKey's menu. It shows what AutoKey is doing and follows your
theme and accent colour.

The text you already typed is highlighted in the editor while AutoKey works, and the status
bar shows progress, time left and corrected typos.

## How the human typing works

Before typing, AutoKey turns the text into a timed sequence of key presses
([`src/typing/planner.rs`](src/typing/planner.rs)):

- **Speed & spacing** – the average time between keystrokes matches the chosen WPM, but every
  interval is randomly varied (log-normal, like real typing) and depends on the keys involved,
  using a model of a QWERTY keyboard: the same finger on two different keys is slow,
  alternating hands and common letter pairs ("th", "er", "in", …) are fast, and Shift, digits
  and symbols cost extra time.
- **Pauses** – short gaps between words, longer ones after commas and sentences, longer
  still at new lines and paragraphs, plus occasional "thinking" pauses and rare hesitations
  inside long words.
- **Rhythm** – the pace drifts slowly up and down, some words come out in quick fluent bursts,
  and the first keystrokes are a little slower while the "typist" warms up.
- **Typos** – hitting a neighbouring key, swapping two letters, doubling or skipping a letter,
  holding Shift too long ("THe"). Like a real person, AutoKey often notices a mistake only
  a few keystrokes later, pauses, presses Backspace and retypes. With *Fix typos* off, the
  mistakes stay in the text.
- **Key holds** – every key is held down for a short, varying time instead of being tapped
  in zero milliseconds.

With *Fix typos* on, the final text is always exactly your text; the test suite checks this
for hundreds of random typing sessions.

## Typing into code editors

Code editors change what you type: they indent new lines, add closing brackets, quotes and
tags, and show suggestions that Enter would accept. Choose how AutoKey deals with that under
**Settings → Typing → Code editors**:

- **Exact** – the code comes out exactly as written, in VS Code, Sublime Text and other code
  editors, and it looks like ordinary typing: each new line starts right at its own
  indentation, the way the editor's auto-indent would put it, and then its content is typed.
  Start at the beginning of an empty line.

  How: together with every Enter, AutoKey deletes what the editor added after the cursor, closes
  its suggestions and replaces the indentation the editor put on the new line with the line's
  own. Editors re-indent a line that starts with a closing bracket or closing tag the moment it
  is typed, so that key brings the line's own indentation back with it. `</` gets its `/`
  after a space that is deleted again, so the editor does not complete the tag. These editing
  keys go out in one burst with the key they belong to (a single `SendInput` call on Windows).
  The editor applies a burst before it redraws, so none of it shows on screen, and pausing or
  stopping never leaves the editor halfway through. The test suite types code in models of
  Sublime Text and VS Code that do all of this, and checks that between bursts the text up to
  the cursor is always exactly the code typed so far
  ([`src/typing/editor_model.rs`](src/typing/editor_model.rs)).
- **Skip indent** – leaves out the indentation at the start of lines and lets the editor indent
  them, for editors such as Vim.

## Build from source

AutoKey is written in **Rust** with **egui/eframe**: a native, GPU-rendered UI compiled into
one self-contained executable, with no web view, runtime or installer. That is why it is
only ~5 MB and starts instantly on every platform.

Requirements: [Rust](https://rustup.rs) 1.95 or newer. On Windows, the MSVC toolchain
(Visual Studio Build Tools, "Desktop development with C++").

```sh
cargo run --release                      # run from source
cargo test                               # unit tests
```

| Platform | Command | Output |
|---|---|---|
| Windows | `powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1` | `dist\AutoKey_windows_v<version>.exe` |
| macOS | `./scripts/build-macos.sh` | `dist/AutoKey_macos_v<version>.zip` (universal `AutoKey.app`) |

`<version>` is the version in `Cargo.toml`, e.g. `AutoKey_windows_v1.0.0.exe`. GitHub releases use the
same file names.

**Continuous integration:** [`.github/workflows/build.yml`](.github/workflows/build.yml)
builds both platforms on every push. Push a tag such as `v1.0.0` to publish the files
as a GitHub release.

### Project layout

```
src/
  main.rs            window setup and start-up
  runner.rs          runs eframe on AutoKey's own event loop (works around an eframe bug)
  app.rs             main window, settings window, status panel, tray menu, glue
  theme.rs           light/dark themes, accent colour, font size
  widgets.rs         buttons, switches, sliders, colour picker, icons
  fonts.rs           native UI fonts (Segoe UI, San Francisco, …)
  hotkeys.rs         global hotkeys
  tray.rs            tray icon: a click shows AutoKey, a right click opens its menu
  instance.rs        single running copy: starting AutoKey again shows the window
  settings.rs        settings file
  platform.rs        OS-specific helpers (focus, permissions)
  typing/
    planner.rs       the human typing model
    layout.rs        keyboard geometry (finger travel, neighbouring keys)
    profile.rs       typing settings and presets
    engine.rs        background typing thread: countdown, pause, focus guard
    keyboard.rs      keystroke output (SendInput, Quartz)
    editor_model.rs  (tests) text fields and code editors that indent and close brackets
assets/              icon (PNG, ICO, ICNS)
packaging/           Windows manifest, macOS Info.plist
scripts/             build scripts
```

### Developer extras

- `cargo test -- --ignored --nocapture dump_sample_plan` prints the keystroke timeline the
  typing model generates for a sample sentence.
- `cargo test -- --ignored injected_keystrokes` (Windows) checks the real `SendInput` output
  with a low-level keyboard hook that swallows the test keystrokes, so no app receives them.
