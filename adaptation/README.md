# Model adaptation (optional)

Hukum remembers and learns without any of this. Memories are rows in a small
database. They never change a model.

This folder is for people who also want to train a small addition (a LoRA
adapter) to the AI on their PC, from tasks that they approved themselves.

**The training script was not run yet.** The PC where Hukum is made has a
graphics card with 4 GB, and the 2B model needs 6 GB. Tested are the script's
checks of the data and the PC, and in Hukum the comparison, the versions and
the way back, with small test adapters.

## What you need

- A graphics card from NVIDIA: 4 GB for Qwen3.5 0.8B, 6 GB for 2B, 12 GB for 4B
- 16 GB of memory and 20 GB on the drive
- Python 3.11 or newer, and the source code of
  [llama.cpp](https://github.com/ggml-org/llama.cpp)

## The steps

1. In Settings, under Memory & Learning, open **Model adaptation** and turn on
   **Collect approved tasks for training**. After a task that went well, say
   "that's right". Only these tasks are collected. Passwords, codes and keys
   are never saved, and personal facts are left out.
2. With 50 tasks, press **Write the training file**. Hukum keeps about a fifth
   of them for the test. The file `train.jsonl` has your requests as plain
   text, so look at it before you give it to anyone.
3. Train. This downloads the original model and some GB of programs:

   ```powershell
   pip install -r requirements.txt
   python train.py --check
   python train.py --llama C:\path\to\llama.cpp
   ```

4. In Settings, press **Compare the new version**. Hukum asks the original and
   the new model the same questions: your tasks that were kept back, and ten
   usual ones. The new version is only used if it gets at least two more of
   your tasks right, and no usual one less.
5. Every version stays in the list. You can go back to an earlier one, or to
   the original model, at any time. The original file never changes.

Hukum never trains by itself, never uses screenshots for it, and sends nothing
anywhere.
