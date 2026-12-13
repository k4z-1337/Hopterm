# Embedded in the helper. The only input is a validated, non-secret JSON
# record on stdin. Return one bounded ASCII response or a fixed failure code.
$ErrorActionPreference = 'Stop'
$WarningPreference = 'SilentlyContinue'
$ProgressPreference = 'SilentlyContinue'
$env:PSModulePath = 'C:\Windows\System32\WindowsPowerShell\v1.0\Modules'
$phase = 20

function Find-EndpointRoute {
    $found = @(Find-NetRoute -RemoteIPAddress $request.endpoint | Where-Object { $_.CimClass.CimClassName -eq 'MSFT_NetRoute' })
    if ($found.Count -ne 1) { throw 'route' }
    return $found[0]
}

function Find-Adapter([UInt64]$luid) {
    $matchesById = @(Get-NetAdapter -IncludeHidden | Where-Object { $_.NetLuid -eq $luid })
    if ($matchesById.Count -gt 1) { throw 'ambiguous adapter' }
    if ($matchesById.Count -eq 1) { return $matchesById[0] }
}

function Find-Tunnel {
    $device = Find-Adapter $request.tunnel
    if ($null -eq $device) { return }
    # WireGuardNT derives the friendly name from the caller's tunnel type.
    # Windows may expose either that name or the driver description.
    if ($device.Name -cnotmatch '^HopTerm-[0-9a-f]{12}$' -or
        ($device.InterfaceDescription -notmatch '^(HopTerm|WireGuard) Tunnel( #\d+)?$' -and
         $device.DriverFileName -ne 'wireguard.sys')) { throw 'wrong adapter' }
    return $device
}

function Get-ActiveRoutes {
    Get-NetRoute -PolicyStore ActiveStore -AddressFamily IPv4
}

function Test-OwnedRoute($entry, $prefix, $index, $hop) {
    return ($entry.DestinationPrefix -eq $prefix -and $entry.InterfaceIndex -eq $index -and
        $entry.NextHop -eq $hop -and $entry.RouteMetric -eq $uplink.metric -and
        $entry.Protocol -eq 'NetMgmt' -and $entry.Publish -eq 'No' -and $entry.Store -eq 'ActiveStore')
}

function Test-Uplink([bool]$active) {
    $nic = Find-Adapter $uplink.luid
    if ($null -eq $nic -or $nic.InterfaceIndex -ne $uplink.index -or $nic.Status -ne 'Up') { return $false }
    $route = Find-EndpointRoute
    if ($active -and $request.pin) {
        return (Test-OwnedRoute $route $hostPrefix $uplink.index $uplink.gateway)
    }
    return ($route.DestinationPrefix -eq $uplink.prefix -and $route.InterfaceIndex -eq $uplink.index -and $route.NextHop -eq $uplink.gateway)
}

function Test-Forwarding {
    $routers = @(Get-NetIPInterface -PolicyStore ActiveStore | Where-Object { $_.Forwarding -eq 'Enabled' })
    return ($routers.Count -ne 0)
}

function Test-Conflict {
    $prefixes = @($request.routes) + @('10.203.74.0/30')
    if ($request.pin) { $prefixes += $hostPrefix }
    $existing = @(Get-ActiveRoutes | Where-Object { $_.DestinationPrefix -in $prefixes })
    $assigned = @(Get-NetIPAddress -PolicyStore ActiveStore -AddressFamily IPv4 | Where-Object { $_.IPAddress -match '^10\.203\.74\.[0-3]$' })
    return ($existing.Count -ne 0 -or $assigned.Count -ne 0)
}

function Add-OwnedRoute($prefix, $index, $hop) {
    New-NetRoute -PolicyStore ActiveStore -AddressFamily IPv4 -DestinationPrefix $prefix -InterfaceIndex $index -NextHop $hop -Protocol NetMgmt -RouteMetric $uplink.metric -Publish No -Confirm:$false | Out-Null
}

function Remove-OwnedRoute($prefix, $index, $hop) {
    if ($null -eq $index -or $index -le 0) { throw 'adapter' }
    $owned = @($snapshot | Where-Object { Test-OwnedRoute $_ $prefix $index $hop })
    if ($owned.Count -eq 0) { return }
    if ($owned.Count -ne 1) { throw 'ambiguous route' }
    Remove-NetRoute -PolicyStore ActiveStore -AddressFamily IPv4 -DestinationPrefix $prefix -InterfaceIndex $index -NextHop $hop -Protocol NetMgmt -RouteMetric $uplink.metric -Publish No -Confirm:$false
}

function Get-LocalAddress($index) {
    Get-NetIPAddress -PolicyStore ActiveStore -AddressFamily IPv4 | Where-Object {
        $_.IPAddress -eq '10.203.74.2' -and $_.PrefixLength -eq 30 -and $_.InterfaceIndex -eq $index -and $_.PrefixOrigin -eq 'Manual'
    }
}

function Test-Dns($index) {
    $addresses = (Get-DnsClientServerAddress -InterfaceIndex $index -AddressFamily IPv4).ServerAddresses
    return ($addresses.Count -eq 1 -and $addresses[0] -eq $request.dns)
}

