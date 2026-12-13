# PowerShell 7 on the original Windows signing account. Keep the key outside the checkout.
[CmdletBinding(DefaultParameterSetName='Sign')]
param(
    [Parameter(Mandatory)][string]$KeyFile,
    [Parameter(Mandatory, ParameterSetName='Sign')][string]$ReleaseDirectory,
    [Parameter(Mandatory, ParameterSetName='Sign')][ValidatePattern('^[a-f0-9]{64}$')][string]$ManifestSha256,
    [Parameter(Mandatory, ParameterSetName='Init')][switch]$Initialize,
    [string]$Python = 'python'
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'This wrapper requires Windows DPAPI.' }
$keyPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($KeyFile)
$checkout = (Resolve-Path "$PSScriptRoot/..").Path
if ($keyPath.StartsWith("$checkout\", [StringComparison]::OrdinalIgnoreCase)) { throw 'Use a key outside the repository.' }
$scope = [System.Security.Cryptography.DataProtectionScope]::CurrentUser
if ($Initialize) {
    $secret = [System.Security.Cryptography.RandomNumberGenerator]::GetBytes(32)
    $protected = [System.Security.Cryptography.ProtectedData]::Protect($secret, $null, $scope)
    $file = [IO.File]::Open($keyPath, [IO.FileMode]::CreateNew)
    try { $file.Write($protected, 0, $protected.Length) } finally { $file.Dispose() }
}
$secret = [System.Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($keyPath), $null, $scope)
try {
    [string[]]$arguments = if ($Initialize) { '--public' } else { (Resolve-Path -LiteralPath $ReleaseDirectory).Path, $ManifestSha256.ToLowerInvariant() }
    [Convert]::ToBase64String($secret) | & $Python -I "$PSScriptRoot/sign_update.py" @arguments
    if ($LASTEXITCODE) { throw 'Could not generate the public key or sign the release.' }
} finally {
    [Array]::Clear($secret)
}
