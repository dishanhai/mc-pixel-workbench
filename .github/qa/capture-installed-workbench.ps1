$ErrorActionPreference='Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'Hosted QA only.' }
$runner=[IO.Path]::GetFullPath($env:RUNNER_TEMP)
$copy=Join-Path $runner 'workbench-qa-sample'
Copy-Item -LiteralPath (Join-Path $env:GITHUB_WORKSPACE 'fixtures\sample-pack') -Destination $copy -Recurse
$file=Join-Path $copy 'assets\workbench\textures\block\lumen_lamp.png'
if (!(Test-Path -LiteralPath "$file.mcmeta" -PathType Leaf)) { throw 'No fixture.' }
$out=Join-Path $runner 'mc-pixel-native-screens'
$null=New-Item -ItemType Directory -Path $out
$env:WEBVIEW2_USER_DATA_FOLDER=Join-Path $runner 'qa-workbench-safe-profile'
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS='--force-renderer-accessibility'

Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class QaUI {
 [StructLayout(LayoutKind.Sequential)] public struct Rect { public int L,T,R,B; }
 [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr context);
 [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h,int x,int y,int w,int height,bool repaint);
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h,out Rect r);
 [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h,int a,out Rect r,int size);
 [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
 [DllImport("user32.dll")] public static extern void mouse_event(uint flag,uint x,uint y,uint data,UIntPtr extra);
}
'@
$null=[QaUI]::SetProcessDpiAwarenessContext([IntPtr](-4))
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$R=[Windows.Automation.AutomationElement]::ControlTypeProperty
$I=[Windows.Automation.AutomationElement]::AutomationIdProperty
$T=[Windows.Automation.TreeScope]::Descendants
$button=[Windows.Automation.ControlType]::Button
$text=[Windows.Automation.ControlType]::Text
$app=Start-Process -FilePath $env:INSTALLED_APP -PassThru

