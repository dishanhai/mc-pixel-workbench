$ErrorActionPreference = 'Stop'
$runner = [IO.Path]::GetFullPath($env:RUNNER_TEMP)
if ($env:GITHUB_ACTIONS -ne 'true' -or !$runner) { throw 'Run this only in the hosted QA job.' }
$copy = Join-Path $runner 'mc-pixel-public-fixture'
$source = Join-Path $env:GITHUB_WORKSPACE 'fixtures\sample-pack'
Copy-Item -LiteralPath $source -Destination $copy -Recurse
$env:QA_TEXTURE = Join-Path $copy 'assets\workbench\textures\block\lumen_lamp.png'
$env:QA_OUTPUT = Join-Path $runner 'mc-pixel-native-screens'
$null = New-Item -ItemType Directory -Path $env:QA_OUTPUT
$env:QA_WEBVIEW_PORT = (Get-Random -Minimum 33000 -Maximum 49000).ToString()
$env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $runner 'mc-pixel-screenshot-webview'
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-address=127.0.0.1 --remote-debugging-port=$env:QA_WEBVIEW_PORT"
$app = Start-Process -FilePath $env:INSTALLED_APP -PassThru
try {
  $capture = Join-Path $PSScriptRoot 'capture-workbench.mjs'
  node $capture welcome
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  node $capture picker
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

  # This worker owns the disposable Windows VM; only inspect the installed app's own dialogs.
  Add-Type -AssemblyName UIAutomationClient
  Add-Type -AssemblyName UIAutomationTypes
  $process = [Windows.Automation.PropertyCondition]::new(
    [Windows.Automation.AutomationElement]::ProcessIdProperty, [int]$app.Id)
  $picker = $null
  for ($i = 0; $i -lt 40 -and !$picker; $i++) {
    $windows = [Windows.Automation.AutomationElement]::RootElement.FindAll(
      [Windows.Automation.TreeScope]::Children, $process)
    $picker = $windows | Where-Object { $_.Current.ClassName -eq '#32770' -and $_.Current.Name -like '*PNG*' } | Select-Object -First 1
    if (!$picker) { Start-Sleep -Milliseconds 250 }
  }
  if (!$picker) { throw 'Native PNG picker belonging to the Workbench process was not detected.' }
  $id = [Windows.Automation.AutomationElement]::AutomationIdProperty
  $role = [Windows.Automation.AutomationElement]::ControlTypeProperty
  $editCondition = [Windows.Automation.AndCondition]::new(
    [Windows.Automation.PropertyCondition]::new($id, '1148'),
    [Windows.Automation.PropertyCondition]::new($role, [Windows.Automation.ControlType]::Edit))
  $field = $picker.FindFirst([Windows.Automation.TreeScope]::Descendants, $editCondition)
  if (!$field) { throw 'The native filename field was not found.' }
  $field.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue($env:QA_TEXTURE)
  $openCondition = [Windows.Automation.AndCondition]::new(
    [Windows.Automation.PropertyCondition]::new($id, '1'),
    [Windows.Automation.PropertyCondition]::new($role, [Windows.Automation.ControlType]::Button))
  $open = $picker.FindFirst([Windows.Automation.TreeScope]::Descendants, $openCondition)
  if (!$open) { throw 'The native Open button was not found.' }
  $open.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()

  node $capture texture
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
  if (!$app.HasExited) {
    $null = $app.CloseMainWindow()
    if (!$app.WaitForExit(5000)) { Stop-Process -InputObject $app -Force }
  }
}
