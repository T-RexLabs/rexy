# Bundled third-party components

The workspace task checker's generated C source includes runtime code from Bend 2.0.40, copyright 2026 HigherOrderCO. The repository builds that source into the TUI task checker and the platform evaluator. The upstream Apache 2.0 license is provided with the generated source. [Bend release](https://github.com/bendlang/bend/releases/tag/v2.0.40) · [Bend license](contracts/workspace-task/BEND-LICENSE.txt)

The platform includes DM Sans and Instrument Serif under the SIL Open Font License 1.1. Their complete license and copyright notices are stored with the fonts. [DM Sans notice](crates/rexy-platform/web/fonts/dm-sans.OFL.txt) · [Instrument Serif notice](crates/rexy-platform/web/fonts/instrument-serif.OFL.txt)

The optional macOS development guest includes the official Go 1.27.3 distribution. Its unmodified license and patent notices remain with the toolchain under `/opt/rexy/go`. [Go license](https://go.dev/LICENSE) · [Release downloads](https://go.dev/dl/)
