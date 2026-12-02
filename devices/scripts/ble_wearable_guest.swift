// Exercise the FR8029D unprovisioned rev2 service on an actual CoreBluetooth connection.
// The separate lab echo after each silent interval confirms the central can receive notifications.
import CoreBluetooth
import Foundation

private func id(_ prefix: String) -> CBUUID {
    CBUUID(string: prefix + "-7FF7-48B0-A64E-D6EBC735B251")
}

final class GuestTrial: NSObject, CBCentralManagerDelegate, CBPeripheralDelegate {
    enum Step { case scanning, connecting, discovering, controlCCCD, dataDenial, challenge, battery, quiet, echoCCCD, echo, disconnect }
    let checkDataDenial: Bool
    let marker: Data
    let service = id("2F8029F0"), writeID = id("2F8029F1"), controlID = id("2F8029F2"), dataID = id("2F8029F3")
    let echoService = id("2F8029D0"), echoID = id("2F8029D1")
    var step = Step.scanning { didSet { print("round=\(round) step=\(step)"); fflush(stdout) } }
    var manager: CBCentralManager!
    var target: CBPeripheral?
    var peerID: UUID?
    var chars = [CBUUID: CBCharacteristic]()
    var round = 1
    var echoAck = false
    var echoReceived = false
    var echoBytes: Data { Data("WEARABLE-GUEST-0\(round)".utf8) }