function Test-Configuration {
    $script:phase = 25
    $device = Find-Tunnel
    if ($null -eq $device -or $device.Status -ne 'Up') { return $false }
    $index = $device.InterfaceIndex
    $script:phase = 26
    $info = Get-NetIPInterface -InterfaceIndex $index -AddressFamily IPv4 -PolicyStore ActiveStore
    if ($info.NlMtu -ne 1380 -or $info.Forwarding -ne 'Disabled' -or $info.InterfaceMetric -ne 1) { return $false }
    if ((Get-LocalAddress $index).AddressState -ne 'Preferred') { return $false }
    $script:phase = 24
    if (-not (Test-Uplink $true)) { return $false }
    $script:phase = 27
    $routes = @(Get-ActiveRoutes)
    foreach ($prefix in $request.routes) {
        $found = @($routes | Where-Object { $_.DestinationPrefix -eq $prefix })
        if ($found.Count -ne 1 -or -not (Test-OwnedRoute $found[0] $prefix $index '0.0.0.0')) { return $false }
    }
    if ($request.dns) {
        $script:phase = 28
        if (-not (Test-Dns $index)) { return $false }
        $resolver = @(Find-NetRoute -RemoteIPAddress $request.dns | Where-Object { $_.CimClass.CimClassName -eq 'MSFT_NetRoute' })
        if ($resolver.Count -ne 1 -or $resolver[0].InterfaceIndex -ne $index) { return $false }
    }
    return $true
}

function Remove-Network {
    # A driver crash can remove the tunnel before we arrive. Never rely on
    # the tunnel to find the physical route, or reuse an interface index.
    $snapshot = @(Get-ActiveRoutes)
    if ($request.pin) {
        $nic = Find-Adapter $uplink.luid
        if ($null -ne $nic -and $nic.InterfaceIndex -eq $uplink.index) {
            Remove-OwnedRoute $hostPrefix $uplink.index $uplink.gateway
            $left = @(Get-ActiveRoutes | Where-Object { Test-OwnedRoute $_ $hostPrefix $uplink.index $uplink.gateway })
            if ($left.Count -ne 0) { throw 'host route' }
        }
    }
    $device = Find-Tunnel
    if ($null -eq $device) { return }
    $index = $device.InterfaceIndex
    if ($request.dns -and (Test-Dns $index)) {
        Set-DnsClientServerAddress -InterfaceIndex $index -ResetServerAddresses -Confirm:$false
    }
    foreach ($prefix in $request.routes) { Remove-OwnedRoute $prefix $index '0.0.0.0' }
    if (Get-LocalAddress $index) {
        Remove-NetIPAddress -PolicyStore ActiveStore -InterfaceIndex $index -AddressFamily IPv4 -IPAddress '10.203.74.2' -PrefixLength 30 -PrefixOrigin Manual -Confirm:$false
    }
}

try {
    $request = ConvertFrom-Json -InputObject ([Console]::In.ReadToEnd())
    $uplink = $request.uplink
    $hostPrefix = $request.endpoint + '/32'
    if ($request.action -eq 'stop') {
        $phase = 29
        Remove-Network
        'ok'
        exit 0
    }
    $phase = 22
    if (Test-Forwarding) { throw 'forwarding' }
    if ($request.action -eq 'preflight') {
        $phase = 21
        $path = Find-EndpointRoute
        $adapters = @(Get-NetAdapter -IncludeHidden -InterfaceIndex $path.InterfaceIndex)
        if ($adapters.Count -ne 1 -or $adapters[0].Status -ne 'Up' -or $adapters[0].InterfaceType -notin 6,71) { throw 'uplink' }
        $phase = 23
        if (Test-Conflict) { throw 'conflict' }
        # Randomized metric is a route ownership marker. Never replace an
        # existing route with the same prefix or modify any persistent route.
        [pscustomobject]@{
            index = $path.InterfaceIndex
            luid = $adapters[0].NetLuid
            prefix = $path.DestinationPrefix
            gateway = $path.NextHop
            metric = Get-Random -Minimum 1024 -Maximum 8192
        } | ConvertTo-Json -Compress
        exit 0
    }
    if ($request.action -eq 'activate') {
        $phase = 24
        if (-not (Test-Uplink $false)) { throw 'uplink' }
        $phase = 23
        if (Test-Conflict) { throw 'conflict' }
        $phase = 25
        for ($retry = 0; $retry -lt 20; $retry++) {
            $device = Find-Tunnel
            if ($null -ne $device -and $device.Status -eq 'Up') { break }
            Start-Sleep -Milliseconds 150
        }
        if ($null -eq $device -or $device.Status -ne 'Up') { throw 'tunnel' }
        $index = $device.InterfaceIndex
        $phase = 26
        Set-NetIPInterface -PolicyStore ActiveStore -InterfaceIndex $index -AddressFamily IPv4 -NlMtuBytes 1380 -Dhcp Disabled -Forwarding Disabled -DadTransmits 0 -AutomaticMetric Disabled -InterfaceMetric 1 -Confirm:$false
        New-NetIPAddress -PolicyStore ActiveStore -AddressFamily IPv4 -InterfaceIndex $index -IPAddress '10.203.74.2' -PrefixLength 30 -Confirm:$false | Out-Null
        # Windows can acknowledge an address before it is ready for routing.
        for ($retry = 0; $retry -lt 20; $retry++) {
            $address = Get-LocalAddress $index
            if ($address.AddressState -eq 'Preferred') { break }
            Start-Sleep -Milliseconds 150
        }
        if ($address.AddressState -ne 'Preferred') { throw 'address' }
        $phase = 27
        if ($request.pin) { Add-OwnedRoute $hostPrefix $uplink.index $uplink.gateway }
        foreach ($prefix in $request.routes) { Add-OwnedRoute $prefix $index '0.0.0.0' }
        if ($request.dns) {
            $phase = 28
            Set-DnsClientServerAddress -InterfaceIndex $index -ServerAddresses @($request.dns) -Confirm:$false
        }
    } elseif ($request.action -ne 'healthy') {
        throw 'operation'
    }
    if (Test-Configuration) { 'ok' }
    elseif ($request.action -eq 'healthy') { 'incomplete' }
    else { exit $phase }
} catch {
    exit $phase
}
