param(
  [string]$FixturesDir = "d:\codex\Nookrel\app\fixtures\excel-reference",
  [string]$ExportedDir = "d:\codex\Nookrel\.nk-work\T096\exported",
  [string]$OutReport = "d:\codex\Nookrel\.nk-work\T096\evidence\t096-c02-excel-roundtrip.json"
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

New-Item -ItemType Directory -Force -Path (Split-Path -Parent $OutReport) | Out-Null

$manifest = Get-Content -Raw -Encoding UTF8 (Join-Path $FixturesDir "manifest.json") | ConvertFrom-Json
$expected = Get-Content -Raw -Encoding UTF8 (Join-Path $FixturesDir "expected-cells.json") | ConvertFrom-Json

function Compare-Cell {
  param($Ws, $Exp)
  $cell = $Ws.Range($Exp.address)
  $text = [string]$cell.Text
  $formula = [string]$cell.Formula2
  $numFmt = [string]$cell.NumberFormat
  $val2 = $cell.Value2
  $isFormula = $formula.StartsWith("=")

  $actualType = "empty"
  $actualVal = $null
  $actualErr = $null

  if ($text -match '^#[A-Z0-9/]+[!?]$') {
    $actualType = "error"
    $actualErr = $text
    $actualVal = $text
  } elseif ($null -eq $val2) {
    $actualType = "empty"
  } elseif ($val2 -is [bool]) {
    $actualType = "bool"
    $actualVal = [bool]$val2
  } elseif ($val2 -is [double] -or $val2 -is [int] -or $val2 -is [decimal] -or $val2 -is [float]) {
    $d = [double]$val2
    if ($d -eq -2146826281) { $actualType = "error"; $actualErr = "#DIV/0!"; $actualVal = "#DIV/0!" }
    elseif ($d -eq -2146826246) { $actualType = "error"; $actualErr = "#N/A"; $actualVal = "#N/A" }
    elseif ($d -eq -2146826259) { $actualType = "error"; $actualErr = "#NAME?"; $actualVal = "#NAME?" }
    elseif ($d -eq -2146826288) { $actualType = "error"; $actualErr = "#NULL!"; $actualVal = "#NULL!" }
    elseif ($d -eq -2146826252) { $actualType = "error"; $actualErr = "#NUM!"; $actualVal = "#NUM!" }
    elseif ($d -eq -2146826265) { $actualType = "error"; $actualErr = "#REF!"; $actualVal = "#REF!" }
    elseif ($d -eq -2146826273) { $actualType = "error"; $actualErr = "#VALUE!"; $actualVal = "#VALUE!" }
    elseif ($d -eq -2146826245) { $actualType = "error"; $actualErr = "#SPILL!"; $actualVal = "#SPILL!" }
    else { $actualType = "number"; $actualVal = $d }
  } else {
    $actualType = "string"
    $actualVal = [string]$val2
  }

  $ok = $true
  $reason = $null
  if ($Exp.is_formula -and (-not $isFormula)) {
    $ok = $false
    $reason = "Formula flattened to static value (actual formula='$formula')"
  } elseif ($Exp.value_type -eq "error") {
    if ($actualType -ne "error" -or $actualErr -ne $Exp.error_code) {
      $ok = $false
      $reason = "Expected error $($Exp.error_code), got $actualType ($actualVal)"
    }
  } elseif ($Exp.value_type -eq "number") {
    if ($actualType -ne "number") {
      $ok = $false
      $reason = "Expected number $($Exp.value), got $actualType ($actualVal)"
    } else {
      $diff = [math]::Abs([double]$actualVal - [double]$Exp.value)
      $tol = [math]::Max(1e-9, 1e-9 * [math]::Abs([double]$Exp.value))
      if ($diff -gt $tol) {
        $ok = $false
        $reason = "Numeric diff $diff > $tol (expected $($Exp.value), got $actualVal)"
      }
    }
  } elseif ($Exp.value_type -eq "bool") {
    if ($actualType -ne "bool" -or ([bool]$actualVal -ne [bool]$Exp.value)) {
      $ok = $false
      $reason = "Expected bool $($Exp.value), got $actualType ($actualVal)"
    }
  } elseif ($Exp.value_type -eq "string") {
    if ($actualType -ne "string" -or ([string]$actualVal -ne [string]$Exp.value)) {
      $ok = $false
      $reason = "Expected string '$($Exp.value)', got $actualType ('$actualVal')"
    }
  }

  return [ordered]@{
    sheet = $Exp.sheet
    address = $Exp.address
    expected_is_formula = [bool]$Exp.is_formula
    actual_is_formula = $isFormula
    actual_formula = $formula
    expected_value = $Exp.value
    actual_value = $actualVal
    expected_type = $Exp.value_type
    actual_type = $actualType
    number_format = $numFmt
    matched = $ok
    diff_reason = $reason
  }
}

$excel = New-Object -ComObject Excel.Application
$excel.Visible = $false
$excel.DisplayAlerts = $false
$excel.AskToUpdateLinks = $false

$results = @()
$totalCells = 0
$totalDiffs = 0

try {
  $excelVersion = "$($excel.Version).$($excel.Build)"
  foreach ($wbDef in $manifest.workbooks) {
    $expPath = Join-Path $ExportedDir $wbDef.file
    if (-not (Test-Path $expPath)) {
      throw "Missing exported workbook: $expPath"
    }
    $expSha = (Get-FileHash -Algorithm SHA256 $expPath).Hash
    $wb = $excel.Workbooks.Open($expPath, 0, $false)
    try {
      $excel.CalculateFull()
      $pivotRefreshed = 0
      $chartCount = 0
      for ($si = 1; $si -le $wb.Worksheets.Count; $si++) {
        $ws = $wb.Worksheets.Item($si)
        $chartCount += $ws.ChartObjects().Count
        $pts = $ws.PivotTables()
        for ($pi = 1; $pi -le $pts.Count; $pi++) {
          $pts.Item($pi).RefreshTable() | Out-Null
          $pivotRefreshed += 1
        }
      }
      $excel.CalculateFull()

      $expObj = $expected.($wbDef.id)
      $cellChecks = @()
      $wbDiffs = 0
      if ($wbDef.id -eq "ref_06_charts_pivot") {
        $pws = $wb.Worksheets.Item("PivotAndCharts")
        $sws = $wb.Worksheets.Item("SourceData")
        # Verify 3 charts preserved and chart summary cells G2:G4 match post series (400, 200, 70)
        if ($chartCount -lt 3) {
          $wbDiffs += 1; $totalDiffs += 1
        }
        $rowIdx = 2
        foreach ($pt in $expObj.post.chart_series) {
          $actualVal = [double]$sws.Range("G$rowIdx").Value2
          $actualFormula = [string]$sws.Range("G$rowIdx").Formula2
          $matched = ($actualFormula.StartsWith("=")) -and ([math]::Abs($actualVal - [double]$pt.value) -le 1e-9)
          $cellChecks += [ordered]@{
            sheet = "SourceData"
            address = "G$rowIdx"
            expected_is_formula = $true
            actual_is_formula = $actualFormula.StartsWith("=")
            actual_formula = $actualFormula
            expected_value = [double]$pt.value
            actual_value = $actualVal
            matched = $matched
            diff_reason = if ($matched) { $null } else { "Chart series mismatch" }
          }
          $totalCells += 1
          if (-not $matched) { $wbDiffs += 1; $totalDiffs += 1 }
          $rowIdx += 1
        }
        # Verify PivotTable refreshed rows match expected pivot_rows
        $ptObj = $pws.PivotTables().Item(1)
        $ptRange = $ptObj.TableRange2
        for ($r = 0; $r -lt $expObj.post.pivot_rows.Count; $r++) {
          $expRow = $expObj.post.pivot_rows[$r]
          for ($c = 0; $c -lt $expRow.Count; $c++) {
            $cellObj = $ptRange.Cells.Item($r + 1, $c + 1)
            $ev = $expRow[$c]
            $av = $cellObj.Value2
            $matched = $true
            if ($ev -is [double] -or $ev -is [int] -or $ev -is [decimal]) {
              $matched = ([math]::Abs([double]$av - [double]$ev) -le 1e-9)
            } else {
              $matched = ([string]$av -eq [string]$ev)
            }
            $cellChecks += [ordered]@{
              sheet = "ChartsPivot"
              address = "Pivot($($r+1),$($c+1))"
              expected_is_formula = $false
              actual_is_formula = $false
              expected_value = $ev
              actual_value = $av
              matched = $matched
              diff_reason = if ($matched) { $null } else { "Pivot cell mismatch: expected '$ev', got '$av'" }
            }
            $totalCells += 1
            if (-not $matched) { $wbDiffs += 1; $totalDiffs += 1 }
          }
        }
      } else {
        foreach ($expCell in $expObj.post) {
          $ws = $wb.Worksheets.Item($expCell.sheet)
          $chk = Compare-Cell -Ws $ws -Exp $expCell
          $cellChecks += $chk
          $totalCells += 1
          if (-not $chk.matched) {
            $wbDiffs += 1
            $totalDiffs += 1
          }
        }
      }

      $results += [ordered]@{
        id = $wbDef.id
        file = $wbDef.file
        original_sha256 = $wbDef.sha256
        exported_sha256 = $expSha
        date_system_1904 = [bool]$wb.Date1904
        charts_preserved = $chartCount
        pivots_refreshed = $pivotRefreshed
        cells_checked = $cellChecks.Count
        diffs = $wbDiffs
        cell_results = $cellChecks
      }
    } finally {
      $wb.Close($false)
    }
  }

  $report = [ordered]@{
    schema = "nookrel-t096-excel-roundtrip/1"
    task = "T096"
    excel_version = $excelVersion
    verified_at_utc = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    workbooks_checked = $results.Count
    total_cells_checked = $totalCells
    total_diffs = $totalDiffs
    ok = ($totalDiffs -eq 0 -and $results.Count -eq 6)
    samples = $results
  }
  $report | ConvertTo-Json -Depth 10 | Set-Content -Encoding UTF8 $OutReport
  Write-Output ($report | ConvertTo-Json -Depth 4)
  if ($totalDiffs -gt 0) { exit 1 }
} finally {
  $excel.Quit()
  [System.Runtime.Interopservices.Marshal]::ReleaseComObject($excel) | Out-Null
}
