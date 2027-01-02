You say it. Your PC does it.

**To install:** download the file that ends with `x64-setup.exe` below and open it. It is for Windows 11 on a 64-bit Intel or AMD PC and needs no administrator.

Hukum is not signed yet, so Windows may show "Windows protected your PC". If you downloaded the file from this page, click **More info**, then **Run anyway**.

After the installation Hukum downloads its local AI by itself (3.1 GB on most PCs, less with little memory, more with a large graphics card). If you had Hukum before, only what is new is downloaded.

**New in 0.4.0**
- Hukum remembers. "Remember that my manager is Priya", "my browser is Edge", "when I say art setup, open Notepad and Paint". A new answer replaces the old one.
- It learns from corrections: "no, I meant Edge". If you open the bar after speaking, the words that it heard stand there to correct.
- A task that worked twice, or that you approved with "that's right", is done the same way next time. Every button is looked up and checked again.
- Settings has a new section, Memory & Learning: see, search, change and delete everything, or turn it off.
- It shows you where to click. Ask "where is the Save button?" or "where do I click to turn on dark mode?" and a ring marks the place. Nothing is clicked.
- "Scroll to the end of the page" goes to the end, "put the words see you on Friday into this document" types exactly that, and a plan that leaves out a page you named goes on to it.
- "Open Wikipedia" brings the browser to the front, if Windows left it behind another window.
- All memories stay on this PC, locked for your Windows account. Passwords, keys and card numbers are never remembered.

**New in 0.3.7**
- No more "Hukum paused. Continue?" after its own action. If a step closes the window, Hukum goes on or finishes. If another window comes to the front, it goes back to its own. It still asks if you use the mouse or keyboard meanwhile.

**New in 0.3.6**
- Hukum listens to the end. It sometimes stopped listening in the middle of a request, if it was not sure at once that it heard its name.
- If the quick listener is in doubt, the words of the better one decide.
- Adding an H Company key is simple: a name, the key, and below it which keys work.
- The keys take turns, and if one fails, the next one goes on at once.
- New installations: it listens for "Hukum", looks at the screen and does not answer with a voice. Private Mode is off, but nothing is sent before you agree for a service. Updates keep your settings.
- After the first installation a note shows once how to add keys. Every message has an X.

**New in 0.3.5**
- A second local model, Holo3.1 0.8B by H Company, finds and clicks things on the screen. Hukum checks every step, and it runs on your PC.
- Hukum follows your window while it works. It waits for pages that are still loading, and looks again if something changed.
- It says "done" only if it did every part that it can check. Otherwise it tells you what is missing.
- It stays in the open page instead of opening another app, and goes on after a "Save as" window.
- The local AI starts by itself, comes back after a crash, and does more without the cloud.
- **Important:** restarting, shutting down and signing out now always ask, also with "Do everything without asking". Please update if you use that setting.

**New since 0.3.0**
- A second speech model reads what you say after "Hukum". In the tests, commands without any wrong word went from 63 % to 84 %.
- Telugu and Hindi are out for now. English comes first, and they will return later.
- H Company can have several keys. They take turns, and if one fails, the next one goes on.

**New since 0.2**
- It can see. Ask "what is on this screen", or say "click the red circle". The local AI looks at the picture, on your PC. A blue frame and an eye show when it looks.
- You choose who works first, the AI on your PC or your AI service.
- Sending and deleting always ask, also with "Do everything without asking".

**Good to know**
- The local AI is small, and its answers can be wrong. The [test report](https://github.com/GV2023001543/hukum/blob/main/tests/report-2027-01-01.md) shows what works and what does not.
- It was tested on one PC, and "Hukum" itself only with computer voices.
- Showing where to click is new. If Hukum is only guessing the place, it says so. The last changes of 0.4.0 went through a part of the screen tests, not all of them.
- Passwords, payments and terminals stay blocked.
- `SHA256.txt` has the checksum of the installer.
