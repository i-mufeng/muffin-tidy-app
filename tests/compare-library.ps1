# Compare the two independent, already asserted contracts on the same host/time zone.
param([Parameter(Mandatory)][string] $Reports)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
function Read-Contract([string] $Case, [string] $Policy) {
    $report = Get-Content -LiteralPath (Join-Path $Reports "$Case-$Policy.json") -Raw | ConvertFrom-Json
    if ($report.fixture_version -cne 'library-v1' -or $report.case_id -cne $Case -or
        $report.policy -cne $Policy -or !$report.rows.Count) { throw "Bad $Case-$Policy report" }
    return $report
}

# Exact allow-list of fields. Each value is also checked against cli.tsv or
# library_contract::groups by its own adapter before reaching this comparison.
$expected = @{
    'one/id.jpg'   = 'role,pair_reason,relative_target'
    'one/id.mov'   = 'role,pair_reason,time_source,relative_target'
    'two/id.jpg'   = 'role,pair_reason,relative_target'
    'two/id.mov'   = 'role,pair_reason,time_source,relative_target'
    'triple/A.jpg' = 'role,pair_reason,relative_target'
    'triple/A.mov' = 'role,pair_reason,time_source,relative_target'
    'triple/A.mp4' = 'relative_target'
}
$diff = foreach ($case in 'G01','G02','G03','G04','G05','G07') {
    $cli = Read-Contract $case 'cli-0.1.7'
    $app = Read-Contract $case 'workspace-0.2.3'
    if ($cli.source_snapshot_sha256 -cne $app.source_snapshot_sha256 -or $cli.rows.Count -ne $app.rows.Count) {
        throw "Different $case inputs"
    }
    for ($i = 0; $i -lt $cli.rows.Count; $i++) {
        $a, $b = $cli.rows[$i], $app.rows[$i]
        $fields = foreach ($field in 'input_order','source','role','pair_reason','time_source','relative_target','digest','result','warning_code') {
            if (![object]::Equals($a.$field, $b.$field)) { $field }
        }
        $allow = if ($case -eq 'G02' -and $expected.ContainsKey($a.source)) { $expected[$a.source] } else { '' }
        if ("$($fields -join ',')" -cne $allow) {
            @{ case_id=$case; allowed=$allow; actual=@($fields); cli=$a; app=$b } |
                ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $Reports 'unexpected.json')
            throw "Unreviewed $case difference on $($a.source): $($fields -join ',')"
        }
        if ($fields) { [ordered]@{ case_id=$case; fields=@($fields); cli=$a; app=$b } }
    }
}
if ($diff.Count -ne $expected.Count) { throw 'Missing G02 cases' }
Read-Contract 'G06' 'workspace-0.2.3' | Out-Null
Read-Contract 'G07' 'workspace-0.2.3-no-dedup' | Out-Null
Read-Contract 'G08' 'cli-0.1.7' | Out-Null
$diff | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $Reports 'differences.json')
Write-Output "library-v1 contracts match with $($diff.Count) approved G02 member differences."
