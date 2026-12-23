#!/usr/bin/env python3
"""Charts and tables example using the GridCraft control-channel client."""

import random
from pathlib import Path

from gridcraft_mcp import GridCraftClient


def generate_financial_data():
    categories = ["Q1 2024", "Q2 2024", "Q3 2024", "Q4 2024"]
    rows = [["Quarter", "Revenue", "Expenses", "Profit"]]
    for category in categories:
        revenue = random.randint(100000, 500000)
        expenses = random.randint(50000, 300000)
        rows.append([category, revenue, expenses, revenue - expenses])
    return rows


def main() -> int:
    print("GridCraft Python client - charts and tables")
    print("=" * 60)

    try:
        with GridCraftClient(port=7979) as client:
            client.new_workbook()
            data = generate_financial_data()
            client.write_range("A1:D5", data)

            table_info = client.create_table(
                range="A1:D5", name="FinancialData", header=True
            )
            print(f"Table created: {table_info.get('table')}")

            client.format_range("B2:D5", number_format="Currency")
            client.format_range("A1:D1", bold=True, fill_color="#DDEBF7")

            client.set_cell("A7", "Financial Dashboard")
            client.format_range("A7:D7", bold=True, font_size=16)

            client.set_cell("A8", "Total Revenue")
            client.set_cell("B8", "=SUM(B2:B5)")
            client.format_range("A8:B8", bold=True)

            chart = client.insert_chart(
                range="A1:D5",
                chart_type="column",
                title="Quarterly Revenue and Expenses",
            )
            print(f"Chart created: {chart.get('chart')}")

            output = Path.cwd() / "charts_and_tables.xlsx"
            client.save_workbook(output)
            print(f"Workbook saved as {output}")

        return 0
    except Exception as exc:  # noqa: BLE001 - example reports the failure
        print(f"Error: {exc}")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
