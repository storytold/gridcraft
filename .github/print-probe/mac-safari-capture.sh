#!/usr/bin/env bash
# Only a disposable hosted Mac with a single, newly created loopback queue may print.
set -euo pipefail
[[ $(uname) == Darwin && ${GITHUB_ACTIONS:-} == true ]]
export LC_ALL=C
export SAFARI_IPP_QUEUE="CraftSafari_${GITHUB_RUN_ID}_${GITHUB_RUN_ATTEMPT}"
export SAFARI_IPP_SPOOL
SAFARI_IPP_SPOOL=$(mktemp -d "$RUNNER_TEMP/safari-ipp.XXXXXXXX")
results="$PWD/browser-capture"
mkdir -p "$results"
existing=$(/usr/bin/lpstat -p 2>/dev/null || true)
if [[ -n "$existing" ]]; then
    echo "Safari verification requires an empty printer list before setting the loopback destination." >&2
    printf '%s\n' "$existing" >"$results/existing-queues.log"
    exit 1
fi
port=$("$1" -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
uri="ipp://localhost:$port/ipp/print"
prefix=$(brew --prefix cups)
attributes="$prefix/share/cups/ipptool/get-printer-attributes.test"
[[ -r "$attributes" ]] || attributes=/usr/share/cups/ipptool/get-printer-attributes.test
[[ -r "$attributes" ]]
"$prefix/bin/ippeveprinter" -r off -n localhost -p "$port" -d "$SAFARI_IPP_SPOOL" -k -s 20,10 -f application/pdf -v "$SAFARI_IPP_QUEUE" >"$results/ipp-printer.log" 2>&1 &
server=$!
created=false
cleanup() {
    if "$created"; then sudo -n /usr/sbin/lpadmin -x "$SAFARI_IPP_QUEUE" || true; fi
    kill "$server" 2>/dev/null || true
    wait "$server" 2>/dev/null || true
}
trap cleanup EXIT
for attempt in {1..20}; do
    if "$prefix/bin/ipptool" -T 2 "$uri" "$attributes" >"$results/attributes.log" 2>&1; then break; fi
    kill -0 "$server"
    sleep 1
done
"$prefix/bin/ipptool" -tv -T 3 "$uri" "$attributes" >"$results/attributes.log" 2>&1
sudo -n /usr/sbin/lpadmin -p "$SAFARI_IPP_QUEUE" -E -v "$uri" -m everywhere -o printer-is-shared=false
created=true
sudo -n /usr/sbin/lpadmin -d "$SAFARI_IPP_QUEUE"
/usr/bin/lpstat -v | tee "$results/device.log"
[[ $(cat "$results/device.log") == "device for $SAFARI_IPP_QUEUE: $uri" ]]
/usr/bin/lpstat -d | tee "$results/default.log"
grep -Fxq "system default destination: $SAFARI_IPP_QUEUE" "$results/default.log"
status=0
"$1" .github/print-probe/safari.py 2>&1 | tee "$results/safari.log" || status=$?
ls -la "$SAFARI_IPP_SPOOL" >"$results/spool-files.log"
exit "$status"
