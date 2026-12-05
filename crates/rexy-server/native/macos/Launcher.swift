import Darwin
import Foundation
import Virtualization

final class VirtualMachineSession: NSObject, VZVirtualMachineDelegate {
    func guestDidStop(_ virtualMachine: VZVirtualMachine) {
        exit(EXIT_SUCCESS)
    }

    func virtualMachine(_ virtualMachine: VZVirtualMachine, didStopWithError error: Error) {
        terminate(error)
    }
}

func terminate(_ error: Error) -> Never {
    FileHandle.standardError.write(Data("Rexy VM: \(error.localizedDescription)\n".utf8))
    exit(EXIT_FAILURE)
}

if CommandLine.arguments == [CommandLine.arguments[0], "--available"] {
    exit(VZVirtualMachine.isSupported ? EXIT_SUCCESS : EXIT_FAILURE)
}
guard (3...4).contains(CommandLine.arguments.count), VZVirtualMachine.isSupported else {
    FileHandle.standardError.write(Data("The native virtual machine is unavailable.\n".utf8))
    exit(EXIT_FAILURE)
}

let boot = VZLinuxBootLoader(kernelURL: URL(fileURLWithPath: CommandLine.arguments[1]))
boot.initialRamdiskURL = URL(fileURLWithPath: CommandLine.arguments[2])
boot.commandLine = "rdinit=/init quiet loglevel=0 panic=1"

let configuration = VZVirtualMachineConfiguration()
configuration.bootLoader = boot
// Loopback in the development guest is private to the VM. Never attach a NIC.
configuration.networkDevices = []
let development = CommandLine.arguments.count == 4
configuration.cpuCount = development ? 4 : 2
configuration.memorySize = UInt64(development ? 6_144 : 1_536) * 1024 * 1024
configuration.entropyDevices = [VZVirtioEntropyDeviceConfiguration()]
if development {
    do {
        let disk = try VZDiskImageStorageDeviceAttachment(
            url: URL(fileURLWithPath: CommandLine.arguments[3]),
            readOnly: false,
            cachingMode: .automatic,
            synchronizationMode: .full
        )
        configuration.storageDevices = [VZVirtioBlockDeviceConfiguration(attachment: disk)]
    } catch {
        terminate(error)
    }
}

let port = VZVirtioConsolePortConfiguration()
port.name = "org.rexy.wire"
port.attachment = VZFileHandleSerialPortAttachment(
    fileHandleForReading: nil,
    fileHandleForWriting: FileHandle.standardOutput
)
let console = VZVirtioConsoleDeviceConfiguration()
console.ports[0] = port
configuration.consoleDevices = [console]

do {
    try configuration.validate()
} catch {
    terminate(error)
}

let session = VirtualMachineSession()
let machine = VZVirtualMachine(configuration: configuration)
machine.delegate = session

// The broker owns the write end of stdin and sends no bytes. EOF also stops the
// VM if the broker is killed before it can cancel the child.
let lifetime = DispatchSource.makeReadSource(fileDescriptor: STDIN_FILENO, queue: .main)
lifetime.setEventHandler {
    var byte: UInt8 = 0
    if read(STDIN_FILENO, &byte, 1) >= 0 {
        exit(EXIT_FAILURE)
    }
}
lifetime.resume()
machine.start { result in
    if case .failure(let error) = result {
        terminate(error)
    }
}
withExtendedLifetime((machine, session, lifetime)) {
    RunLoop.main.run()
}
