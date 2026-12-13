# Exclusive to disposable hosted Windows VMs. No default route, DNS or
# full-mode policy is made live. All peer traffic stays on loopback.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or $env:HOPTERM_TEST_WINDOWS_VPN -ne '1') {
    throw 'Requires a disposable GitHub-hosted Windows runner.'
}
$root = 'C:\Program Files\HopTerm VPN'
if (Test-Path -LiteralPath $root) { throw 'Expected a clean machine.' }
function Invoke-CheckedTest([string] $package, [string] $name) {
    $log = Join-Path $env:RUNNER_TEMP "$name.log"
    cargo +stable test --locked -p $package $name -- --ignored 2>&1 | Tee-Object -FilePath $log
    if ($LASTEXITCODE -or !(Select-String -SimpleMatch 'test result: ok. 1 passed' $log)) {
        Get-Content $log -Tail 20 | ForEach-Object {Write-Host "::error::$_"}
        throw "Failed $name"
    }
    Write-Host "::notice::$name passed"
}
try {
    $temp = Join-Path $env:RUNNER_TEMP 'wireguard'
    New-Item -ItemType Directory -Path $temp | Out-Null
    $sdk = Join-Path $temp 'wg.zip'
    Invoke-WebRequest 'https://download.wireguard.com/wireguard-nt/wireguard-nt-1.1.zip' -OutFile $sdk
    if ((Get-FileHash $sdk).Hash -ne 'DCEB30A9BC4BE48CCE0F74160FC88A585A2C2627366E8F846FC6658F9038DACE') {
        throw 'Unexpected WireGuard SDK'
    }
    Expand-Archive $sdk -DestinationPath $temp
    $source = (Resolve-Path 'target/release').Path
    Copy-Item "$temp/wireguard-nt/bin/amd64/wireguard.dll" $source
    Copy-Item "$temp/wireguard-nt/LICENSE.txt" "$source/WIREGUARD-LICENSE.txt"
    $digests = @('hopterm-vpn.exe','rosenpass.exe','ROSENPASS-NOTICES.txt','wireguard.dll','WIREGUARD-LICENSE.txt') |
        ForEach-Object { (Get-FileHash "$source/$_").Hash }
    if ($digests[3] -ne 'B1B85E072C45D81358BE29D94C599DC76652F912BE8C0F0A41E2D5D89A6461D3') {
        throw 'Wrong WireGuardNT binary'
    }
    # Use the same Windows PowerShell 5.1 program that runs after UAC approval.
    $body = (Get-Content crates/hopterm-vpn/src/windows/permissions.ps1 -Raw) + "`n" + (Get-Content crates/hopterm/src/vpn/setup-windows.ps1 -Raw)
    $setup = "`$source='$source'`n`$digests=@('$($digests -join "','")')`n$body"
    $setup = "try {`n$setup`n} catch { Write-Host ('::error::Setup line ' + `$_.InvocationInfo.ScriptLineNumber + ' ' + `$_.Exception.Message); exit 1 }"
    foreach ($pass in 1,2) {
        $payload = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($setup))
        & 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' -NoProfile -NonInteractive -EncodedCommand $payload
        if ($LASTEXITCODE) {throw "Windows tool installation failed on pass $pass"}
        $acl = Get-Acl "$root/private"
        if (!$acl.AreAccessRulesProtected) { throw 'Key directory inherited permissions' }
        foreach ($rule in $acl.Access) {
            if ($rule.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value -notin 'S-1-5-32-544','S-1-5-18') {
                throw 'Unexpected permission on secret directory'
            }
        }
        $helper = "$root/hopterm-vpn.exe"
        $info = (& $helper client-identity | ConvertFrom-Json)
        if ($LASTEXITCODE -or $info.wg.Length -ne 44 -or $info.rp.Length -ne 698880) { throw 'Wrong identity format' }
        if ($pass -eq 2 -and ($first.wg -ne $info.wg -or $first.rp -ne $info.rp)) {throw 'Identity lost during upgrade'}
        $first = $info
        if ((& $helper client-status) -ne 'Stopped' -or (& $helper client-stop) -ne 'stopped') {throw 'Wrong initial status'}
    }
    # Force replacement of the last executable to fail and verify rollback.
    $held = [IO.File]::OpenRead($helper)
    try {
        & 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' -NoProfile -NonInteractive -EncodedCommand $payload *> $null
        if (!$LASTEXITCODE) { throw 'Refresh ignored a locked helper' }
    } finally { $held.Dispose() }
    if ((& $helper client-status) -ne 'Stopped' -or !(Test-Path "$root/HopTerm.install")) {throw 'Rollback failed'}
    $id = [guid]::NewGuid().ToString('N')
    & $helper "client-status.$id"
    if ($LASTEXITCODE -or (Get-Content "$root/responses/$id" -Raw).Trim() -ne 'Stopped') {throw 'Protected reply failed'}
    Write-Host '::notice::Windows setup, protected identity and refresh passed'
    Invoke-CheckedTest 'hopterm-wireguard' 'native_driver_pair'
    Invoke-CheckedTest 'hopterm-wfp' 'hosted_session_lifecycle'
    Invoke-CheckedTest 'hopterm-vpn' 'hosted_adapter_routes'
    Invoke-CheckedTest 'hopterm-vpn' 'windows_rose_exchange'
    Invoke-CheckedTest 'hopterm-vpn' 'hosted_protected_pair'
} catch {
    Write-Host "::error::Windows VPN check failed at line $($_.InvocationInfo.ScriptLineNumber) - $($_.Exception.Message)"
    throw
}
