#!/bin/bash
# Fixed SSH setup program. Only the reviewed forwarding choice is an argument.
# Never send package logs, repository URLs or command output back to the UI.
exec 3>&1 </dev/null >/dev/null 2>&1
set -euo pipefail
export PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C HOME=/root
unset CDPATH TAR_OPTIONS
cd /
umask 077
reply='error INSTALL'
scratch=
candidate=
cleanup() {
    set +e
    if [[ -n $candidate ]]; then rm -f -- "$candidate"; fi
    if [[ -n $scratch ]]; then rm -rf -- "$scratch"; fi
    printf '%s\n' "$reply" >&3
    exit 0
}
trap cleanup EXIT
fail() { reply="error $1"; exit 0; }
[[ $EUID == 0 ]] || fail ADMIN
[[ $# == 1 && ($1 == keep || $1 == forward) ]] || fail INSTALL

[[ $(uname -m) == x86_64 && $(dpkg --print-architecture) == amd64 &&
   -d /run/systemd/system && -r /etc/os-release ]] || fail PLATFORM
os=$(sed -nE 's/^ID="?([a-z]+)"?$/\1/p' /etc/os-release)
version=$(sed -nE 's/^VERSION_ID="?([0-9.]+)"?$/\1/p' /etc/os-release)
# The pinned gateway binary needs glibc 2.39.
case "$os" in
    ubuntu)
        [[ $version =~ ^[0-9]{2}\.[0-9]{2}$ ]] || fail PLATFORM
        dpkg --compare-versions "$version" ge 24.04 || fail PLATFORM ;;
    debian)
        [[ $version =~ ^[0-9]{2}$ ]] || fail PLATFORM
        dpkg --compare-versions "$version" ge 13 || fail PLATFORM ;;
    *) fail PLATFORM ;;
esac
for cmd in apt-get dpkg-deb systemctl systemd-run flock timeout sha256sum; do
    command -v "$cmd" || fail PLATFORM
done

