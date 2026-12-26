param(
    [Parameter(Mandatory)][ValidateSet('Native', 'Language', 'Compiler')][string] $Phase,
    [Parameter(Mandatory)][string] $Arcw,
    [Parameter(Mandatory)][string] $Bundle,
    [Parameter(Mandatory)][string] $Output,
    [string] $Adventure,
    [string] $AdventureReplay,
    [ValidateRange(1, 100)][int] $Trials = 15,
    [ValidateRange(0, 20)][int] $Warmups = 3
)

$ErrorActionPreference = 'Stop'
$Workspace = Split-Path $PSScriptRoot
$Binary = (Resolve-Path -LiteralPath $Arcw).Path
$PublicBundle = (Resolve-Path -LiteralPath $Bundle).Path
$Output = [IO.Path]::GetFullPath($Output)
$LocalAdventure = if ($Adventure) { (Resolve-Path -LiteralPath $Adventure).Path }
$LocalReplay = if ($AdventureReplay) { (Resolve-Path -LiteralPath $AdventureReplay).Path }
if ($LocalReplay -and !$LocalAdventure) { throw 'AdventureReplay requires Adventure' }
$null = New-Item -ItemType Directory -Path $Output -Force
$Utf8 = [Text.UTF8Encoding]::new($false)

function Write-JsonFile([string] $Path, $Data) {
    [IO.File]::WriteAllText($Path, (ConvertTo-Json -InputObject $Data -Depth 100), $Utf8)
}

function Assert-Equal($Left, $Right, [string] $Label) {
    $leftJson = ConvertTo-Json -InputObject $Left -Depth 100 -Compress
    $rightJson = ConvertTo-Json -InputObject $Right -Depth 100 -Compress
    if (![System.Text.Json.Nodes.JsonNode]::DeepEquals(
        [System.Text.Json.Nodes.JsonNode]::Parse($leftJson),
        [System.Text.Json.Nodes.JsonNode]::Parse($rightJson)
    )) { throw "$Label differs: $leftJson vs $rightJson" }
}

function Measure-Arcweft([string] $Case, [int] $Index, [string[]] $Arguments) {
    $start = [Diagnostics.ProcessStartInfo]::new($Binary)
    $start.WorkingDirectory = $Workspace
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.StandardOutputEncoding = $Utf8
    $start.StandardErrorEncoding = $Utf8
    foreach ($argument in $Arguments) { $start.ArgumentList.Add($argument) }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $proc = [Diagnostics.Process]::Start($start)
    try {
        $stdout = $proc.StandardOutput.ReadToEndAsync()
        $stderr = $proc.StandardError.ReadToEndAsync()
        $workingSet = $null
        $privateBytes = $null
        do {
            try {
                $proc.Refresh()
                $workingSet = [Math]::Max([long]$workingSet, $proc.PeakWorkingSet64)
                $privateBytes = [Math]::Max([long]$privateBytes, $proc.PrivateMemorySize64)
            } catch [InvalidOperationException] {
                if (!$proc.HasExited) { throw }
            }
            if (!$proc.WaitForExit(15) -and $clock.Elapsed.TotalMinutes -ge 5) {
                $proc.Kill($true)
                $proc.WaitForExit()
                throw "$Case exceeded five minutes"
            }
        } until ($proc.HasExited)
        $elapsed = $clock.Elapsed.TotalMilliseconds
        $raw = $stdout.GetAwaiter().GetResult()
        $errors = $stderr.GetAwaiter().GetResult()
        if ($proc.ExitCode -ne 0) { throw "$Case exited $($proc.ExitCode)`n$errors`n$raw" }
        $report = ConvertFrom-Json -InputObject $raw -AsHashtable -Depth 100
        $sample = [ordered]@{
            case = $Case
            index = $Index
            elapsed_ms = $elapsed
            peak_working_set_bytes = $workingSet
            max_sampled_private_bytes = $privateBytes
            report = $report
        }
        if ($Index -ge 0) {
            if ($Index -ne [int]$metadata.trial_counts[$Case]) {
                throw "Unexpected trial index $Index for $Case"
            }
            $metadata.trial_counts[$Case] = $Index + 1
            $path = Join-Path $Output "$Case-$Index.json"
            Write-JsonFile $path $sample
            Write-Host ('{0,-28} {1,2} {2,9:N2} ms' -f $Case, $Index, $elapsed)
        }
        return $report
    } finally { $proc.Dispose() }
}

function Case-Order([int] $Round, [string[]] $Cases) {
    if ($Round % 2 -ne 0) { [array]::Reverse($Cases) }
    return $Cases
}

