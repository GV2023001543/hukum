# How hukum.onnx was made

`hukum.onnx` decides 12 times a second whether the last 1.3 seconds of sound
end with "Hukum". It is the last of three parts. The first two, `pitches.onnx`
and `describe.onnx`, are general parts of openWakeWord. They turn sound into
96 numbers for every 80 ms, and are not changed.

[train.py](train.py) trains it in a few minutes on a small graphics card. It
needs the descriptions of all sounds as files, which are not in this
repository: they are several GB.

## What it learned from

- The name in 14 ways of saying it, with 300 mixed Kokoro voices and with VCTK
  voices, mostly followed by a request.
- Similar words: "who can", "how come", "book him", "kumkum", "welcome".
- About 25 hours of other people, partly as heard from across a room: books,
- Indonesian sentences with the word "hukum" from real people.

Everything was mixed with rooms, noise and other people talking. The sources
and their licences are in `app/src-tauri/licenses/wake-word.txt`.

## How good it is

Measured on 31 December 2026 with the whole chain: name, end of the request,
and text. The voices are computer voices that were never used in training or
for choosing the limits.

| Around the user | Hukum reacted | All words right |
|---|---|---|
| A fan | 41 of 48 | 28 |
| Quiet speech | 42 of 49 | 34 |
| Others talk, 15 dB softer | 38 of 49 | 26 |
| Others talk, 10 dB softer | 29 of 48 | 16 |
| Others talk, 5 dB softer | 17 of 52 | 9 |

- Two hours of other people talking without a pause: 6 false alarms.
- A quiet room: none.

A real user with a real microphone was not measured.
