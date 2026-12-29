Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public class UI {
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f,int dx,int dy,uint d,UIntPtr e);
  public struct RECT { public int L,T,R,B; }
}
"@
$script:p = $null
# Bring the app to the front (the Alt tap lets SetForegroundWindow succeed).
function Focus-App {
  [UI]::keybd_event(0x12, 0, 0, [UIntPtr]::Zero); [UI]::keybd_event(0x12, 0, 2, [UIntPtr]::Zero)
  [UI]::SetForegroundWindow($script:p.MainWindowHandle) | Out-Null
  Start-Sleep -Milliseconds 300
}
# Refuse to send input unless the app is the foreground window, so keystrokes can never land in another program.
function Assert-Foreground {
  $script:p.Refresh()
  if ($script:p.HasExited) { throw "app is not running" }
  if ([UI]::GetForegroundWindow() -ne $script:p.MainWindowHandle) { Focus-App }
  if ([UI]::GetForegroundWindow() -ne $script:p.MainWindowHandle) { throw "app window is not in the foreground; refusing to send input" }
}
function Start-App($arg){
  $script:p = Start-Process C:\Projects\Sharedboard\target\debug\app.exe -ArgumentList $arg -PassThru
  Start-Sleep 4
  Focus-App
  Start-Sleep 1
}
function Keys($k, $ms = 350){ Assert-Foreground; [System.Windows.Forms.SendKeys]::SendWait($k); Start-Sleep -Milliseconds $ms }
function Shot($name){
  $r = New-Object UI+RECT; [UI]::GetWindowRect($script:p.MainWindowHandle, [ref]$r) | Out-Null
  $w = $r.R - $r.L; $h = $r.B - $r.T
  $b = New-Object System.Drawing.Bitmap $w, $h
  $g = [System.Drawing.Graphics]::FromImage($b)
  $g.CopyFromScreen($r.L, $r.T, 0, 0, $b.Size)
  $f = "$env:SB_OUT\$name.png"; $b.Save($f); $g.Dispose(); $b.Dispose(); $f
}
function Click($x, $y){
  Assert-Foreground
  $r = New-Object UI+RECT; [UI]::GetWindowRect($script:p.MainWindowHandle, [ref]$r) | Out-Null
  [UI]::SetCursorPos($r.L + $x, $r.T + $y) | Out-Null; Start-Sleep -Milliseconds 150
  [UI]::mouse_event(2,0,0,0,[UIntPtr]::Zero); [UI]::mouse_event(4,0,0,0,[UIntPtr]::Zero); Start-Sleep -Milliseconds 350
}
function Stop-App(){ if ($script:p -and -not $script:p.HasExited) { Stop-Process $script:p.Id -Force } }