function Replay-Commands($Fixture, [bool] $Capture) {
    $list = [Collections.Generic.List[object]]::new()
    $index = 0
    foreach ($command in $Fixture.commands) {
        if ($command.kind -eq 'capture') {
            $list.Add(@{ kind = 'mark'; name = "frame-$index" })
            if ($Capture) { $list.Add($command) }
            $index++
        } else {
            $list.Add($command)
        }
    }
    return @{ schema = $Fixture.schema; width = $Fixture.width; height = $Fixture.height; commands = $list }
}

function Invoke-NativeBaseline {
    $fixturePath = Join-Path $Workspace 'web/tests/fixtures/retained-surface/native-replay.json'
    $fixture = Get-Content -Raw -LiteralPath $fixturePath | ConvertFrom-Json -AsHashtable
    $plainReplay = Join-Path $Output 'replay-no-capture.json'
    $captureReplay = Join-Path $Output 'replay-with-capture.json'
    Write-JsonFile $plainReplay (Replay-Commands $fixture $false)
    Write-JsonFile $captureReplay (Replay-Commands $fixture $true)
    $keys = @('logical_tick', 'full_frames', 'partial_frames', 'damage_pixels', 'image_uploads', 'image_bytes')
    $reference = $null
    for ($index = -$Warmups; $index -lt $Trials; $index++) {
        foreach ($mode in (Case-Order $index @('plain', 'profile', 'capture'))) {
            $frames = Join-Path $Output "frames-$mode-$index"
            $replayPath = if ($mode -eq 'capture') { $captureReplay } else { $plainReplay }
            $cli = @('play-native', $PublicBundle, '--replay', $replayPath, '--frames', $frames)
            if ($mode -ne 'profile') { $cli += '--replay-no-profile' }
            $result = Measure-Arcweft "native-$mode" $index $cli
            if ($null -eq $reference) { $reference = $result }
            foreach ($key in $keys) { Assert-Equal $reference[$key] $result[$key] "Native $key" }
            Assert-Equal ($mode -eq 'profile') $result.Contains('cpu') 'Native profile presence'
            if ($mode -eq 'profile') {
                Assert-Equal 32 ($result.marks[1].cpu.unchanged_frames - $result.marks[0].cpu.unchanged_frames) 'Unchanged frames'
                Assert-Equal 32 ($result.marks[1].logical_tick - $result.marks[0].logical_tick) 'Idle tick count'
                if ($result.marks[4].cpu.revealing_frames -le $result.marks[3].cpu.revealing_frames) {
                    throw 'The typewriter interval did not publish a revealing frame'
                }
            }
            $expectedCaptures = if ($mode -eq 'capture') { 8 } else { 0 }
            Assert-Equal $expectedCaptures $result.captures 'Native capture count'
            Assert-Equal ($reference.marks | ForEach-Object logical_tick) ($result.marks | ForEach-Object logical_tick) 'Native mark ticks'
        }
    }

    if ($LocalAdventure) {
        $replayPath = $LocalReplay
        if (!$replayPath) {
            $replayPath = Join-Path $Output 'local-adventure-replay.json'
            Write-JsonFile $replayPath @{
                schema = 1; width = 1280; height = 720; commands = @(
                    @{ kind = 'tick'; count = 8 }, @{ kind = 'mark'; name = 'ready' },
                    @{ kind = 'tick'; count = 32 }, @{ kind = 'mark'; name = 'idle' },
                    @{ kind = 'move'; x = 640; y = 410 }, @{ kind = 'tick'; count = 8 },
                    @{ kind = 'mark'; name = 'pointer' }
                )
            }
        }
        $reference = $null
        for ($index = -1; $index -lt 5; $index++) {
            $frames = Join-Path $Output "local-adventure-frames-$index"
            $result = Measure-Arcweft 'native-adventure' $index @('play-native', $LocalAdventure, '--replay', $replayPath, '--frames', $frames)
            if ($null -eq $reference) { $reference = $result }
            foreach ($key in $keys) { Assert-Equal $reference[$key] $result[$key] "Local adventure $key" }
            Assert-Equal 32 ($result.marks[1].logical_tick - $result.marks[0].logical_tick) 'Local adventure idle tick count'
        }
    }
}

function Assert-CompletedFlow($Runtime, [string] $Value) {
    Assert-Equal 'completed' $Runtime.outcome 'Flow outcome'
    Assert-Equal $Value $Runtime.return_value 'Flow return value'
    if ($Runtime.steps.Count -eq 0) { throw 'Missing executor work' }
}

