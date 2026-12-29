# Hukum

You say it. Your PC does it. See [PRD.md](PRD.md) for the full plan.

Status: M2 (Safety and privacy, no AI yet).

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
esc, frozen, opening, approval, takeover.

```powershell
cargo test -p hukum-core --test live calculator -- --ignored --nocapture --exact
```
