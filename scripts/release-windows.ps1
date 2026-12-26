# Builds the Windows installers on this computer, signs them with the Certum code signing
# certificate in SimplySign Desktop, and adds them to the tag's draft release that CI made
# for the other systems, with their entries in latest.json. The command line (`detour`) is
# signed first and goes into the installers and, zipped, into the release on its own.
# With -Store the MSI is made again for the Microsoft Store (Detour_<version>_x64_store.msi)
# and leaves WebView2 to Windows: the Store takes only installers that download nothing, and
# with WebView2 inside it is about 300 MB. The Store's description has to begin with the need
# for WebView2. Last, scripts/mcpb.py makes the MCP bundle from every system's command line.
#
# Needs: SimplySign Desktop signed in, the GitHub CLI signed in, the updater key at
# ~/.tauri/detour-updater.key (or TAURI_SIGNING_PRIVATE_KEY), Python for the MCP bundle. Its password comes from
# TAURI_SIGNING_PRIVATE_KEY_PASSWORD, or the build asks for it. PowerShell can't set
# an empty variable, so for a key without a password start it from Git Bash:
#
#   TAURI_SIGNING_PRIVATE_KEY_PASSWORD= powershell -ExecutionPolicy Bypass -File scripts/release-windows.ps1

param(
  # Build and sign, but don't touch the release.
  [switch]$NoUpload,
  # Upload what an earlier run built.
  [switch]$SkipBuild,
  # Make the Microsoft Store's MSI too.
  [switch]$Store
)

$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

$version = (Get-Content src-tauri\tauri.conf.json -Raw | ConvertFrom-Json).version
$tag = "v$version"
$repo = "INotSleep/Detour"

function Step($text) { Write-Host "`n== $text" -ForegroundColor Cyan }

# ---------- the certificate ----------

Step "Certificate"
$cert = Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert |
  Where-Object { $_.HasPrivateKey -and $_.Issuer -like "*Certum*" -and $_.NotAfter -gt (Get-Date) } |
  Sort-Object NotAfter -Descending | Select-Object -First 1
if (-not $cert) { throw "No Certum code signing certificate: start SimplySign Desktop and sign in." }
Write-Host "$($cert.Subject), until $($cert.NotAfter.ToString('yyyy-MM-dd'))"

$signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
  Sort-Object FullName -Descending | Select-Object -First 1
if (-not $signtool) { throw "signtool.exe not found: install the Windows SDK." }

# ---------- the updater key ----------

if (-not $env:TAURI_SIGNING_PRIVATE_KEY) {
  $key = Join-Path $HOME ".tauri\detour-updater.key"
  if (-not (Test-Path $key)) { throw "No updater key at $key." }
  $env:TAURI_SIGNING_PRIVATE_KEY = Get-Content $key -Raw
}

# ---------- build and sign ----------

$sidecar = Join-Path $root "src-tauri\binaries\detour-x86_64-pc-windows-msvc.exe"
$cliZip = Join-Path $root "target\release\detour-cli-$version-windows-x86_64.zip"

