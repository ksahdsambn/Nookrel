param(
  [string]$OutDir = "d:\codex\Nookrel\app\fixtures\excel-reference"
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

function Cell-Addr {
  param([int]$Row, [int]$Col)
  $letters = ""
  $n = $Col
  while ($n -gt 0) {
    $rem = ($n - 1) % 26
    $letters = [char](65 + $rem) + $letters
    $n = [math]::Floor(($n - 1) / 26)
  }
  return "$letters$Row"
}

function Set-Cell {
  param($Ws, [int]$Row, [int]$Col, $Val)
  $addr = Cell-Addr -Row $Row -Col $Col
  if ($null -eq $Val) {
    $Ws.Range($addr).ClearContents() | Out-Null
  } elseif ($Val -is [bool]) {
    $Ws.Range($addr).Value2 = [bool]$Val
  } elseif ($Val -is [string]) {
    $Ws.Range($addr).Value2 = [string]$Val
  } else {
    $Ws.Range($addr).Value2 = [double]$Val
  }
}

function Set-CellFormula {
  param($Ws, [int]$Row, [int]$Col, [string]$Formula)
  $addr = Cell-Addr -Row $Row -Col $Col
  $Ws.Range($addr).Formula2 = $Formula
}

function Set-CellFmt {
  param($Ws, [int]$Row, [int]$Col, [string]$Fmt)
  $addr = Cell-Addr -Row $Row -Col $Col
  $Ws.Range($addr).NumberFormat = $Fmt
}

# Helper: map Excel cell value/text/formula to canonical JSON object
function Read-CellSnapshot {
  param($Ws, [string]$Addr, [string]$CompareMode = "auto")
  $cell = $Ws.Range($Addr)
  $text = [string]$cell.Text
  $formula = [string]$cell.Formula2
  $numFmt = [string]$cell.NumberFormat
  $val2 = $cell.Value2

  $isFormula = $formula.StartsWith("=")
  $hasSpill = $false
  $spillRows = 1
  $spillCols = 1
  $spillAddr = $null
  try {
    if ($cell.HasSpill) {
      $hasSpill = $true
      $sp = $cell.SpillingToRange
      $spillRows = [int]$sp.Rows.Count
      $spillCols = [int]$sp.Columns.Count
      $spillAddr = [string]$sp.Address($false, $false)
    }
  } catch {}

  $vtype = "empty"
  $vval = $null
  $errCode = $null

  if ($text -match '^#[A-Z0-9/]+[!?]$') {
    $vtype = "error"
    $errCode = $text
    $vval = $text
  } elseif ($null -eq $val2) {
    $vtype = "empty"
    $vval = $null
  } elseif ($val2 -is [bool]) {
    $vtype = "bool"
    $vval = [bool]$val2
  } elseif ($val2 -is [double] -or $val2 -is [int] -or $val2 -is [decimal] -or $val2 -is [float]) {
    # Check if Excel COM CVErr leaked through
    $d = [double]$val2
    if ($d -eq -2146826281) { $vtype = "error"; $errCode = "#DIV/0!"; $vval = "#DIV/0!" }
    elseif ($d -eq -2146826246) { $vtype = "error"; $errCode = "#N/A"; $vval = "#N/A" }
    elseif ($d -eq -2146826259) { $vtype = "error"; $errCode = "#NAME?"; $vval = "#NAME?" }
    elseif ($d -eq -2146826288) { $vtype = "error"; $errCode = "#NULL!"; $vval = "#NULL!" }
    elseif ($d -eq -2146826252) { $vtype = "error"; $errCode = "#NUM!"; $vval = "#NUM!" }
    elseif ($d -eq -2146826265) { $vtype = "error"; $errCode = "#REF!"; $vval = "#REF!" }
    elseif ($d -eq -2146826273) { $vtype = "error"; $errCode = "#VALUE!"; $vval = "#VALUE!" }
    else {
      $vtype = "number"
      $vval = $d
    }
  } else {
    $vtype = "string"
    $vval = [string]$val2
  }

  $mode = $CompareMode
  if ($mode -eq "auto") {
    if ($vtype -eq "error") { $mode = "error_exact" }
    elseif ($vtype -eq "bool") { $mode = "bool_exact" }
    elseif ($vtype -eq "string") { $mode = "string_exact" }
    elseif ($vtype -eq "empty") { $mode = "empty_exact" }
    elseif ($numFmt -match '[\$¥€£]|0\.00') { $mode = "currency_display_exact" }
    elseif ($numFmt -match 'yyyy|mm|dd') { $mode = "date_serial_exact" }
    else { $mode = "float_1e9" }
  }

  $spillValues = $null
  if ($hasSpill) {
    $sp = $cell.SpillingToRange
    $rowsArr = @()
    for ($r = 1; $r -le $spillRows; $r++) {
      $rowArr = @()
      for ($c = 1; $c -le $spillCols; $c++) {
        $sub = $sp.Cells.Item($r, $c)
        $st = [string]$sub.Text
        if ($st -match '^#[A-Z0-9/]+[!?]$') { $rowArr += $st }
        else { $rowArr += $sub.Value2 }
      }
      $rowsArr += ,$rowArr
    }
    $spillValues = $rowsArr
  }

  return [ordered]@{
    address       = $Addr
    sheet         = [string]$Ws.Name
    is_formula    = $isFormula
    formula       = if ($isFormula) { $formula } else { $null }
    value_type    = $vtype
    value         = $vval
    error_code    = $errCode
    display_text  = $text
    number_format = $numFmt
    compare_mode  = $mode
    has_spill     = $hasSpill
    spill_range   = $spillAddr
    spill_shape   = @($spillRows, $spillCols)
    spill_values  = $spillValues
  }
}

function Capture-Addresses {
  param($Ws, [object[]]$SpecList)
  $out = @()
  foreach ($item in $SpecList) {
    if ($item -is [string]) {
      $out += Read-CellSnapshot -Ws $Ws -Addr $item
    } else {
      $out += Read-CellSnapshot -Ws $Ws -Addr $item.addr -CompareMode $item.mode
    }
  }
  return $out
}

function File-Sha256 {
  param([string]$Path)
  return (Get-FileHash -Algorithm SHA256 -Path $Path).Hash
}

$excel = $null
try {
  $excel = New-Object -ComObject Excel.Application
  $excel.Visible = $false
  $excel.DisplayAlerts = $false
  $excel.ScreenUpdating = $false
  $excel.EnableEvents = $false

  $excelMeta = [ordered]@{
    application_name = [string]$excel.Name
    version          = [string]$excel.Version
    build            = [string]$excel.Build
    version_report   = (Get-ItemProperty -Path "HKLM:\SOFTWARE\Microsoft\Office\ClickToRun\Configuration" -ErrorAction SilentlyContinue).VersionToReport
    platform         = (Get-ItemProperty -Path "HKLM:\SOFTWARE\Microsoft\Office\ClickToRun\Configuration" -ErrorAction SilentlyContinue).Platform
    client_culture   = (Get-ItemProperty -Path "HKLM:\SOFTWARE\Microsoft\Office\ClickToRun\Configuration" -ErrorAction SilentlyContinue).ClientCulture
    operating_system = [string]$excel.OperatingSystem
    generated_at_utc = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    fixed_clock_utc  = "2026-12-15T00:00:00Z"
    fixed_clock_serial_1900 = 46371
    fixed_clock_serial_1904 = 44909
    random_contract  = "RAND() in [0,1), RANDBETWEEN(1,100) integer in [1,100]; engine tests use deterministic seed=20261215"
  }

  $workbooksMeta = @()
  $expectedAll = [ordered]@{}

  # =========================================================================
  # 1. ref_01_conditional_stats.xlsx
  # =========================================================================
  $wb1 = $excel.Workbooks.Add()
  $wb1.Date1904 = $false
  $ws1 = $wb1.Worksheets.Item(1)
  $ws1.Name = "CondStats"

  # Data table A1:E7
  $headers1 = @("Dept", "Region", "Score", "Amount", "Active")
  for ($c = 1; $c -le $headers1.Count; $c++) { Set-Cell $ws1 (1) ($c) ($headers1[$c - 1]) }
  $rows1 = @(
    @("Eng", "East", 92, 120.50, $true),
    @("Eng", "West", 78, 80.25, $true),
    @("Ops", "East", 65, 200.00, $false),
    @("Ops", "East", 88, 150.75, $true),
    @("Fin", "West", 50, 95.00, $true),
    @("Eng", "East", $null, 60.00, $true)
  )
  for ($r = 0; $r -lt $rows1.Count; $r++) {
    for ($c = 0; $c -lt 5; $c++) {
      $val = $rows1[$r][$c]
      if ($null -ne $val) { Set-Cell $ws1 ($r + 2) ($c + 1) ($val) }
    }
    Set-CellFmt $ws1 ($r + 2) (4) ('$#,##0.00')
  }
  # Hide row 4 (Ops, East, 65, 200.00, FALSE) to test SUBTOTAL(109/9, 103/3, 101/1)
  $ws1.Rows.Item(4).Hidden = $true

  # Formulas in G2:H18
  $ws1.Range("G1").Value2 = "Case"; $ws1.Range("H1").Value2 = "Result"
  $f1 = @(
    @("NestedIF_High",      '=IF(C2>=90,"A",IF(C2>=75,"B",IF(C2>=60,"C","D")))', "string_exact"),
    @("NestedIF_Low",       '=IF(C6>=90,"A",IF(C6>=75,"B",IF(C6>=60,"C","D")))', "string_exact"),
    @("IFS_Mid",            '=IFS(C3>=90,"A",C3>=75,"B",C3>=60,"C",TRUE,"D")',   "string_exact"),
    @("AND_True",           '=AND(A2="Eng",C2>80,E2)',                            "bool_exact"),
    @("OR_True",            '=OR(A4="Eng",D4>=200)',                              "bool_exact"),
    @("AND_False",          '=AND(A4="Ops",E4)',                                  "bool_exact"),
    @("IFERROR_Div0",       '=IFERROR(10/0,"SAFE_FALLBACK")',                     "string_exact"),
    @("IFERROR_Pass",       '=IFERROR(D2*2,0)',                                   "currency_display_exact"),
    @("Err_Div0",           '=10/0',                                              "error_exact"),
    @("Err_Value",          '="abc"+1',                                           "error_exact"),
    @("Err_BlankProp",      '=IF(ISBLANK(C7),"EMPTY",C7+1)',                      "string_exact"),
    @("Blank_Arith",        '=C7+10',                                             "float_1e9"),
    @("SUMIFS_EngEast",     '=SUMIFS(D2:D7,A2:A7,"Eng",B2:B7,"East")',            "currency_display_exact"),
    @("COUNTIFS_EngActive", '=COUNTIFS(A2:A7,"Eng",E2:E7,TRUE)',                  "float_1e9"),
    @("AVERAGEIFS_East",    '=AVERAGEIFS(D2:D7,B2:B7,"East",E2:E7,TRUE)',         "currency_display_exact"),
    @("SUMPRODUCT_Wgt",     '=SUMPRODUCT((A2:A7="Eng")*D2:D7)',                   "currency_display_exact"),
    @("SUBTOTAL_9_All",     '=SUBTOTAL(9,D2:D7)',                                 "currency_display_exact"),
    @("SUBTOTAL_109_Vis",   '=SUBTOTAL(109,D2:D7)',                               "currency_display_exact"),
    @("SUBTOTAL_103_Vis",   '=SUBTOTAL(103,A2:A7)',                               "float_1e9"),
    @("SUBTOTAL_101_Vis",   '=SUBTOTAL(101,D2:D7)',                               "float_1e9")
  )
  $specs1 = @()
  for ($i = 0; $i -lt $f1.Count; $i++) {
    $row = $i + 2
    Set-Cell $ws1 ($row) (7) ($f1[$i][0])
    Set-CellFormula $ws1 ($row) (8) ($f1[$i][1])
    if ($f1[$i][2] -eq "currency_display_exact") { Set-CellFmt $ws1 ($row) (8) ('$#,##0.00') }
    $specs1 += @{ addr = "H$row"; mode = $f1[$i][2] }
  }
  $excel.CalculateFull()
  $path1 = Join-Path $OutDir "ref_01_conditional_stats.xlsx"
  $wb1.SaveAs($path1, 51)
  $pre1 = Capture-Addresses -Ws $ws1 -SpecList $specs1

  # Mutate inputs: D2 -> 250.50, C6 -> 82, E4 -> TRUE, Row 4 unhidden
  $ws1.Range("D2").Value2 = 250.50
  $ws1.Range("C6").Value2 = 82
  $ws1.Range("E4").Value2 = $true
  $ws1.Rows.Item(4).Hidden = $false
  $excel.CalculateFull()
  $post1 = Capture-Addresses -Ws $ws1 -SpecList $specs1
  $wb1.Close($false)

  $workbooksMeta += [ordered]@{
    id = "ref_01_conditional_stats"
    file = "ref_01_conditional_stats.xlsx"
    sha256 = (File-Sha256 $path1)
    date_system = "1900"
    categories = @("条件与容错", "多条件统计")
    functions = @("IF", "IFS", "AND", "OR", "IFERROR", "ISBLANK", "SUMIFS", "COUNTIFS", "AVERAGEIFS", "SUMPRODUCT", "SUBTOTAL")
    mutations = @(
      @{ sheet = "CondStats"; address = "D2"; new_value = 250.50 },
      @{ sheet = "CondStats"; address = "C6"; new_value = 82 },
      @{ sheet = "CondStats"; address = "E4"; new_value = $true },
      @{ sheet = "CondStats"; row_hidden = @{ row = 4; hidden = $false } }
    )
  }
  $expectedAll["ref_01_conditional_stats"] = [ordered]@{ pre = $pre1; post = $post1 }

  # =========================================================================
  # 2. ref_02_lookup_dynarray.xlsx
  # =========================================================================
  $wb2 = $excel.Workbooks.Add()
  $wb2.Date1904 = $false
  $ws2a = $wb2.Worksheets.Item(1); $ws2a.Name = "Catalog"
  $ws2b = $wb2.Worksheets.Add($ws2a); $ws2b.Name = "LookupDyn"

  # Catalog sheet: A1:C6
  $ws2a.Range("A1").Value2 = "SKU"; $ws2a.Range("B1").Value2 = "Name"; $ws2a.Range("C1").Value2 = "Price"
  $catRows = @(
    @("A100", "服务器节点", 120.00),
    @("B200", "对象存储",   45.50),
    @("C300", "带宽包",     88.00),
    @("D400", "对象存储",   45.50),
    @("E500", "备份空间",   30.00)
  )
  for ($r = 0; $r -lt $catRows.Count; $r++) {
    Set-Cell $ws2a ($r + 2) (1) ($catRows[$r][0])
    Set-Cell $ws2a ($r + 2) (2) ($catRows[$r][1])
    Set-Cell $ws2a ($r + 2) (3) ($catRows[$r][2])
    Set-CellFmt $ws2a ($r + 2) (3) ('$#,##0.00')
  }
  # Cross-sheet Named Ranges
  $wb2.Names.Add("SkuCodes", $ws2a.Range("A2:A6")) | Out-Null
  $wb2.Names.Add("SkuNames", $ws2a.Range("B2:B6")) | Out-Null
  $wb2.Names.Add("SkuPrices", $ws2a.Range("C2:C6")) | Out-Null
  $wb2.Names.Add("CatalogTable", $ws2a.Range("A2:C6")) | Out-Null

  # LookupDyn sheet
  $ws2b.Range("A1").Value2 = "Case"; $ws2b.Range("B1").Value2 = "Result"
  $f2 = @(
    @("XLOOKUP_Hit",     '=XLOOKUP("C300",SkuCodes,SkuPrices,"MISSING")',              "currency_display_exact"),
    @("XLOOKUP_Miss",    '=XLOOKUP("Z999",SkuCodes,SkuPrices,"MISSING")',              "string_exact"),
    @("XLOOKUP_Rev",     '=XLOOKUP("对象存储",SkuNames,SkuCodes,"NONE",0,-1)',         "string_exact"),
    @("VLOOKUP_Exact",   '=VLOOKUP("B200",CatalogTable,3,FALSE)',                      "currency_display_exact"),
    @("VLOOKUP_Miss",    '=VLOOKUP("Z999",CatalogTable,3,FALSE)',                      "error_exact"),
    @("INDEX_MATCH_Hit", '=INDEX(SkuNames,MATCH("E500",SkuCodes,0))',                  "string_exact"),
    @("INDEX_MATCH_Err", '=INDEX(SkuNames,MATCH("Z999",SkuCodes,0))',                  "error_exact")
  )
  $specs2 = @()
  for ($i = 0; $i -lt $f2.Count; $i++) {
    $row = $i + 2
    Set-Cell $ws2b ($row) (1) ($f2[$i][0])
    Set-CellFormula $ws2b ($row) (2) ($f2[$i][1])
    if ($f2[$i][2] -eq "currency_display_exact") { Set-CellFmt $ws2b ($row) (2) ('$#,##0.00') }
    $specs2 += @{ addr = "B$row"; mode = $f2[$i][2] }
  }

  # Dynamic arrays:
  # D2: FILTER(SkuCodes, SkuPrices>=50) -> spills D2:D3
  $ws2b.Range("D1").Value2 = "FILTER_Ge50"
  $ws2b.Range("D2").Formula2 = '=FILTER(SkuCodes,SkuPrices>=50,"EMPTY")'
  $specs2 += @{ addr = "D2"; mode = "string_exact" }

  # F2: SORT(SkuPrices, 1, -1) -> spills F2:F6
  $ws2b.Range("F1").Value2 = "SORT_Desc"
  $ws2b.Range("F2").Formula2 = '=SORT(SkuPrices,1,-1)'
  $specs2 += @{ addr = "F2"; mode = "float_1e9" }

  # H2: UNIQUE(SkuNames) -> spills H2:H5
  $ws2b.Range("H1").Value2 = "UNIQUE_Names"
  $ws2b.Range("H2").Formula2 = '=UNIQUE(SkuNames)'
  $specs2 += @{ addr = "H2"; mode = "string_exact" }

  # J2: SEQUENCE(3,2,10,5) -> spills J2:K4
  $ws2b.Range("J1").Value2 = "SEQUENCE_3x2"
  $ws2b.Range("J2").Formula2 = '=SEQUENCE(3,2,10,5)'
  $specs2 += @{ addr = "J2"; mode = "float_1e9" }

  # M2: Blocked spill -> #SPILL! because M3 has "BLOCKER"
  $ws2b.Range("M1").Value2 = "SPILL_Conflict"
  $ws2b.Range("M3").Value2 = "BLOCKER"
  $ws2b.Range("M2").Formula2 = '=SEQUENCE(3,1,1,1)'
  $specs2 += @{ addr = "M2"; mode = "auto" }

  $excel.CalculateFull()
  $path2 = Join-Path $OutDir "ref_02_lookup_dynarray.xlsx"
  $wb2.SaveAs($path2, 51)
  $pre2 = Capture-Addresses -Ws $ws2b -SpecList $specs2

  # Mutate: Catalog!C5 -> 99.00 (now >=50!), clear M3 blocker so M2 resolves from #SPILL! to 3x1 array
  $ws2a.Range("C5").Value2 = 99.00
  $ws2b.Range("M3").ClearContents() | Out-Null
  $excel.CalculateFull()
  $post2 = Capture-Addresses -Ws $ws2b -SpecList $specs2
  $wb2.Close($false)

  $workbooksMeta += [ordered]@{
    id = "ref_02_lookup_dynarray"
    file = "ref_02_lookup_dynarray.xlsx"
    sha256 = (File-Sha256 $path2)
    date_system = "1900"
    categories = @("查找与引用", "动态数组")
    functions = @("XLOOKUP", "VLOOKUP", "INDEX", "MATCH", "FILTER", "SORT", "UNIQUE", "SEQUENCE")
    named_ranges = @("SkuCodes", "SkuNames", "SkuPrices", "CatalogTable")
    mutations = @(
      @{ sheet = "Catalog"; address = "C5"; new_value = 99.00 },
      @{ sheet = "LookupDyn"; address = "M3"; new_value = $null }
    )
  }
  $expectedAll["ref_02_lookup_dynarray"] = [ordered]@{ pre = $pre2; post = $post2 }

  # =========================================================================
  # 3. ref_03_text_date_1900.xlsx
  # =========================================================================
  $wb3 = $excel.Workbooks.Add()
  $wb3.Date1904 = $false
  $ws3 = $wb3.Worksheets.Item(1); $ws3.Name = "TextDate1900"

  $ws3.Range("A1").Value2 = "StartDate"; $ws3.Range("B1").Value2 = "=DATE(2024,1,31)"; $ws3.Range("B1").NumberFormat = "yyyy-mm-dd"
  $ws3.Range("A2").Value2 = "EndDate";   $ws3.Range("B2").Value2 = "=DATE(2025,12,31)"; $ws3.Range("B2").NumberFormat = "yyyy-mm-dd"
  $ws3.Range("A3").Value2 = "Holiday1";  $ws3.Range("B3").Value2 = "=DATE(2026,1,1)";  $ws3.Range("B3").NumberFormat = "yyyy-mm-dd"
  $ws3.Range("A4").Value2 = "Amount";    $ws3.Range("B4").Value2 = 1234.5;             $ws3.Range("B4").NumberFormat = '$#,##0.00'
  $ws3.Range("A5").Value2 = "Part1";     $ws3.Range("B5").Value2 = "北京"
  $ws3.Range("A6").Value2 = "Part2";     $ws3.Range("B6").Value2 = ""
  $ws3.Range("A7").Value2 = "Part3";     $ws3.Range("B7").Value2 = "Shanghai"
  $ws3.Range("A8").Value2 = "FixedDate"; $ws3.Range("B8").Value2 = "=DATE(2026,12,15)"; $ws3.Range("B8").NumberFormat = "yyyy-mm-dd"

  $f3 = @(
    @("TEXT_Currency",       '=TEXT(B4,"$#,##0.00")',                   "string_exact"),
    @("TEXT_Date",           '=TEXT(B2,"yyyy-mm-dd")',                  "string_exact"),
    @("TEXTJOIN_Ignore",     '=TEXTJOIN(" / ",TRUE,B5:B7)',             "string_exact"),
    @("TEXTJOIN_Keep",       '=TEXTJOIN("-",FALSE,B5:B7)',              "string_exact"),
    @("DAYS_Diff",           '=DAYS(B2,B1)',                            "float_1e9"),
    @("DATEDIF_Months",      '=DATEDIF(B1,B2,"M")',                     "float_1e9"),
    @("EOMONTH_Leap2024",    '=EOMONTH(B1,1)',                          "date_serial_exact"),
    @("EOMONTH_CrossYear",   '=EOMONTH(B2,1)',                          "date_serial_exact"),
    @("WORKDAY_CrossYear",   '=WORKDAY(DATE(2025,12,30),3,B3:B3)',      "date_serial_exact"),
    @("NETWORKDAYS_YearEnd", '=NETWORKDAYS(DATE(2025,12,29),DATE(2026,1,5),B3:B3)', "float_1e9"),
    @("FixedClock_Serial",   '=B8',                                     "date_serial_exact")
  )
  $specs3 = @()
  for ($i = 0; $i -lt $f3.Count; $i++) {
    $row = $i + 2
    Set-Cell $ws3 ($row) (4) ($f3[$i][0])
    Set-CellFormula $ws3 ($row) (5) ($f3[$i][1])
    if ($f3[$i][2] -eq "date_serial_exact") { Set-CellFmt $ws3 ($row) (5) ("yyyy-mm-dd") }
    $specs3 += @{ addr = "E$row"; mode = $f3[$i][2] }
  }
  $excel.CalculateFull()
  $path3 = Join-Path $OutDir "ref_03_text_date_1900.xlsx"
  $wb3.SaveAs($path3, 51)
  $pre3 = Capture-Addresses -Ws $ws3 -SpecList $specs3

  # Mutate: B4 -> 9876.54, B6 -> "深圳", B2 -> DATE(2026,2,28)
  $ws3.Range("B4").Value2 = 9876.54
  $ws3.Range("B6").Value2 = "深圳"
  $ws3.Range("B2").Formula2 = "=DATE(2026,2,28)"
  $excel.CalculateFull()
  $post3 = Capture-Addresses -Ws $ws3 -SpecList $specs3
  $wb3.Close($false)

  $workbooksMeta += [ordered]@{
    id = "ref_03_text_date_1900"
    file = "ref_03_text_date_1900.xlsx"
    sha256 = (File-Sha256 $path3)
    date_system = "1900"
    categories = @("文本与日期")
    functions = @("TEXT", "TEXTJOIN", "DAYS", "DATEDIF", "EOMONTH", "WORKDAY", "NETWORKDAYS", "DATE")
    mutations = @(
      @{ sheet = "TextDate1900"; address = "B4"; new_value = 9876.54 },
      @{ sheet = "TextDate1900"; address = "B6"; new_value = "深圳" },
      @{ sheet = "TextDate1900"; address = "B2"; new_formula = "=DATE(2026,2,28)" }
    )
  }
  $expectedAll["ref_03_text_date_1900"] = [ordered]@{ pre = $pre3; post = $post3 }

  # =========================================================================
  # 4. ref_04_date_1904.xlsx (1904 Date System!)
  # =========================================================================
  $wb4 = $excel.Workbooks.Add()
  $wb4.Date1904 = $true
  $ws4 = $wb4.Worksheets.Item(1); $ws4.Name = "Date1904"

  $ws4.Range("A1").Value2 = "BaseDate";  $ws4.Range("B1").Formula2 = "=DATE(2024,1,31)"; $ws4.Range("B1").NumberFormat = "yyyy-mm-dd"
  $ws4.Range("A2").Value2 = "YearEnd";   $ws4.Range("B2").Formula2 = "=DATE(2025,12,31)"; $ws4.Range("B2").NumberFormat = "yyyy-mm-dd"
  $ws4.Range("A3").Value2 = "FixedDate"; $ws4.Range("B3").Formula2 = "=DATE(2026,12,15)"; $ws4.Range("B3").NumberFormat = "yyyy-mm-dd"

  $f4 = @(
    @("Serial_2024_01_31", '=B1',                        "date_serial_exact"),
    @("EOMONTH_Leap1904",  '=EOMONTH(B1,1)',             "date_serial_exact"),
    @("EOMONTH_Cross1904", '=EOMONTH(B2,1)',             "date_serial_exact"),
    @("WORKDAY_1904",      '=WORKDAY(B2,2)',             "date_serial_exact"),
    @("DAYS_1904",         '=DAYS(B2,B1)',               "float_1e9"),
    @("TEXT_1904",         '=TEXT(B3,"yyyy-mm-dd")',     "string_exact")
  )
  $specs4 = @()
  for ($i = 0; $i -lt $f4.Count; $i++) {
    $row = $i + 2
    Set-Cell $ws4 ($row) (4) ($f4[$i][0])
    Set-CellFormula $ws4 ($row) (5) ($f4[$i][1])
    if ($f4[$i][2] -eq "date_serial_exact") { Set-CellFmt $ws4 ($row) (5) ("yyyy-mm-dd") }
    $specs4 += @{ addr = "E$row"; mode = $f4[$i][2] }
  }
  $excel.CalculateFull()
  $path4 = Join-Path $OutDir "ref_04_date_1904.xlsx"
  $wb4.SaveAs($path4, 51)
  $pre4 = Capture-Addresses -Ws $ws4 -SpecList $specs4

  # Mutate: B1 -> DATE(2025,1,31) (non-leap year!)
  $ws4.Range("B1").Formula2 = "=DATE(2025,1,31)"
  $excel.CalculateFull()
  $post4 = Capture-Addresses -Ws $ws4 -SpecList $specs4
  $wb4.Close($false)

  $workbooksMeta += [ordered]@{
    id = "ref_04_date_1904"
    file = "ref_04_date_1904.xlsx"
    sha256 = (File-Sha256 $path4)
    date_system = "1904"
    categories = @("文本与日期")
    functions = @("DATE", "EOMONTH", "WORKDAY", "DAYS", "TEXT")
    mutations = @(
      @{ sheet = "Date1904"; address = "B1"; new_formula = "=DATE(2025,1,31)" }
    )
  }
  $expectedAll["ref_04_date_1904"] = [ordered]@{ pre = $pre4; post = $post4 }

  # =========================================================================
  # 5. ref_05_numeric_financial_composite.xlsx
  # =========================================================================
  $wb5 = $excel.Workbooks.Add()
  $wb5.Date1904 = $false
  $ws5a = $wb5.Worksheets.Item(1); $ws5a.Name = "FinComp"
  $ws5b = $wb5.Worksheets.Add($ws5a); $ws5b.Name = "LargeRange"
  $ws5c = $wb5.Worksheets.Add($ws5b); $ws5c.Name = "CircularRef"

  # LargeRange: 200 rows of synthetic amounts
  $ws5b.Range("A1").Value2 = "Idx"; $ws5b.Range("B1").Value2 = "Val"
  for ($r = 1; $r -le 200; $r++) {
    Set-Cell $ws5b ($r + 1) (1) ($r)
    Set-Cell $ws5b ($r + 1) (2) ([math]::Round($r * 1.25, 2))
  }

  # FinComp inputs: Cashflows A2:A6 (valid IRR), B2:B6 (all positive -> IRR #NUM!)
  $ws5a.Range("A1").Value2 = "CF_Valid"; $ws5a.Range("B1").Value2 = "CF_NoConv"; $ws5a.Range("C1").Value2 = "Rate"
  $cfValid = @(-10000, 3000, 4200, 6800, 2500)
  $cfBad   = @(1000, 2000, 3000, 4000, 5000)
  for ($i = 0; $i -lt 5; $i++) {
    Set-Cell $ws5a ($i + 2) (1) ($cfValid[$i])
    Set-Cell $ws5a ($i + 2) (2) ($cfBad[$i])
  }
  $ws5a.Range("C2").Value2 = 0.08
  $ws5a.Range("C3").Value2 = 12
  $ws5a.Range("C4").Value2 = 100000
  # Mixed reference grid D2:E3
  $ws5a.Range("D1").Value2 = "M1"; $ws5a.Range("E1").Value2 = "M2"
  $ws5a.Range("D2").Value2 = 10; $ws5a.Range("E2").Value2 = 20
  $ws5a.Range("D3").Value2 = 30; $ws5a.Range("E3").Value2 = 40

  $f5 = @(
    @("ROUND_Precision",  '=ROUND(0.1+0.2,2)',                              "currency_display_exact"),
    @("ROUND_HalfUp",     '=ROUND(1234.565,2)',                             "currency_display_exact"),
    @("ROUND_NegDigits",  '=ROUND(1234.56,-2)',                             "float_1e9"),
    @("PMT_Monthly",      '=PMT(C2/12,C3*5,C4)',                            "currency_display_exact"),
    @("NPV_Cashflow",     '=NPV(C2,A3:A6)+A2',                              "currency_display_exact"),
    @("IRR_Valid",        '=IRR(A2:A6)',                                    "float_1e9"),
    @("IRR_NonConverge",  '=IRR(B2:B6)',                                    "error_exact"),
    @("LET_Composite",    '=LET(r,C2/12,n,C3*5,p,PMT(r,n,C4),ROUND(ABS(p)*n-C4,2))', "currency_display_exact"),
    @("MixedRef_1",       '=$D2+D$2+$D$2',                                  "float_1e9"),
    @("MixedRef_2",       '=$D3+E$2+$D$2',                                  "float_1e9"),
    @("LargeRange_Sum",   '=SUM(LargeRange!B2:B201)',                       "currency_display_exact"),
    @("Nested_LetIf",     '=LET(s,SUM(LargeRange!B2:B201),IF(s>20000,ROUND(s*0.1,2),0))', "currency_display_exact")
  )
  $specs5 = @()
  for ($i = 0; $i -lt $f5.Count; $i++) {
    $row = $i + 2
    Set-Cell $ws5a ($row) (7) ($f5[$i][0])
    Set-CellFormula $ws5a ($row) (8) ($f5[$i][1])
    if ($f5[$i][2] -eq "currency_display_exact") { Set-CellFmt $ws5a ($row) (8) ('$#,##0.00') }
    $specs5 += @{ addr = "H$row"; mode = $f5[$i][2] }
  }

  # CircularRef sheet (intentionally circular, detected by engine)
  $ws5c.Range("A1").Formula2 = "=B1+1"
  $ws5c.Range("B1").Formula2 = "=A1+1"

  $excel.CalculateFull()
  $path5 = Join-Path $OutDir "ref_05_numeric_financial_composite.xlsx"
  $wb5.SaveAs($path5, 51)
  $pre5 = Capture-Addresses -Ws $ws5a -SpecList $specs5

  # Mutate: C2 -> 0.06, A4 -> 5200, LargeRange!B2 -> 1001.25
  $ws5a.Range("C2").Value2 = 0.06
  $ws5a.Range("A4").Value2 = 5200
  $ws5b.Range("B2").Value2 = 1001.25
  $excel.CalculateFull()
  $post5 = Capture-Addresses -Ws $ws5a -SpecList $specs5
  $wb5.Close($false)

  $workbooksMeta += [ordered]@{
    id = "ref_05_numeric_financial_composite"
    file = "ref_05_numeric_financial_composite.xlsx"
    sha256 = (File-Sha256 $path5)
    date_system = "1900"
    categories = @("数值与财务", "组合表达式")
    functions = @("ROUND", "PMT", "NPV", "IRR", "LET", "ABS", "SUM", "IF")
    circular_sheet = "CircularRef"
    circular_cells = @("A1", "B1")
    mutations = @(
      @{ sheet = "FinComp"; address = "C2"; new_value = 0.06 },
      @{ sheet = "FinComp"; address = "A4"; new_value = 5200 },
      @{ sheet = "LargeRange"; address = "B2"; new_value = 1001.25 }
    )
  }
  $expectedAll["ref_05_numeric_financial_composite"] = [ordered]@{ pre = $pre5; post = $post5 }

  # =========================================================================
  # 6. ref_06_charts_pivot.xlsx (Charts: Line, Column, Pie + PivotTable)
  # =========================================================================
  $wb6 = $excel.Workbooks.Add()
  $wb6.Date1904 = $false
  $ws6a = $wb6.Worksheets.Item(1); $ws6a.Name = "SourceData"
  $ws6b = $wb6.Worksheets.Add($ws6a); $ws6b.Name = "PivotAndCharts"

  $ws6a.Range("A1").Value2 = "Asset"
  $ws6a.Range("B1").Value2 = "Category"
  $ws6a.Range("C1").Value2 = "Month"
  $ws6a.Range("D1").Value2 = "Cost"
  $src6 = @(
    @("SRV-01", "Compute", "2026-01", 120),
    @("SRV-02", "Compute", "2026-02", 180),
    @("STO-01", "Storage", "2026-01", 60),
    @("STO-02", "Storage", "2026-02", 90),
    @("NET-01", "Network", "2026-01", 50),
    @("NET-02", "Network", "2026-02", 70)
  )
  for ($r = 0; $r -lt $src6.Count; $r++) {
    for ($c = 0; $c -lt 4; $c++) {
      Set-Cell $ws6a ($r + 2) ($c + 1) ($src6[$r][$c])
    }
    Set-CellFmt $ws6a ($r + 2) (4) ('$#,##0.00')
  }

  # Summary table for charts on SourceData F1:G4
  $ws6a.Range("F1").Value2 = "Category"; $ws6a.Range("G1").Value2 = "TotalCost"
  $ws6a.Range("F2").Value2 = "Compute";  $ws6a.Range("G2").Formula2 = '=SUMIFS(D2:D7,B2:B7,F2)'
  $ws6a.Range("F3").Value2 = "Storage";  $ws6a.Range("G3").Formula2 = '=SUMIFS(D2:D7,B2:B7,F3)'
  $ws6a.Range("F4").Value2 = "Network";  $ws6a.Range("G4").Formula2 = '=SUMIFS(D2:D7,B2:B7,F4)'
  $ws6a.Range("G2:G4").NumberFormat = '$#,##0.00'

  # Create 3 charts on PivotAndCharts: Column (51), Line (4), Pie (5)
  $chartRange = $ws6a.Range("F1:G4")
  $chCol = $ws6b.ChartObjects().Add(20, 200, 320, 200).Chart
  $chCol.ChartType = 51
  $chCol.SetSourceData($chartRange)
  $chCol.HasTitle = $true; $chCol.ChartTitle.Text = "CostByCategory_Column"

  $chLine = $ws6b.ChartObjects().Add(360, 200, 320, 200).Chart
  $chLine.ChartType = 4
  $chLine.SetSourceData($chartRange)
  $chLine.HasTitle = $true; $chLine.ChartTitle.Text = "CostByCategory_Line"

  $chPie = $ws6b.ChartObjects().Add(700, 200, 320, 200).Chart
  $chPie.ChartType = 5
  $chPie.SetSourceData($chartRange)
  $chPie.HasTitle = $true; $chPie.ChartTitle.Text = "CostByCategory_Pie"

  # Create real Excel PivotTable at PivotAndCharts!A1
  $pc = $wb6.PivotCaches().Create(1, $ws6a.Range("A1:D7"))
  $pt = $pc.CreatePivotTable($ws6b.Range("A1"), "CategoryCostPivot")
  $pfRow = $pt.PivotFields("Category")
  $pfRow.Orientation = 1 # xlRowField
  $pt.AddDataField($pt.PivotFields("Cost"), "SumCost", -4157) | Out-Null    # xlSum
  $pt.AddDataField($pt.PivotFields("Asset"), "CountAsset", -4112) | Out-Null # xlCount
  $pt.RefreshTable() | Out-Null

  $excel.CalculateFull()
  $path6 = Join-Path $OutDir "ref_06_charts_pivot.xlsx"
  $wb6.SaveAs($path6, 51)

  function Read-PivotAndChartSnapshot {
    param($WsSrc, $WsDst, $Pt)
    $chartSeries = @(
      @{ category = [string]$WsSrc.Range("F2").Value2; value = [double]$WsSrc.Range("G2").Value2 },
      @{ category = [string]$WsSrc.Range("F3").Value2; value = [double]$WsSrc.Range("G3").Value2 },
      @{ category = [string]$WsSrc.Range("F4").Value2; value = [double]$WsSrc.Range("G4").Value2 }
    )
    $ptRange = $Pt.TableRange2
    $ptRows = @()
    for ($r = 1; $r -le $ptRange.Rows.Count; $r++) {
      $rowVals = @()
      for ($c = 1; $c -le $ptRange.Columns.Count; $c++) {
        $rowVals += $ptRange.Cells.Item($r, $c).Value2
      }
      $ptRows += ,$rowVals
    }
    return [ordered]@{
      chart_types  = @("column", "line", "pie")
      chart_series = $chartSeries
      pivot_range  = [string]$ptRange.Address($false, $false)
      pivot_rows   = $ptRows
    }
  }

  $pre6 = Read-PivotAndChartSnapshot -WsSrc $ws6a -WsDst $ws6b -Pt $pt

  # Mutate SourceData: D2 -> 220, B6 -> "Storage" (NET-01 moved from Network to Storage)
  $ws6a.Range("D2").Value2 = 220
  $ws6a.Range("B6").Value2 = "Storage"
  $pt.RefreshTable() | Out-Null
  $excel.CalculateFull()
  $post6 = Read-PivotAndChartSnapshot -WsSrc $ws6a -WsDst $ws6b -Pt $pt
  $wb6.Close($false)

  $workbooksMeta += [ordered]@{
    id = "ref_06_charts_pivot"
    file = "ref_06_charts_pivot.xlsx"
    sha256 = (File-Sha256 $path6)
    date_system = "1900"
    categories = @("图表与透视表")
    charts = @("column", "line", "pie")
    pivot_tables = @("CategoryCostPivot")
    mutations = @(
      @{ sheet = "SourceData"; address = "D2"; new_value = 220 },
      @{ sheet = "SourceData"; address = "B6"; new_value = "Storage" }
    )
  }
  $expectedAll["ref_06_charts_pivot"] = [ordered]@{ pre = $pre6; post = $post6 }

  # Write manifest.json and expected-cells.json
  $manifest = [ordered]@{
    schema = "nookrel-excel-reference-manifest/1"
    task = "T081"
    ec_id = "EC-10"
    excel_environment = $excelMeta
    comparison_rules = [ordered]@{
      currency_display_exact = "金额按显示精度与约定舍入结果精确比对（差值必须为 0）"
      float_1e9 = "一般浮点绝对误差 <= 1e-9 或相对误差 <= 1e-9"
      date_serial_exact = "日期序列号按对应日期系统（1900/1904）逐项精确相等"
      string_exact = "文本逐字符精确相等（含中文与空字符串区分）"
      bool_exact = "逻辑值精确相等"
      error_exact = "错误类型码精确相等（#DIV/0!, #VALUE!, #NAME?, #N/A, #REF!, #NUM!, #SPILL!）"
      array_shape_exact = "动态数组溢出尺寸 [rows, cols] 与逐格值精确相等"
    }
    compatibility_boundary = [ordered]@{
      clause = "R08/8.3#11a"
      unsupported_not_promised = @(
        "VBA 宏（.xlsm / vbaProject.bin）",
        "桌面 Excel 历史特性与 Excel 4.0 宏表",
        "外部数据连接与 Power Query（connections.xml / externalLinks）",
        "第三方插件与 XLL 扩展"
      )
      handling_policy = "遇到未支持元素必须列出位置与影响，保留不可变原件，允许只读查看或经用户确认后生成转换副本，严禁静默丢弃公式、样式或对象"
    }
    workbooks = $workbooksMeta
  }

  $manifestPath = Join-Path $OutDir "manifest.json"
  $expectedPath = Join-Path $OutDir "expected-cells.json"
  [System.IO.File]::WriteAllText($manifestPath, ($manifest | ConvertTo-Json -Depth 12) + "`n", (New-Object System.Text.UTF8Encoding($false)))
  [System.IO.File]::WriteAllText($expectedPath, ($expectedAll | ConvertTo-Json -Depth 12) + "`n", (New-Object System.Text.UTF8Encoding($false)))

  Write-Output "GENERATED_OK workbooks=$($workbooksMeta.Count) manifest=$manifestPath expected=$expectedPath"
} finally {
  if ($null -ne $excel) {
    try { $excel.Quit() } catch {}
    try { [System.Runtime.Interopservices.Marshal]::ReleaseComObject($excel) | Out-Null } catch {}
  }
  [GC]::Collect()
  [GC]::WaitForPendingFinalizers()
}
