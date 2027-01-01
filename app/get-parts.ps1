# Gets the programs and small models that come inside the installer. Run it
# once in a new copy of the source, before building:
#
#   powershell -ExecutionPolicy Bypass -File app\get-parts.ps1
#
# Every file has a fixed version and a fixed checksum.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$app = Join-Path $PSScriptRoot 'src-tauri'
$work = Join-Path ([IO.Path]::GetTempPath()) "hukum-parts-$PID"
New-Item -ItemType Directory $work | Out-Null

function Get-Part($url, $sha) {
    $file = Join-Path $work ([IO.Path]::GetFileName($url))
    Invoke-WebRequest $url -OutFile $file -UseBasicParsing
    if ($sha) { Assert-Sum $file $sha }
    $file
}
function Assert-Sum($file, $sha) {
    if ((Get-FileHash $file -Algorithm SHA256).Hash -ne $sha) { throw "Wrong checksum: $file" }
}

try {
    # The server for the local AI, without the parts that Hukum does not use.
    $zip = Get-Part 'https://github.com/ggml-org/llama.cpp/releases/download/b13810/llama-b13810-bin-win-vulkan-x64.zip' '7850b6925a12084c97f459ef95c710d979319f3fa1975d5f10f797418b9eb87a'
    Expand-Archive $zip (Join-Path $work 'engine')
    $engine = New-Item -ItemType Directory -Force (Join-Path $app 'engine')
    $wanted = 'LICENSE-LLVM-OpenMP', 'ggml*.dll', 'libomp.dll', 'llama-common.dll', 'llama-server-impl.dll', 'llama-server.exe', 'llama.dll', 'mtmd.dll'
    Get-ChildItem (Join-Path $work 'engine') -Recurse -File -Include $wanted -Exclude 'ggml-rpc.dll' | Copy-Item -Destination $engine

    # Speech or not, and the two general parts for finding "Hukum" in sound.
    # The last part, hukum.onnx, was made for Hukum: see voice-training.
    $voice = New-Item -ItemType Directory -Force (Join-Path $app 'voice')
    $sherpa = 'https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models'
    $words = 'https://github.com/dscripka/openWakeWord/releases/download/v0.5.1'
    Copy-Item (Get-Part "$sherpa/silero_vad.onnx" '9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6') (Join-Path $voice 'vad.onnx')
    Copy-Item (Get-Part "$words/melspectrogram.onnx" 'ba2b0e0f8b7b875369a2c89cb13360ff53bac436f2895cced9f479fa65eb176f') (Join-Path $voice 'pitches.onnx')
    Copy-Item (Get-Part "$words/embedding_model.onnx" '70d164290c1d095d1d4ee149bc5e00543250a7316b59f31d056cff7bd3075c1f') (Join-Path $voice 'describe.onnx')
    Copy-Item (Join-Path $PSScriptRoot '..\voice-training\hukum.onnx') $voice

    # TinyASR turns speech into text. This is its pack with English.
    $packed = Get-Part 'https://huggingface.co/TelegramMessenger/TinyASR/resolve/0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239/models/en-ru-uk.tzf.gz' '5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53'
    $speech = Join-Path $voice 'speech.tzf'
    $from = New-Object IO.Compression.GZipStream ([IO.File]::OpenRead($packed)), ([IO.Compression.CompressionMode]::Decompress)
    $to = [IO.File]::Create($speech)
    try { $from.CopyTo($to) } finally { $to.Dispose(); $from.Dispose() }
    Assert-Sum $speech '78ab8bfdf294829dcc804ec9403283bb9ce4e69483ea59812c49ea5934b7ee69'
    'All parts are here.'
} finally {
    Remove-Item $work -Recurse -Force
}