# The command line, signed, where Tauri takes it for the installers (scripts/sidecar.mjs
# would build it again unsigned: DETOUR_SIDECAR_READY tells it not to). Then Tauri signs
# the app before packing it, and each installer.
if (-not $SkipBuild) {
  Step "Building the command line"
  cargo build -p detour-cli --release --locked
  if ($LASTEXITCODE -ne 0) { throw "The command line build failed." }
  New-Item -ItemType Directory -Force (Split-Path $sidecar) | Out-Null
  Copy-Item (Join-Path $root "target\release\detour.exe") $sidecar -Force
  & $signtool.FullName sign /sha1 $cert.Thumbprint /fd sha256 /tr http://time.certum.pl /td sha256 $sidecar
  if ($LASTEXITCODE -ne 0) { throw "Signing the command line failed." }
  $zipDir = Join-Path $env:TEMP "detour-cli-zip"
  Remove-Item -Recurse -Force $zipDir -ErrorAction SilentlyContinue
  New-Item -ItemType Directory $zipDir | Out-Null
  Copy-Item $sidecar (Join-Path $zipDir "detour.exe")
  Compress-Archive -Path (Join-Path $zipDir "detour.exe") -DestinationPath $cliZip -Force
  $hash = (Get-FileHash $cliZip -Algorithm SHA256).Hash.ToLower()
  [IO.File]::WriteAllText("$cliZip.sha256", "$hash  $(Split-Path $cliZip -Leaf)`n", (New-Object Text.UTF8Encoding $false))

  Step "Building $tag"
  $config = Join-Path $env:TEMP "detour-sign.json"
  $sign = @{ bundle = @{ windows = @{ certificateThumbprint = $cert.Thumbprint; digestAlgorithm = "sha256"; timestampUrl = "http://time.certum.pl"; tsp = $true } } }
  [IO.File]::WriteAllText($config, ($sign | ConvertTo-Json -Depth 5), (New-Object Text.UTF8Encoding $false))
  $env:DETOUR_SIDECAR_READY = "1"
  npm run tauri build -- --bundles nsis,msi --config src-tauri/tauri.bundle.conf.json --config $config
  if ($LASTEXITCODE -ne 0) { throw "The build failed." }
}

$bundle = Join-Path $root "target\release\bundle"
$files = @{
  nsis = Join-Path $bundle "nsis\Detour_${version}_x64-setup.exe"
  msi = Join-Path $bundle "msi\Detour_${version}_x64_en-US.msi"
  store = Join-Path $bundle "store\Detour_${version}_x64_store.msi"
}

# The same app packed again without anything that installs WebView2. Tauri gives it the MSI's
# name, so the MSI and its update signature stand aside meanwhile.
if ($Store -and -not $SkipBuild) {
  Step "Building the Store's MSI"
  $storeDir = Split-Path $files.store
  Remove-Item -Recurse -Force $storeDir -ErrorAction SilentlyContinue
  New-Item -ItemType Directory -Force $storeDir | Out-Null
  $aside = Join-Path $storeDir "aside"
  New-Item -ItemType Directory $aside | Out-Null
  Move-Item $files.msi, "$($files.msi).sig" $aside
  try {
    $storeConfig = Join-Path $env:TEMP "detour-store.json"
    $storeSettings = @{ bundle = @{ createUpdaterArtifacts = $false; windows = $sign.bundle.windows + @{ webviewInstallMode = @{ type = "skip" } } } }
    [IO.File]::WriteAllText($storeConfig, ($storeSettings | ConvertTo-Json -Depth 6), (New-Object Text.UTF8Encoding $false))
    npm run tauri bundle -- --bundles msi --config src-tauri/tauri.bundle.conf.json --config $storeConfig
    if ($LASTEXITCODE -ne 0) { throw "The Store's MSI failed." }
    Move-Item $files.msi $files.store
  } finally {
    Move-Item (Join-Path $aside "*") (Split-Path $files.msi) -Force
    Remove-Item $aside
  }
}

Step "Checking signatures"
& $signtool.FullName verify /pa /q $sidecar
if ($LASTEXITCODE -ne 0) { throw "Not signed: $sidecar" }
Write-Host "signed  detour.exe (command line)"
foreach ($file in @($files.nsis, $files.msi)) {
  & $signtool.FullName verify /pa /q $file
  if ($LASTEXITCODE -ne 0) { throw "Not signed: $file" }
  if (-not (Test-Path "$file.sig")) { throw "No update signature: $file.sig" }
  Write-Host "signed  $(Split-Path $file -Leaf)"
}

# Windows comes without the Visual C++ runtime: a program that needs it as a DLL doesn't start there.
foreach ($exe in $sidecar, (Join-Path $root "target\release\detour-desktop.exe")) {
  if ([Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($exe)) -match "(?i)vcruntime140(_1)?\.dll|msvcp140\.dll") { throw "$(Split-Path $exe -Leaf) needs the Visual C++ runtime ($($Matches[0]))." }
}
Write-Host "neither program needs the Visual C++ runtime"

