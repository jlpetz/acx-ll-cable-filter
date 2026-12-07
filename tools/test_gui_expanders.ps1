<#
.SYNOPSIS
    Check the legacy settings window's Diagnostics and Measure latency sections through Windows UI Automation.
.DESCRIPTION
    Start noise-filter.exe with a fresh test profile, leave audio stopped and both sections collapsed,
    and run this script with Windows PowerShell on the same desktop. It refreshes device discovery and restores the sections.
.EXAMPLE
    .\tools\test_gui_expanders.ps1 -TargetProcessId 1234
#>
using namespace System.Windows.Automation
param([Parameter(Mandatory)][ValidateRange(1, 2147483647)][int]$TargetProcessId)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$process = Get-Process -Id $TargetProcessId
if ($process.ProcessName -ne 'noise-filter') { throw "PID $TargetProcessId is '$($process.ProcessName)'. Expected noise-filter.exe." }

function Wait-For($description, [scriptblock]$check) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        $value = & $check
        if ($value) { return $value }
        Start-Sleep -Milliseconds 50
    } while ($timer.Elapsed.TotalSeconds -lt 10)
    throw "Timed out waiting for $description."
}

$window = Wait-For "the legacy noise-filter window for PID $TargetProcessId on this desktop" {
    $pidMatch = [PropertyCondition]::new([AutomationElement]::ProcessIdProperty, $TargetProcessId)
    $title = [PropertyCondition]::new([AutomationElement]::NameProperty, 'noise-filter')
    [AutomationElement]::RootElement.FindFirst([TreeScope]::Children, [AndCondition]::new($pidMatch, $title))
}
function Find-Named($name, $requiredPattern, $within = $window) {
    $matchesName = [PropertyCondition]::new([AutomationElement]::NameProperty, $name)
    foreach ($element in $within.FindAll([TreeScope]::Descendants, $matchesName)) {
        $pattern = $null
        if (!$requiredPattern -or $element.TryGetCurrentPattern($requiredPattern, [ref]$pattern)) { return $element }
    }
}

function Get-Section($name) {
    $section = Find-Named $name ([ExpandCollapsePattern]::Pattern)
    if (!$section) { throw "Missing expander '$name' in the legacy settings window." }
    $section.GetCurrentPattern([ExpandCollapsePattern]::Pattern)
}
function Assert-Sections($diagnostics, $latency) {
    Wait-For "Diagnostics $diagnostics and Measure latency $latency" {
        (Get-Section 'Diagnostics').Current.ExpandCollapseState -eq $diagnostics -and
            (Get-Section 'Measure latency').Current.ExpandCollapseState -eq $latency
    } | Out-Null
}
function Assert-Content {
    Wait-For 'the Streams heading and Run test button in the expanded sections' {
        $diag = Find-Named 'Diagnostics' ([ExpandCollapsePattern]::Pattern)
        $latency = Find-Named 'Measure latency' ([ExpandCollapsePattern]::Pattern)
        (Find-Named 'Streams' $null $diag) -and (Find-Named 'Run test' ([InvokePattern]::Pattern) $latency)
    } | Out-Null
}

Wait-For 'startup to finish with the engine Stopped (use a fresh profile)' { Find-Named 'Stopped' } | Out-Null
foreach ($name in 'Diagnostics', 'Measure latency') {
    if ((Get-Section $name).Current.ExpandCollapseState -ne 'Collapsed') {
        throw "Start with both sections collapsed. '$name' is already open."
    }
}

# A fast refresh can finish before Invoke returns. Observe the disabled transition on a .NET callback
# thread, then wait for the enabled button again. An enabled button alone also matches the initial state.
if (!('NfRefreshObserver' -as [type])) {
    Add-Type -ReferencedAssemblies UIAutomationClient, UIAutomationTypes, WindowsBase -TypeDefinition @'
using System;
using System.Threading.Tasks;
using System.Windows.Automation;
public static class NfRefreshObserver {
    public static void Invoke(AutomationElement button) {
        var disabled = new TaskCompletionSource<bool>();
        AutomationPropertyChangedEventHandler handler = (sender, change) => {
            if (object.Equals(change.NewValue, false)) disabled.TrySetResult(true);
        };
        Automation.AddAutomationPropertyChangedEventHandler(button, TreeScope.Element, handler, AutomationElement.IsEnabledProperty);
        try {
            ((InvokePattern)button.GetCurrentPattern(InvokePattern.Pattern)).Invoke();
            if (!disabled.Task.Wait(TimeSpan.FromSeconds(10))) throw new TimeoutException("Did not observe device refresh start.");
        } finally {
            Automation.RemoveAutomationPropertyChangedEventHandler(button, handler);
        }
    }
}
'@
}

try {
    (Get-Section 'Diagnostics').Expand()
    Assert-Sections Expanded Collapsed
    (Get-Section 'Measure latency').Expand()
    Assert-Sections Expanded Expanded
    Assert-Content
    $refresh = Wait-For 'the enabled Refresh devices and models button' {
        $button = Find-Named 'Refresh devices and models' ([InvokePattern]::Pattern)
        if ($button -and $button.Current.IsEnabled) { $button }
    }
    [NfRefreshObserver]::Invoke($refresh)
    Wait-For 'device refresh to finish' {
        $button = Find-Named 'Refresh devices and models' ([InvokePattern]::Pattern)
        $button -and $button.Current.IsEnabled
    } | Out-Null
    Assert-Sections Expanded Expanded
    Assert-Content
    (Get-Section 'Diagnostics').Collapse()
    Assert-Sections Collapsed Expanded
} finally {
    foreach ($name in 'Diagnostics', 'Measure latency') {
        $section = Get-Section $name
        if ($section.Current.ExpandCollapseState -ne 'Collapsed') { $section.Collapse() }
    }
    Assert-Sections Collapsed Collapsed
}
Write-Output 'PASS: both sections remained populated and independently expandable through a device refresh.'
