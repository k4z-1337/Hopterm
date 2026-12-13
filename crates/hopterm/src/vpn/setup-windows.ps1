# The desktop injects $source and $digests from a verified download.
# Run only this fixed program elevated. No user-writable script is imported.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$env:PSModulePath = 'C:\Windows\System32\WindowsPowerShell\v1.0\Modules'
$root = 'C:\Program Files\HopTerm VPN'
$private = Join-Path $root 'private'
$replies = Join-Path $root 'responses'
$marker = Join-Path $root 'HopTerm.install'
$files = @('hopterm-vpn.exe', 'rosenpass.exe', 'ROSENPASS-NOTICES.txt', 'wireguard.dll', 'WIREGUARD-LICENSE.txt')
if ($digests.Count -ne $files.Count -or $source -notmatch '^[A-Za-z]:\\') { throw 'Invalid installation source' }
if (-not [Environment]::Is64BitProcess -or [Environment]::SystemDirectory -ine 'C:\Windows\System32') {
    throw 'Windows x64 on the system drive is required.'
}

function Confirm-Directory([string]$path) {
    $item = Get-Item -LiteralPath $path -Force
    if (-not $item.PSIsContainer -or $item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'Expected a local directory without links.'
    }
}

function New-ProtectedFolder([string]$path, [bool]$readable) {
    $acl = New-Object System.Security.AccessControl.DirectorySecurity
    $sddl = 'O:BAG:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)'
    if ($readable) { $sddl += '(A;OICI;0x1200a9;;;BU)' }
    $acl.SetSecurityDescriptorSddlForm($sddl)
    [IO.Directory]::CreateDirectory($path, $acl) | Out-Null
    Confirm-HopTermPath $path $true $readable
}

function Protect-Component([string]$path) {
    $acl = New-Object System.Security.AccessControl.FileSecurity
    $acl.SetSecurityDescriptorSddlForm('O:BAG:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;BU)')
    [IO.File]::SetAccessControl($path, $acl)
    Confirm-HopTermPath $path $false $true
}

Confirm-Directory 'C:\Program Files'
if (Test-Path -LiteralPath $root) {
    Confirm-HopTermPath $root $true $true
    Confirm-HopTermPath $private $true $false
    Confirm-HopTermPath $replies $true $true
    if (Test-Path -LiteralPath $marker) {
        Confirm-HopTermPath $marker $false $true
        if ([IO.File]::ReadAllText($marker) -cne 'HopTerm VPN 1') { throw 'Unrecognized VPN folder.' }
    }
} else {
    New-ProtectedFolder $root $true
    New-ProtectedFolder $private $false
    New-ProtectedFolder $replies $true
}

$control = [IO.File]::Open((Join-Path $private 'control.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
$stage = Join-Path $private ([guid]::NewGuid().ToString('N'))
$saved = @()
$keep = $false
try {
    if (Test-Path -LiteralPath (Join-Path $private 'session')) { throw 'Disconnect before updating the VPN tools.' }
    New-ProtectedFolder $stage $false
    for ($i=0; $i -lt $files.Count; ++$i) {
        $name = $files[$i]
        $src = Join-Path $source $name
        $dst = Join-Path $stage $name
        $info = Get-Item -LiteralPath $src
        if ($info.PSIsContainer -or $info.Length -gt 32MB -or $info.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Invalid VPN component.'
        }
        # Copy the unnamed data stream only, then hash the protected copy.
        [IO.File]::WriteAllBytes($dst, [IO.File]::ReadAllBytes($src))
        if ((Get-FileHash -LiteralPath $dst -Algorithm SHA256).Hash -ne $digests[$i]) { throw 'VPN component changed.' }
    }
    $sig = Get-AuthenticodeSignature -LiteralPath (Join-Path $stage 'wireguard.dll')
    if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch '^CN=WireGuard LLC,') {
        throw 'WireGuard signature could not be verified.'
    }
    # Invalidate the completion marker before replacing any file.
    # On a crash a later setup can repair this protected directory.
    if ([IO.File]::Exists($marker)) {
        [IO.File]::Move($marker, (Join-Path $stage 'previous'))
    }
    try {
        foreach ($name in $files[4..0]) {
            $out = Join-Path $root $name
            $inputFile = Join-Path $stage $name
            if (Test-Path -LiteralPath $out) {
                Confirm-HopTermPath $out $false $true
                [IO.File]::Replace($inputFile, $out, (Join-Path $stage ($name + '.old')))
            } else {
                [IO.File]::Copy($inputFile, $out, $false)
            }
            $saved += $name
            Protect-Component $out
        }
        [IO.File]::WriteAllText($marker, 'HopTerm VPN 1')
        Protect-Component $marker
    } catch {
        $keep = $true
        [IO.File]::Delete($marker)
        foreach ($name in $saved) {
            $backup = Join-Path $stage ($name + '.old')
            $out = Join-Path $root $name
            [IO.File]::Delete($out)
            if ([IO.File]::Exists($backup)) {
                [IO.File]::Move($backup, $out)
                Protect-Component $out
            }
        }
        if ([IO.File]::Exists((Join-Path $stage 'previous'))) { [IO.File]::Move((Join-Path $stage 'previous'), $marker) }
        $keep = $false
        throw
    }
} finally {
    try {
        if (!$keep -and [IO.Directory]::Exists($stage)) {
            foreach ($name in $files) {
                [IO.File]::Delete((Join-Path $stage $name))
                [IO.File]::Delete((Join-Path $stage ($name + '.old')))
            }
            [IO.File]::Delete((Join-Path $stage 'previous'))
            [IO.Directory]::Delete($stage, $false)
        }
    } finally { $control.Dispose() }
}
