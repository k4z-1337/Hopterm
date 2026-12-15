#!/bin/bash
# Fixed SSH setup program. The desktop verifies the signed Debian digest before invoking sudo.
# Never send package logs, repository URLs or command output back to the UI.
exec 3>&1 </dev/null >/dev/null 2>&1
set -euo pipefail
export PATH=/usr/sbin:/usr/bin LC_ALL=C HOME=/root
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
[[ $# == 2 && ($1 == keep || $1 == forward) ]] || fail INSTALL
[[ $2 =~ ^[0-9a-f]{64}$ ]] || fail HASH
deb_hash=$2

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

root=/usr/lib/hopterm/gateway
helper=$root/hopterm-vpn
rose=$root/rosenpass
stamp=$root/helper.sha256
# The helper inside the pinned gateway package. An older private helper that
# still matches its stamp is replaced by this one. Never any other file.
current=a5f238d4fa3ce3ab4fad62278f4c796b4f47e68bbde74e5e0add272f609f6376
rose_hash=76eab37359084d11c4abd4f3ed9d0e1994db5b6b3bdf7b4744f082ec410a103b
trusted() {
    local info
    info=$(stat -Lc '%u:%a' -- "$1") &&
        [[ $info =~ ^0:([0-7]{3,4})$ ]] && (( (8#${BASH_REMATCH[1]} & 022) == 0 ))
}
digest() {
    local hash
    hash=$(sha256sum -- "$1") && [[ ${hash%% *} == "$2" ]]
}
exists() { [[ -e $1 || -L $1 ]]; }
directory() {
    [[ -d $1 && ! -L $1 ]] && trusted "$1" || fail "$2"
}
validate() {
    [[ -f $1 && ! -L $1 && ! -u $1 && ! -g $1 ]] || fail "${2}_TYPE"
    trusted "$1" && [[ $(stat -c '%a' -- "$1") == "$3" ]] || fail "${2}_PERMS"
}
existing() {
    if exists "$stamp"; then
        validate "$stamp" STAMP 644
        [[ $(stat -c '%s' "$stamp") == 65 ]] || fail STAMP_HASH
        helper_hash=$(cat "$stamp")
        [[ $helper_hash =~ ^[0-9a-f]{64}$ ]] || fail STAMP_HASH
    fi
    if exists "$helper"; then
        validate "$helper" HELPER 755
        exists "$stamp" || fail HELPER_HASH
        # The current helper with a stale stamp means an interrupted update.
        digest "$helper" "$helper_hash" || digest "$helper" "$current" || fail HELPER_HASH
    fi
    if exists "$rose"; then
        validate "$rose" ROSE 755
        digest "$rose" "$rose_hash" || fail ROSE_HASH
    fi
}
inactive() {
    [[ ! -e /run/hopterm-vpn/session && ! -e /sys/class/net/ht-vpn0 ]] || fail ACTIVE
}
exec 8>>/run/hopterm-gateway-install.lock
flock -n 8 || fail BUSY
inactive
# Keep all automatic installation and resolution outside /usr/local. Never
# change shared directory permissions or replace a user-managed binary.
directory /usr USR
directory /usr/lib LIB
directory /usr/bin BIN
directory /usr/sbin SBIN
if exists /usr/lib/hopterm; then directory /usr/lib/hopterm HOPDIR; fi
if exists "$root"; then directory "$root" GATEDIR; fi
existing

# Update an older verified private helper to the pinned one.
update=0
if exists "$helper" && ! digest "$helper" "$current"; then update=1; fi
packages=()
command -v wg || packages+=(wireguard-tools)
command -v ip || packages+=(iproute2)
command -v nft || packages+=(nftables)
if [[ ! -e $helper || $update == 1 || ! -e $rose ]]; then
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
    path=$(type -P "$cmd") || fail PACKAGES
    trusted "$path" || fail "TOOL_${cmd^^}"
done

download() {
    curl --disable --proto '=https' --proto-redir '=https' --fail --location --max-redirs 5 \
        --connect-timeout 15 --max-time 90 --max-filesize "$3" --output "$1" "$2" || fail DOWNLOAD
    digest "$1" "$4" || fail HASH
}
scratch=$(mktemp -d /var/tmp/hopterm-install.XXXXXXXXXX)
if [[ ! -e $helper || $update == 1 ]]; then
    download "$scratch/hopterm.deb" \
        https://github.com/k4z-1337/Hopterm/releases/download/v1.6.9/hopterm-v1.6.9-x86_64-unknown-linux-gnu.deb \
        33554432 "$deb_hash"
    dpkg-deb --fsys-tarfile "$scratch/hopterm.deb" |
        tar -xOf - ./usr/bin/hopterm-vpn > "$scratch/helper" || fail VERIFY
    [[ -s $scratch/helper ]] || fail VERIFY
    digest "$scratch/helper" "$current" || fail HASH
    printf '%s\n' "$current" > "$scratch/hash"
    if exists "$stamp" && [[ $update == 0 ]]; then cmp -s "$stamp" "$scratch/hash" || fail STAMP_HASH; fi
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
    candidate=$(mktemp "$root/.hopterm.XXXXXXXXXX")
    install -o root -g root -m "$3" -- "$1" "$candidate"
    cmp -s -- "$1" "$candidate" || fail VERIFY
    ln -T -- "$candidate" "$2" || fail "${4}_TYPE"
    rm -- "$candidate"
    candidate=
}
# Atomically replace a verified file in the private directory. Helper first,
# then stamp: check.sh and existing() accept the current helper either way.
replace() {
    validate "$2" "$4" "$3"
    candidate=$(mktemp "$root/.hopterm.XXXXXXXXXX")
    install -o root -g root -m "$3" -- "$1" "$candidate"
    cmp -s -- "$1" "$candidate" || fail VERIFY
    mv -fT -- "$candidate" "$2" || fail "${4}_TYPE"
    candidate=
}
exec 9>>/run/hopterm-vpn.lock
flock -n 9 || fail BUSY
inactive
if ! exists /usr/lib/hopterm; then mkdir -m 0755 /usr/lib/hopterm || fail HOPDIR; fi
directory /usr/lib/hopterm HOPDIR
if ! exists "$root"; then mkdir -m 0755 "$root" || fail GATEDIR; fi
directory "$root" GATEDIR
existing
if [[ -e $scratch/rose ]]; then publish "$scratch/rose" "$rose" 0755 ROSE; fi
if [[ -e $scratch/helper && $update == 1 ]]; then
    replace "$scratch/helper" "$helper" 755 HELPER
    replace "$scratch/hash" "$stamp" 644 STAMP
elif [[ -e $scratch/helper ]]; then
    if ! exists "$stamp"; then publish "$scratch/hash" "$stamp" 0644 STAMP; fi
    publish "$scratch/helper" "$helper" 0755 HELPER
elif exists "$helper" && [[ $helper_hash != "$current" ]]; then
    # Finish an interrupted update: the helper is current, the stamp is not.
    printf '%s\n' "$current" > "$scratch/hash"
    replace "$scratch/hash" "$stamp" 644 STAMP
fi
existing
[[ -f $helper && -f $rose ]] || fail VERIFY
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
