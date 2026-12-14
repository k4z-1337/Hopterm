#!/bin/bash
# Fixed gateway preparation program, run with sudo before each Connect. It is
# idempotent and only changes HopTerm's own settings:
#   - IPv4 forwarding (until reboot, as Set up gateway always did),
#   - two ufw rules commented 'HopTerm VPN', only while ufw is active,
#   - two marked lines in /etc/apparmor.d/local/wg for gateway helpers up to
#     1.6.8, which let wg read the private key file.
# Default policies, other rules and other firewalls are never changed. Other
# blockers are only reported. One fixed reply line, never command output.
exec 3>&1 </dev/null >/dev/null 2>&1
set -uo pipefail
shopt -s lastpipe
export PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C HOME=/root
unset CDPATH
cd /
umask 022
reply='error PREPARE'
scratch=
finish() {
    if [[ -n $scratch ]]; then rm -f -- "$scratch"; fi
    printf '%s\n' "$reply" >&3
    exit 0
}
trap finish EXIT
fail() { reply="error $1"; exit 0; }
[[ $EUID == 0 ]] || fail ADMIN

tag='HopTerm VPN'
device=ht-vpn0
client=10.203.74.2
profile=/etc/apparmor.d/wg
aa_dir=/etc/apparmor.d/local
aa_file=$aa_dir/wg
aa_note='# HopTerm VPN: wg reads the HopTerm gateway key. Remove in HopTerm: VPN > Advanced.'
aa_rule='/etc/hopterm-vpn/keys/wg.key r,'

case "${1-}" in
    apply)
        [[ $# == 3 && $2 =~ ^[1-9][0-9]{3,4}$ && $3 =~ ^[1-9][0-9]{3,4}$ ]] || fail ARGS
        wg=$2
        rp=$3
        (( wg >= 1024 && wg <= 65534 && rp == wg + 1 )) || fail ARGS
        ;;
    remove) [[ $# == 1 ]] || fail ARGS ;;
    *) fail ARGS ;;
esac

# Root-owned, not a link, and not writable by group or others.
owned() {
    local info
    [[ ! -L $1 ]] && info=$(stat -c '%u:%a' -- "$1") || return 1
    [[ $info =~ ^0:([0-7]{3,4})$ ]] && (( (8#${BASH_REMATCH[1]} & 022) == 0 ))
}
tool() {
    local path
    path=$(type -P "$1") && owned "$path" && printf '%s' "$path"
}
exec 8>>/run/hopterm-gateway-install.lock
flock -w 30 8 || fail BUSY

ufw=$(tool ufw) || ufw=
ufw_active=0
if [[ -n $ufw ]]; then
    status=$(timeout 30 "$ufw" status) || fail UFW
    [[ ${status%%$'\n'*} == 'Status: active' ]] && ufw_active=1
fi
parser=$(tool apparmor_parser) || parser=
apparmor=0
if [[ -e $profile && -n $parser && $(cat /sys/module/apparmor/parameters/enabled) == Y ]]; then
    apparmor=1
fi

# Reload the wg profile, or put the previous local file back.
reload() {
    timeout 60 "$parser" -r -- "$profile"
}
# Write a new local/wg through a root-owned temporary file in the same place.
rewrite() {
    scratch=$(mktemp "$aa_dir/.hopterm.XXXXXXXXXX") || return 1
    cat > "$scratch" && chmod 0644 -- "$scratch" && mv -fT -- "$scratch" "$aa_file" || return 1
    scratch=
}
ours() { grep -qxF -- "$aa_rule" "$aa_file"; }

if [[ $1 == remove ]]; then
    removed=0
    if [[ $ufw_active == 1 ]]; then
        # Delete the highest numbers first so the others keep their numbers.
        numbers=()
        while IFS= read -r line; do
            if [[ $line =~ ^\[\ *([0-9]+)\]\ .*\#\ HopTerm\ VPN[[:space:]]*$ ]]; then
                numbers=("${BASH_REMATCH[1]}" "${numbers[@]}")
            fi
        done < <(timeout 30 "$ufw" status numbered)
        for n in "${numbers[@]}"; do
            timeout 30 "$ufw" --force delete "$n" || fail UFW
            removed=$((removed + 1))
        done
    fi
    aa=none
    if [[ -f $aa_file ]] && owned "$aa_file" && ours; then
        grep -vxF -e "$aa_note" -e "$aa_rule" -- "$aa_file" | rewrite || fail APPARMOR
        aa=removed
        if [[ $apparmor == 1 ]]; then reload || fail APPARMOR; fi
    fi
    reply="removed ufw=$removed apparmor=$aa"
    exit 0
fi

# ufw: the two rules a gateway needs, added once. ufw itself skips a rule
# that already exists, so a repeated Connect changes nothing.
ufw_state=absent
if [[ -n $ufw ]]; then
    ufw_state=inactive
    if [[ $ufw_active == 1 ]]; then
        ufw_state=present
        out=$(timeout 30 "$ufw" allow "$wg:$rp/udp" comment "$tag") || fail UFW
        if [[ $out == *'Rule added'* ]]; then ufw_state=added; fi
        out=$(timeout 30 "$ufw" route allow in on "$device" from "$client" comment "$tag") || fail UFW
        if [[ $out == *'Rule added'* ]]; then ufw_state=added; fi
    fi
fi

# AppArmor: only when a wg profile is loaded and reads <local/wg>.
aa=none
if [[ $apparmor == 1 ]]; then
    if ! grep -Eq '^[[:space:]]*#?include[[:space:]]+(if[[:space:]]+exists[[:space:]]+)?<local/wg>' -- "$profile"; then
        aa=noinclude
    elif [[ -f $aa_file ]] && ours; then
        aa=present
    else
        if [[ ! -e $aa_dir ]]; then mkdir -m 0755 -- "$aa_dir" || fail APPARMOR; fi
        [[ -d $aa_dir ]] && owned "$aa_dir" || fail APPARMOR
        before=
        if [[ -e $aa_file ]]; then
            [[ -f $aa_file ]] && owned "$aa_file" || fail APPARMOR
            before=$(cat -- "$aa_file") || fail APPARMOR
        fi
        { if [[ -n $before ]]; then printf '%s\n' "$before"; fi
          printf '%s\n%s\n' "$aa_note" "$aa_rule"; } | rewrite || fail APPARMOR
        if reload; then
            aa=added
        else
            # Leave the profile as it was.
            if [[ -n $before ]]; then printf '%s\n' "$before" | rewrite; else rm -f -- "$aa_file"; fi
            reload
            aa=failed
        fi
    fi
fi

# Report other firewalls that drop forwarded traffic. Never change them.
other=none
if [[ $ufw_active == 0 ]]; then
    if systemctl is-active --quiet firewalld; then
        other=firewalld
    elif iptables=$(tool iptables) && policy=$(timeout 10 "$iptables" -S FORWARD) &&
        [[ ${policy%%$'\n'*} == '-P FORWARD DROP' ]]; then
        other=forward-drop
    elif nft=$(tool nft) && rules=$(timeout 10 "$nft" list ruleset) &&
        grep -Eq 'hook forward .*policy drop;' <<<"$rules"; then
        other=forward-drop
    fi
fi

flag=/proc/sys/net/ipv4/ip_forward
forwarding=on
if [[ $(<"$flag") != 1 ]]; then
    printf '1\n' > "$flag" || fail FORWARD
    forwarding=enabled
fi
[[ $(<"$flag") == 1 ]] || fail FORWARD
reply="prepared ufw=$ufw_state apparmor=$aa other=$other forwarding=$forwarding"
