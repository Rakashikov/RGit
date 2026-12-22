# Starts the debug build, saves its window to shots/window.png and stops it.
param([string]$Repo = '.', [int]$Wait = 4)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Win {
  [StructLayout(LayoutKind.Sequential)] public struct Rect { public int L, T, R, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
'@
[void][Win]::SetProcessDPIAware()
# The tabs and repositories of real work stay as they are.
$env:RGIT_SESSION = Join-Path $target 'shot-session.json'
$app = Start-Process (Join-Path $target 'debug\rgit.exe') -ArgumentList "`"$((Resolve-Path $Repo).Path)`"" -PassThru
try {
    Start-Sleep -Seconds $Wait
    $app.Refresh()
    if ($app.HasExited) { throw "rgit exited with code $($app.ExitCode)" }
    if ($app.MainWindowHandle -eq 0) { throw 'rgit opened no window' }
    $r = New-Object Win+Rect
    [void][Win]::GetWindowRect($app.MainWindowHandle, [ref]$r)
    $image = New-Object Drawing.Bitmap ($r.R - $r.L), ($r.B - $r.T)
    $g = [Drawing.Graphics]::FromImage($image)
    $dc = $g.GetHdc()
    # 2 = PW_RENDERFULLCONTENT: includes what the GPU has drawn, even behind other windows.
    $ok = [Win]::PrintWindow($app.MainWindowHandle, $dc, 2)
    $g.ReleaseHdc($dc)
    if (-not $ok) { throw 'the window could not be captured' }
    New-Item -ItemType Directory -Force (Join-Path $root 'shots') | Out-Null
    $image.Save((Join-Path $root 'shots\window.png'))
    "shots/window.png $($image.Width)x$($image.Height)"
} finally {
    if (-not $app.HasExited) { Stop-Process -Id $app.Id -Confirm:$false }
}
