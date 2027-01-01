# Installs Muse on a Windows machine nobody uses (GitHub's), tries it as someone would, and leaves
# pictures of the screen in the folder it's given. Never on a real one: it ends by uninstalling.
param([Parameter(Mandatory)] [string] $out, [switch] $engine)
$ErrorActionPreference = "Stop"
if (-not $env:CI) { throw "This is only for a machine nobody uses" }
$null = New-Item -ItemType Directory -Force $out
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type -Namespace Tour -Name Mouse -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint x, uint y, uint data, UIntPtr extra);
'@

function Save-Screen($name) {
  $screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $picture = [System.Drawing.Bitmap]::new($screen.Width, $screen.Height)
  [System.Drawing.Graphics]::FromImage($picture).CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $screen.Size)
  $picture.Save("$out/$name.png")
}
function Press($keys, $wait = 400) {
  [System.Windows.Forms.SendKeys]::SendWait($keys)
  Start-Sleep -Milliseconds $wait
}
function Click($x, $y, $times = 1) {
  $null = [Tour.Mouse]::SetCursorPos($x, $y)
  Start-Sleep -Milliseconds 200
  foreach ($n in 1..$times) {
    [Tour.Mouse]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero)
    [Tour.Mouse]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
  }
  Start-Sleep -Milliseconds 600
}
function Running { @(Get-Process Muse -ErrorAction SilentlyContinue) }
function Wait-Until($what, $test, $seconds = 30) {
  foreach ($n in 1..($seconds * 5)) {
    if (& $test) { Write-Host "ok: $what"; return }
    Start-Sleep -Milliseconds 200
  }
  Save-Screen "stuck"
  throw "Never happened: $what"
}

$package = Join-Path $PSScriptRoot "../target/package"
$installer = (Get-Item "$package/Muse-Installer-*-x64.exe").FullName
$home_ = "$env:LOCALAPPDATA/Programs/Muse"
$data = "$env:APPDATA/Muse"

Start-Process $installer "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART" -Wait
Wait-Until "installed" { (Test-Path "$home_/Muse.exe") -and (Test-Path "$home_/libvips-42.dll") -and (Test-Path "$home_/resources/browser-extension/manifest.json") }
(Get-Item "$home_/Muse.exe").VersionInfo | Format-List ProductName, ProductVersion, FileDescription, CompanyName

$muse = Start-Process "$home_/Muse.exe" -PassThru -RedirectStandardError "$out/log.txt"
Wait-Until "a library" { Test-Path "$data/library/library.db" }
Start-Sleep 5
Save-Screen "1-first"
# "Skip for now", on GitHub's 1024 by 768 screen.
Click 511 504
Save-Screen "2-without-ai"

# What the browser extension does, with the address Chrome gives it.
$key = (Get-Content "$home_/resources/browser-extension/manifest.json" | ConvertFrom-Json).key
$sum = [System.Security.Cryptography.SHA256]::HashData([Convert]::FromBase64String($key))
$id = -join ($sum[0..15] | ForEach-Object { [char](97 + ($_ -shr 4)); [char](97 + ($_ -band 15)) })
$random = [System.Random]::new(1)
function Colour { [System.Drawing.Color]::FromArgb($random.Next(256), $random.Next(256), $random.Next(256)) }
$pictures = New-Item -ItemType Directory "$env:RUNNER_TEMP/tour-pictures"
foreach ($n in 1..8) {
  $picture = [System.Drawing.Bitmap]::new($random.Next(400, 1200), 800)
  $canvas = [System.Drawing.Graphics]::FromImage($picture)
  $canvas.Clear((Colour))
  foreach ($shape in 1..12) { $canvas.FillEllipse([System.Drawing.SolidBrush]::new((Colour)), $random.Next(-80, 1000), $random.Next(-80, 700), $random.Next(50, 400), $random.Next(50, 400)) }
  if ($n % 2) { $picture.Save("$pictures/$n.jpg", [System.Drawing.Imaging.ImageFormat]::Jpeg) } else { $picture.Save("$pictures/$n.png") }
}
Copy-Item (Join-Path $PSScriptRoot "../spike/tests/red-then-blue.mp4") "$pictures/9.mp4"
$kinds = @{ ".jpg" = "image/jpeg"; ".png" = "image/png"; ".mp4" = "video/mp4" }
foreach ($file in Get-ChildItem $pictures | Sort-Object Name) {
  $answer = Invoke-WebRequest "http://127.0.0.1:47821/v1/capture?filename=$($file.Name)" -Method Post -InFile $file.FullName -ContentType $kinds[$file.Extension] -Headers @{ origin = "chrome-extension://$id"; "x-muse-capture" = "1" } -SkipHttpErrorCheck
  Write-Host "$($file.Name): $($answer.StatusCode) $($answer.Content)"
  if ($answer.StatusCode -ge 300) { $failed = $true }
}
Start-Sleep 3
Save-Screen "3-captured"
if ($failed) { throw "Something wasn't captured" }

