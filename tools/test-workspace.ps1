# Shared nextest surface for local recipes and Windows CI.
[CmdletBinding()]
param(
    [ValidatePattern('^[A-Za-z0-9_-]+$')]
    [string]$Affected,
    [ValidateSet('all', 'workspace', 'cli', 'integration', 'minimal-cli', 'api')]
    [string]$Group = 'all'
)

$ErrorActionPreference = 'Stop'
# Inspect nextest's status directly even when the caller enabled native errors.
$PSNativeCommandUseErrorActionPreference = $false
$noTestsRun = 4
$groups = [ordered]@{
    workspace = @('--workspace', '--lib', '--tests', '--exclude', 'arcweft-cli')
    cli = @('-p', 'arcweft-cli', '--lib', '--bins')
    'minimal-cli' = @(
        '-p', 'arcweft-cli', '--no-default-features',
        '--test', 'check_core_cli', '--test', 'check'
    )
}

if ($Group -in 'all', 'integration') {
    # The mixed check target runs without capture in minimal-cli. List the other
    # targets explicitly so Cargo does not link its device tests for integration.
    $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json -AsHashtable
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $cli = @($metadata.packages | Where-Object { $_.name -ceq 'arcweft-cli' })
    if ($cli.Count -ne 1) { throw 'Expected one arcweft-cli workspace package' }
    $targets = @($cli[0].targets | Where-Object {
        $_.test -and 'test' -cin $_.kind -and $_.name -cne 'check'
    } | Sort-Object -Property name -CaseSensitive)
    if (!$targets.Count) { throw 'No CLI integration test targets in Cargo metadata' }
    $groups.integration = @(
        '-p'
        'arcweft-cli'
        foreach ($target in $targets) {
            '--test'
            $target.name
        }
    )
}

$filter = @()
if ($Affected) { $filter = @('-E', "rdeps(=$Affected)") }
$completed = 0
foreach ($name in $groups.Keys) {
    if ($Group -ne 'all' -and $Group -ne $name) { continue }
    $selection = $groups[$name] + $filter
    Write-Host "[$name] cargo nextest run --locked --no-tests fail $selection"
    cargo nextest run --locked --no-tests fail @selection
    $result = $LASTEXITCODE
    if ($result -eq $noTestsRun -and $Affected) {
        Write-Host "[$name] selected 0 tests for $Affected"
        continue
    }
    if ($result -ne 0) { exit $result }
    $completed++
}

# Rustdoc compiles each forbidden use as a separate external crate. The
# test-only trait assertions are checked by compiling the library tests.
if ($Group -eq 'api' -or ($Group -eq 'all' -and !$Affected)) {
    $owners = @(
        '-p', 'arcweft-core',
        '-p', 'arcweft-id',
        '-p', 'arcweft-interaction-model',
        '-p', 'arcweft-lang-syntax',
        '-p', 'arcweft-lang-hir',
        '-p', 'arcweft-lang-sema',
        '-p', 'arcweft-runtime-plan',
        '-p', 'arcweft-runtime-driver',
        '-p', 'arcweft-rust-abi-macros',
        '-p', 'arcweft-view'
    )
    cargo check --locked --tests @owners
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo test --locked --doc @owners
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo nextest run --locked --no-tests fail -p arcweft-data --features derive --test derive_attrs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $completed++
}

if ($completed -eq 0) {
    [Console]::Error.WriteLine("No tests selected across the requested groups for $Affected")
    exit $noTestsRun
}
Write-Host "Completed $completed test group(s)."
exit 0
