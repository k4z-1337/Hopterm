#!/bin/sh
# Read-only preflight and helper selection use identical trust checks. Never
# resolve a program through /usr/local for a managed installation.
exec </dev/null 2>/dev/null
PATH=/usr/sbin:/usr/bin
LC_ALL=C
export PATH LC_ALL

reject() {
    printf 'error %s\n' "$1"
    exit 0
}

present() {
    if path=$(command -v "$1") && [ -f "$path" ] && [ -x "$path" ]; then
        printf 1
    else
        printf 0
    fi
}

exists() { [ -e "$1" ] || [ -L "$1" ]; }
trusted_dir() {
    [ -d "$1" ] && [ ! -L "$1" ] && [ "$(stat -c '%u' "$1")" = 0 ] || return 1
    mode=$(stat -c '%a' "$1") || return 1
    [ "$((0$mode & 022))" = 0 ]
}
file() {
    [ -f "$1" ] && [ ! -L "$1" ] || reject "${2}_TYPE"
    [ "$(stat -c '%u:%a' "$1")" = "0:$3" ] || reject "${2}_PERMS"
}
root=/usr/lib/hopterm/gateway
helper=$root/hopterm-vpn
rose=$root/rosenpass
stamp=$root/helper.sha256
# The helper inside the gateway package that Set up gateway installs. Also
# accepted with a stale stamp, so an interrupted update can be repaired.
current=002eeae1b25e1488febead712340bd2d849b69914702756a2beba94cff3c5c3e
installed=0
rp=0
location=missing
trusted_dir /usr || reject USR
trusted_dir /usr/bin || reject BIN
trusted_dir /usr/sbin || reject SBIN
trusted_dir /usr/lib || reject LIB
if exists /usr/lib/hopterm; then trusted_dir /usr/lib/hopterm || reject HOPDIR; fi
if exists "$root"; then
    trusted_dir "$root" || reject GATEDIR
    if exists "$helper"; then
        file "$helper" HELPER 755
        exists "$stamp" || reject HELPER_HASH
        file "$stamp" STAMP 644
        [ "$(stat -c '%s' "$stamp")" = 65 ] || reject STAMP_HASH
        digest=$(cat "$stamp")
        actual=$(sha256sum "$helper")
        [ "$actual" = "$digest  $helper" ] || [ "$actual" = "$current  $helper" ] ||
            reject HELPER_HASH
        installed=1
        location=private
    fi
    # Status and stop must still be available if the key service fails.
    if [ "$0" != hopterm-route ] && exists "$rose"; then
        file "$rose" ROSE 755
        rose_hash=76eab37359084d11c4abd4f3ed9d0e1994db5b6b3bdf7b4744f082ec410a103b
        [ "$(sha256sum "$rose")" = "$rose_hash  $rose" ] || reject ROSE_HASH
        rp=1
    fi
elif [ -x /usr/bin/hopterm-vpn ] && [ ! -L /usr/bin/hopterm-vpn ]; then
    # Retain working manual installs. Never execute an older helper that
    # might resolve commands from an untrusted local PATH component.
    safe=1
    for dir in /usr/local /usr/local/bin /usr/local/sbin; do
        if exists "$dir" && ! trusted_dir "$dir"; then safe=0; fi
    done
    if [ "$safe" = 1 ] && [ "$(stat -c '%u:%a' /usr/bin/hopterm-vpn)" = 0:755 ]; then
        helper=/usr/bin/hopterm-vpn
        installed=1
        location=legacy
        rp=$(PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin present rosenpass)
    fi
fi
if [ "$0" = hopterm-route ]; then
    printf '%s\n' "$location"
    exit 0
fi

# Do not source os-release or relay arbitrary host strings to the desktop.
[ "$(uname -m)" = x86_64 ] && [ "$(dpkg --print-architecture)" = amd64 ] &&
    [ -r /etc/os-release ] || reject platform
os=
version=
while IFS='=' read -r name value; do
    case "$value" in
        \"*\") value=${value#\"}; value=${value%\"} ;;
        \'*\') value=${value#\'}; value=${value%\'} ;;
    esac
    case "$name" in
        ID) os=$value ;;
        VERSION_ID) version=$value ;;
    esac
done </etc/os-release
case "$os-$version" in
    ubuntu-[0-9][0-9].[0-9][0-9]) [ "${version%.*}${version#*.}" -ge 2404 ] || reject platform ;;
    debian-[0-9][0-9]) [ "$version" -ge 13 ] || reject platform ;;
    *) reject platform ;;
esac
[ -d /run/systemd/system ] && [ "$(present systemd-run)$(present systemctl)" = 11 ] || reject systemd
for tool in apt-get dpkg-deb flock timeout sha256sum stat /bin/bash; do
    [ "$(present "$tool")" = 1 ] || reject platform
done
[ -x /usr/bin/sudo ] || reject sudo
if [ -e /sys/class/net/ht-vpn0 ] || [ -e /run/hopterm-vpn/session ]; then
    reject active
fi
# Report which UDP ports from 51820 to 51899 other programs already hold,
# such as an existing wg-quick interface, as numbers only. HopTerm then picks
# a free WireGuard/Rosenpass pair and never touches the other listeners.
# Kernel WireGuard sockets have no owning process, so only the bound local
# port is read. Without ss the result is unknown and reported as free.
busy=
if [ "$(present ss)" = 1 ] && sockets=$(ss -Hlun); then
    while read -r _ _ _ local _; do
        port=${local##*:}
        case "$port" in 518[2-9][0-9]) ;; *) continue ;; esac
        case ",$busy," in *",$port,"*) ;; *) busy=${busy:+$busy,}$port ;; esac
    done <<EOF
$sockets
EOF
fi
# Helpers up to 1.6.5 always listen on 51820/51821 and refuse other ports.
# Only ask the checksum-verified private helper, without privileges.
caps=0
if [ "$location" = private ] &&
    [ "$(timeout 10 "$helper" capabilities)" = "hopterm-vpn ports" ]; then
    caps=1
fi
# Set up gateway would replace an older private helper with the current one.
update=0
if [ "$location" = private ] && [ "$actual" != "$current  $helper" ]; then
    update=1
fi
forwarding=$(cat /proc/sys/net/ipv4/ip_forward) || reject forwarding
case "$forwarding" in 0|1) ;; *) reject forwarding ;; esac

# Ignore cached sudo tickets. Probe install and operation permissions separately
# since a configured account may only have the four gateway commands.
admin=0
if /usr/bin/sudo -n -k -- /bin/bash -c true >/dev/null; then admin=1; fi
status=0
if [ "$installed" = 1 ]; then
    # A manually built helper may have a different hash. Do not invoke it
    # automatically for the status probe unless it is the known release.
    old=d8c7a33d95d0dc5e15ce541de6ef7885c2fb7ec1066f49684afb5eac6193b1b1
    if { [ "$location" = private ] || [ "$(sha256sum "$helper")" = "$old  $helper" ]; } &&
        reply=$(/usr/bin/sudo -n -k -- "$helper" gateway-status); then
        [ "$reply" = Stopped ] || reject active
        status=1
    fi
fi
printf 'ready %s-%s %s %s %s %s %s %s %s %s %s %s %s\n' "$os" "$version" "$installed" \
    "$(present wg)" "$rp" "$(present nft)" "$(present ip)" \
    "$forwarding" "$admin" "$status" "${busy:--}" "$caps" "$update"
