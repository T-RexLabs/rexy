#if DEBUG
import SwiftUI

struct TelemetrySettings: View {
    @State private var configuration = TraceConfiguration()
    @State private var address = TraceConfiguration().destination

    var body: some View {
        VStack(alignment: .leading, spacing: FlightDeck.Spacing.row) {
            Text("OpenTelemetry").font(FlightDeck.TypeScale.label)
            Text("Send performance timings and counts to your own collector. Excludes messages, names and file paths.")
                .fixedSize(horizontal: false, vertical: true)
            if configuration.usesEnvironmentDestination {
                Text(configuration.endpoint?.absoluteString ?? "Invalid or empty environment destination")
                    .lineLimit(1).truncationMode(.middle)
                    .help("Set by REXY_DESKTOP_OTEL_ENDPOINT")
            } else {
                HStack {
                    TextField("Collector URL", text: $address)
                        .accessibilityLabel("OpenTelemetry collector URL")
                    Button("Apply", action: save)
                        .disabled(address == configuration.destination || invalid)
                }
                if invalid {
                    Text("Use HTTPS or a local HTTP address without credentials, query or fragment.")
                        .foregroundStyle(FlightDeck.warning)
                }
            }
            if configuration.usesEnvironmentSwitch {
                Text(configuration.enabled ? "Enabled by environment" : "Disabled by environment")
                    .help("Set by REXY_DESKTOP_OTEL_ENABLED")
            } else {
                Toggle("Send performance traces", isOn: Binding(
                    get: { configuration.enabled },
                    set: { enabled in
                        UserDefaults.standard.set(enabled, forKey: TraceConfiguration.enabledKey)
                        reload()
                    }))
                    .disabled(!configuration.enabled && (configuration.endpoint == nil || address != configuration.destination))
            }
            if configuration.enabled && configuration.endpoint == nil {
                Text("No traces sent. Set a valid destination.").foregroundStyle(FlightDeck.warning)
            } else if let delivery = DesktopTelemetry.current?.delivery {
                Text(delivery.status).foregroundStyle(FlightDeck.muted)
            }
        }
        .font(FlightDeck.TypeScale.interface)
    }

    private var invalid: Bool {
        !address.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && TraceConfiguration.resolve(address) == nil
    }

    private func save() {
        guard !invalid else { return }
        let defaults = UserDefaults.standard
        defaults.set(false, forKey: TraceConfiguration.enabledKey)
        address = address.trimmingCharacters(in: .whitespacesAndNewlines)
        defaults.set(address, forKey: TraceConfiguration.destinationKey)
        reload()
    }

    private func reload() {
        configuration = TraceConfiguration()
        DesktopTelemetry.configure(configuration)
        DesktopTelemetry.current?.monitor(NSApp.isActive)
    }
}
#endif