function WaitFor([string] $label,[scriptblock] $probe) {
  for($i=0;$i -lt 60;$i++) {
    $app.Refresh()
    if($app.HasExited){throw "App exited: $($app.ExitCode)"}
    $v=& $probe
    if($v){return $v}
    Start-Sleep -Milliseconds 200
  }
  throw "Timed out: $label"
}
function FindControl($tree,$type,[string] $pattern) {
  $q=[Windows.Automation.PropertyCondition]::new($R,$type)
  $tree.FindAll($T,$q) | Where-Object { $_.Current.Name -like $pattern } | Select-Object -First 1
}
function AwaitText([string] $pattern) {
  $null=WaitFor $pattern { FindControl $ui $text $pattern }
}
function Click([string] $pattern) {
  $el=WaitFor "button $pattern" { FindControl $ui $button $pattern }
  $invoke=$null
  if($el.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$invoke)){
    $invoke.Invoke()
  } else {
    if([QaUI]::GetForegroundWindow() -ne $h){throw 'Unexpected foreground window.'}
    $b=$el.Current.BoundingRectangle
    if($b.IsEmpty){throw "No visible bounds for $pattern"}
    $null=[QaUI]::SetCursorPos(($b.X+$b.Width/2),($b.Y+$b.Height/2))
    [QaUI]::mouse_event(2,0,0,0,[UIntPtr]::Zero)
    [QaUI]::mouse_event(4,0,0,0,[UIntPtr]::Zero)
  }
}
function Shot([string] $name) {
  $null=[QaUI]::SetForegroundWindow($h)
  $null=WaitFor 'native window foreground' { [QaUI]::GetForegroundWindow() -eq $h }
  Start-Sleep -Milliseconds 250
  [QaUI+Rect]$r=New-Object 'QaUI+Rect'
  if([QaUI]::DwmGetWindowAttribute($h,9,[ref]$r,16) -ne 0 -and ![QaUI]::GetWindowRect($h,[ref]$r)){
    throw 'Could not get app bounds.'
  }
  $w=$r.R-$r.L
  $height=$r.B-$r.T
  if($w -lt 500 -or $height -lt 400){throw 'Invalid app bounds.'}
  $bm=[Drawing.Bitmap]::new($w,$height)
  $g=[Drawing.Graphics]::FromImage($bm)
  try {
    $g.CopyFromScreen($r.L,$r.T,0,0,$bm.Size)
    $colors=@{}
    for($y=4;$y -lt $height;$y+=23){
      for($x=4;$x -lt $w;$x+=23){$colors[$bm.GetPixel($x,$y).ToArgb()]=1}
    }
    if($colors.Count -lt 12){throw 'Native capture appears blank.'}
    $bm.Save((Join-Path $out $name),[Drawing.Imaging.ImageFormat]::Png)
    Write-Output "Captured installed native window $name ($w x $height)."
  } finally {$g.Dispose();$bm.Dispose()}
}
function Stroke {
  if([QaUI]::GetForegroundWindow() -ne $h){throw 'Unexpected foreground window.'}
  $canvas=WaitFor 'pixel canvas' { FindControl $ui ([Windows.Automation.ControlType]::Image) '*像素画布*' }
  $b=$canvas.Current.BoundingRectangle
  $pad=[Math]::Max(2,[Math]::Round(56*[QaUI]::GetDpiForWindow($h)/96.0))
  $s=[Math]::Max(1,[Math]::Min(128,[Math]::Floor([Math]::Min(($b.Width-$pad)/16,($b.Height-$pad)/16))))
  $x=$b.X+[Math]::Round(($b.Width-16*$s)/2)
  $y=$b.Y+[Math]::Round(($b.Height-16*$s)/2)+5.5*$s
  $null=[QaUI]::SetCursorPos(($x+3.5*$s),$y)
  [QaUI]::mouse_event(2,0,0,0,[UIntPtr]::Zero)
  try {foreach($c in 4..6){$null=[QaUI]::SetCursorPos(($x+($c+.5)*$s),$y);Start-Sleep -Milliseconds 40}}
  finally {[QaUI]::mouse_event(4,0,0,0,[UIntPtr]::Zero)}
}
try {
  $h=WaitFor 'actual native workbench window' { if ($app.MainWindowHandle -ne [IntPtr]::Zero) { $app.MainWindowHandle } }
  $screen=[Windows.Forms.Screen]::PrimaryScreen.WorkingArea
  $null=[QaUI]::MoveWindow($h,($screen.Left+12),($screen.Top+12),[Math]::Min(1200,$screen.Width-24),[Math]::Min(840,$screen.Height-24),$true)
  $null=[QaUI]::SetForegroundWindow($h)
  $ui=[Windows.Automation.AutomationElement]::FromHandle($h)
  $null=WaitFor 'own WebView2 child process' {
    @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $($app.Id)" |
      Where-Object Name -EQ 'msedgewebview2.exe').Count -gt 0
  }
  Start-Sleep -Milliseconds 1100
  Shot '01-welcome-windows-vm.png'

  $uiaOpen=FindControl $ui $button '*打开 PNG*'
  if ($uiaOpen) { Click '*打开 PNG*' }
  else {
    [QaUI+Rect] $bp=New-Object 'QaUI+Rect'
    if (![QaUI]::GetWindowRect($h,[ref]$bp) -or [QaUI]::GetForegroundWindow() -ne $h) {
      throw 'No owned window geometry for the Open PNG button.'
    }
    $scale=[QaUI]::GetDpiForWindow($h)/96.0
    $null=[QaUI]::SetCursorPos(($bp.R-155*$scale),($bp.T+62*$scale))
    [QaUI]::mouse_event(2,0,0,0,[UIntPtr]::Zero)
    [QaUI]::mouse_event(4,0,0,0,[UIntPtr]::Zero)
  }

  $pidFilter=[Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ProcessIdProperty,[int]$app.Id)
  $picker=WaitFor 'native file dialog of this app' {
    [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Children,$pidFilter) |
      Where-Object {$_.Current.ClassName -eq '#32770' -and $_.Current.Name -like '*PNG*'} | Select-Object -First 1
  }
  $editCond=[Windows.Automation.AndCondition]::new(
    [Windows.Automation.PropertyCondition]::new($I,'1148'),
    [Windows.Automation.PropertyCondition]::new($R,[Windows.Automation.ControlType]::Edit))
  $edit=$picker.FindFirst($T,$editCond)
  $openCond=[Windows.Automation.AndCondition]::new(
    [Windows.Automation.PropertyCondition]::new($I,'1'),
    [Windows.Automation.PropertyCondition]::new($R,$button))
  $open=$picker.FindFirst($T,$openCond)
  if($edit -and $open){
    $edit.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue($file)
    $open.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
  } else {
    $pickerHandle=[IntPtr]$picker.Current.NativeWindowHandle
    $null=[QaUI]::SetForegroundWindow($pickerHandle)
    if ([QaUI]::GetForegroundWindow() -ne $pickerHandle -or $pickerHandle -eq [IntPtr]::Zero) {
      throw 'Cannot target the owned file picker.'
    }
    [Windows.Forms.SendKeys]::SendWait('%n')
    [Windows.Forms.SendKeys]::SendWait($file)
    [Windows.Forms.SendKeys]::SendWait('{ENTER}')
  }
  $null=WaitFor 'native picker closes after opening the fixture' {
    @([Windows.Automation.AutomationElement]::RootElement.FindAll(
      [Windows.Automation.TreeScope]::Children,$pidFilter) |
      Where-Object {$_.Current.ClassName -eq '#32770' -and $_.Current.Name -like '*PNG*'}).Count -eq 0
  }
  Start-Sleep -Milliseconds 900
  Shot '02-animated-texture-windows-vm.png'
  AwaitText '已打开 lumen_lamp.png'
  $null=WaitFor 'three real animation step controls' {
    $matches=$ui.FindAll($T,[Windows.Automation.PropertyCondition]::new($R,$button)) |
      Where-Object {$_.Current.Name -like '*源帧缩略图*'}
    @($matches).Count -eq 3
  }
  $original=(Get-FileHash -LiteralPath $file).Hash
  $meta=(Get-FileHash -LiteralPath "$file.mcmeta").Hash
  Stroke
  AwaitText '笔触完成'
  if((Get-FileHash -LiteralPath $file).Hash -ne $original){throw 'Painting saved prematurely.'}
  Click '显示磁盘对比区域'
  Shot '03-brush-and-diff-windows-vm.png'
  Click '撤销'
  AwaitText '撤销完成'
  Click '重做'
  AwaitText '重做完成'
  Click '保存'
  AwaitText '已保存到磁盘'
  $saved=(Get-FileHash -LiteralPath $file).Hash
  if($saved -eq $original -or (Get-FileHash -LiteralPath "$file.mcmeta").Hash -ne $meta){throw 'PNG-only explicit saving failed.'}
  Click '橡皮*'
  Stroke
  AwaitText '笔触完成'
  [IO.File]::AppendAllText("$file.mcmeta",[Environment]::NewLine,[Text.UTF8Encoding]::new($false))
  Click '保存'
  AwaitText '磁盘文件已变更*'
  if((Get-FileHash -LiteralPath $file).Hash -ne $saved){throw 'Conflict overwrote saved PNG.'}
  Write-Output 'PASS: native picker, real brush and eraser, undo, redo, explicit save, and outside-file conflict.'
} finally {
  if(!$app.HasExited){
    $null=$app.CloseMainWindow()
    if(!$app.WaitForExit(5000)){Stop-Process -InputObject $app -Force}
  }
}
