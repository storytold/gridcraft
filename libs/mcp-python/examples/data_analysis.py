#!/usr/bin/env python3
"""Data analysis example using the GridCraft control-channel client."""

import random
from datetime import datetime, timedelta
from pathlib import Path

from gridcraft_mcp import GridCraftClient


def generate_sample_data():
    """Generate sample sales data as a 2-D table."""
    products = ["Laptop", "Phone", "Tablet", "Monitor", "Keyboard"]
    regions = ["North", "South", "East", "West"]

    data = [["Date", "Product", "Region", "Sales", "Profit"]]
    start_date = datetime(2024, 1, 1)
    for i in range(100):
        date = start_date + timedelta(days=i % 30)
        product = products[i % len(products)]
        region = regions[i % len(regions)]
        sales = random.randint(50, 500)
        profit = round(sales * random.uniform(0.2, 0.4), 2)
        data.append(
            [date.strftime("%Y-%m-%d"), product, region, sales, profit]
        )
    return data


def main() -> int:
    print("GridCraft Python client - data analysis")
    print("=" * 60)

    try:
        with GridCraftClient(port=7979) as client:
            client.new_workbook()

            data = generate_sample_data()
            client.write_range("A1:E101", data)
            print(f"Wrote {len(data) - 1} data rows")

            table_info = client.create_table(
                range="A1:E101", name="SalesData", header=True
            )
            print(f"Table created: {table_info.get('table')}")

            client.sort_range(
                range="A1:E101",
                keys=["D desc"],
                header=True,
                sheet="Sheet1",
            )
            print("Data sorted by sales (descending)")

            total_sales = client.evaluate_formula("=SUM(D2:D101)")
            total_profit = client.evaluate_formula("=SUM(E2:E101)")
            avg_sales = client.evaluate_formula("=AVERAGE(D2:D101)")
            max_sales = client.evaluate_formula("=MAX(D2:D101)")
            min_sales = client.evaluate_formula("=MIN(D2:D101)")
            print("\nSales statistics:")
            print(f"  Total sales: {total_sales}")
            print(f"  Total profit: {total_profit}")
            print(f"  Average sale: {avg_sales}")
            print(f"  Maximum sale: {max_sales}")
            print(f"  Minimum sale: {min_sales}")

            client.add_conditional_format(
                "D2:D101",
                {"type": "top10", "rank": 10, "preset": "lightRedFill"},
            )
            print("Highlighted the top 10 sales")

            client.write_range(
                "G1:H1", [["Metric", "Value"]]
            )
            metrics = [
                ["Total Sales", total_sales],
                ["Total Profit", total_profit],
                ["Average Sale", avg_sales],
                ["Max Sale", max_sales],
                ["Min Sale", min_sales],
            ]
            client.write_range("G2:H6", metrics)
            client.format_range("G1:H1", bold=True)
            client.format_range("H2:H6", number_format="Currency")
            print("Summary table created")

            chart = client.insert_chart(
                range="A1:E101",
                chart_type="column",
                title="Sales by Product",
            )
            print(f"Chart created: {chart.get('chart')}")

            csv_path = Path.cwd() / "sales_analysis.csv"
            client.export_csv(csv_path)
            print(f"Exported sheet to {csv_path}")

            timestamp = datetime.now().strftime("%Y%m%d_%H%M%S")
            output = Path.cwd() / f"sales_analysis_{timestamp}.xlsx"
            client.save_workbook(output)
            print(f"Workbook saved as {output}")

        return 0
    except Exception as exc:  # noqa: BLE001 - example reports the failure
        print(f"Error: {exc}")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