if ($Store) {
  & $signtool.FullName verify /pa /q $files.store
  if ($LASTEXITCODE -ne 0) { throw "Not signed: $($files.store)" }
  Write-Host "signed  $(Split-Path $files.store -Leaf)"

  # The Store refuses an installer that downloads anything.
  Step "Checking the Store's MSI downloads nothing"
  $db = (New-Object -ComObject WindowsInstaller.Installer).OpenDatabase($files.store, 0)
  $view = $db.OpenView('SELECT `Action`, `Target` FROM `CustomAction`')
  $view.Execute()
  $actions = while ($r = $view.Fetch()) { "$($r.StringData(1)) $($r.StringData(2))" }
  $view.Close()
  $bad = "https?:|Invoke-WebRequest|WebView2|Bootstrap"
  if ($actions -match $bad) { throw "The Store's MSI installs or downloads something else: $($actions -match $bad)" }
  Write-Host "nothing downloaded, $([math]::Round((Get-Item $files.store).Length / 1MB)) MB"
}

if ($NoUpload) { exit 0 }

# ---------- the release ----------

Step "Waiting for CI to finish $tag"
while ($true) {
  $runs = gh run list -R $repo -w CI -b $tag --json status,conclusion | ConvertFrom-Json
  if ($runs.Count -and ($runs | Where-Object { $_.status -ne "completed" }).Count -eq 0) {
    if (($runs | Where-Object { $_.conclusion -ne "success" }).Count) { throw "CI for $tag did not succeed." }
    break
  }
  Start-Sleep -Seconds 30
}

Step "Uploading"
$assets = @($files.nsis, "$($files.nsis).sig", $files.msi, "$($files.msi).sig", $cliZip, "$cliZip.sha256")
if ($Store) { $assets += $files.store }
gh release upload $tag @assets -R $repo --clobber
if ($LASTEXITCODE -ne 0) { throw "Upload failed." }

# latest.json: the other systems come from CI, Windows is added here (the MSI is the default, as tauri-action has it).
$work = Join-Path $env:TEMP "detour-release"
New-Item -ItemType Directory -Force $work | Out-Null
$latestPath = Join-Path $work "latest.json"
gh release download $tag -R $repo -p latest.json -D $work --clobber
if ($LASTEXITCODE -ne 0) { throw "No latest.json in the $tag release." }
$latest = Get-Content $latestPath -Raw | ConvertFrom-Json
$url = "https://github.com/$repo/releases/download/$tag"
$entry = { param($file) [pscustomobject]@{ signature = (Get-Content "$file.sig" -Raw).Trim(); url = "$url/$(Split-Path $file -Leaf)" } }
$latest.platforms | Add-Member -Force NoteProperty "windows-x86_64" (& $entry $files.msi)
$latest.platforms | Add-Member -Force NoteProperty "windows-x86_64-msi" (& $entry $files.msi)
$latest.platforms | Add-Member -Force NoteProperty "windows-x86_64-nsis" (& $entry $files.nsis)
[IO.File]::WriteAllText($latestPath, ($latest | ConvertTo-Json -Depth 5), (New-Object Text.UTF8Encoding $false))
gh release upload $tag $latestPath -R $repo --clobber
if ($LASTEXITCODE -ne 0) { throw "latest.json upload failed." }

# The MCP bundle needs every system's command line, Windows' included, so it is made now.
Step "MCP bundle"
python scripts/mcpb.py $tag
if ($LASTEXITCODE -ne 0) { throw "The MCP bundle failed." }

Write-Host "`nDone: the signed Windows installers and the MCP bundle are in the $tag draft." -ForegroundColor Green
Write-Host "After publishing the release: commit server.json, then mcp-publisher login github; mcp-publisher publish server.json" -ForegroundColor Green