    init(freeRTOS: Bool, checkDataDenial: Bool) {
        self.checkDataDenial = checkDataDenial
        marker = Data([0xff, 0xff, 2, freeRTOS ? 0xcf : 0xce, 0x80, 0x29, 1, 0x25, 0xc3])
        super.init()
        manager = CBCentralManager(delegate: self, queue: .main)
    }
    func stop(_ reason: String) -> Never {
        print("FAIL round=\(round) step=\(step) \(reason)")
        if let target { manager.cancelPeripheralConnection(target) }
        exit(1)
    }
    func centralManagerDidUpdateState(_ central: CBCentralManager) {
        if central.state == .poweredOn { central.scanForPeripherals(withServices: nil) }
        else if central.state != .unknown && central.state != .resetting { stop("Bluetooth state \(central.state)") }
    }
    func centralManager(_ central: CBCentralManager, didDiscover p: CBPeripheral, advertisementData a: [String: Any], rssi: NSNumber) {
        guard step == .scanning, a[CBAdvertisementDataManufacturerDataKey] as? Data == marker,
              peerID == nil || p.identifier == peerID else { return }
        peerID = p.identifier
        target = p
        step = .connecting
        central.stopScan()
        p.delegate = self
        central.connect(p)
    }
    func centralManager(_ central: CBCentralManager, didFailToConnect p: CBPeripheral, error: Error?) { stop("Connection failed \(String(describing: error))") }
    func centralManager(_ central: CBCentralManager, didConnect p: CBPeripheral) {
        step = .discovering
        p.discoverServices(nil)
    }
    func peripheral(_ p: CBPeripheral, didDiscoverServices error: Error?) {
        guard error == nil, let services = p.services,
              let wearable = services.first(where: { $0.uuid == service }),
              services.contains(where: { $0.uuid == echoService }) else { stop("Services missing: \(String(describing: error)); \(p.services?.map { $0.uuid.uuidString } ?? [])") }
        p.discoverCharacteristics([writeID, controlID, dataID], for: wearable)
    }
    func peripheral(_ p: CBPeripheral, didDiscoverCharacteristicsFor s: CBService, error: Error?) {
        guard step == .discovering else { return } // CoreBluetooth can repeat cached callbacks.
        guard error == nil else { stop("Characteristic discovery error \(String(describing: error))") }
        // MacOS can include additional previously discovered characteristics, so
        // only require the four specific value handles this trial will use.
        for c in s.characteristics ?? [] where [writeID,controlID,dataID,echoID].contains(c.uuid) { chars[c.uuid] = c }
        if s.uuid == service, chars[echoID] == nil,
           let echo = p.services?.first(where: { $0.uuid == echoService }) {
            p.discoverCharacteristics([echoID], for: echo)
            return
        }
        guard [writeID,controlID,dataID,echoID].allSatisfy({ chars[$0] != nil }) else { return }
        guard chars[writeID]?.properties == .write,
              chars[controlID]?.properties == .notify,
              chars[dataID]?.properties == .notify,
              let control = chars[controlID] else { stop("Wearable characteristic properties") }
        step = .controlCCCD
        p.setNotifyValue(true, for: control)
    }
    func peripheral(_ p: CBPeripheral, didUpdateNotificationStateFor ch: CBCharacteristic, error: Error?) {
        switch (step, ch.uuid) {
        case (.controlCCCD, controlID):
            guard error == nil, ch.isNotifying else { stop("Control CCCD failed") }
            if checkDataDenial, let data = chars[dataID] {
                step = .dataDenial
                p.setNotifyValue(true, for: data)
            } else {
                sendChallenge(p)
            }
        case (.dataDenial, dataID):
            // CoreBluetooth may surface a link-security error while the peer's
            // ATT_ERROR_RSP on the same write carries insufficient authorization.
            // Keep the observed App code in the log for comparison with SWD.
            let denied = [CBATTError.Code.insufficientAuthorization.rawValue,
                          CBATTError.Code.insufficientEncryption.rawValue]
            guard let att = error as NSError?, att.domain == CBATTErrorDomain,
                  denied.contains(att.code), !ch.isNotifying else {
                stop("Protected data subscription was not denied as expected: notifying=\(ch.isNotifying) error=\(String(describing: error))")
            }
            print("round=\(round) dataSubscriptionDenied=true appDomain=\(att.domain) appCode=\(att.code)")
            sendChallenge(p)
        case (.echoCCCD, echoID):
            guard error == nil, ch.isNotifying else { stop("Independent echo CCCD failed") }
            step = .echo
            p.writeValue(echoBytes, for: ch, type: .withResponse)
        default: stop("Unexpected CCCD callback")
        }
    }
    func sendChallenge(_ p: CBPeripheral) {
        guard let writer = chars[writeID] else { stop("Missing control writer") }
        step = .challenge
        p.writeValue(Data([0,1] + Array(UInt8(0x10)...UInt8(0x1f)) + [0x8a]), for: writer, type: .withResponse)
    }
    func peripheral(_ p: CBPeripheral, didWriteValueFor ch: CBCharacteristic, error: Error?) {
        guard error == nil else { stop("Write failed \(String(describing: error))") }
        switch (step, ch.uuid) {
        case (.challenge, writeID):
            step = .battery
            p.writeValue(Data([1,2,0x1b]), for: ch, type: .withResponse)
        case (.battery, writeID):
            step = .quiet
            DispatchQueue.main.asyncAfter(deadline: .now() + 5) { [self] in
                guard step == .quiet, let echo = chars[echoID] else { stop("Unexpected session state") }
                step = .echoCCCD
                p.setNotifyValue(true, for: echo)
            }
        case (.echo, echoID):
            echoAck = true
            finishEcho(p)
        default: stop("Unexpected Write Response")
        }
    }
    func peripheral(_ p: CBPeripheral, didUpdateValueFor ch: CBCharacteristic, error: Error?) {
        guard step == .echo, ch.uuid == echoID, error == nil, ch.value == echoBytes else { stop("Unexpected notification on \(ch.uuid)") }
        echoReceived = true
        finishEcho(p)
    }
    func finishEcho(_ p: CBPeripheral) {
        guard echoAck && echoReceived else { return }
        step = .disconnect
        manager.cancelPeripheralConnection(p)
    }
    func centralManager(_ central: CBCentralManager, didDisconnectPeripheral p: CBPeripheral, error: Error?) {
        guard step == .disconnect, error == nil else { stop("Unexpected disconnect") }
        print("PASS round=\(round) controlSubscribed=true guestWrites=2 silentSeconds=5 independentEcho=true")
        if round == 2 { exit(0) }
        round += 1
        chars.removeAll()
        echoAck = false
        echoReceived = false
        step = .scanning
        central.scanForPeripherals(withServices: nil)
    }
}
let args = Array(CommandLine.arguments.dropFirst())
guard Set(args).count == args.count, Set(args).isSubset(of: ["--freertos", "--check-data-denial"]) else {
    print("Usage: ble_wearable_guest [--freertos] [--check-data-denial]")
    exit(2)
}
let trial = GuestTrial(freeRTOS: args.contains("--freertos"), checkDataDenial: args.contains("--check-data-denial"))
DispatchQueue.main.asyncAfter(deadline: .now() + 90) { trial.stop("Timeout") }
RunLoop.main.run()
