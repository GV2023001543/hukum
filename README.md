# Hukum

You say it. Your PC does it. See [PRD.md](PRD.md) for the full plan.

Status: M3 (Holo cloud AI for tasks with several steps), in progress.

## Build

Needs Rust stable and the Microsoft C++ Build Tools. In PowerShell:

```powershell
cargo build --release
Set-Alias hukum-cli "$PWD\target\release\hukum-cli.exe"
```

## Use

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

## Cloud AI

Off by default. Simple commands never need it. To use it for tasks with
several steps, get a key at https://platform.hcompany.ai and run:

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

`holo_tasks` runs the 10 tasks of the PRD with the real cloud AI. It needs a
key and Private Mode off. `$env:HUKUM_TASKS = "1,5"` picks some of them.

```powershell
cargo test -p hukum-core --test live calculator -- --ignored --nocapture --exact
```
