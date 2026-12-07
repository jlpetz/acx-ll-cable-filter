using namespace System.Windows.Automation

# Shared by the legacy window's UI Automation integration tests. The caller supplies the target PID.
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes

function Wait-For($description, [scriptblock]$check) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        $value = & $check
        if ($value) { return $value }
        Start-Sleep -Milliseconds 50
    } while ($timer.Elapsed.TotalSeconds -lt 10)
    throw "Timed out waiting for $description."
}

function Get-LegacyWindow([int]$TargetProcessId) {
    $process = Get-Process -Id $TargetProcessId
    if ($process.ProcessName -ne 'noise-filter') { throw "PID $TargetProcessId is '$($process.ProcessName)'. Expected noise-filter.exe." }
    Wait-For "the legacy noise-filter window for PID $TargetProcessId on this desktop" {
        $pidMatch = [PropertyCondition]::new([AutomationElement]::ProcessIdProperty, $TargetProcessId)
        $title = [PropertyCondition]::new([AutomationElement]::NameProperty, 'noise-filter')
        [AutomationElement]::RootElement.FindFirst([TreeScope]::Children, [AndCondition]::new($pidMatch, $title))
    }
}

function Find-Named($name, $requiredPattern, $within = $window) {
    $matchesName = [PropertyCondition]::new([AutomationElement]::NameProperty, $name)
    foreach ($element in $within.FindAll([TreeScope]::Descendants, $matchesName)) {
        $pattern = $null
        if (!$requiredPattern -or $element.TryGetCurrentPattern($requiredPattern, [ref]$pattern)) { return $element }
    }
}
