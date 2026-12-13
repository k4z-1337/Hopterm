# Used before elevation by the desktop and by the installer and helper.
$ErrorActionPreference = 'Stop'
$env:PSModulePath = 'C:\Windows\System32\WindowsPowerShell\v1.0\Modules'
function Confirm-HopTermPath([string]$path, [bool]$folder, [bool]$public) {
    $entry = Get-Item -LiteralPath $path -Force
    if ($entry.PSIsContainer -ne $folder -or $entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unsafe VPN path' }
    $acl = Get-Acl -LiteralPath $path
    $sid = [Security.Principal.SecurityIdentifier]
    $admins = 'S-1-5-32-544','S-1-5-18'
    if ($acl.GetOwner($sid).Value -notin $admins -or ($folder -and !$acl.AreAccessRulesProtected)) { throw 'Unsafe VPN owner' }
    $seen = @{}
    foreach ($rule in $acl.GetAccessRules($true, $true, $sid)) {
        $id = $rule.IdentityReference.Value
        if ($rule.AccessControlType -ne 'Allow' -or $rule.PropagationFlags -ne 'None') { throw 'Unexpected ACL' }
        if ($id -in $admins -and [int]$rule.FileSystemRights -eq 0x1f01ff) { $seen[$id]=$true }
        elseif ($public -and $id -eq 'S-1-5-32-545' -and [int]$rule.FileSystemRights -eq 0x1200a9) { $seen[$id]=$true }
        else { throw 'Untrusted permissions on VPN files' }
    }
    if ($seen.Count -ne (2 + [int]$public)) { throw 'Incomplete VPN permissions' }
}
