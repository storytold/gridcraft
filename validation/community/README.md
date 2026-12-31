# Community overview demonstration

Overview.bas is an original synthetic macro, MIT OR Apache-2.0, written for the
v63 contribution presentation from the documented APIs in docs/vba-v58.md through
docs/vba-v63.md. It uses invented labels and quantities. No external files, private
workbooks or proprietary application output is used.

Build matching GridCraft and craft-vba, create a NEW expendable workbook, save the
source as module Overview and run Overview.Demo. It writes A1:E15 and creates a
column chart plus data bars. Run once per new workbook; each run creates a chart.
The displayed total is 115, UTF-16 length is 4, byte length is 3 and SLN is 2000.

The screenshots accompanying the PR are captures of this workbook and the actual
GridCraft editor rendered through its existing offscreen harness. They are not
mockups, generated UI artwork or evidence of Windows/Excel acceptance. A matching
AccessKit tree was inspected alongside the captures; that does not certify full
screen-reader behavior.
