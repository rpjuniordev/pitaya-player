# Gera o APK assinado do Pitaya Player em C:\Pitaya\instalador.
# Uso:  pwsh -File C:\Pitaya\pitaya-player\gerar-apk.ps1
# A versão vem do src-tauri\tauri.conf.json (mudar também em Cargo.toml e package.json).
$ErrorActionPreference = 'Stop'
$projeto = $PSScriptRoot
$sdk = 'C:\Pitaya\android-sdk'
$chave = 'C:\Pitaya\player-chave'
$saida = 'C:\Pitaya\instalador'
$env:ANDROID_HOME = $sdk
$env:NDK_HOME = "$sdk\ndk\28.2.13676358"
$env:CARGO_TERM_COLOR = 'never'
$ferramentas = "$sdk\build-tools\36.0.0"

Set-Location $projeto
$versao = (Get-Content 'src-tauri\tauri.conf.json' -Raw | ConvertFrom-Json).version
npx tauri android build --ci --apk --target aarch64 armv7
if ($LASTEXITCODE) { throw "A compilação falhou ($LASTEXITCODE)." }

$cru = Get-ChildItem 'src-tauri\gen\android\app\build\outputs\apk\universal\release\*.apk' |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
$apk = "$saida\Pitaya Player $versao.apk"
& "$ferramentas\zipalign.exe" -f -P 16 4 $cru.FullName $apk
if ($LASTEXITCODE) { throw 'zipalign falhou.' }
& "$ferramentas\apksigner.bat" sign --ks "$chave\pitaya-player.jks" --ks-key-alias pitaya-player --ks-pass "file:$chave\senha.txt" $apk
if ($LASTEXITCODE) { throw 'A assinatura falhou.' }
& "$ferramentas\apksigner.bat" verify --print-certs $apk
if ($LASTEXITCODE) { throw 'A conferência da assinatura falhou.' }
Remove-Item "$apk.idsig" -ErrorAction Ignore
"APK pronto: $apk ($([math]::Round((Get-Item $apk).Length / 1MB, 1)) MB)"
