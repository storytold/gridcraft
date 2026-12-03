#!/usr/bin/env bash
set -euo pipefail

shared=shared-print/crates/print/examples/print_acceptance/cups_capture.sh
anchor='timeout 20s "$harness" list | tee "$results/discovery.log"'
grep -Fxq "$anchor" "$shared"
awk -v anchor="$anchor" '$0 == anchor { exit } { print }' "$shared" >"$RUNNER_TEMP/gridcraft-cups-setup.sh"
source "$RUNNER_TEMP/gridcraft-cups-setup.sh" "$1" "$PWD/gridcraft-print-output"

timeout 20s lpadmin -h "$CUPS_SERVER" -d "$queue"
test -z "$(timeout 10s lpstat -W all -o "$queue")"
sudo -n test ! -e "$capture"
sudo -n install -m 0600 /dev/null "$capture"
GRIDCRAFT_PRIVATE_CUPS=1 timeout 90s "$harness" --test-threads=1 --nocapture selected_queue_legal_paper_and_page_range_reach_the_private_cups_file |
    tee "$results/app.log"
mapfile -t receipts < <(sed -nE 's/^.*GRIDCRAFT_RECEIPT=.*(craft-print-capture-[0-9]+).*$/\1/p' "$results/app.log")
[[ ${#receipts[@]} == 1 ]]
job_id=${receipts[0]}
for elapsed in {1..60}; do
    timeout 10s lpstat -W completed -o "$queue" >"$results/completed-jobs.log"
    if awk -v id="$job_id" '$1 == id { seen=1 } END { exit !seen }' "$results/completed-jobs.log" && sudo -n test -s "$capture"; then
        sudo -n cat -- "$capture" >"$results/captured.pdf"
        break
    fi
    sleep 1
done
timeout 10s lpstat -W all -o "$queue" >"$results/all-jobs.log"
[[ $(awk '{print $1}' "$results/all-jobs.log") == "$job_id" ]]
pdfinfo "$results/captured.pdf" >"$results/captured.pdfinfo"
pdftotext -layout "$results/captured.pdf" "$results/captured.txt"
grep -Eq '^Pages: +1$' "$results/captured.pdfinfo"
grep -Eq '^Page size: +612 x 1008 pts' "$results/captured.pdfinfo"
grep -Fq 'Paper form selected page' "$results/captured.txt"
if grep -Fq 'Paper form first page' "$results/captured.txt"; then
    echo "The unselected worksheet page was printed" >&2
    exit 1
fi
echo "Verified one US Legal sheet with only the second worksheet page from $job_id"
