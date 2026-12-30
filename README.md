# Hukum

You say it. Your PC does it. See [PRD.md](PRD.md) for the full plan.

Status: all parts are built. The 10 tasks of the PRD were run with the real cloud
AI. On the current code 9 of 10 pass. Task 4 fails often: the AI changes the word
"Hukum" into another one, and Hukum then asks before typing it.
Not tested yet: a second laptop, and two screens with different scaling.

## Install

Run `target\release\bundle\nsis\Hukum_0.1.0_x64-setup.exe` (see Build). It
installs for your user only and needs no administrator. It is not signed yet,
so Windows may warn you.

Press Ctrl+Alt+Space in any app, type a command and press Enter. Hukum also
has an icon next to the clock: Open, Private Mode, Settings, Quit.

Uninstalling keeps your settings, history and the speech model in
`%LOCALAPPDATA%\Hukum`, and your cloud key. To remove them too, first use the
delete buttons in Settings.

## Build

Needs Rust stable, the Microsoft C++ Build Tools and Node.js. Voice also needs
CMake and libclang:

```powershell
uv tool install cmake
uv venv "$env:LOCALAPPDATA\hukum-build-tools"
uv pip install --python "$env:LOCALAPPDATA\hukum-build-tools" libclang==18.1.1
$env:LIBCLANG_PATH = "$env:LOCALAPPDATA\hukum-build-tools\Lib\site-packages\clang\native"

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

## Local AI

Optional. It does one step that is not an exact command, such as "tick the
checkbox please". It works without internet and in Private Mode.

```powershell
winget install Ollama.Ollama
ollama pull qwen3-vl:2b-instruct      # about 2 GB
hukum-cli local                       # is it ready?
```

## Voice

English. Download the speech model (148 MB) in Settings, then use the
microphone button. It is recognized on this computer, and nothing runs until
you have read the text and pressed Enter.

## Cloud AI

Off by default. Simple commands never need it. To use it for tasks with
several steps, get a key at https://platform.hcompany.ai. Save it in Settings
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
- The speech model download, once, when you click it.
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
goal_safety, goal_picture. These use a scripted model, never the cloud.
`local_ai` uses the real local model.

The voice test speaks 10 commands with the voices of Windows, silently:

```powershell
cargo test --release -p hukum-core --features voice --test voice -- --ignored --nocapture
```

[tests/tasks.md](tests/tasks.md) lists the test tasks. `holo_tasks` runs the
10 tasks of the PRD with the real cloud AI. It needs a
key and Private Mode off. `$env:HUKUM_TASKS = "1,5"` picks some of them.

```powershell
cargo test -p hukum-core --test live calculator -- --ignored --nocapture --exact
```
