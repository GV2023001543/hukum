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

    # Finding "Hukum" in sound, speech or not, and less noise.
    $voice = New-Item -ItemType Directory -Force (Join-Path $app 'voice')
    $base = 'https://github.com/k2-fsa/sherpa-onnx/releases/download'
    $tar = Get-Part "$base/kws-models/sherpa-onnx-kws-zipformer-zh-en-3M-2025-12-20.tar.bz2"
    & "$env:SystemRoot\System32\tar.exe" -xf $tar -C $work
    $kws = Join-Path $work 'sherpa-onnx-kws-zipformer-zh-en-3M-2025-12-20'
    Copy-Item (Join-Path $kws 'encoder*chunk-8-left-64.int8.onnx') (Join-Path $voice 'encoder.onnx')
    Copy-Item (Join-Path $kws 'decoder*chunk-8-left-64.onnx') (Join-Path $voice 'decoder.onnx')
    Copy-Item (Join-Path $kws 'joiner*chunk-8-left-64.int8.onnx') (Join-Path $voice 'joiner.onnx')
    Copy-Item (Join-Path $kws 'tokens.txt') $voice
    Copy-Item (Get-Part "$base/asr-models/silero_vad.onnx") (Join-Path $voice 'vad.onnx')
    Copy-Item (Get-Part "$base/speech-enhancement-models/gtcrn_simple.onnx") (Join-Path $voice 'clean.onnx')
    $sums = @{
        'encoder.onnx' = '2ca84d6bfe73e1ea3c9c49f600f7cad1c9ddd423c53c906b8bfe802444dd78d5'
        'decoder.onnx' = '63a22dd60f40fff082ac3e09afa507f6787da36df76ded2fbe145fa233e22c21'
        'joiner.onnx'  = '190d4067b4cc20b72a42a1916e69d92052000fb7051a427ebb1bc72a69207dc1'
        'tokens.txt'   = '2d3f32311f9b692b964da3c90e830258d3e78e013cb0c992dbfb15cd5a1a71b0'
        'vad.onnx'     = '9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6'
        'clean.onnx'   = 'e77603ac0c23dac3227dd2d7135b3a585cbee2679048aecfa886657d3ae1b534'
    }
    foreach ($name in $sums.Keys) { Assert-Sum (Join-Path $voice $name) $sums[$name] }
    'All parts are here.'
} finally {
    Remove-Item $work -Recurse -Force
}
