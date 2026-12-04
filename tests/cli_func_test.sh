#!/usr/bin/env bash
# Functional test of the Rust CLI on the bench loopback:
#   IIC0 <-> IIC2 (master on channel 0, slave on channel 2) and SPI D0 <-> D1.
#
# Usage: bash tests/cli_func_test.sh <si104.exe>
#
# Every check asserts the exit code and one or more patterns in the output
# (patterns are joined by ";;"). The shared VCC output is switched off and
# back on near the end; channel 2 is reset at the end. An exit trap also
# restores both if the script is interrupted. A second si104
# process holding the adapter makes the checks fail with "USB access denied".
# The path is made absolute: some checks run from another directory (the
# profile ones), and the runtime DLLs sit next to the executable. Already
# absolute paths are kept: Unix style, Windows drive style, and MSYS-style
# UNC (`//server/share`); a bare `C:name` is drive-relative and is kept as
# such, since prefixing a working directory would change its meaning.
X="${1:?usage: cli_func_test.sh <si104.exe>}"
case "$X" in
    /* | [A-Za-z]:[\\/]* | //*) ;;
    *) X="$PWD/${X#./}" ;;
esac
pass=0
fail=0
vcc_may_be_off=0
ch2_dirty=0

cleanup() {
    local status=$? out scan_out
    trap - EXIT
    if [ "$vcc_may_be_off" -eq 1 ]; then
        if out=$("$X" vcc --on --persist 2>&1) &&
           grep -q -E 'Output +yes' <<<"$out" &&
           grep -q -E 'Persisted +yes' <<<"$out"; then
            echo "recovered VCC output"
        else
            echo "FAIL recovery: could not confirm VCC is on"
            echo "$out" | sed 's/^/     | /'
            status=1
        fi
    fi
    if [ "$ch2_dirty" -eq 1 ]; then
        if out=$("$X" recover --channel 2 --action reset 2>&1) &&
           scan_out=$("$X" scan --channel 2 2>&1) &&
           grep -q -E 'found=0  addresses=' <<<"$scan_out"; then
            echo "recovered ch2 master mode"
        else
            echo "FAIL recovery: could not confirm ch2 master mode"
            echo "$out" | sed 's/^/     | /'
            echo "$scan_out" | sed 's/^/     | /'
            status=1
        fi
    fi
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# check <name> <expected rc> <regex[;;regex...] or empty> <arguments...>
check() {
    local name="$1" want="$2" pattern="$3"
    shift 3
    local out rc ok p
    # IN_DIR runs the command somewhere else (the profile checks need a
    # directory of their own, for the config lookup) without a subshell:
    # the counters must stay in this process.
    out=$(cd "${IN_DIR:-.}" && "$X" "$@" 2>&1)
    rc=$?
    if [ "$rc" != "$want" ]; then
        echo "FAIL $name: rc=$rc, want $want: si104 $*"
        echo "$out" | sed 's/^/     | /'
        fail=$((fail + 1))
        return
    fi
    ok=1
    while [ -n "$pattern" ]; do
        p="${pattern%%;;*}"
        if [ "$p" = "$pattern" ]; then pattern=""; else pattern="${pattern#*;;}"; fi
        grep -q -E -- "$p" <<<"$out" || ok=0
    done
    if [ "$ok" = 1 ]; then
        echo "ok   $name"
        pass=$((pass + 1))
    else
        echo "FAIL $name: a pattern is missing: si104 $*"
        echo "$out" | sed 's/^/     | /'
        fail=$((fail + 1))
    fi
}

# check_in <dir> ...: run check with the command executed in <dir>. The
# variable is set and unset around the call: env prefixes before a function
# are restored by bash after it returns, but POSIX mode or another shell
# would leak it into the later checks.
check_in() {
    local dir="$1"
    shift
    IN_DIR="$dir"
    check "$@"
    unset IN_DIR
}

# check_not <name> <expected rc> <regex that must match> <regex that must not match> <arguments...>
check_not() {
    local name="$1" want="$2" present="$3" absent="$4"
    shift 4
    local out rc
    out=$("$X" "$@" 2>&1)
    rc=$?
    if [ "$rc" = "$want" ] && grep -q -E -- "$present" <<<"$out" &&
       ! grep -q -E -- "$absent" <<<"$out"; then
        echo "ok   $name"
        pass=$((pass + 1))
    else
        echo "FAIL $name: rc=$rc (want $want); must match /$present/ and must not match /$absent/: si104 $*"
        echo "$out" | sed 's/^/     | /'
        fail=$((fail + 1))
    fi
}

# shell_check <name> <regex> <lines typed into the interactive shell>
# The output is matched as one line, so `.*` can span several output lines.
shell_check() {
    local name="$1" pattern="$2"
    shift 2
    local out flat
    # --no-log: the tests must not leave log files in the user's folder.
    out=$({ printf '%s\n' "$@"; echo exit; } | "$X" --no-log 2>&1)
    flat=$(printf '%s' "$out" | tr '\n' ' ')
    if grep -q -E -- "$pattern" <<<"$flat"; then
        echo "ok   $name"
        pass=$((pass + 1))
    else
        echo "FAIL $name: missing /$pattern/ for shell input: $*"
        echo "$out" | sed 's/^/     | /'
        fail=$((fail + 1))
    fi
}

echo "== basics"
check "list shows the adapter"            0 '34B7:E481'                      list
check "config alone shows the configuration" 0 'Config file'                  config
check "old names are gone"                2 "unrecognized subcommand 'read-regs'" read-regs --address 0x45 --reg 0x20
check "info is one line"                 0 'Detected adapter: UTools-SI104' info
check "info --verbose has every block"   0 'I2C channel 0 status'           info --verbose
check "vcc block"                        0 'Output +yes'                    vcc
check "spist names what it shows"        0 'Long send;;State +[a-z_]+ *$;;Session +[0-9]+;;may be from an earlier run' spist
check "raw VCC query"                    0 'reply_bytes=10'                 raw --interface 0 --command 0x1F
# Every subcommand's help ends in copyable examples (the README says so).
missing=""
for c in comp config list info vcc i2c scan read write slave recover spi spitx spist spistop raw watch; do
    "$X" "$c" --help 2>&1 | grep -q '^Examples:' || missing="$missing $c"
done
if [ -z "$missing" ]; then
    echo "ok   every subcommand's --help has examples"
    pass=$((pass + 1))
else
    echo "FAIL every subcommand's --help has examples: no Examples in$missing"
    fail=$((fail + 1))
fi
check "comp writes a completion script"  0 'si104'                          comp bash

echo "== profiles"
# `--profile` is global: it reads the same before or after the command. The
# config file is looked up from the working directory, so these checks run
# in a throwaway directory holding one profile, in a subshell; the test's
# own directory does not change.
cfgd=$(mktemp -d)
printf '[i2c]\nchannel = 0\nmode = 0\n\n[profiles.lab]\nchannel = 2\nmode = 3\nbus_hz = 250000\n' > "$cfgd/si104.toml"
check_in "$cfgd" "--profile before the command" 0 'Profile +lab;;I2C channel +2;;Bus rate \(mode 3 only\) +250000 Hz' --profile lab config
check_in "$cfgd" "--profile after the command" 0 'Profile +lab;;I2C channel +2;;Bus rate \(mode 3 only\) +250000 Hz' config --profile lab
check_in "$cfgd" "--profile=NAME"               0 'Profile +lab;;I2C channel +2'                 config --profile=lab
check_in "$cfgd" "an unknown profile is still an error" 2 "unknown profile 'nope'" scan --profile nope
check_in "$cfgd" "without --profile the file's own defaults apply" 0 'Profile +\(none\);;I2C channel +0' config
rm -rf "$cfgd"

echo "== argument errors (exit 2, nothing is sent)"
check "spi clock too low"                2 'hz must be 50000..40000000'       spi --hz 10 --tx 00 --rx 1
check "spi clock is not a number"        2 'bad rate'                         spi --tx 00 --rx 1 --hz 10X
check "spi polarity out of range"        2 'cpol and cpha must each be 0 or 1' spi --tx 00 --rx 1 --cpol 5
check "spi timeout zero"                 2 'timeout must be 1..60000'         spi --tx 00 --rx 1 --timeout 0
check "long-send timeout too large"      2 'timeout must be 1..60000'         spitx --tx deadbeef --timeout 70000
check "10-bit address without --addr10"  2 'address must be 0..127'           i2c --address 0x80 --rx 1
check "a 10-bit address gets the way out" 2 'this is a 10-bit address; add --addr10' read --address 0x155 --reg 0x20
check "an 8-bit address from a datasheet names its 7-bit form" 2 'use 0x42 \(0x84 W, 0x85 R\);;otherwise this is a 10-bit address; add --addr10' read --address 0x84 --reg 0x20
check "raw interface out of range"       2 'interface must be 0..5'           raw --interface 7 --command 0x1F
check "i2c read over the cap"            2 'rx must be 0..512'                i2c --address 0x42 --rx 513
check "no address outside the shell"     2 'address is required'              read --reg 0x20
check "rate out of range"                2 'rate must be 10k..1m'            scan --rate 5k
check "rate and mode together"           2 "cannot be used with '--mode"      scan --rate 400k --mode 1
check "channel out of range"             2 'channel must be 0..3, got 4'      scan --channel 4
check "vendor command out of range"      2 'command must be 0..255, got 256'  raw --command 0x100
check "doubled hex prefix"               2 'bad hex'                          i2c --address 0x42 --tx 0x0xaa
check "signed number"                    2 'bad number'                       i2c --address +5 --rx 1
check "8-bit register out of range"      2 'reg must be 0..0xFF'              read --address 0x45 --reg 0x100
check "push is not a register-mode op"   2 'push/pop need mailbox mode'       slave --channel 2 --action push --slave-mode 2 --data aa
check "push is not a register-mode op, by name" 2 'push/pop need mailbox mode' slave --channel 2 --action push --slave-mode register --data aa
check "--reg on slave gets the right hint" 2 'unexpected argument .--reg.;;slave command takes no register' slave --action configure --reg 0x10
check "spi word alignment"               2 'multiples of 2'                   spi --bits 16 --tx aa --rx 2
check "spi read over the cap"            2 'rx must be 0..512'                spi --rx 513
# The SDK takes an I2C timeout of 60000 ms at most.
check "i2c timeout over the SDK's limit"  2 '60001 is not in 0..=60000'       i2c --address 0x42 --rx 1 --timeout 60001
check "slave timeout over the SDK's limit" 2 '60001 is not in 0..=60000'      slave --action configure --addr 0x42 --timeout 60001

echo "== I2C raw slave on ch2, master on ch0"
ch2_dirty=1
# The firmware keeps a channel's configuration across sessions: whatever the
# adapter was left as (a register-mode slave makes `configure --addr 0x42`
# keep that mode) must not color what follows.
check "ch2 starts as a master"          0 'ch2 reset'                       recover --channel 2 --action reset
check "configure raw slave 0x42"         0 'Role +slave;;Initialized +yes;;Address +0x42' slave --channel 2 --action configure --addr 0x42
check "scan finds it"                    0 'found=1  addresses=0x42'          scan
check "scan names the 8-bit read and write forms" 0 '^0x42 \(0x84 W\) \(0x85 R\)$' scan
check "scan example: one range with the device" 0 'found=1  addresses=0x42'  scan --first 0x40 --last 0x4f
check "scan example: one range without it"     0 'found=0  addresses='      scan --first 0x20 --last 0x2f
check "scan at 400 kHz (--rate)"        0 'found=1  addresses=0x42'          scan --rate 400k
check "scan at 1 MHz (--rate)"          0 'found=1  addresses=0x42'          scan --rate 1M
check "scan at 250 kHz custom (--rate)" 0 'found=1  addresses=0x42'          scan --rate 250k
check "the rate reached the channel"     0 'Speed +250 kHz \(custom\)'        info --verbose
check "slave write"                      0 'written_bytes=4'                 slave --channel 2 --action write --addr 0x42 --data cafebabe
check "master reads it back"             0 'rx_hex=cafebabe  rx_bytes=4'      i2c --address 0x42 --rx 4
# The address is kept (the next check proves it); the data action itself
# shows only its result line, not the channel's status block again.
check_not "slave write without --addr shows its data only" 0 'written_bytes=4' 'I2C channel|Initialized|Logic mode' \
    slave --channel 2 --action write --data cafebabe
check "the master still reads it at 0x42" 0 'rx_hex=cafebabe  rx_bytes=4'      i2c --address 0x42 --rx 4
check "master write"                     0 ''                                i2c --address 0x42 --tx 11223344
check_not "a pure write reports its size, no empty rx" 0 'written_bytes=4' 'rx_hex|rx_bytes' \
    i2c --address 0x42 --tx 11223344
check "slave reads it back"              0 'data_hex=11223344  size=4'        slave --channel 2 --action read --addr 0x42 --size 4
check "an empty slave read explains the two buffers" 0 'data_hex=  size=0;;nothing pending' \
    slave --channel 2 --action read --size 4
check "nobody at 0x71: NACK report"      1 'code=-10 \(device rejected the request\);;firmware_status=7 \(IO_ERROR\)' i2c --address 0x71 --rx 1
# Nobody at 0x71 answers the address, so none of these 320 bytes reaches
# the wire: the write is here for what it says on the way.
big=$(printf 'a5%.0s' $(seq 1 320))
check "a 320-byte register write says what was seen on hardware" 1 'hint: a single write of 320 B or more' \
    write --address 0x71 --reg 0x20 --data "$big"
check "a 320-byte i2c --tx says it too" 1 'hint: a single write of 320 B or more' i2c --address 0x71 --tx "$big"
check "a --timeout above 3 s still completes" 0 'rx_hex=cafebabe  rx_bytes=4' i2c --address 0x42 --rx 4 --timeout 10000
check "custom rate out of range"         2 'bus_hz must be 10000..1000000'    scan --mode 3 --bus-hz 5000
check "scan refuses the slave channel"   1 'configured as an I2C slave'       scan --channel 2
check "i2c refuses the slave channel"    1 'configured as an I2C slave'       i2c --channel 2 --address 0x42 --rx 1
check "read refuses the slave channel"  1 'configured as an I2C slave'  read --channel 2 --address 0x42 --reg 0x00
check "write refuses the slave channel" 1 'configured as an I2C slave'  write --channel 2 --address 0x42 --reg 0x00 --data aa
check "the slave survived the refusals" 0 'found=1  addresses=0x42'          scan --rate 100k
check "VCC monitor block"                0 'VCC;;ADC +[0-9]+ mV;;Output +yes' i2c --address 0x42 --tx aabb --rx 2 --vcc-mon

echo "== register-mode slave"
check "configure register slave 0x45"    0 'Logic mode +register;;Register width +8 bits' slave --channel 2 --action configure --addr 0x45 --slave-mode 2
check "--slave-mode takes the name"      0 'Logic mode +register;;Register width +8 bits' slave --channel 2 --action configure --addr 0x45 --slave-mode register
check "register write"                   0 'written_bytes=4'                 write --address 0x45 --reg 0x20 --data 11223344
check_not "a small write gets no such hint" 0 'written_bytes=4' 'register mirror' \
    write --address 0x45 --reg 0x20 --data 11223344
check "register read"                    0 'data_hex=11223344  size=4'        read --address 0x45 --reg 0x20 --size 4
# The `i2c --help` example: one pointer byte, then a read, like `read` does.
check "the i2c help example points, then reads" 0 'rx_hex=11223344  rx_bytes=4' i2c --address 0x45 --tx 20 --rx 4
check "a 4-byte read shows the register offsets" 0 '^  0020  11 22 33 44' read --address 0x45 --reg 0x20 --size 4
echo "== JSON output (--json)"
check "--json: a register read" 0 '^\{"data_hex":"11223344","exit_code":0,"ok":true,"size":4\}$' read --address 0x45 --reg 0x20 --size 4 --json
check "--json: a write" 0 '^\{"exit_code":0,"ok":true,"written_bytes":4\}$' write --address 0x45 --reg 0x20 --data 11223344 --json
check "--json: a device error keeps its codes" 1 '^\{"backend":"[0-9-]+","code":"-10 \(device rejected the request\)","completion_unknown":"[a-z]+","errors":\["\[register read\] ' read --address 0x71 --reg 0x20 --size 1 --json
check "--json: scan lists its addresses" 0 '^\{"addresses":\["0x45"\],"exit_code":0,"found":1,"ok":true\}$' scan --json
check "--json: an empty scan keeps its hints" 0 '^\{"addresses":\[\],"exit_code":0,"found":0,"hints":\["no I2C device answered on channel 0 .*pull-ups","on a loopback fixture.*0x42"\],"ok":true\}$' scan --first 0x20 --last 0x2f --json
check "--json: vcc is one group at the top level" 0 '^\{"adc":"[0-9]+ mV","exit_code":0,"fail_reason":"[0-9]+","measured":"[0-9]+ mV","ok":true,"op_result":"[0-9]+","output":"yes","persisted":"yes","threshold":"[0-9]+ mV"\}$' vcc --json
check "--json: list has its adapters as records" 0 '^\{"adapters":\[\{"bus":[0-9]+,"device":[0-9]+,"pid":"E481","serial":"SI104[0-9A-F]+","vid":"34B7"\}\],"exit_code":0,"ok":true,"results":\["SI104[0-9A-F]+ +34B7:E481  bus [0-9]+  device [0-9]+"\]\}$' list --json
check "--json: a monitored transfer has its block under blocks" 0 '^\{"blocks":\{"vcc":\{"adc":"[0-9]+ mV","output":"yes","threshold":"[0-9]+ mV","valid":"yes"\}},"exit_code":0,"ok":true,"rx_bytes":2,"rx_hex":"[0-9a-f]{4}"\}$' i2c --address 0x45 --tx 20 --rx 2 --vcc-mon --json
# A shell fed from a pipe prints one object per command; its own words
# (`addr`, `rate`) stay text, so of these four lines two are JSON.
jsonl=$({ printf '%s\n' "addr 0x45" "read 0x20 4" "rate 9k" "scan"; echo exit; } | "$X" --json --no-log 2>/dev/null | grep '^{')
if [ "$(printf '%s\n' "$jsonl" | wc -l | tr -d ' ')" = 2 ] && grep -q '"data_hex":"11223344"' <<<"$jsonl" &&
   grep -q '"addresses":\["0x45"\]' <<<"$jsonl" &&
   [ "$("$X" scan --json 2>/dev/null | wc -l | tr -d ' ')" = 1 ]; then
    echo "ok   a piped shell with --json prints one object per command, and nothing else on stdout"
    pass=$((pass + 1))
else
    echo "FAIL a piped shell with --json prints one object per command, and nothing else"
    printf '%s\n' "$jsonl" | sed 's/^/     | /'
    fail=$((fail + 1))
fi
check "scan finds the new address"       0 'found=1  addresses=0x45'          scan
check "16-bit pointers"                  0 'Register width +16 bits'         slave --channel 2 --action configure --addr 0x45 --slave-mode 2 --reg16
check "register write, 16-bit pointer"   0 'written_bytes=1'                 write --address 0x45 --reg 0x0035 --reg16 --data cc
check "register read, 16-bit pointer"    0 'data_hex=cc  size=1'             read --address 0x45 --reg 0x0035 --reg16 --size 1
check "the pointer is really two bytes"  0 'data_hex=00  size=1'             read --address 0x45 --reg 0x0001 --reg16 --size 1
check "slave read without options still answers" 0 'data_hex='              slave --channel 2 --action read --size 1
# It did not reconfigure: the channel is as `configure` left it.
check "that read kept register mode and the pointer width" 0 'I2C channel 2 status;;Logic mode +register;;Register width +16 bits' info --verbose --channel 2
check "info shows each channel's role at a glance" 0 'iic 0 master  iic 1 master  iic 2 slave 0x45  iic 3 master  vcc on,' info

echo "== mailbox slave"
check "configure mailbox slave 0x42"     0 'Logic mode +mailbox'             slave --channel 2 --action configure --addr 0x42 --slave-mode mailbox
check "slave pushes 4 bytes"             0 'pushed_bytes=4'                  slave --channel 2 --action push --addr 0x42 --data aabbccdd
check "master reads them"                0 'rx_hex=aabbccdd  rx_bytes=4'      i2c --address 0x42 --rx 4
check "master writes into the mailbox"   0 ''                                i2c --address 0x42 --tx 005566
check "slave pops them"                  0 'data_hex=5566  size=2'           slave --channel 2 --action pop --addr 0x42 --size 2

echo "== interactive shell: addr, read, write"
check "register slave again for the shell" 0 'Logic mode +register'          slave --channel 2 --action configure --addr 0x45 --slave-mode 2
shell_check "a shell fed from a pipe says it has no prompt" \
    'stdin is not a terminal: no prompt, completion or history'
shell_check "read without an address says what it takes and how to set the device" \
    'read takes a register of the session device; no addr is set yet, set the device with .addr 0x50..*\(exit code 2\)' "read 0x50 4"
shell_check "an unknown command points at help" \
    "unrecognized subcommand 'foobar'.*hint: type .help. to list the commands.*\(exit code 2\)" "foobar"
shell_check "--profile after a command is still the shell's to refuse" \
    "only read when starting the shell.*switch this session with .profile lab..*\(exit code 2\)" "scan --profile lab"
shell_check "a refused --profile leaves the session as it was" \
    "switch this session with .profile lab..*Profile +\\(none\\).*I2C channel +0" "scan --profile lab" "config"
shell_check "a refused shell word ends with its exit code" 'rate must be 10k..1m.*\(exit code 2\)' "rate 9k"
shell_check "addr, then write and read" \
    'addr = 0x45.*written_bytes=4.*data_hex=11223344  size=4.*data_hex=11223344  size=4' \
    "addr 0x45" "write 0x20 11223344" "read 0x20 4" "read --reg 0x20 --size 4"
shell_check "--address still wins over the session address" \
    'firmware_status=7 \(IO_ERROR\).*(exit code 1)' \
    "addr 0x45" "read --address 0x71 --reg 0x20 --size 1"
shell_check "usage errors of the short forms" 'usage: read REG \[SIZE\].*usage: write REG DATA' "read" "write"
shell_check "addr out of range keeps the old one" 'addr must be a device address.*addr = 0x45' "addr 0x45" "addr 0x400" "addr"
shell_check "channel switches, rate shows and sets" \
    'channel = 2.*rate = 100 kHz.*rate = 100 kHz.*rate = 400 kHz' \
    "channel 2" "rate" "rate 100000" "rate 400k"
# The tail the screen shows for the connected adapter.
serial_tail=$("$X" list | awk 'NR == 1 && $1 ~ /^SI104/ { print substr($1, length($1) - 3) }')
if [ -n "$serial_tail" ]; then
    shell_check "adapter is selected by the tail the screen shows" "adapter selected: \.\.\.$serial_tail" "adapter $serial_tail"
fi

echo "== operation log"
logf=$(mktemp)
# A shell fed from a pipe keeps no input history, so the user's own must be
# exactly as it was once the test is over.
hist="${LOCALAPPDATA:-$HOME/.local/share}/utools/si104/data/history"
hist_before=""
if [ -f "$hist" ]; then hist_before=$(mktemp); cp "$hist" "$hist_before"; fi
"$X" read --address 0x45 --reg 0x20 --size 4 --log-file "$logf" >/dev/null 2>&1
"$X" scan --channel 4 --log-file "$logf" >/dev/null 2>&1
{ printf '%s\n' "addr 0x45" "read 0x20 4" "rate 9k" "help read" "scan --help"; echo exit; } | "$X" --log-file "$logf" >/dev/null 2>&1
log_check() {
    if grep -q -E -- "$2" "$logf"; then
        echo "ok   $1"
        pass=$((pass + 1))
    else
        echo "FAIL $1: no log line matches /$2/"
        sed 's/^/     | /' "$logf"
        fail=$((fail + 1))
    fi
}
log_check "log header names the tool, the start time and the session" '^# si104 [0-9.]+  start [0-9T:.+-]+  serial=auto'
log_check "log keeps a one-shot command without the logging option itself" \
    '  ok  [0-9.]+s  read --address 0x45 --reg 0x20 --size 4  data_hex=11223344  size=4$'
log_check "log keeps a failed command with its exit code and reason" \
    '  exit 2  [0-9.]+s  scan --channel 4  error: .*channel must be 0..3, got 4$'
log_check "log shows what a short shell command acted on" \
    '  ok  [0-9.]+s  read 0x20 4  \(iic 0, addr 0x45, 100 kHz\)  data_hex=11223344  size=4$'
log_check "log marks a refused shell word with the usage error's exit code" \
    '  exit 2  [0-9.]+s  rate 9k  .*  error: rate must be 10k..1m'
"$X" vcc --log-file "$logf" >/dev/null 2>&1
log_check "log keeps a block under the command line" \
    '^    Output=yes  Persisted=yes  Threshold=[0-9]+ mV  Measured=[0-9]+ mV'
{ printf '%s\n' "log" "log off" "rate 7k" "log on" "rate 8k"; echo exit; } | "$X" --log-file "$logf" >"$logf.out" 2>&1
if grep -q -E '^log = ' "$logf.out" && grep -q "log paused" "$logf.out" && grep -q "log resumed" "$logf.out" \
    && ! grep -q -E '  rate 7k  ' "$logf" \
    && grep -q -E '  exit 2  [0-9.]+s  rate 8k  .*  error: rate must be 10k..1m' "$logf"; then
    echo "ok   log off skips the commands typed until log on"
    pass=$((pass + 1))
else
    echo "FAIL log off skips the commands typed until log on"
    sed 's/^/     | /' "$logf.out"
    sed 's/^/     | /' "$logf"
    fail=$((fail + 1))
fi
if grep -q "help" "$logf"; then
    echo "FAIL reading help leaves no line in the log"
    grep "help" "$logf" | sed 's/^/     | /'
    fail=$((fail + 1))
else
    echo "ok   reading help leaves no line in the log"
    pass=$((pass + 1))
fi
"$X" info --log-file "$logf" >/dev/null 2>&1
if grep -q -E '  ok  [0-9.]+s  info  Detected adapter: .*protocol [0-9.]+' "$logf"; then
    echo "ok   info's answer is in the log"
    pass=$((pass + 1))
else
    echo "FAIL info's answer is in the log"
    fail=$((fail + 1))
fi
rm -f "$logf" "$logf.out"
if [ -z "$hist_before" ]; then
    # There was no history file; the piped shells must not have made one.
    if [ ! -e "$hist" ]; then
        echo "ok   a piped shell saves no input history (there was none)"
        pass=$((pass + 1))
    else
        echo "FAIL a piped shell saves no input history: the file was created"
        sed 's/^/     | /' "$hist"
        rm -f "$hist"
        fail=$((fail + 1))
    fi
elif cmp -s "$hist_before" "$hist"; then
    echo "ok   a piped shell leaves the input history as it was"
    pass=$((pass + 1))
    rm -f "$hist_before"
else
    echo "FAIL a piped shell leaves the input history as it was (put back as it was)"
    diff "$hist_before" "$hist" | sed 's/^/     | /'
    cp "$hist_before" "$hist"
    rm -f "$hist_before"
    fail=$((fail + 1))
fi

echo "== scripts (--script, source, sleep)"
# Files of shell lines. CRLF and a comment, as a file written on Windows
# has them. The slave's mode is spelled out: a channel that is a slave
# already keeps the mode it has.
scd=$(mktemp -d)
# Git Bash's `mktemp` names an MSYS folder (`/tmp/...`). MSYS translates
# such a path only where it is an argument: typed into a file or a pipe it
# reaches the CLI as is, and a native program cannot open it.
case "$(uname -s)" in
    MSYS* | MINGW*) scd=$(cygpath -m "$scd") ;;
esac
printf '# the far end of the loopback\r\nchannel 2\r\nslave configure 0x50 --slave-mode raw\r\nslave write cafebabe\r\nchannel 0\r\naddr 0x50\r\nsleep 50ms\r\nscan\r\nread 0x20 4\r\n' > "$scd/init.si104"
printf 'channel 2\nslave write deadbeef --slave-mode raw\naddr 0x99\nchannel 3\n' > "$scd/half.si104"
printf 'source %s/init.si104\n' "$scd" > "$scd/outer.si104"
printf 'channel 1\nsleep 3s\nchannel 3\n' > "$scd/wait.si104"
check "script: every line runs, CRLF and comments included" 0 'channel = 2;;written_bytes=4;;found=1  addresses=0x50;;data_hex=cafebabe  size=4' \
    --no-log --script "$scd/init.si104"
check_not "script: a failing line stops the file and names it" 2 'half.si104:3: stopped at .addr 0x99. \(exit code 2\)' 'channel = 3' \
    --no-log --script "$scd/half.si104"
check "script: a missing file is a usage error" 2 'cannot read .*nope.si104: no such file or folder' --no-log --script "$scd/nope.si104"
check "script: a script cannot source another" 2 'a script cannot run another script;;outer.si104:1: stopped at' --no-log --script "$scd/outer.si104"
check "script: --script takes no command" 2 'takes no command' --script "$scd/init.si104" scan
check_not "script: only the lines' own output is on stdout" 0 'found=1  addresses=0x50' 'init.si104' --no-log --script "$scd/init.si104"
shell_check "source leaves the session as its file set it" 'written_bytes=4.*channel = 0.*addr = 0x50' \
    "source $scd/init.si104" "channel" "addr"
shell_check "a sourced file cannot source another" 'a script cannot run another script.*\(exit code 2\)' "source $scd/outer.si104"
shell_check "sleep needs a unit" 'a duration needs a unit.*\(exit code 2\)' "sleep 50ms" "sleep 5"
check "sleep is a shell word only, not a one-shot command" 2 "unrecognized subcommand 'sleep'" sleep 1s
# Ctrl+C stops the line that runs; a script ends with it. A Windows console
# gets Ctrl+C as an event a script cannot send, so only POSIX is checked.
case "$(uname -s)" in
    Linux* | Darwin*)
        "$X" --no-log --script "$scd/wait.si104" > "$scd/wait.out" 2>&1 &
        waiter=$!
        sleep 1
        kill -INT "$waiter" 2>/dev/null
        wait "$waiter"
        rc=$?
        if [ "$rc" = 130 ] && grep -q -E 'wait.si104:2: stopped at .sleep 3s. \(exit code 130\)' "$scd/wait.out" &&
           ! grep -q 'channel = 3' "$scd/wait.out"; then
            echo "ok   Ctrl+C stops a script at the line it was on (exit code 130)"
            pass=$((pass + 1))
        else
            echo "FAIL Ctrl+C stops a script at the line it was on: rc=$rc, want 130"
            sed 's/^/     | /' "$scd/wait.out"
            fail=$((fail + 1))
        fi
        ;;
    *)
        echo "skip Ctrl+C stops a script: this platform cannot send SIGINT to the executable"
        ;;
esac
rm -rf "$scd"
# What follows needs the register slave the earlier sections used.
check "script: the register slave again for what follows" 0 'Logic mode +register' slave --channel 2 --action configure --addr 0x45 --slave-mode 2

echo "== watch"
"$X" write --address 0x45 --reg 0x20 --data 11223344 >/dev/null 2>&1
wd=$(mktemp -d)
check "watch: a register that does not change" 0 'every 20ms;;^[0-9:.]+  data_hex=11223344  size=4$;;^samples=5  changes=0  errors=0  duration=[0-9.]+s$' \
    watch read --address 0x45 --reg 0x20 --size 4 --count 5 --interval 20ms
check "watch: the ADC reading that jitters is no change" 0 'every 40ms;;^samples=4  changes=0  errors=0' \
    watch --interval 40ms --count 4 vcc
check "watch --json: one object per change, then a summary" 0 \
    '^\{"data_hex":"11223344","exit_code":0,"ok":true,"size":4,"time":"[0-9:.]+"\}$;;^\{"changes":0,"duration_s":[0-9.]+,"errors":0,"exit_code":0,"ok":true,"samples":2\}$' \
    watch read --address 0x45 --reg 0x20 --size 4 --count 2 --interval 20ms --json
check "watch: a write is refused" 2 'read-only commands only.*not that command' \
    watch write --address 0x45 --reg 0x20 --data aa --count 1
check "watch: vcc --on is refused" 2 'not vcc with --on or --off' watch vcc --on --count 1
check "watch: a transfer that writes is refused" 2 'not i2c with --tx' watch i2c --address 0x45 --tx aa --count 1
check "watch: a register pointer is a write too" 2 'not i2c with --tx' watch i2c --address 0x45 --tx 20 --rx 2 --count 1
check "watch: spi with --tx is refused"         2 'not spi with --tx' watch spi --tx a5 --rx 2 --count 1
check_not "watch: a usage error is not retried" 2 'size must be 1..512, got 0' 'every .*Ctrl+C' \
    watch read --address 0x45 --reg 0x20 --size 0 --count 3
check "watch: the interval needs a unit" 2 'invalid argument: --interval 5: a duration needs a unit' \
    watch read --address 0x45 --reg 0x20 --size 4 --interval 5
check "watch: --count counts samples, from 1" 2 'invalid argument: --count needs a number of samples of at least 1, got 0' \
    watch read --address 0x45 --reg 0x20 --size 4 --count 0
check "watch: the logging options go before it" 2 'type them before .watch.' \
    watch read --address 0x45 --reg 0x20 --size 4 --count 1 --log-file "$wd/none.log"
"$X" --no-log watch read --address 0x71 --reg 0x20 --size 1 --count 3 --interval 20ms > "$wd/err.out" 2>&1
rc=$?
if [ "$rc" = 1 ] && [ "$(grep -c 'error: \[register read\]' "$wd/err.out")" = 1 ] &&
   grep -q -E '^samples=3  changes=0  errors=3  duration=' "$wd/err.out"; then
    echo "ok   watch: an error is said once, counted in each sample, and fails the run"
    pass=$((pass + 1))
else
    echo "FAIL watch: an error is said once, counted in each sample, and fails the run: rc=$rc, want 1"
    sed 's/^/     | /' "$wd/err.out"
    fail=$((fail + 1))
fi
# A change made from outside while the register is watched. The adapter is
# one process's at a time, so the write is tried until it lands between two
# samples; bounded, so a watch that never lets go cannot hang the test.
"$X" --no-log watch read --address 0x45 --reg 0x20 --size 4 --count 25 --interval 100ms > "$wd/change.out" 2>&1 &
watcher=$!
sleep 0.8
tries=0
until "$X" write --address 0x45 --reg 0x20 --data 1122aa44 >/dev/null 2>&1; do
    tries=$((tries + 1))
    [ "$tries" -ge 50 ] && break
    sleep 0.03
done
wait "$watcher"
rc=$?
if [ "$tries" -lt 50 ] && [ "$rc" = 0 ] &&
   grep -q -E '^[0-9:.]+  data_hex=11223344  size=4$' "$wd/change.out" &&
   grep -q -E '^[0-9:.]+  data_hex=1122aa44  size=4$' "$wd/change.out" &&
   grep -q -E '^samples=25  changes=1  errors=0  duration=' "$wd/change.out" &&
   [ "$(grep -c 'data_hex=' "$wd/change.out")" = 2 ]; then
    echo "ok   watch: a change gets a line of its own, with its time"
    pass=$((pass + 1))
else
    echo "FAIL watch: a change gets a line of its own, with its time: rc=$rc, tries=$tries"
    sed 's/^/     | /' "$wd/change.out"
    fail=$((fail + 1))
fi
# Ctrl+C stops a watch between two samples. A Windows console gets Ctrl+C
# as an event a script cannot send, so only POSIX is checked.
case "$(uname -s)" in
    Linux* | Darwin*)
        "$X" --no-log watch vcc --interval 200ms > "$wd/int.out" 2>&1 &
        watcher=$!
        sleep 0.7
        kill -INT "$watcher" 2>/dev/null
        wait "$watcher"
        rc=$?
        if [ "$rc" = 130 ] && grep -q -E '^samples=[0-9]+  changes=0  errors=0  duration=' "$wd/int.out"; then
            echo "ok   Ctrl+C stops a watch with its summary (exit code 130)"
            pass=$((pass + 1))
        else
            echo "FAIL Ctrl+C stops a watch with its summary: rc=$rc, want 130"
            sed 's/^/     | /' "$wd/int.out"
            fail=$((fail + 1))
        fi
        ;;
    *) echo "skip Ctrl+C stops a watch: this platform cannot send SIGINT to the executable" ;;
esac
rm -rf "$wd"
shell_check "watch in the shell takes the session address" 'every 30ms.*data_hex=1122  size=2.*samples=2  changes=0' \
    "addr 0x45" "watch read 0x20 2 --count 2 --interval 30ms"
shell_check "watch in the shell refuses a write" "read-only commands only.*\(exit code 2\)" "watch slave write aa"
# Leave the register as the earlier sections had it.
"$X" write --address 0x45 --reg 0x20 --data 11223344 >/dev/null 2>&1

echo "== SPI loopback (D0 <-> D1)"
check "8-bit words"                      0 'rx_hex=a55ac35c  rx_bytes=4'     spi --tx a55ac35c --rx 4
check "16-bit words"                     0 'rx_hex=a55ac35c  rx_bytes=4'     spi --tx a55ac35c --rx 4 --bits 16
check "32-bit words"                     0 'rx_hex=a55ac35c  rx_bytes=4'     spi --tx a55ac35c --rx 4 --bits 32
check "50 kHz"                           0 'rx_hex=00ff  rx_bytes=2'         spi --tx 00ff --rx 2 --hz 50000
check "10 MHz (--hz 10M)"                0 'rx_hex=00ff  rx_bytes=2'         spi --tx 00ff --rx 2 --hz 10M
check "40 MHz"                           0 'rx_hex=00ff  rx_bytes=2'         spi --tx 00ff --rx 2 --hz 40000000
check "mode 3 (cpol=1, cpha=1)"          0 'rx_hex=0f  rx_bytes=1'           spi --tx 0f --rx 1 --cpol 1 --cpha 1
check "LSB first"                        0 'rx_hex=01  rx_bytes=1'           spi --tx 01 --rx 1 --lsb
check "short long-send is direct"        0 'words=2;;transfer=direct'        spitx --tx deadbeef --bits 16
check "spitx example: two 16-bit words" 0 'words=2;;transfer=direct'        spitx --tx a55a5a5a --bits 16
check "spitx example: 10 MHz"           0 'words=1;;transfer=direct'        spitx --tx a55a --bits 16 --hz 10M
hex=$(printf 'a5%.0s' $(seq 1 512))
check "512-byte long-send is staged"     0 'words=512;;transfer=staged'      spitx --tx "$hex" --bits 8
check "its completion record"            0 'State +done_ok;;Total bytes +512;;Received bytes +512;;Result +0' spist
check "a direct send after it"           0 'transfer=direct'                 spitx --tx deadbeef --bits 16
check "the direct send left that record" 0 'State +done_ok;;Total bytes +512;;Received bytes +512' spist
check "spi abort"                        0 'aborted'                         spistop

echo "== VCC off and on again"
vcc_may_be_off=1
check "VCC off"                          0 'Output +no'                      vcc --off
check "transfer without power"           1 'firmware_status=11 \(NO_POWER\);;vcc --on' i2c --address 0x45 --rx 4
recovery_fail=$fail
check "VCC on, persisted"                0 'Output +yes;;Persisted +yes'     vcc --on --persist
if [ "$fail" -eq "$recovery_fail" ]; then vcc_may_be_off=0; fi
check "bus alive again"                  0 'found=1  addresses=0x45'          scan

echo "== recovery"
recovery_fail=$fail
check "reset ch2"                        0 'ch2 reset'                       recover --channel 2 --action reset
check "abort ch2"                        0 'ch2 aborted'                     recover --channel 2 --action abort
check "ch2 is a master again"            0 'found=0  addresses='              scan --channel 2
if [ "$fail" -eq "$recovery_fail" ]; then ch2_dirty=0; fi

echo
echo "passed $pass, failed $fail"
[ "$fail" -eq 0 ]
