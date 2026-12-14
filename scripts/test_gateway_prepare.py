"""Exercise crates/hopterm-ssh/src/gateway/prepare.sh against stub tools.

The script normally runs as root on the gateway. Here its fixed system paths
point into a temporary directory, and ufw, apparmor_parser, systemctl,
iptables, nft, stat and flock are small stubs that record every call. The
tests check what the script changes, that it is idempotent, that removal
only takes HopTerm's own rules, and that it never touches default policies.
"""

import os
import pathlib
import shutil
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "crates" / "hopterm-ssh" / "src" / "gateway" / "prepare.sh"


def find_bash():
    if os.name == "nt":
        for candidate in (
            r"C:\Program Files\Git\bin\bash.exe",
            r"C:\Program Files\Git\usr\bin\bash.exe",
        ):
            if os.path.exists(candidate):
                return candidate
        return None
    return shutil.which("bash")


BASH = find_bash()


def posix(path):
    """A path as bash sees it (Git Bash on Windows uses /c/...)."""
    text = str(path)
    if os.name == "nt" and len(text) > 1 and text[1] == ":":
        text = "/" + text[0].lower() + text[2:].replace("\\", "/")
    return text


UFW = r'''#!/bin/bash
# A tiny ufw: rules live in $STATE/ufw.rules, one per line, "spec # comment".
log() { printf 'ufw %s\n' "$*" >> "$STATE/calls"; }
log "$@"
rules="$STATE/ufw.rules"
touch "$rules"
add() {
    if grep -qxF -- "$1" "$rules"; then echo 'Skipping adding existing rule'; else echo "$1" >> "$rules"; echo 'Rule added'; fi
}
case "$1" in
    status)
        if [ "$(cat "$STATE/ufw.state")" != active ]; then echo 'Status: inactive'; exit 0; fi
        echo 'Status: active'
        if [ "${2-}" = numbered ]; then
            echo; echo '     To                         Action      From'; echo '     --                         ------      ----'
            n=0
            while IFS= read -r line; do n=$((n+1)); printf '[%2d] %s\n' "$n" "$line"; done < "$rules"
            echo
        fi ;;
    allow)
        [ "$3" = comment ] || exit 3
        add "$2 ALLOW IN Anywhere # $4"
        add "$2 (v6) ALLOW IN Anywhere (v6) # $4" >/dev/null ;;
    route)
        [ "$2 $3 $4 $5 $6 $7" = "allow in on ht-vpn0 from 10.203.74.2" ] && [ "$8" = comment ] || exit 3
        add "Anywhere on ht-vpn0 ALLOW FWD $7 # $9" ;;
    --force)
        [ "$2" = delete ] || exit 3
        sed -i "${3}d" "$rules" ;;
    *) exit 3 ;;
esac
'''

PARSER = r'''#!/bin/bash
printf 'apparmor_parser %s\n' "$*" >> "$STATE/calls"
exit "$(cat "$STATE/parser.exit" 2>/dev/null || echo 0)"
'''

SYSTEMCTL = r'''#!/bin/bash
printf 'systemctl %s\n' "$*" >> "$STATE/calls"
[ "$*" = "is-active --quiet firewalld" ] && [ -e "$STATE/firewalld" ]
'''

IPTABLES = r'''#!/bin/bash
printf 'iptables %s\n' "$*" >> "$STATE/calls"
[ "$*" = "-S FORWARD" ] || exit 3
echo "-P FORWARD $(cat "$STATE/forward" 2>/dev/null || echo ACCEPT)"
'''

NFT = r'''#!/bin/bash
printf 'nft %s\n' "$*" >> "$STATE/calls"
echo 'table inet filter {'
echo '	chain forward {'
echo '		type filter hook forward priority filter; policy accept;'
echo '	}'
echo '}'
'''

# Every file the script checks is reported as root-owned and not writable
# by others, which is what a real gateway shows.
STAT = r'''#!/bin/bash
for last; do :; done
if [ -d "$last" ]; then echo 0:755; else echo 0:644; fi
'''

FLOCK = "#!/bin/bash\nexit 0\n"


