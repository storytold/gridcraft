#!/usr/bin/env bash
set -euo pipefail

shared=shared-print/crates/print/examples/print_acceptance/cups_capture.sh
anchor='timeout 20s "$harness" list | tee "$results/discovery.log"'
grep -Fxq "$anchor" "$shared"
# libcups fetches the queue's advertised PPD from localhost:631. Give it
# that endpoint on the same disposable scheduler, alongside the private socket.
sudo -n systemctl stop cups.service cups.socket cups.path
test -z "$(ss -ltn 'sport = :631' | tail -n +2)"
awk -v anchor="$anchor" '
  $0 == anchor { exit }
  { print }
  /^Listen \$CUPS_SERVER$/ { print "Listen localhost:631" }
' "$shared" >"$RUNNER_TEMP/gridcraft-cups-setup.sh"
source "$RUNNER_TEMP/gridcraft-cups-setup.sh" "$1" "$PWD/gridcraft-print-output"

timeout 20s lpadmin -h "$CUPS_SERVER" -d "$queue"
test -z "$(timeout 10s lpstat -W all -o "$queue")"
# Give the private printer distinct names with the same Legal geometry. The
# size suffix lets the shared catalog interpret lpoptions on a private socket,
# where it deliberately does not read the host system's PPD directory.
awk '
  { print }
  /^\*(PageSize|PageRegion|ImageableArea|PaperDimension) Legal([/:])/ {
    left = right = $0
    sub(/ Legal[^:]*:/, " qa_left_8.5x14in/Legal left feed:", left)
    sub(/ Legal[^:]*:/, " qa_right_8.5x14in/Legal right feed:", right)
    print left
    print right
  }
' "$work/capture.ppd" >"$work/equal-forms.ppd"
for key in qa_left_8.5x14in qa_right_8.5x14in; do
    grep -Eq "^\*PaperDimension $key[/:]" "$work/equal-forms.ppd"
done
timeout 20s lpadmin -h "$CUPS_SERVER" -p "$queue" -P "$work/equal-forms.ppd"
timeout 20s lpoptions -p "$queue" -l | tee "$results/client-options.log"
for key in qa_left_8.5x14in qa_right_8.5x14in; do
    grep -Fq "$key" "$results/client-options.log"
done

for key in qa_left_8.5x14in qa_right_8.5x14in; do
    case_dir="$results/$key"
    mkdir "$case_dir"
    sudo -n test ! -e "$capture"
    sudo -n install -m 0600 /dev/null "$capture"
    offset=$(wc -l <"$results/scheduler.log")
    GRIDCRAFT_PRIVATE_CUPS=1 GRIDCRAFT_TEST_PAPER="$key" timeout 90s "$harness" \
        --test-threads=1 --nocapture selected_queue_legal_paper_and_page_range_reach_the_private_cups_file | tee "$case_dir/app.log"
    mapfile -t receipts < <(sed -nE 's/^.*GRIDCRAFT_RECEIPT=.*(craft-print-capture-[0-9]+).*$/\1/p' "$case_dir/app.log")
    [[ ${#receipts[@]} == 1 ]]
    job_id=${receipts[0]}
    echo "$job_id" >>"$results/receipts.txt"
    for elapsed in {1..60}; do
        timeout 10s lpstat -W completed -o "$queue" >"$case_dir/completed-jobs.log"
        if awk -v id="$job_id" '$1 == id { seen=1 } END { exit !seen }' "$case_dir/completed-jobs.log" && sudo -n test -s "$capture"; then
            sudo -n cat -- "$capture" >"$case_dir/captured.pdf"
            sudo -n rm -- "$capture"
            break
        fi
        sleep 1
    done
    tail -n "+$((offset + 1))" "$results/scheduler.log" >"$case_dir/ipp.log"
    grep -F 'cupsdProcessIPPRequest: media ' "$case_dir/ipp.log" | grep -Fq "'$key'"
    pdfinfo "$case_dir/captured.pdf" >"$case_dir/captured.pdfinfo"
    pdftotext -layout "$case_dir/captured.pdf" "$case_dir/captured.txt"
    grep -Eq '^Pages: +1$' "$case_dir/captured.pdfinfo"
    grep -Eq '^Page size: +612 x 1008 pts' "$case_dir/captured.pdfinfo"
    grep -Fq 'Paper form selected page' "$case_dir/captured.txt"
    if grep -Fq 'Paper form first page' "$case_dir/captured.txt"; then
        echo "The unselected worksheet page was printed" >&2
        exit 1
    fi
    echo "Verified $key in the scheduler request, one Legal sheet and only the selected worksheet page from $job_id"
done
timeout 10s lpstat -W all -o "$queue" >"$results/all-jobs.log"
diff -u <(sort "$results/receipts.txt") <(awk '{print $1}' "$results/all-jobs.log" | sort)