function Compare-Compiler([int] $Index) {
    $mini = Join-Path $Workspace 'samples/visual-novel-mini/arcw.toml'
    $calibrated = @{}
    foreach ($mode in (Case-Order $Index @('coarse', 'profile'))) {
        $cli = @('profile', '--manifest-path', $mini, '--profile', 'game.main',
            '--steps', '12', '--mode', 'one-op', '--max-ops', '1', '--json')
        if ($mode -eq 'coarse') { $cli += '--coarse-only' }
        $report = Measure-Arcweft "compiler-$mode" $Index $cli
        Assert-Equal ($mode -eq 'profile') $report.Contains('profile') 'Language profile presence'
        Assert-Equal 'pending' $report.runtime.outcome 'Visual Novel Mini outcome'
        Assert-Equal 'dialogue' $report.runtime.steps[-1].fiber_status.kind 'Visual Novel Mini checkpoint'
        $calibrated[$mode] = $report
    }
    Assert-Equal $calibrated.coarse.compiler $calibrated.profile.compiler 'Compiler counters'
    Assert-Equal $calibrated.coarse.runtime.steps $calibrated.profile.runtime.steps 'Compiler operation trace'
}

function Invoke-LanguageBaseline {
    $calls = Join-Path $PSScriptRoot 'fixtures/profile-executor.arcw'
    $batch = Join-Path $Workspace 'tests/fixtures/arcw/spec_should_pass/bench/008_large_map_pure_batch.arcw'
    $pure = Join-Path $Workspace 'tests/fixtures/arcw/spec_should_pass/bench/033_mixed_for_iter_pure_jit.arcw'
    $hostDirectory = Join-Path $Output 'native-host'
    $saveDirectory = Join-Path $hostDirectory '.arcweft/save'
    $null = New-Item -ItemType Directory -Path $saveDirectory -Force
    $hostPath = Join-Path $hostDirectory 'profile-host.arcw'
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'fixtures/profile-host.arcw') -Destination $hostPath
    [IO.File]::WriteAllText((Join-Path $saveDirectory 'input.txt'), 'profile-native-ok', $Utf8)
    $proofRoot = Join-Path $Workspace 'tests/fixtures/arcw/structural_proof'
    $proofCounts = [ordered]@{ list = 4; tree = 1; sort = 5; mini_compiler = 3 }
    $complete = @('--steps', '32', '--mode', 'one-op', '--max-ops', '1', '--json')
    for ($index = -$Warmups; $index -lt $Trials; $index++) {
        Compare-Compiler $index

        foreach ($name in $proofCounts.Keys) {
            $proof = Join-Path $proofRoot "$name.arcw"
            $report = Measure-Arcweft "verify-$name" $index @('verify', $proof, '--mode', 'release', '--backend', 'emit', '--json')
            Assert-Equal $proofCounts[$name] $report.proofs.Count 'Proof count'
            foreach ($theorem in $report.proofs) { Assert-Equal 'verified' $theorem.trust.kind "Proof $($theorem.id)" }
        }

        foreach ($executor in (Case-Order $index @('bytecode-vm', 'aot', 'awbc-product'))) {
            $cli = @('profile', $calls, '--entry', 'entry.main', '--executor', $executor,
                '--steps', '128', '--mode', 'one-op', '--max-ops', '1', '--json')
            $report = Measure-Arcweft "executor-$executor" $index $cli
            if ($report.runtime.steps.Where({ $_.stats.executed_ops -gt 1 }).Count) { throw 'Runtime operation budget exceeded' }
            # The trace above verifies the one-op budget. Compare execution
            # times separately with a generous safety bound and a typed exit.
            $drain = @('profile', $calls, '--entry', 'entry.main', '--executor', $executor,
                '--steps', '64', '--mode', 'drain', '--max-ops', '4096', '--json')
            $completeRun = Measure-Arcweft "complete-$executor" $index $drain
            Assert-CompletedFlow $report.runtime '42'
            Assert-CompletedFlow $completeRun.runtime '42'
        }

        foreach ($variant in (Case-Order $index @('file_round_trip', 'immediate'))) {
            $cli = @('profile', $hostPath, '--entry', "entry.$variant", '--executor', 'bytecode-vm') + $complete
            $report = Measure-Arcweft "host-$variant" $index $cli
            Assert-CompletedFlow $report.runtime 'profile-native-ok'
            if ($variant -eq 'file_round_trip') {
                $expected = [IO.File]::ReadAllText((Join-Path $saveDirectory 'output.txt'))
                Assert-Equal 'profile-native-ok' $expected 'Host write contents'
                Assert-Equal 1 $report.runtime.native_io.read_ops 'Host read count'
                Assert-Equal 1 $report.runtime.native_io.write_ops 'Host write count'
            }
        }

        $checkpoint = Join-Path $Output "state-$index.awfs"
        $resaved = Join-Path $Output "resaved-$index.awfs"
        $base = @('profile', $calls, '--entry', 'entry.main', '--mode', 'one-op', '--max-ops', '1', '--json')
        $save = Measure-Arcweft 'session-save' $index ($base + @('--steps', '1', '--session-save-out', $checkpoint))
        $restore = Measure-Arcweft 'session-restore-resave' $index ($base + @('--executor', 'aot', '--steps', '0', '--session-load', $checkpoint, '--session-save-out', $resaved))
        $resume = Measure-Arcweft 'session-restore-resume' $index ($base + @('--executor', 'aot', '--steps', '32', '--session-load', $checkpoint))
        Assert-Equal (Get-FileHash -LiteralPath $checkpoint).Hash (Get-FileHash -LiteralPath $resaved).Hash 'Save bytes after zero-step restoration'
        Assert-Equal 'pending' $save.runtime.outcome 'Checkpoint is live'
        Assert-Equal 1 $save.runtime.steps.Count 'Checkpoint operation count'
        Assert-Equal 'pending' $restore.runtime.outcome 'Restored checkpoint is live'
        Assert-Equal 0 $restore.runtime.steps.Count 'Restore without advancing'
        Assert-CompletedFlow $resume.runtime '42'
        Assert-Equal 1 $save.profile.phases.session_capture.samples 'Capture timing'
        Assert-Equal 1 $restore.profile.phases.session_restore.samples 'Restore timing'
    }

    $pureWork = $null
    for ($index = 0; $index -lt $Trials; $index++) {
        foreach ($backend in (Case-Order $index @('vm', 'jit', 'aot'))) {
            $cli = @('bench', $pure, '--pure-backend', $backend, '--steps', '128', '--mode', 'drain', '--max-ops', '128', '--iterations', '16', '--warmup', '3', '--samples', '1', '--json')
            $result = Measure-Arcweft "pure-$backend" $index $cli
            Assert-Equal 'measured' $result.benches[0].status 'Pure benchmark result'
            $work = $result.benches[0].sections[0].measurement.deterministic
            if ($null -eq $pureWork) { $pureWork = $work }
            Assert-Equal $pureWork.pure_calls_median $work.pure_calls_median 'Pure workload calls'
        }
        $cli = @('bench', $batch, '--pure-backend', 'auto', '--pure-workers', '4', '--pure-batch-min-len', '64', '--steps', '64', '--mode', 'drain', '--max-ops', '64', '--iterations', '16', '--warmup', '3', '--samples', '1', '--json')
        $result = Measure-Arcweft 'pure-batch-fusion' $index $cli
        Assert-Equal 'measured' $result.benches[0].status 'Batch benchmark result'
        Assert-Equal 1 $result.compiler.runtime_plan.sequence_map_sum_fusions 'Map and sum fusion count'
        Assert-Equal 4096 $result.benches[0].sections[0].measurement.deterministic.pure_batch_items_median 'Batch item count'
    }
}

$metadata = [ordered]@{
    schema = 1
    phase = $Phase
    git = (git -C $Workspace rev-parse HEAD)
    cpu = (Get-CimInstance Win32_Processor | Select-Object -ExpandProperty Name)
    os = (Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version, BuildNumber)
    physical_memory_bytes = (Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory
    gpu = (Get-CimInstance Win32_VideoController | Select-Object Name, DriverVersion)
    power_plan = (powercfg /getactivescheme)
    rustc = (rustc -Vv)
    cargo = (cargo -V)
    arcw_sha256 = (Get-FileHash -LiteralPath $Binary).Hash
    bundle_sha256 = (Get-FileHash -LiteralPath $PublicBundle).Hash
    trials = $Trials
    warmups = $Warmups
    trial_counts = [ordered]@{}
}
Write-JsonFile (Join-Path $Output 'metadata.json') $metadata
switch ($Phase) {
    'Native' { Invoke-NativeBaseline }
    'Language' { Invoke-LanguageBaseline }
    'Compiler' { for ($index = -$Warmups; $index -lt $Trials; $index++) { Compare-Compiler $index } }
}

# The initial empty inventory makes a stopped run ineligible for aggregation.
Write-JsonFile (Join-Path $Output 'metadata.json') $metadata
