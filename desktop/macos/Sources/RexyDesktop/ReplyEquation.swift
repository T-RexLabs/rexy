import SwiftUI

/// A small display-math subset. Never evaluate TeX commands. If any token is
/// unsupported, keep the entire original example as selectable source.
struct ReplyEquation {
    let source: String
    let display: AttributedString

    private static let symbols = [
        "alpha": "α", "beta": "β", "gamma": "γ", "delta": "δ", "Delta": "Δ",
        "theta": "θ", "lambda": "λ", "mu": "μ", "pi": "π", "sigma": "σ", "omega": "ω",
        "cdot": "⋅", "times": "×", "div": "÷", "pm": "±", "infty": "∞",
        "le": "≤", "leq": "≤", "ge": "≥", "geq": "≥", "ne": "≠", "neq": "≠",
        "approx": "≈", "to": "→", "rightarrow": "→"
    ]

    init?(_ source: String, size: CGFloat) {
        guard source.utf8.count <= 512 else { return nil }
        var rest = source.trimmingCharacters(in: .whitespacesAndNewlines)[...]
        guard !rest.isEmpty else { return nil }
        var result = AttributedString()
        var plain = ""
        var canAttach = false
        while let character = rest.popFirst() {
            if character == "\\" {
                let name = rest.prefix(while: \.isLetter)
                guard let symbol = Self.symbols[String(name)] else { return nil }
                plain += symbol
                rest = rest.dropFirst(name.count)
                canAttach = true
            } else if character == "^" || character == "_" {
                guard canAttach, let start = rest.popFirst() else { return nil }
                let script: String
                if start == "{" {
                    guard let end = rest.firstIndex(of: "}") else { return nil }
                    script = String(rest[..<end])
                    rest = rest[rest.index(after: end)...]
                } else {
                    guard start.isLetter || start.isNumber else { return nil }
                    script = String(start)
                }
                guard script.wholeMatch(of: #/[a-zA-Z0-9+()=-]{1,24}/#) != nil else { return nil }
                result.append(AttributedString(plain))
                plain = ""
                var raised = AttributedString(script)
                raised.font = .system(size: size * 0.84, design: .serif)
                raised.baselineOffset = character == "^" ? size * 0.5 : -size * 0.25
                result.append(raised)
                canAttach = false
            } else {
                guard character.isNumber || character.isLetter || " +-=*/().,[]<>|".contains(character) else { return nil }
                plain.append(character)
                canAttach = character.isLetter || character.isNumber || ")]".contains(character)
            }
        }
        result.append(AttributedString(plain))
        self.source = source
        self.display = result
    }
}

struct EquationView: View {
    let equation: ReplyEquation
    let size: CGFloat
    @State private var showSource = false

    var body: some View {
        VStack(spacing: 8) {
            HStack {
                Button(showSource ? "Equation" : "Source") { showSource.toggle() }
                    .buttonStyle(ControlStyle(size: .compact))
                Spacer()
                CopyCodeButton(source: equation.source)
            }.font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            if showSource {
                Text(verbatim: equation.source).font(FlightDeck.TypeScale.code).textSelection(.enabled)
            } else {
                Text(equation.display).font(.system(size: size * 1.3, design: .serif))
                    .textSelection(.enabled).fixedSize(horizontal: false, vertical: true).padding(.vertical, 8)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Text(verbatim: equation.source))
            }
        }.padding(12).background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
    }
}
