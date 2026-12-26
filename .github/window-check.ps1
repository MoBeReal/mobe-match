Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public class W {
 public struct R { public int l,t,r,b; }
 [StructLayout(LayoutKind.Sequential)] public struct P { public int len,flags,show,a,b,c,d; public R n; }
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c,string t);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h,out R r);
 [DllImport("user32.dll")] public static extern bool GetWindowPlacement(IntPtr h,ref P p);
 [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
 [DllImport("user32.dll")] public static extern bool IsWindowArranged(IntPtr h);
 [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h,int c);
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
 [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);
 [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h,IntPtr a,int x,int y,int w,int g,uint f);
 [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
 [DllImport("user32.dll")] public static extern void mouse_event(uint f,int x,int y,uint d,IntPtr e);
 [DllImport("user32.dll")] public static extern void keybd_event(byte k,byte s,uint f,IntPtr e);
}
'@
function Win { [IntPtr][W]::FindWindow([NullString]::Value, "MoBe Match") }
function Show($what) {
  $h = Win; $r = New-Object W+R; $p = New-Object W+P; $p.len = 44
  [void][W]::GetWindowRect($h, [ref]$r); [void][W]::GetWindowPlacement($h, [ref]$p)
  "  {0,-22} {1}x{2} at {3},{4}  maximized={5} snapped={6} kept={7}x{8}" -f $what, ($r.r-$r.l), ($r.b-$r.t), $r.l, $r.t, [W]::IsZoomed($h), [W]::IsWindowArranged($h), ($p.n.r-$p.n.l), ($p.n.b-$p.n.t)
}
function Shot($n) {
  $b = [Windows.Forms.Screen]::PrimaryScreen.Bounds; $i = New-Object Drawing.Bitmap $b.Width, $b.Height
  $g = [Drawing.Graphics]::FromImage($i); $g.CopyFromScreen(0,0,0,0,$i.Size); $i.Save("$PWD/t/$n.png")
}
function Drag {
  $r = New-Object W+R; [void][W]::GetWindowRect((Win), [ref]$r)
  $x = $r.l + 150; $y = [Math]::Max($r.t, 0) + 14
  [void][W]::SetCursorPos($x, $y); sleep -m 200; [W]::mouse_event(2,0,0,0,0); sleep -m 200
  1..10 | % { [void][W]::SetCursorPos($x + 12*$_, $y + 10*$_); sleep -m 60 }
  [W]::mouse_event(4,0,0,0,0); sleep 1
}
function Key($keys) { foreach ($k in $keys) { [W]::keybd_event($k,0,0,0); sleep -m 80 }; [array]::Reverse($keys); foreach ($k in $keys) { [W]::keybd_event($k,0,2,0) }; sleep 2 }
function Start-App($exe, $files) {
  $a = @{ FilePath = "$PWD/t/$exe.exe" }; if ($files) { $a.ArgumentList = $files }
  $script:p = Start-Process @a -PassThru
  foreach ($i in 1..40) { sleep -m 500; if ((Win) -ne [IntPtr]::Zero) { break } }; sleep 4; [void][W]::SetForegroundWindow((Win))
}
function Stop-App { [void][W]::PostMessage((Win), 0x10, 0, 0); if (!$p.WaitForExit(8000)) { $p.Kill() }; sleep 1 }
$files = 1,2 | % { $f = "$PWD/t/Show S01E0$_.mkv"; Set-Content $f x; "`"$f`"" }
foreach ($exe in 'old','new') {
  "== $exe"
  $data = "$env:APPDATA/MoBe Match"; if (Test-Path $data) { rm -r -Force $data }
  " 1: closed while maximized, then started again"
  Start-App $exe; Show 'first start'; [void][W]::SetWindowPos((Win),0,60,60,800,560,4); sleep 1
  [void][W]::ShowWindow((Win),3); sleep 2; Show 'maximized'; Stop-App
  Start-App $exe; Show 'started again'; Shot "$exe-1a"; Drag; Show 'dragged'; Shot "$exe-1b"; Stop-App
  $n = 2
  foreach ($how in 'maximized','snapped') {
    " ${n}: files open, $how, then Esc"
    rm -r -Force $data -ErrorAction Ignore
    Start-App $exe $files; Show 'files open'
    if ($how -eq 'maximized') { [void][W]::ShowWindow((Win),3); sleep 2 } else { Key 0x5B,0x25; Key 0x1B; [void][W]::SetForegroundWindow((Win)); sleep 1 }
    Show $how; Shot "$exe-${n}a"; Key @(0x1B); Show 'after Esc'; Shot "$exe-${n}b"; Drag; Show 'dragged'; Shot "$exe-${n}c"; Stop-App
    $n++
  }
}
exit 0
