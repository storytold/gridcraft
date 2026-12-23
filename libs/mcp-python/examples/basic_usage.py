#!/usr/bin/env python3
"""Basic usage example for the GridCraft control-channel client."""

from pathlib import Path

from gridcraft_mcp import GridCraftClient


def main() -> int:
    print("GridCraft Python client - basic usage")
    print("=" * 60)

    try:
        with GridCraftClient(port=7979) as client:
            print("Connected to GridCraft")

            client.new_workbook()
            client.set_cell("A1", "Product")
            client.set_cell("B1", "Sales")
            client.set_cell("C1", "Profit")
            client.set_cell("A2", "Widget A")
            client.set_cell("B2", 100)
            client.set_cell("C2", 30)
            client.set_cell("A3", "Widget B")
            client.set_cell("B3", 150)
            client.set_cell("C3", 45)
            client.set_cell("A4", "Widget C")
            client.set_cell("B4", 200)
            client.set_cell("C4", 60)

            print("\nSheet content:")
            for row in client.read_range("A1:C4"):
                print(f"  {row}")

            total_sales = client.evaluate_formula("=SUM(B2:B4)")
            total_profit = client.evaluate_formula("=SUM(C2:C4)")
            avg_profit = client.evaluate_formula("=AVERAGE(C2:C4)")
            print(f"\nTotal sales: {total_sales}")
            print(f"Total profit: {total_profit}")
            print(f"Average profit: {avg_profit}")

            client.format_range("B2:B4", number_format="Currency")
            client.format_range("C2:C4", number_format="Currency")
            client.format_range("A1:C1", bold=True)

            chart = client.insert_chart(
                range="A1:C4",
                chart_type="column",
                title="Sales and Profit by Product",
            )
            print(f"\nChart created: {chart.get('chart')}")

            output = Path.cwd() / "basic_example.xlsx"
            client.save_workbook(output)
            print(f"Workbook saved as {output}")

        print("\nAll operations completed successfully")
        return 0
    except Exception as exc:  # noqa: BLE001 - example reports the failure
        print(f"Error: {exc}")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
