#!/usr/bin/env python3
"""Automation example using the GridCraft control-channel client."""

from pathlib import Path

from gridcraft_mcp import GridCraftClient


def create_monthly_report(client: GridCraftClient, month: str, year: int, sales_data):
    """Create a monthly sales report in a new workbook."""
    print(f"\nCreating {month} {year} report...")

    client.new_workbook()

    headers = ["Date", "Product", "Region", "Sales", "Profit", "Margin %"]
    client.write_range("A1:F1", [headers])

    rows = []
    for date, product, region, sales, profit in sales_data:
        margin = (profit / sales) * 100 if sales > 0 else 0
        rows.append([date, product, region, sales, profit, round(margin, 1)])
    if rows:
        client.write_range(f"A2:F{len(rows) + 1}", rows)

    table_name = f"{month}_{year}_Sales"
    table_info = client.create_table(
        range=f"A1:F{max(len(rows) + 1, 2)}",
        name=table_name,
        header=True,
    )
    print(f"Table created: {table_info.get('table')}")

    last_row = max(len(rows) + 1, 2)
    total_sales = client.evaluate_formula(f"=SUM(D2:D{last_row})")
    total_profit = client.evaluate_formula(f"=SUM(E2:E{last_row})")
    avg_margin = client.evaluate_formula(f"=AVERAGE(F2:F{last_row})")

    summary = [
        ["Report Summary", ""],
        ["Period", f"{month} {year}"],
        ["Total Sales", total_sales],
        ["Total Profit", total_profit],
        ["Average Margin", avg_margin],
    ]
    client.write_range("H1:I5", summary)
    client.format_range("H1:I1", bold=True)
    client.format_range("I3:I4", number_format="Currency")
    client.format_range("I5", number_format="0.00")

    chart = client.insert_chart(
        range=f"A1:F{last_row}",
        chart_type="column",
        title=f"Sales by Product - {month} {year}",
    )
    print(f"Chart created: {chart.get('chart')}")

    filename = Path.cwd() / f"{month.lower()}_{year}_sales_report.xlsx"
    client.save_workbook(filename)
    print(f"Report created: {filename}")
    return filename


def main() -> int:
    data = {
        "January": [
            ["2024-01-01", "Laptop", "North", 150, 45],
            ["2024-01-02", "Phone", "South", 200, 60],
            ["2024-01-03", "Tablet", "East", 120, 36],
        ],
        "February": [
            ["2024-02-01", "Laptop", "North", 180, 54],
            ["2024-02-02", "Phone", "South", 190, 57],
            ["2024-02-03", "Tablet", "East", 130, 39],
        ],
        "March": [
            ["2024-03-01", "Laptop", "North", 200, 60],
            ["2024-03-02", "Phone", "South", 210, 63],
            ["2024-03-03", "Tablet", "East", 140, 42],
        ],
    }

    try:
        with GridCraftClient(port=7979) as client:
            print("Starting automated report generation...")
            reports = []
            for month, sales_data in data.items():
                reports.append(
                    create_monthly_report(client, month, 2024, sales_data)
                )

            print("\nCreating quarterly summary...")
            client.new_workbook()
            client.write_range(
                "A1:C1", [["Month", "Total Sales", "Total Profit"]]
            )
            summary_rows = []
            for index, (month, sales_data) in enumerate(data.items(), start=2):
                total_sales = sum(record[3] for record in sales_data)
                total_profit = sum(record[4] for record in sales_data)
                summary_rows.append([month, total_sales, total_profit])
            client.write_range("A2:C4", summary_rows)
            client.set_cell("A5", "Quarter Total")
            client.set_cell("B5", "=SUM(B2:B4)")
            client.set_cell("C5", "=SUM(C2:C4)")
            client.format_range("B2:C5", number_format="Currency")
            client.format_range("A5:C5", bold=True)

            quarterly_report = Path.cwd() / "Q1_2024_Summary.xlsx"
            client.save_workbook(quarterly_report)
            reports.append(quarterly_report)

            print(f"Quarterly summary created: {quarterly_report}")
            print(f"Generated {len(reports)} reports")
    except Exception as exc:  # noqa: BLE001 - example reports the failure
        print(f"Error: {exc}")
        return 1

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