# Alt goes to the menu bar, and the arrows from there.
Press "%"; Press "{RIGHT}"; Press "{DOWN}"
Save-Screen "4-menu"
Press "{ESC}{ESC}{ESC}"
Press "{F11}" 2000
Save-Screen "5-full-screen"
Press "{F11}" 2000
Press "^," 1500
Save-Screen "6-settings"
Press "{ESC}" 800
# The video is last, and plays under the mouse: red for two seconds, then blue.
$null = [Tour.Mouse]::SetCursorPos(560, 560)
Start-Sleep -Milliseconds 1200
Save-Screen "7-hover-red"
Start-Sleep 2
Save-Screen "7-hover-blue"
Click 600 560 2
Start-Sleep -Milliseconds 400
foreach ($n in 1..4) { Save-Screen "8-video-$n"; Start-Sleep 1 }
Press "{LEFT}" 1500
Save-Screen "8-picture"
Press "{ESC}" 800
Press "{TAB}"
Save-Screen "8-ring-1"
Press "{TAB}"; Press "{TAB}"
Save-Screen "8-ring-2"

# Opening it again brings this one forward.
$null = (New-Object -ComObject Shell.Application).MinimizeAll()
Start-Sleep 1
Start-Process "$home_/Muse.exe"
Start-Sleep 3
if ((Running).Count -ne 1) { throw "There are $((Running).Count) running" }
Save-Screen "9-forward"

# An update: the installer waits for Muse to quit, and opens it again.
$before = $muse.Id
Start-Process $installer "/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/REOPEN"
Start-Sleep 4
if ((Running).Id -notcontains $before) { throw "The installer didn't wait" }
Press "^q"
Wait-Until "quit" { (Running).Id -notcontains $before }
Wait-Until "updated and opened again" { (Running).Count -eq 1 } 60
Start-Sleep 5
Save-Screen "10-updated"

# The AI engine, for real: 1.5 GB, so only when asked. The models after it are too much for here.
if ($engine) {
  Click 511 431
  Start-Sleep 5
  Save-Screen "11-fetching"
  Wait-Until "the engine fetched" { Test-Path "$data/ollama/ollama.exe" } 400
  Wait-Until "the engine running" { Get-Process ollama -ErrorAction SilentlyContinue } 90
  Wait-Until "a model arriving" { (Get-ChildItem "$data/ollama-models" -Recurse -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum -gt 100MB } 180
  Start-Sleep 3
  Save-Screen "12-model"
}

$null = (Running)[0].CloseMainWindow()
Wait-Until "closing the window quits" { (Running).Count -eq 0 }
Wait-Until "nothing of the engine left running" { -not (Get-Process ollama -ErrorAction SilentlyContinue) }
Start-Process "$home_/unins000.exe" "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART" -Wait
Wait-Until "uninstalled" { -not (Test-Path "$home_/Muse.exe") }
if (Test-Path "$data/ollama") { throw "The engine was left behind" }
if (-not (Test-Path "$data/library/library.db")) { throw "The library went with it" }
Get-Content "$out/log.txt"
