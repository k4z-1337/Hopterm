#!/bin/sh
# Fixed preflight over the verified SSH channel. No terminal or password input.
exec </dev/null 2>/dev/null
PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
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
forwarding=$(cat /proc/sys/net/ipv4/ip_forward) || reject forwarding
case "$forwarding" in 0|1) ;; *) reject forwarding ;; esac

# Ignore cached sudo tickets. Probe install and operation permissions separately
# since a configured account may only have the four gateway commands.
admin=0
if /usr/bin/sudo -n -k -- /bin/bash -c true >/dev/null; then admin=1; fi
helper=/usr/bin/hopterm-vpn
installed=$(present "$helper")
status=0
# Never run an unrecognized executable as root just to populate a dialog.
digest=d8c7a33d95d0dc5e15ce541de6ef7885c2fb7ec1066f49684afb5eac6193b1b1
if [ "$installed" = 1 ] && [ ! -L "$helper" ] &&
    [ "$(stat -c '%u:%a' "$helper")" = 0:755 ] &&
    [ "$(sha256sum "$helper")" = "$digest  $helper" ] &&
    reply=$(/usr/bin/sudo -n -k -- "$helper" gateway-status); then
    [ "$reply" = Stopped ] || reject active
    status=1
fi
printf 'ready %s-%s %s %s %s %s %s %s %s %s\n' "$os" "$version" "$installed" \
    "$(present wg)" "$(present rosenpass)" "$(present nft)" "$(present ip)" \
    "$forwarding" "$admin" "$status"
