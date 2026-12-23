"""Exceptions raised by the GridCraft control-channel client."""


class GridCraftError(Exception):
    """Base exception for all GridCraft client errors."""


class ConnectionError(GridCraftError):
    """Raised when connecting or authenticating to GridCraft fails."""


class CommandError(GridCraftError):
    """Raised when GridCraft returns an ``ok: false`` reply.

    Attributes:
        message: Error message from the server.
        command: Method or command that failed.
        response: Full reply payload from the server.
    """

    def __init__(self, message: str, command: str, response: dict = None) -> None:
        super().__init__(message)
        self.command = command
        self.response = response or {}

    def __str__(self) -> str:
        base = super().__str__()
        if self.response:
            return f"{base}\nResponse: {self.response}"
        return base


class RangeError(GridCraftError):
    """Raised when a range specification is invalid."""


class SheetError(GridCraftError):
    """Raised when a sheet operation fails."""


class FileError(GridCraftError):
    """Raised when a file operation fails."""


class FormulaError(GridCraftError):
    """Raised when formula evaluation fails."""
