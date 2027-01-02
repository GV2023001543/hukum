"""Train a small addition (LoRA) to the AI of Hukum, with tasks that the user
approved. The original model is only read.

    python train.py --check                      look at the data and the PC
    python train.py --llama C:\\path\\to\\llama.cpp   train, and write new.gguf

Hukum then compares new.gguf with the original model, and only uses it if it is
better. See README.md.
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

LEAST_EXAMPLES = 30  # Hukum asks for 50 and keeps about a fifth for the test.
GB = 1 << 30
# The original models, and the memory that the graphics card needs for them.
MODELS = {"0.8B": ("Qwen/Qwen3.5-0.8B", 4), "2B": ("Qwen/Qwen3.5-2B", 6), "4B": ("Qwen/Qwen3.5-4B", 12)}


def read(path: Path) -> list[dict]:
    """The examples, as "prompt" and "completion". Stops at the first bad one."""
    if not path.is_file():
        sys.exit(f"{path} is missing. Write it in Hukum: Settings, Memory & Learning, Model adaptation.")
    rows = []
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        try:
            row = json.loads(line)
            roles = [message["role"] for message in row["prompt"]]
            good = roles[0] == "system" and roles[-1] == "user" and row["completion"][0]["role"] == "assistant"
            steps = json.loads(row["completion"][0]["content"])["steps"]
            good = good and steps and all(step["do"] and step["what"] for step in steps)
        except (ValueError, KeyError, IndexError, TypeError):
            good = False
        if not good:
            sys.exit(f"Line {number} of {path} is not a training example. Write the file again in Hukum.")
        # Hukum always uses the model without its thinking.
        rows.append({**row, "chat_template_kwargs": {"enable_thinking": False}})
    if len(rows) < LEAST_EXAMPLES:
        sys.exit(f"{len(rows)} examples are not enough, it needs {LEAST_EXAMPLES}. The model would learn them by heart.")
    return rows


def card_memory() -> int:
    """In GB, from the driver. 0: no card that can do it."""
    try:
        command = ["nvidia-smi", "--query-gpu=memory.total", "--format=csv,noheader,nounits"]
        out = subprocess.run(command, capture_output=True, text=True, check=True).stdout
        return round(max(int(line) for line in out.split()) / 1024)
    except (OSError, ValueError, subprocess.CalledProcessError):
        return 0


def train(rows: list[dict], model: str, folder: Path) -> Path:
    # Only now: these are large, and --check works without them.
    import torch
    from datasets import Dataset
    from peft import LoraConfig
    from transformers import AutoModelForCausalLM, AutoTokenizer
    from trl import SFTConfig, SFTTrainer

    if not torch.cuda.is_available():
        sys.exit("PyTorch does not see the graphics card. Install the version for CUDA.")
    adapter = folder / "training"
    trainer = SFTTrainer(
        model=AutoModelForCausalLM.from_pretrained(model, dtype=torch.bfloat16, device_map={"": 0}),
        processing_class=AutoTokenizer.from_pretrained(model),
        train_dataset=Dataset.from_list(rows),
        # Only the answers count, because the questions are in "prompt".
        args=SFTConfig(
            output_dir=str(adapter),
            per_device_train_batch_size=1,
            gradient_accumulation_steps=4,
            num_train_epochs=3,
            learning_rate=1e-4,
            max_length=2048,
            bf16=True,
            gradient_checkpointing=True,
            save_strategy="no",
            report_to="none",
            seed=1,
        ),
        peft_config=LoraConfig(
            r=8,
            lora_alpha=16,
            lora_dropout=0.05,
            task_type="CAUSAL_LM",
            target_modules=["q_proj", "k_proj", "v_proj", "o_proj", "gate_proj", "up_proj", "down_proj"],
        ),
    )
    trainer.train()
    trainer.save_model(str(adapter))
    return adapter


def main() -> None:
    home = Path(os.environ.get("LOCALAPPDATA", ".")) / "Hukum" / "adapt"
    parser = argparse.ArgumentParser(description="Train an addition to the AI of Hukum.")
    parser.add_argument("--folder", type=Path, default=home, help="where train.jsonl is")
    parser.add_argument("--model", choices=MODELS, default="2B", help="the model that Settings shows")
    parser.add_argument("--llama", type=Path, help="the source code of llama.cpp")
    parser.add_argument("--check", action="store_true", help="only look, do not train")
    options = parser.parse_args()

    model, needed = MODELS[options.model]
    rows = read(options.folder / "train.jsonl")
    print(f"{len(rows)} good examples.")
    if (memory := card_memory()) < needed:
        sys.exit(f"{model} needs a graphics card from NVIDIA with {needed} GB. This PC has {memory} GB.")
    if (free := shutil.disk_usage(options.folder).free) < 20 * GB:
        sys.exit(f"It needs 20 GB on the drive, and {free // GB} GB are free.")
    if options.check:
        print("This PC can do it.")
        return
    convert = (options.llama or Path()) / "convert_lora_to_gguf.py"
    if not convert.is_file():
        sys.exit("--llama has to be the folder of llama.cpp with convert_lora_to_gguf.py in it.")

    adapter = train(rows, model, options.folder)
    # Hukum never sees a file that is only half written.
    half = options.folder / "new.part"
    command = [sys.executable, str(convert), str(adapter), "--base-model-id", model]
    subprocess.run([*command, "--outfile", str(half), "--outtype", "f16"], check=True)
    half.replace(options.folder / "new.gguf")
    shutil.rmtree(adapter)
    print("Done. In Hukum, press “Compare the new version”.")


if __name__ == "__main__":
    main()
