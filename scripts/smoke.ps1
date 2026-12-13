param([string]$Exe, [string]$Out)
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Text;
public static class W {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string cls, string title);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public static IntPtr LP(int x, int y) { return (IntPtr)((y << 16) | (x & 0xffff)); }
}
"@
function Wait-Window($cls, $timeout) {
  $t = [DateTime]::Now
  while (([DateTime]::Now - $t).TotalSeconds -lt $timeout) {
    $h = [W]::FindWindowW($cls, "Sniper")
    if ($h -ne [IntPtr]::Zero) { return $h }
    Start-Sleep -Milliseconds 100
  }
  return [IntPtr]::Zero
}
function Mouse($h, $x1, $y1, $x2, $y2) {
  [void][W]::PostMessageW($h, 0x201, [IntPtr]1, [W]::LP($x1, $y1))   # WM_LBUTTONDOWN
  $steps = 10
  for ($i = 1; $i -le $steps; $i++) {
    $x = [int]($x1 + ($x2 - $x1) * $i / $steps); $y = [int]($y1 + ($y2 - $y1) * $i / $steps)
    [void][W]::PostMessageW($h, 0x200, [IntPtr]1, [W]::LP($x, $y))   # WM_MOUSEMOVE
    Start-Sleep -Milliseconds 15
  }
  [void][W]::PostMessageW($h, 0x202, [IntPtr]0, [W]::LP($x2, $y2))   # WM_LBUTTONUP
}
function Shot($h, $name) {
  $r = New-Object W+RECT; [void][W]::GetWindowRect($h, [ref]$r)
  & $Exe --shot $r.L $r.T ($r.R - $r.L) ($r.B - $r.T) "$Out\$name.png"
  "shot $name rect $($r.L),$($r.T) $($r.R - $r.L)x$($r.B - $r.T)"
}

$p = Start-Process -FilePath $Exe -ArgumentList "--instance","smoke","--capture" -PassThru
"started pid $($p.Id)"
$ov = Wait-Window "SniperOverlay" 5
"overlay: $ov"
if ($ov -eq [IntPtr]::Zero) { "NO OVERLAY"; Stop-Process -Id $p.Id -Force; exit 1 }
Start-Sleep -Milliseconds 400
Shot $ov "overlay0"
# hover to draw crosshair then drag a selection 600x400 at (500,300)
[void][W]::PostMessageW($ov, 0x200, [IntPtr]0, [W]::LP(500, 300)); Start-Sleep -Milliseconds 200
[void][W]::PostMessageW($ov, 0x201, [IntPtr]1, [W]::LP(500, 300)); Start-Sleep -Milliseconds 50
[void][W]::PostMessageW($ov, 0x200, [IntPtr]1, [W]::LP(900, 500)); Start-Sleep -Milliseconds 300
Shot $ov "overlay1"
[void][W]::PostMessageW($ov, 0x200, [IntPtr]1, [W]::LP(1100, 700)); Start-Sleep -Milliseconds 50
[void][W]::PostMessageW($ov, 0x202, [IntPtr]0, [W]::LP(1100, 700))
$ed = Wait-Window "SniperEditor" 5
"editor: $ed visible=$([W]::IsWindowVisible($ed))"
if ($ed -eq [IntPtr]::Zero) { "NO EDITOR"; Stop-Process -Id $p.Id -Force; exit 1 }
Start-Sleep -Milliseconds 800
Shot $ed "editor0"
$r = New-Object W+RECT; [void][W]::GetWindowRect($ed, [ref]$r)
$cw = $r.R - $r.L; $ch = $r.B - $r.T
# draw a pen stroke in the canvas (client coords; window has a title bar so offset generously)
Mouse $ed ([int]($cw*0.3)) ([int]($ch*0.35)) ([int]($cw*0.6)) ([int]($ch*0.6))
Start-Sleep -Milliseconds 300
Shot $ed "editor1"
"alive: $(-not $p.HasExited)"
Stop-Process -Id $p.Id -Force
"done"