class GatewayPrepareScript(unittest.TestCase):
    def setUp(self):
        if BASH is None:
            self.skipTest("bash is not available")
        self.tmp = tempfile.TemporaryDirectory()
        base = pathlib.Path(self.tmp.name)
        self.state = base / "state"
        self.bin = base / "bin"
        self.etc = base / "etc" / "apparmor.d"
        for d in (self.state, self.bin, self.etc, base / "run", base / "proc", base / "sys"):
            d.mkdir(parents=True)
        for name, body in {
            "ufw": UFW,
            "apparmor_parser": PARSER,
            "systemctl": SYSTEMCTL,
            "iptables": IPTABLES,
            "nft": NFT,
            "stat": STAT,
            "flock": FLOCK,
        }.items():
            path = self.bin / name
            path.write_text(body, newline="\n")
            path.chmod(0o755)
        (self.state / "ufw.state").write_text("active")
        (self.state / "ufw.rules").write_text("22/tcp ALLOW IN Anywhere\n", newline="\n")
        self.forward = base / "proc" / "ip_forward"
        self.forward.write_text("0\n")
        self.enabled = base / "sys" / "enabled"
        self.enabled.write_text("Y\n")
        self.profile = self.etc / "wg"
        self.profile.write_text(
            "profile wg /usr/bin/wg {\n  include if exists <local/wg>\n}\n", newline="\n"
        )
        self.local = self.etc / "local" / "wg"
        text = SCRIPT.read_text()
        replacements = {
            "export PATH=/usr/sbin:/usr/bin:/sbin:/bin": f"export PATH={posix(self.bin)}:/usr/bin:/bin",
            "[[ $EUID == 0 ]] || fail ADMIN": "",
            "/run/hopterm-gateway-install.lock": posix(base / "run" / "lock"),
            "/etc/apparmor.d": posix(self.etc),
            "/sys/module/apparmor/parameters/enabled": posix(self.enabled),
            "/proc/sys/net/ipv4/ip_forward": posix(self.forward),
        }
        for old, new in replacements.items():
            self.assertIn(old, text)
            text = text.replace(old, new)
        self.script = base / "prepare.sh"
        self.script.write_text(text, newline="\n")

    def tearDown(self):
        self.tmp.cleanup()

    def run_script(self, *args):
        env = dict(os.environ, STATE=posix(self.state))
        out = subprocess.run(
            [BASH, posix(self.script), *args],
            capture_output=True,
            env=env,
            timeout=120,
        )
        self.assertEqual(out.returncode, 0, out.stderr)
        return out.stdout.decode()

    def rules(self):
        return (self.state / "ufw.rules").read_text().splitlines()

    def calls(self):
        path = self.state / "calls"
        return path.read_text().splitlines() if path.exists() else []

    def test_apply_opens_ports_once_and_is_idempotent(self):
        reply = self.run_script("apply", "51820", "51821")
        self.assertEqual(
            reply, "prepared ufw=added apparmor=added other=none forwarding=enabled\n"
        )
        self.assertEqual(self.forward.read_text().strip(), "1")
        rules = self.rules()
        self.assertEqual(rules[0], "22/tcp ALLOW IN Anywhere")
        self.assertIn("51820:51821/udp ALLOW IN Anywhere # HopTerm VPN", rules)
        self.assertIn("Anywhere on ht-vpn0 ALLOW FWD 10.203.74.2 # HopTerm VPN", rules)
        local = self.local.read_text().splitlines()
        self.assertEqual(local[-1], "/etc/hopterm-vpn/keys/wg.key r,")
        self.assertTrue(local[-2].startswith("# HopTerm VPN"))
        self.assertIn(f"apparmor_parser -r -- {posix(self.profile)}", self.calls())
        # Connect again: nothing new.
        again = self.run_script("apply", "51820", "51821")
        self.assertEqual(
            again, "prepared ufw=present apparmor=present other=none forwarding=on\n"
        )
        self.assertEqual(self.rules(), rules)
        self.assertEqual(self.local.read_text().count("wg.key"), 1)
        # Only adding and status queries, never policies or other rules.
        for call in self.calls():
            if call.startswith("ufw "):
                self.assertRegex(call, r"^ufw (status|allow 51820:51821/udp comment HopTerm VPN|route allow in on ht-vpn0 from 10\.203\.74\.2 comment HopTerm VPN)$")

    def test_remove_takes_only_hopterm_rules_and_lines(self):
        self.local.parent.mkdir()
        self.local.write_text("/srv/keys/** r,\n", newline="\n")
        self.run_script("apply", "51830", "51831")
        self.assertEqual(len(self.rules()), 4)
        reply = self.run_script("remove")
        self.assertEqual(reply, "removed ufw=3 apparmor=removed\n")
        self.assertEqual(self.rules(), ["22/tcp ALLOW IN Anywhere"])
        self.assertEqual(self.local.read_text(), "/srv/keys/** r,\n")
        self.assertEqual(self.run_script("remove"), "removed ufw=0 apparmor=none\n")

    def test_other_firewalls_are_reported_and_left_alone(self):
        (self.state / "ufw.state").write_text("inactive")
        (self.state / "forward").write_text("DROP")
        reply = self.run_script("apply", "51820", "51821")
        self.assertEqual(
            reply, "prepared ufw=inactive apparmor=added other=forward-drop forwarding=enabled\n"
        )
        self.assertEqual(self.rules(), ["22/tcp ALLOW IN Anywhere"])
        (self.state / "firewalld").write_text("")
        self.assertIn("other=firewalld", self.run_script("apply", "51820", "51821"))
        self.assertFalse(any(c.startswith("iptables -P") for c in self.calls()))

    def test_apparmor_failures_restore_the_profile(self):
        self.local.parent.mkdir()
        self.local.write_text("/srv/keys/** r,\n", newline="\n")
        (self.state / "parser.exit").write_text("1")
        reply = self.run_script("apply", "51820", "51821")
        self.assertIn("apparmor=failed", reply)
        self.assertEqual(self.local.read_text(), "/srv/keys/** r,\n")
        # A profile without the local include is reported, not edited.
        (self.state / "parser.exit").write_text("0")
        self.profile.write_text("profile wg /usr/bin/wg {\n}\n", newline="\n")
        self.assertIn("apparmor=noinclude", self.run_script("apply", "51820", "51821"))
        self.assertEqual(self.local.read_text(), "/srv/keys/** r,\n")
        # AppArmor off: nothing to do.
        self.enabled.write_text("N\n")
        self.assertIn("apparmor=none", self.run_script("apply", "51820", "51821"))

    def test_only_valid_port_pairs_are_accepted(self):
        for args in (
            ("apply", "51820", "51822"),
            ("apply", "80", "81"),
            ("apply", "65535", "65536"),
            ("apply", "51820"),
            ("apply", "5182x", "51821"),
            ("remove", "extra"),
            ("reset",),
            (),
        ):
            self.assertEqual(self.run_script(*args), "error ARGS\n", args)
        self.assertEqual(self.rules(), ["22/tcp ALLOW IN Anywhere"])


if __name__ == "__main__":
    unittest.main()