helper=/usr/bin/hopterm-vpn
rose=/usr/local/bin/rosenpass
helper_hash=d8c7a33d95d0dc5e15ce541de6ef7885c2fb7ec1066f49684afb5eac6193b1b1
rose_hash=76eab37359084d11c4abd4f3ed9d0e1994db5b6b3bdf7b4744f082ec410a103b
tool_path=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
trusted() {
    local info
    info=$(stat -Lc '%u:%a' -- "$1") &&
        [[ $info =~ ^0:([0-7]{3,4})$ ]] && (( (8#${BASH_REMATCH[1]} & 022) == 0 ))
}
digest() {
    local hash
    hash=$(sha256sum -- "$1") && [[ ${hash%% *} == "$2" ]]
}
existing() {
    [[ -f $1 && -x $1 && ! -L $1 && ! -u $1 && ! -g $1 ]] &&
        trusted "$1" && digest "$1" "$2" || fail CONFLICT
}
inactive() {
    [[ ! -e /run/hopterm-vpn/session && ! -e /sys/class/net/ht-vpn0 ]] || fail ACTIVE
}
exec 8>>/run/hopterm-gateway-install.lock
flock -n 8 || fail BUSY
inactive
for dir in /usr /usr/bin /usr/sbin /usr/local /usr/local/bin /usr/local/sbin; do
    if [[ -e $dir || -L $dir ]]; then
        [[ -d $dir && ! -L $dir ]] && trusted "$dir" || fail CONFLICT
    fi
done
if [[ -e $helper || -L $helper ]]; then existing "$helper" "$helper_hash"; fi
# Match the helper's search order, including broken links and non-executable files.
for dir in /usr/local/sbin /usr/local/bin /usr/sbin /usr/bin /sbin /bin; do
    if [[ -e $dir/rosenpass || -L $dir/rosenpass ]]; then
        rose=$dir/rosenpass
        existing "$rose" "$rose_hash"
        break
    fi
done

packages=()
command -v wg || packages+=(wireguard-tools)
command -v ip || packages+=(iproute2)
command -v nft || packages+=(nftables)
if [[ ! -e $helper || ! -e $rose ]]; then
    command -v curl || packages+=(curl)
    [[ -s /etc/ssl/certs/ca-certificates.crt ]] || packages+=(ca-certificates)
fi
if (( ${#packages[@]} )); then
    umask 022
    export DEBIAN_FRONTEND=noninteractive NEEDRESTART_MODE=l
    apt=(apt-get -o Acquire::Retries=1 -o Acquire::http::Timeout=20 -o Acquire::https::Timeout=20
         -o DPkg::Lock::Timeout=30)
    timeout 90 "${apt[@]}" update || fail PACKAGES
    # Bound network and lock waits, but never forcibly terminate dpkg mid-install.
    "${apt[@]}" install -y --no-install-recommends --no-remove --no-upgrade "${packages[@]}" || fail PACKAGES
    umask 077
fi
for cmd in wg ip nft systemctl systemd-run; do
    path=$(PATH=$tool_path type -P "$cmd") || fail PACKAGES
    trusted "$path" || fail CONFLICT
done

download() {
    curl --disable --proto '=https' --proto-redir '=https' --fail --location --max-redirs 5 \
        --connect-timeout 15 --max-time 90 --max-filesize "$3" --output "$1" "$2" || fail DOWNLOAD
    digest "$1" "$4" || fail HASH
}
scratch=$(mktemp -d /var/tmp/hopterm-install.XXXXXXXXXX)
if [[ ! -e $helper ]]; then
    download "$scratch/hopterm.deb" \
        https://github.com/mclol0/Hopterm/releases/download/v1.6.0/hopterm-v1.6.0-x86_64-unknown-linux-gnu.deb \
        25165824 2e77ab5074307ab01a50414bc3a247ce98e5792aa4c512f582c93c2c8d5bbf51
    dpkg-deb --fsys-tarfile "$scratch/hopterm.deb" |
        tar -xOf - ./usr/bin/hopterm-vpn > "$scratch/helper" || fail VERIFY
    digest "$scratch/helper" "$helper_hash" || fail HASH
fi
if [[ ! -e $rose ]]; then
    download "$scratch/rose.tar" \
        https://github.com/rosenpass/rosenpass/releases/download/v0.2.3/rosenpass-x86_64-linux-0.2.3.tar \
        8388608 53158a8c339e3be1a9520b91c33a9e83eab05ea49af346cdb7e6eec522f2318b
    tar -xOf "$scratch/rose.tar" bin/rosenpass > "$scratch/rose" || fail VERIFY
    digest "$scratch/rose" "$rose_hash" || fail HASH
fi

# Serialize the commit with native VPN operations. Link each fully verified
# executable in place without replacing any path that appeared during setup.
publish() {
    candidate=$(mktemp "${2%/*}/.hopterm.XXXXXXXXXX")
    install -o root -g root -m 0755 -- "$1" "$candidate"
    digest "$candidate" "$3" || fail HASH
    ln -T -- "$candidate" "$2" || fail CONFLICT
    rm -- "$candidate"
    candidate=
}
exec 9>>/run/hopterm-vpn.lock
flock -n 9 || fail BUSY
inactive
if [[ -e $scratch/rose ]]; then
    if [[ ! -d /usr/local/bin ]]; then install -d -m 0755 /usr/local/bin; fi
    publish "$scratch/rose" "$rose" "$rose_hash"
fi
if [[ -e $scratch/helper ]]; then publish "$scratch/helper" "$helper" "$helper_hash"; fi
existing "$helper" "$helper_hash"
existing "$rose" "$rose_hash"
timeout 10 "$rose" --version || fail VERIFY
flock -u 9
status=$(timeout 10 "$helper" gateway-status) || fail VERIFY
[[ $status == Stopped ]] || fail ACTIVE

# This switch is global to the host. Never persist it or edit firewall rules.
if [[ $1 == forward ]]; then
    flock -n 9 || fail BUSY
    inactive
    flag=/proc/sys/net/ipv4/ip_forward
    if [[ $(<"$flag") != 1 ]]; then printf '1\n' > "$flag" || fail FORWARD; fi
    [[ $(<"$flag") == 1 ]] || fail FORWARD
fi
reply=installed
