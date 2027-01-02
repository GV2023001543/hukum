# Hukum

**You say it. Your PC does it.** Hukum is a voice assistant for Windows 11. Say
"Hukum, open Notepad" and it happens. No button, no Enter, no account. It sees
what is on the screen, and its AI runs on your own PC.

**[Download Hukum for Windows](https://github.com/GV2023001543/hukum/releases/latest)**

## Get started in 4 steps

> [!IMPORTANT]
> **Do all four steps. Hukum works best with its local AI and a Holo key together.**
>
> **Step 1. Install the latest version.** Open
> [Releases](https://github.com/GV2023001543/hukum/releases/latest), download the
> file that ends with `x64-setup.exe`, and open it. If Windows warns you, see
> [More about installing](#more-about-installing).
>
> **Step 2. Open Settings.** Right-click the Hukum icon and click **Settings**.
>
> **Step 3. Add your Holo keys.** Under **AI services**, open H Company Holo and
> agree. [Get a key from H Company](https://platform.hcompany.ai/?product=modelsapi),
> give it a name, paste it and press **Add key**. Hukum checks it at once, and the
> list shows which keys work. Add 3 to 4 keys from different accounts. They take
> turns, and if one fails or reaches its limit, the next one goes on.
>
> **Step 4. Let the Qwen models download, and keep Private Mode off.** Hukum gets
> all its models by itself after the installation. **On this PC** in Settings
> shows how far they are. **Private Mode** is off in a new installation, so that
> Holo can help when the AI on your PC cannot do something.

With Private Mode off, Hukum may send your request and what it needs from the
window, such as its texts or a picture of it, to the service you chose. Nothing
is sent before you agreed to that service, and Settings shows first what it gets.
With Private Mode on, Hukum still works, but only with the AI on your PC.

[![Hukum answers a question, opens an app, asks before it deletes, and plays a film on YouTube](docs/demo.gif)](docs/demo.mp4)

[Watch the video](docs/demo.mp4) (49 seconds, no sound). It shows the real app.
The commands are typed here, and saying them after "Hukum" does the same.
Waiting between the scenes was cut.

| It answers | It asks before something risky |
|---|---|
| ![Hukum explains how rainbows form](docs/answer.png) | ![Hukum asks before it clicks Delete](docs/ask.png) |

## More about installing

You need Windows 11 on a 64-bit Intel or AMD PC, about 3 GB of free space, a
microphone for speaking, and the internet for the first start.

1. Open the [latest release](https://github.com/GV2023001543/hukum/releases/latest)
   and download the file that ends with `x64-setup.exe`.
2. Open it. Hukum is not signed yet, so Windows may show "Windows protected
   your PC". If you downloaded the file from this page, click **More info**, then
   **Run anyway**.
3. Click through the installer. It installs for your user only and needs no
   administrator.
4. Hukum opens and gets its local AI by itself. Wait for it, or start already:
   voice and simple commands work without it. A note tells you about Holo keys,
   only this once. Click **Add keys**, or close it and do it later.
5. Say "Hukum, open Notepad".

To check the file first, compare this with `SHA256.txt` of the release:

```powershell
Get-FileHash "$HOME\Downloads\Hukum_*_x64-setup.exe"
```

To update, install the new version over the old one. Your settings stay.

The local AI has parts for words, for listening and for pictures. Hukum chooses
them for your memory and graphics card, see [Local AI](#local-ai-screen-and-voice).
On most PCs that is 3.1 GB. Settings shows how much space they need and how
much is free. Hukum checks the files and starts the AI, and from then on it starts together with Hukum. A lost
connection or a restart does not matter, the download goes on. You can cancel
it, and repair or delete the files in Settings. Hukum was tested on one PC, with
16 GB of memory and an RTX 3050. If something does not work on yours, please
[open an issue](https://github.com/GV2023001543/hukum/issues).

Hukum is a blue drop of light at the top of the screen. It becomes small when you do
not need it. Pull it to another place, click it or press Ctrl+Alt+Space to
type, and right-click it for the menu. There is also an icon next to the clock.
It answers in writing. If you want it to speak too, turn that on in Settings.
Every message has an X to close it, and goes away by itself.

To remove Hukum, open Windows Settings, Apps, Installed apps. That keeps your
settings, history and models in `%LOCALAPPDATA%\Hukum`, and your keys. To remove
them too, first use the Remove and Delete buttons in Settings.

## Use it

| You say | What happens |
|---|---|
| "Hukum, open Notepad and type hello" | Hukum does it itself, without any AI |
| "Hukum, open VS Code and run my project" | It presses Ctrl+F5 in VS Code |
| "Hukum, silence the PC", "which planet is the biggest" | The AI on your PC answers or finds the right command |
| "Hukum, open YouTube", then "play any Telugu comedy movie" | It searches in the open YouTube page, picks a whole movie and checks that it plays |
| Then "pause", "play another one", "play the second one" | The same page goes on |
| "Hukum, search for running shoes" | It searches in the open website if that has a search (YouTube, Amazon, Wikipedia ...), or in the app that Hukum just opened. Otherwise on Google |
| "Hukum, search the web for running shoes" | It always uses Google |
| "Hukum, what is on this screen?" | It looks at the screen and tells you |
| "Hukum, where is the Save button?", "where do I click to turn on dark mode?" | It marks the place on the screen with a ring and says where it is. It clicks nothing |
| "Hukum, click the red circle" | It also finds what has no name, and shows you the place before it clicks |
| Long questions, tasks with several steps | The AI on your PC tries. If it cannot do it, the service you chose goes on, if you chose one |
| "Hukum, ask the cloud AI why the sky is blue" | The service you chose |
| "Hukum, ask Gemini why the sky is blue" | Google Gemini, if you set it up. Never another one instead |
| "Hukum, show me the mouse settings" | It opens that page of Windows Settings |
| "Multiply 6 by 7", while Calculator is open | It types the sum and reads the result |
| "Hukum, remember that my manager is Priya", later "who is my manager" | It remembers, and answers from that |
| "Hukum, when I say work setup, open VS Code and Chrome", later "start my work setup" | It opens both |
| "Hukum, no, I meant Edge" | It opens Edge, and learns from it |
| "Hukum, do that again", "continue", "what did I do yesterday" | It knows the last tasks |
| "Hukum, stop" | Stops the task. Esc does too |

- Typing works too. "Hukum" is not needed there.
- If something is risky, Hukum asks on the screen. Only a click allows it.
- To never be asked, turn on "Do everything without asking" in Settings, or
  click "Always allow everything" in a question. Hukum still asks before it
  sends or deletes something, or restarts the PC. Terminals, passwords and payments
  stay blocked.
- While the PC is locked, Hukum ignores all voices.
- No pause is needed before the name, and other people may talk meanwhile.
- Settings turn off the name, the voice or the microphone.
- Answers of the local AI can be wrong.

## Build it yourself

You do not need this to use Hukum. It needs Rust stable, the Microsoft C++
Build Tools and Node.js. The plan and all rules are in [PRD.md](PRD.md).

```powershell
powershell -ExecutionPolicy Bypass -File app\get-parts.ps1   # once: engine and voice files

cd app
npm install
npx tauri build          # the app and its installer
```

The installer is then in `target\release\bundle\nsis`. GitHub builds the
releases in the same way, see
[release.yml](.github/workflows/release.yml). To publish a version, change it in
`app/src-tauri/tauri.conf.json`, commit, and push a tag such as `v0.3.6`.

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

## Local AI, screen and voice

Everything here runs on this computer, also in Private Mode. Hukum starts the
local AI in the background, on the graphics card if there is one, and starts it
again if it crashes or hangs. After every start each part gets a small real task,
and Settings shows the result. If other apps need memory, the local AI makes
itself smaller and goes on. It uses up to 3.1 GB of the graphics card. On battery it leaves the
graphics card after twenty minutes without work, and comes back as soon as you
say "Hukum". With the battery saver on, it uses the processor.

| Your PC | Local AI |
|---|---|
| 12 GB of memory or more, and a graphics card with 6 GB | Qwen3.5 4B |
| 11 GB of memory, or 7 GB and a graphics card with 4 GB | Qwen3.5 2B |
| Less | Qwen3.5 0.8B |

With 7 GB of memory or more, a second model, Holo3.1 0.8B by H Company, decides
what to click on the screen. It only proposes one action at a time. Hukum checks it with
the same rules as always and does it itself.

**The screen.** Hukum first asks Windows for the names of buttons and texts, as a
screen reader does. That is quick and exact. Some apps do not tell them. Then
Hukum takes a picture of that window and reads the words in it, and if that is
not enough, the local AI looks at the picture. After a click it looks whether
something changed. A blue frame and an eye show when Hukum looks. Pictures are
never saved, and a picture of the whole screen never leaves your PC. You can
turn this off in Settings.

From the moment you call Hukum until the task ends, it also follows the window you
are in. It waits for a page that is still loading, and looks again if the screen
changed while it was deciding. For this it only compares pictures in memory.

On the test PC with an RTX 3050 a new picture takes about 1 to 2 seconds. Without
a graphics card it took about 9 seconds, and short requests about 1 second.
In 51 of 60 pictures of real apps and websites the 2B model found the right place.

**The voice.** Listening costs about 3 % of one processor core. Sound is never
saved and never leaves your PC. Hukum understands English. Other languages may
come later. Two speech models work together: a quick one finds the name, and a
better one (Qwen3-ASR, on the processor, about 1.3 GB of memory) reads what comes
after it. It needs about half a second. PCs with less than 7 GB of memory only
use the quick one.

| Requests without any wrong word | Quick one alone | Both |
|---|---|---|
| 180 commands for Hukum, computer voices, British and Indian | 63 % | 84 % |
| 300 requests by real people, with the name put before them | 39 % | 52 % |

## Memory and learning

Hukum gets to know you. In Settings, under **Memory & Learning**, you can see,
search, change and delete everything it knows, or turn all of it off.

- **What you tell it:** facts, your names for apps, and workflows. "Forget my
  manager" deletes one, "forget everything" deletes all, after a question.
- **What you correct:** say "no, I meant Edge", or click the text in the bar after
  speaking and correct the word there. Corrections change how Hukum reads
  the text. They do not change the speech model.
- **What it notices:** the apps you use often, and the steps that worked. If you
  often open the same apps together, it offers to make a workflow of them.
  Nothing else about you is kept without your yes.

Everything is in one file on this PC, `%LOCALAPPDATA%\Hukum\memory.db`, locked
for your Windows account. Another user of the PC has an own, separate one. No AI
service gets any of it. Passwords, codes, keys and card numbers are refused,
also if you ask. Workflows never open terminals such as PowerShell. Each step
is looked up and checked again, never replayed from old places on the screen.

Training a model with your approved tasks is a separate, optional thing for PCs
with a larger graphics card. See [adaptation](adaptation/README.md).

## AI services

The local AI comes first. Another service only helps when the local one could
not do something, or when you ask for it. You choose which one in Settings
under "AI services", or none at all. If you want the service to do the work
first, change "Who works first".

| Service | Usual model | Needs |
|---|---|---|
| H Company Holo | holo3-1-35b-a3b | [a key](https://platform.hcompany.ai/?product=modelsapi) |
| Google Gemini | gemini-3.5-flash-lite | [a key](https://aistudio.google.com/apikey) |
| Groq | qwen/qwen3.8-27b | [a key](https://console.groq.com/keys) |
| OpenAI | gpt-6.2-sol | [a key](https://platform.openai.com/api-keys) |
| Anthropic Claude | claude-opus-5-6 | [a key](https://platform.claude.com/settings/keys) |
| OpenRouter | you choose | [a key](https://openrouter.ai/settings/keys) |
| Ollama | you choose | Ollama on this PC |
| Other service | you choose | an address that works like OpenAI's |

1. Open the service in Settings. Read what is sent to that company and agree.
   The consent is for this company only.
2. Click "Get a key", make one on that page, and save it here. Windows Credential Manager keeps it. Hukum never shows it
   again and never writes it anywhere else.
3. Change the model if you want, and press Test. The test sends a made-up
   window and a made-up picture. It finds out whether the model answers in the
   right form, calls functions and finds things in a picture.
4. Choose it under "Service". Under "If it does not answer" you can allow a
   second one. Without it, Hukum asks you before another
   service gets your request.

Hukum shows whom it asks while it waits, with a cloud if data leaves the PC,
and names the service and the model under the answer. In Private Mode nothing
goes to a cloud service. One on this PC still works. Models that Ollama runs in
its own cloud are refused. "Remove" deletes the key and takes the consent back.

For H Company, give a name and a key and press "Add key". Hukum checks it at once,
and a list shows which keys work. You can add up to five. Its usual model needs no
test. The model and the test are under "More options". The keys take turns
(round robin). If one is refused, has no credit, reaches its limit or H Company
has a problem with it, the next one goes on, and that one rests. If all are at
their limit, Hukum waits for the one that is free first.

The same without the app:

```powershell
hukum-cli services                      # what is set up, and what is chosen
hukum-cli key set --service gemini      # the key stays hidden
hukum-cli key test --service gemini
hukum-cli key delete --service gemini
hukum-cli private on                    # stops all cloud requests
```

Without `--service`, the key is the one of H Company. Consent, models and the
choice are in Settings.

The AI only suggests one action at a time. Hukum checks each one. It asks you
before text, buttons or web pages that you did not name in your command.

## What uses the internet

- The AI services in the cloud, each only with your consent and never in
  Private Mode.
- The download of the local AI, once, after the installation. It comes from
  huggingface.co and sends nothing about you.
- Websites and apps that you ask Hukum to open.
- Microsoft's WebView2, which draws the windows, sometimes asks Microsoft for
  its own configuration. Hukum gives it no data and cannot switch this off.

## Files

The log is in `%LOCALAPPDATA%\Hukum\logs\hukum.log`. It holds times, action
types and results, never your text, commands, window titles or file names.
`memory.db` beside it holds what Hukum remembers, see
[Memory and learning](#memory-and-learning).

Exit codes: 0 done, 1 failed, 2 not confirmed, 3 refused, 4 paused,
5 stopped, 6 name not clear.

## Test

```powershell
cargo test --workspace
```

The live tests take over the screen for a few seconds each, so do not touch
the mouse or keyboard. Names: calculator, settings, explorer, notepad, chrome,
esc, frozen, opening, approval, takeover, goal_calculator, goal_notepad,
goal_safety, goal_picture, drawn_buttons, youtube (plays videos without sound in its own
Chrome), vscode (opens VS Code and runs a small project).
None of them uses the cloud.

These use the real local AI: `local_ai`, `context` and
`drawn_buttons` (take over the screen), `requests`
(sorts 156 requests, runs none), `engine_life` (start, crash, restart) and
`engine_rests_on_battery`.

The voice tests use the voices of Windows with added noise. They make no sound:

```powershell
cargo test --release -p hukum-core --features voice --test voice -- --ignored --nocapture
```

[The report of 1 January 2027](tests/report-2027-01-01.md) shows 31 tasks on the screen, with
all failures. [tests/tasks.md](tests/tasks.md) lists the test tasks. `holo_tasks` runs the
10 tasks of the PRD with the service you chose. It needs its
key and Private Mode off. `$env:HUKUM_BRAIN = "local"` uses the local AI
instead. `$env:HUKUM_TASKS = "1,5"` picks some of them.
On 30 December 2026 each of the 10 tasks passed, but not all in one run: 1, 4
and 10 needed a second or third try, after a fix or a better check.

```powershell
cargo test -p hukum-core --test live calculator -- --ignored --nocapture --exact
```

## Licence

Hukum is under the [MIT License](LICENSE). The parts made by others keep their
own licences, for example `vendor/tinyasr` (Apache License 2.0). They are listed
in [app/src-tauri/licenses](app/src-tauri/licenses/README.txt).

The film in the demo video is "Big Buck Bunny", (c) copyright 2008, Blender
Foundation / www.bigbuckbunny.org, under
[CC BY 3.0](https://creativecommons.org/licenses/by/3.0/).
