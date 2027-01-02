"""Keep the desktop sRGB roles in sync with the Flight Deck preset."""
import re
from pathlib import Path

here = Path(__file__).resolve().parent
palette = (here.parents[1] / "terminal/rexy-tui/src/theme/palette.rs").read_text()
flight = palette.split("fn flight_deck()", 1)[1].split("}", 1)[0]
swift = (here / "Sources/RexyDesktop/FlightDeck.swift").read_text()
roles = dict(re.findall(r"static let (\w+) = color\(0x([0-9A-F]{6})\)", swift))
expected = {}
for name, red, green, blue in re.findall(r"(\w+): Rgb\((\d+), (\d+), (\d+)\)", flight):
    key = re.sub(r"_(.)", lambda match: match[1].upper(), name)
    expected[key] = bytes(map(int, (red, green, blue))).hex().upper()

if not expected or roles != expected:
    raise SystemExit(f"Flight Deck mismatch. TUI {expected!r}, desktop {roles!r}")
print(f"Verified {len(roles)} Flight Deck roles.")
