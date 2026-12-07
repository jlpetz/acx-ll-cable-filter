<#
.SYNOPSIS
    Save and recall a noise gate preset through the legacy window's real controls.
.DESCRIPTION
    Launch noise-filter.exe with a fresh, disposable APPDATA directory. Run this script with the same
    APPDATA and on the same desktop, with audio stopped. It removes its preset and restores the original gate.
.EXAMPLE
    .\tools\test_gui_preset.ps1 -TargetProcessId 1234
#>
using namespace System.Windows.Automation
param([Parameter(Mandatory)][ValidateRange(1, 2147483647)][int]$TargetProcessId)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/gui_test_support.ps1"
if (!$env:APPDATA -or [IO.Path]::GetFullPath($env:APPDATA) -eq [Environment]::GetFolderPath('ApplicationData')) {
    throw 'Launch the app and this test together with APPDATA set to a fresh, disposable profile.'
}
$window = Get-LegacyWindow $TargetProcessId
Wait-For 'the stopped engine' { Find-Named 'Stopped' } | Out-Null

function Get-DropDowns($within) {
    $combo = [PropertyCondition]::new([AutomationElement]::ControlTypeProperty, [ControlType]::ComboBox)
    $within.FindAll([TreeScope]::Descendants, $combo)
}
function Get-Gate {
    # WinUI's ComboBox header isn't exposed as its accessible name on Reactor 0.100.
    foreach ($combo in (Get-DropDowns $window)) {
        $items = $combo.GetCurrentPattern([ItemContainerPattern]::Pattern)
        if ($items.FindItemByProperty($null, [AutomationElement]::NameProperty, 'Static')) { return $combo }
    }
}
function Get-Selection($element) {
    if ($element) {
        $selected = $element.GetCurrentPattern([SelectionPattern]::Pattern).Current.GetSelection()
        if ($selected.Count -eq 1) { return $selected[0].Current.Name }
    }
}
function Set-Gate($name) {
    if ((Get-Selection (Get-Gate)) -eq $name) { return }
    $dropdown = (Get-Gate).GetCurrentPattern([ExpandCollapsePattern]::Pattern)
    $dropdown.Expand()
    try {
        $item = Wait-For "gate option '$name'" { Find-Named $name ([SelectionItemPattern]::Pattern) }
        $item.GetCurrentPattern([SelectionItemPattern]::Pattern).Select()
    } finally {
        if ($dropdown.Current.ExpandCollapseState -eq 'Expanded') { $dropdown.Collapse() }
    }
    Wait-For "the '$name' gate" { (Get-Selection (Get-Gate)) -eq $name } | Out-Null
}
function Invoke-PresetButton($name) {
    $button = Wait-For "the enabled '$name' preset button" {
        $control = Find-Named $name ([InvokePattern]::Pattern) $presets
        if ($control -and $control.Current.IsEnabled) { $control }
    }
    $button.GetCurrentPattern([InvokePattern]::Pattern).Invoke()
}

$presets = Wait-For 'the Processing presets section' { Find-Named 'Processing presets' ([ExpandCollapsePattern]::Pattern) }
$section = $presets.GetCurrentPattern([ExpandCollapsePattern]::Pattern)
if ($section.Current.ExpandCollapseState -ne 'Collapsed' -or (Get-Selection (Get-Gate)) -ne 'Off') {
    throw 'Expected a fresh profile with the gate off and Processing presets collapsed.'
}
$name = 'UIA gate ' + [Guid]::NewGuid().ToString('N')
$section.Expand()
try {
    $field = (Wait-For 'the Preset name field' { Find-Named 'Preset name' ([ValuePattern]::Pattern) $presets }).GetCurrentPattern([ValuePattern]::Pattern)
    if (Get-DropDowns $presets) { throw 'Expected a fresh test profile with no saved presets.' }
    Set-Gate 'Static'
    foreach ($text in 'UIA', $name) {
        $field.SetValue($text)
        Wait-For 'the edited preset name' { $field.Current.Value -eq $text } | Out-Null
    }
    Invoke-PresetButton 'Save preset'
    Wait-For 'the selected saved preset' { (Get-Selection (Get-DropDowns $presets)) -eq $name } | Out-Null
    Set-Gate 'Off'
    Invoke-PresetButton 'Load'
    Wait-For 'Load restoring the Static gate' { (Get-Selection (Get-Gate)) -eq 'Static' } | Out-Null
} finally {
    try {
        if ((Get-Selection (Get-DropDowns $presets)) -eq $name) {
            Invoke-PresetButton 'Remove'
            Wait-For 'removal of the test preset' { !(Get-DropDowns $presets) } | Out-Null
        }
        Set-Gate 'Off'
    } finally { $section.Collapse() }
}
Write-Output 'PASS: loading the named preset restored the Static gate after it was switched Off.'
