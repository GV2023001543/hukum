# Hukum

You say it. Your PC does it. See [PRD.md](PRD.md) for the full plan.

Say "Hukum, open Notepad". Nothing else is needed: no button, no Enter.

## Install

Run `target\release\bundle\nsis\Hukum_0.2.0_x64-setup.exe` (see Build). It
installs for your user only and needs no administrator. It is not signed yet,
so Windows may warn you.

At the end of the installation Hukum opens and gets its local AI by itself:
1.3 GB, or a smaller one on a PC with less than 11 GB of memory. It checks the
file and starts it, and from then on it starts together with Hukum. A lost
connection or a restart does not matter, the download goes on. You can cancel
it, and repair or delete the file in Settings. Voice and simple commands work
without any download.

Hukum is a blue drop of light at the top of the screen. It becomes small when you do
not need it. Pull it to another place, click it or press Ctrl+Alt+Space to
type, and right-click it for the menu. There is also an icon next to the clock.
It answers in writing. If you want it to speak too, turn that on in Settings.

Uninstalling keeps your settings, history and models in
`%LOCALAPPDATA%\Hukum`, and your cloud key. To remove them too, first use the
delete buttons in Settings.

## Use it

| You say | What does it |
|---|---|
| "Hukum, open Notepad and type hello" | Rust, without any AI |
| "Hukum, open VS Code and run my project" | Rust. It presses Ctrl+F5 in VS Code |
| "Hukum, silence the PC", "which planet is the biggest" | The local AI |
| Long questions, tasks with several steps | The local AI. If it cannot do it, the cloud AI goes on, if you allowed it |
| "Hukum, ask the cloud AI why the sky is blue" | The cloud AI, if you allowed it |
| "Hukum, stop" | Stops the task. Esc does too |

- Typing works too. "Hukum" is not needed there.
- If something is risky, Hukum asks on the screen. Only a click allows it.
- To never be asked, turn on "Do everything without asking" in Settings, or
  click "Always allow everything" in a question. Hukum then also deletes and
  sends without a question. Terminals, passwords and payments stay blocked.
- While the PC is locked, Hukum ignores all voices.
- No pause is needed before the name, and other people may talk meanwhile.
- Settings turn off the name, the voice or the microphone.
- Answers of the local AI can be wrong.

## Build

Needs Rust stable, the Microsoft C++ Build Tools and Node.js:

```powershell
powershell -ExecutionPolicy Bypass -File app\get-parts.ps1   # once: engine and voice files

cd app
npm install
npx tauri build          # the app and its installer
```

The command line tool alone needs only Rust and the C++ Build Tools:

```powershell
cargo build --release -p hukum-cli
Set-Alias hukum-cli "$PWD\target\release\hukum-cli.exe"
```

If the build stops with LNK1104, run it again. An antivirus sometimes holds a
new file for a moment.

## Command line

```powershell
hukum-cli list --delay 3                 # what can be clicked in the front window
hukum-cli click "Save" --delay 3
hukum-cli type "Hello" --delay 3
hukum-cli run "open downloads"
hukum-cli run "show numbers" --delay 3   # then type a number
```

The delay gives you time to switch windows. Esc stops everything.

High-risk or unknown buttons ask first. Type `yes` and press Enter to allow
one action. Anything else means no, and the question expires after 60 seconds.
If you click or type in another window while Hukum works, it pauses and asks.

## Local AI and voice

Everything here runs on this computer, also in Private Mode. Hukum starts the
local AI in the background, on the graphics card if there is one, and starts it
again if it crashes. It uses about 1.7 GB of memory. On battery it leaves the
graphics card after three minutes without work, and comes back as soon as you
say "Hukum". With the battery saver on, it uses the processor.

Listening costs about 2 % of one processor core. Sound is never saved. Voice
understands English.

## Cloud AI

Off by default. The local AI always comes first. The cloud AI only helps when
the local one could not do something, or when you ask for it. To allow that,
get a key at https://platform.hcompany.ai. Save it in Settings
and turn off Private Mode there, or run:

```powershell
hukum-cli key set        # the key stays hidden, kept in Windows Credential Manager
hukum-cli private off    # shows what may be sent, and asks first
hukum-cli key test
hukum-cli run "Calculator: work out 25 x 4 and check that it shows 100"
```

`hukum-cli private on` stops all cloud requests again, and
`hukum-cli key delete` removes the key.

The AI only suggests one action at a time. Hukum checks each one. It asks you
before text, buttons or web pages that you did not name in your command.

## What uses the internet

- The cloud AI, only with your consent and never in Private Mode.
- The download of the local AI, once, after the installation. It comes from
  huggingface.co and sends nothing about you.
- Websites and apps that you ask Hukum to open.
- Microsoft's WebView2, which draws the windows, sometimes asks Microsoft for
  its own configuration. Hukum gives it no data and cannot switch this off.

## Files

The log is in `%LOCALAPPDATA%\Hukum\logs\hukum.log`. It holds times, action
types and results, never your text, commands, window titles or file names.

Exit codes: 0 done, 1 failed, 2 not confirmed, 3 refused, 4 paused,
5 stopped, 6 name not clear.

## Test

```powershell
cargo test --workspace
```

The live tests take over the screen for a few seconds each, so do not touch
the mouse or keyboard. Names: calculator, settings, explorer, notepad, chrome,
esc, frozen, opening, approval, takeover, goal_calculator, goal_notepad,
goal_safety, goal_picture, vscode (opens VS Code and runs a small project).
These use a scripted model, never the cloud.

These use the real local AI: `local_ai` (takes over the screen), `requests`
(sorts 156 requests, runs none), `engine_life` (start, crash, restart) and
`engine_rests_on_battery`.

The voice tests use the voices of Windows with added noise. They make no sound:

```powershell
cargo test --release -p hukum-core --features voice --test voice -- --ignored --nocapture
```

[tests/tasks.md](tests/tasks.md) lists the test tasks. `holo_tasks` runs the
10 tasks of the PRD with the real cloud AI. It needs a
key and Private Mode off. `$env:HUKUM_BRAIN = "local"` uses the local AI
instead. `$env:HUKUM_TASKS = "1,5"` picks some of them.
On 30 December 2026 each of the 10 tasks passed, but not all in one run: 1, 4
and 10 needed a second or third try, after a fix or a better check.

```powershell
cargo test -p hukum-core --test live calculator -- --ignored --nocapture --exact
```
