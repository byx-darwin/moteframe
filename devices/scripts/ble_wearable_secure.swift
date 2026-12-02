// Mac acceptance for the provisioned wearable service. The App receives only its
// installation credential. Its proof helper uses the same Rust KDF as firmware.
import CoreBluetooth
import Foundation

private func id(_ prefix: String) -> CBUUID {
    CBUUID(string: prefix + "-7FF7-48B0-A64E-D6EBC735B251")
}
private func crc8(_ bytes: [UInt8]) -> UInt8 {
    bytes.reduce(0) { crc, byte in
        var value = crc ^ byte
        for _ in 0..<8 { value = value & 0x80 == 0 ? value << 1 : (value << 1) ^ 7 }
        return value
    }
}
private func frame(_ bytes: [UInt8]) -> Data { Data(bytes + [crc8(bytes)]) }
private func chunkSize(_ request: Int, _ singlePDU: Int) -> Int {
    // CoreBluetooth may report 512 for a queued Write Request. E1 accepts one ATT PDU.
    max(0, min(244, request, singlePDU) - 5)
}
private func dataPayload(_ request: Int, _ singlePDU: Int, cap: Int) -> Int? {
    let available = chunkSize(request, singlePDU)
    guard available >= 15 else { return nil }
    return min(cap, available)
}
private func le(_ value: UInt32) -> [UInt8] {
    withUnsafeBytes(of: value.littleEndian) { Array($0) }
}
private func manifest(_ image: Data) -> Data {
    var crc = UInt32.max
    for byte in image {
        crc ^= UInt32(byte)
        for _ in 0..<8 { crc = (crc >> 1) ^ (crc & 1 == 0 ? 0 : 0xedb88320) }
    }
    return Data([1] + le(UInt32(image.count)) + le(~crc))
}
private func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data(("FAIL " + message + "\n").utf8))
    exit(1)
}
private func log(_ message: String) { print(message); fflush(stdout) }
private enum Phase: String {
    case scan, connect, discover, subscribe, beforeAuth, challenge, proof, battery, grant, data, finish, disconnect
}

private struct FinishRetryEvidence {
    var connections = 0, disconnects = 0, authentications = 0
    var finishSuccesses = 0, ignoredCallbacks = 0
    var dataWrites = 0, dataBytes = 0, largestPayload = 0
    var retryWrites = 0, retryDataWrites = 0
    var onRetry: Bool { connections == 2 }

    mutating func recordOTA(_ value: Data) -> Bool {
        if onRetry {
            retryWrites += 1
            if value.first == 2 { retryDataWrites += 1 }
            return authentications == 2 && retryWrites == 1 && value == Data([3])
        }
        if value.first == 2 {
            guard value.count > 5 else { return false }
            dataWrites += 1
            dataBytes += value.count - 5
            largestPayload = max(largestPayload, value.count - 5)
        }
        return true
    }

    mutating func ignoreFinishSuccess() -> Bool {
        finishSuccesses += 1
        guard connections == 1, finishSuccesses == 1 else { return false }
        ignoredCallbacks += 1
        return true
    }

    func passed(imageBytes: Int) -> Bool {
        connections == 2 && disconnects == 2 && authentications == 2 &&
            finishSuccesses == 2 && ignoredCallbacks == 1 && dataWrites > 0 &&
            dataBytes == imageBytes && retryWrites == 1 && retryDataWrites == 0
    }
}

private final class Trial: NSObject, CBCentralManagerDelegate, CBPeripheralDelegate {
    let wearable = id("2F8029F0"), input = id("2F8029F1"), control = id("2F8029F2")
    let ota = id("2F8029E0"), upload = id("2F8029E1")
    let marker: Data, image: Data, approvedManifest: Data, helper: URL
    let payloadCap: Int
    var credential: URL, installation: [UInt8], upgrade: Bool
    var nextCredential: (URL, [UInt8])?
    var previousNonce: [UInt8]?
    var phase = Phase.scan
    var central: CBCentralManager!
    var peer: CBPeripheral?
    var handles = [CBUUID: CBCharacteristic]()
    var subscriptionRetries = 0
    var ack = false, reply: [UInt8]?
    let traceData = ProcessInfo.processInfo.environment["FR29_TRACE_OTA_DATA"] == "1"
    var acknowledged = 0, pendingEnd = 0, maxChunk = 0
    var replay: FinishRetryEvidence?
    let startedAt = ProcessInfo.processInfo.systemUptime
    var finishRequestedAt = 0.0, ignoredAt = 0.0
    var deadline = ProcessInfo.processInfo.systemUptime + 60

    static func identity(_ credential: URL) throws -> Data {
        let attributes = try FileManager.default.attributesOfItem(atPath: credential.path)
        guard (attributes[.type] as? FileAttributeType) == .typeRegular,
              let mode = attributes[.posixPermissions] as? NSNumber, mode.intValue & 0o077 == 0,
              (attributes[.size] as? NSNumber)?.intValue == 38 else { fail("expected a private 38-byte App credential") }
        let handle = try FileHandle(forReadingFrom: credential)
        defer { try? handle.close() }
        guard let bytes = try handle.read(upToCount: 22), bytes.count == 22 else { fail("short App identity") }
        return bytes
    }
    init(helper: URL, credential: URL, image: Data, upgrade: Bool, next: URL?, retryFinish: Bool) throws {
        guard (36...232*1024).contains(image.count) else { fail("invalid layout-v1 image length") }
        let identity = try Self.identity(credential)
        marker = Data([0xff, 0xff, 2]) + identity.prefix(6)
        installation = Array(identity.dropFirst(6))
        if let next {
            let other = try Self.identity(next)
            guard other.prefix(6) == identity.prefix(6), other != identity else { fail("expected two installations for the same device") }
            nextCredential = (next, Array(other.dropFirst(6)))
        }
        let configured = ProcessInfo.processInfo.environment["WEARABLE_OTA_DATA_CAP"] ?? "239"
        guard let cap = Int(configured), (1...239).contains(cap) else { fail("expected OTA DATA cap in 1...239") }
        payloadCap = cap
        self.helper = helper
        self.credential = credential
        self.upgrade = upgrade
        self.image = image
        replay = retryFinish ? FinishRetryEvidence() : nil
        approvedManifest = manifest(image)
        super.init()
        central = CBCentralManager(delegate: self, queue: .main)
        Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            guard let self else { return }
            if ProcessInfo.processInfo.systemUptime > self.deadline { fail("timeout at \(self.phase.rawValue)") }
        }
    }
    func enter(_ next: Phase) {
        phase = next
        deadline = ProcessInfo.processInfo.systemUptime + 60
        if next != .data { log("phase=\(next.rawValue)") }
    }
    func proof(_ nonce: ArraySlice<UInt8>) throws -> Data {
        let child = Process(), send = Pipe(), receive = Pipe()
        child.executableURL = helper
        child.arguments = ["proof", credential.path]
        child.standardInput = send
        child.standardOutput = receive
        try child.run()
        try send.fileHandleForWriting.write(contentsOf: Data(nonce))
        try send.fileHandleForWriting.close()
        let result = receive.fileHandleForReading.readDataToEndOfFile()
        child.waitUntilExit()
        guard child.terminationStatus == 0, result.count == 16 else { fail("App proof helper failed") }
        return result
    }
    func centralManagerDidUpdateState(_ central: CBCentralManager) {
        if central.state == .poweredOn { central.scanForPeripherals(withServices: nil) }
        else if central.state != .unknown && central.state != .resetting { fail("Bluetooth state \(central.state.rawValue)") }
    }
    func centralManager(_ central: CBCentralManager, didDiscover p: CBPeripheral, advertisementData a: [String:Any], rssi: NSNumber) {
        guard phase == .scan, a[CBAdvertisementDataManufacturerDataKey] as? Data == marker else { return }
        enter(.connect)
        peer = p
        p.delegate = self
        central.stopScan()
        central.connect(p)
    }
    func centralManager(_ central: CBCentralManager, didConnect p: CBPeripheral) {
        guard phase == .connect, p.identifier == peer?.identifier else { fail("unexpected connection") }
        replay?.connections += 1
        if let replay {
            guard replay.connections == replay.disconnects + 1, replay.connections <= 2 else { fail("unexpected connection count") }
            log("connected link=\(replay.connections) peer=\(p.identifier) elapsed_s=\(secondsSince(startedAt))")
        }
        enter(.discover)
        p.discoverServices([wearable, ota])
    }
    func centralManager(_ central: CBCentralManager, didFailToConnect p: CBPeripheral, error: Error?) {
        fail("connect \(String(describing: error))")
    }
    func centralManager(_ central: CBCentralManager, didDisconnectPeripheral p: CBPeripheral, error: Error?) {
        guard phase == .disconnect else { fail("disconnected at \(phase.rawValue), bytes acknowledged=\(acknowledged) pending=\(pendingEnd), \(String(describing: error))") }
        if replay != nil {
            guard error == nil, p.identifier == peer?.identifier else { fail("unexpected disconnect during FINISH replay") }
            replay?.disconnects += 1
            if let evidence = replay, evidence.connections == 1, evidence.ignoredCallbacks == 1 {
                log("disconnected link=1; reconnecting to peer=\(p.identifier)")
                handles.removeAll()
                subscriptionRetries = 0
                ack = false
                reply = nil
                enter(.connect)
                central.connect(p)
                return
            }
            guard let evidence = replay, evidence.passed(imageBytes: image.count) else { fail("incomplete FINISH replay evidence") }
            log("PASS FINISH replay connections=\(evidence.connections) disconnects=\(evidence.disconnects) appAuth=\(evidence.authentications) ignoredCallbacks=\(evidence.ignoredCallbacks) finishSuccesses=\(evidence.finishSuccesses) dataWrites=\(evidence.dataWrites) dataBytes=\(evidence.dataBytes) largestDataPayload=\(evidence.largestPayload) retryOTAWrites=\(evidence.retryWrites) retryDATA=\(evidence.retryDataWrites) total_s=\(secondsSince(startedAt))")
            exit(0)
        }
        log(upgrade ? "PASS authorised OTA FINISH acknowledged" : "PASS authenticated ordinary installation denied OTA")
        exit(0)
    }
    func peripheral(_ p: CBPeripheral, didDiscoverServices error: Error?) {
        guard error == nil, let services = p.services, let w = services.first(where: { $0.uuid == wearable }),
              let o = services.first(where: { $0.uuid == ota }) else { fail("secure wearable or OTA service missing") }
        p.discoverCharacteristics([input, control], for: w)
        p.discoverCharacteristics([upload], for: o)
    }
    func peripheral(_ p: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: Error?) {
        guard phase == .discover else { return }
        guard error == nil else { fail("characteristic discovery") }
        for ch in service.characteristics ?? [] { handles[ch.uuid] = ch }
        guard let w = handles[input], let c = handles[control], let u = handles[upload] else { return }
        guard w.properties.contains(.write), c.properties.contains(.notify), u.properties.contains(.write) else { fail("wrong GATT properties") }
        let requestLimit = p.maximumWriteValueLength(for: .withResponse)
        let singlePDULimit = p.maximumWriteValueLength(for: .withoutResponse)
        guard let payload = dataPayload(requestLimit, singlePDULimit, cap: payloadCap) else {
            fail("unexpected ATT write limit request=\(requestLimit) singlePDU=\(singlePDULimit)")
        }
        maxChunk = payload
        log("OTA payload=\(maxChunk) bytes requestLimit=\(requestLimit) singlePDULimit=\(singlePDULimit)")
        enter(.subscribe)
        p.setNotifyValue(true, for: c)
    }
    func peripheral(_ p: CBPeripheral, didUpdateNotificationStateFor ch: CBCharacteristic, error: Error?) {
        guard phase == .subscribe, ch.uuid == control else { fail("unexpected subscription callback") }
        if let att = error as NSError?, att.domain == CBATTErrorDomain,
           [CBATTError.Code.insufficientEncryption.rawValue, CBATTError.Code.insufficientAuthentication.rawValue].contains(att.code),
           subscriptionRetries < 2, !ch.isNotifying {
            subscriptionRetries += 1
            log("awaiting system pairing; retrying protected CCCD on same connection")
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in
                if self?.phase == .subscribe { p.setNotifyValue(true, for: ch) }
            }
            return
        }
        guard ch.isNotifying, error == nil else { fail("control subscription \(String(describing: error))") }
        if replay?.onRetry == true {
            log("protected control subscription ready on link=2; requesting fresh challenge")
            send(.challenge, frame([0,1] + installation))
        } else { send(.beforeAuth, approvedManifest, ota: true) }
    }
    func recordData(_ event: String) {
        guard traceData else { return }
        log("DATA \(event) offset=\(acknowledged) end=\(pendingEnd) unix=\(Date().timeIntervalSince1970)")
    }
    func send(_ next: Phase, _ data: Data, ota: Bool = false) {
        guard let p = peer, let ch = handles[ota ? upload : input] else { fail("missing channel") }
        if ota, replay?.recordOTA(data) == false { fail("unexpected OTA write on FINISH replay") }
        if next == .finish { finishRequestedAt = ProcessInfo.processInfo.systemUptime }
        ack = false
        reply = nil
        enter(next)
        if next == .data { recordData("requested") }
        p.writeValue(data, for: ch, type: .withResponse)
    }
    func peripheral(_ p: CBPeripheral, didWriteValueFor ch: CBCharacteristic, error: Error?) {
        if phase == .beforeAuth || (phase == .grant && !upgrade) {
            // macOS can surface an ATT 0x08 rejection as 0x0f. Match the board counters as well as both App proofs.
            guard ch.uuid == upload, let att = error as NSError?, att.domain == CBATTErrorDomain,
                  [CBATTError.Code.insufficientAuthorization.rawValue, CBATTError.Code.insufficientEncryption.rawValue].contains(att.code) else {
                fail("expected an ATT security denial at \(phase.rawValue), got \(String(describing: error))")
            }
            log("OTA denied at \(phase.rawValue), CoreBluetooth code=\(att.code); compare board authorization counters")
            if phase == .beforeAuth { send(.challenge, frame([0,1] + installation)) }
            else if let (file, id) = nextCredential {
                credential = file
                installation = id
                nextCredential = nil
                upgrade = true
                log("switching to separately granted installation")
                send(.challenge, frame([0,1] + installation))
            } else { disconnect() }
            return
        }
        guard error == nil else { fail("write \(phase.rawValue) \(String(describing: error))") }
        if ch.uuid == input {
            guard [.challenge, .proof, .battery].contains(phase), !ack else { fail("unexpected control write response") }
            ack = true
            advanceControl()
        } else if ch.uuid == upload {
            switch phase {
            case .grant: sendChunk()
            case .data:
                recordData("responded")
                if pendingEnd / 512 > acknowledged / 512 { log("DATA acknowledged=\(pendingEnd)/\(image.count)") }
                acknowledged = pendingEnd
                if acknowledged == image.count { send(.finish, Data([3]), ota: true) }
                else { sendChunk() }
            case .finish:
                if replay?.ignoreFinishSuccess() == true {
                    ignoredAt = ProcessInfo.processInfo.systemUptime
                    log("intentionally ignored first successful FINISH callback bytes=\(acknowledged) finish_s=\(secondsSince(finishRequestedAt)) elapsed_s=\(secondsSince(startedAt))")
                } else {
                    log("FINISH ATT success bytes=\(acknowledged) finish_s=\(secondsSince(finishRequestedAt))")
                    if replay != nil { log("reconnect and confirmation elapsed_s=\(secondsSince(ignoredAt))") }
                }
                disconnect()
            default: fail("unexpected OTA response")
            }
        } else { fail("unexpected characteristic") }
    }
    func peripheral(_ p: CBPeripheral, didUpdateValueFor ch: CBCharacteristic, error: Error?) {
        guard ch.uuid == control, error == nil, let value = ch.value, value.count >= 4,
              [.challenge, .proof, .battery].contains(phase), reply == nil else { fail("unexpected control notification") }
        let bytes = Array(value)
        guard crc8(Array(bytes.dropLast())) == bytes.last else { fail("control CRC mismatch") }
        reply = Array(bytes.dropLast())
        advanceControl()
    }
    func advanceControl() {
        guard ack, let value = reply else { return } // Notify and Write Response may arrive in either order.
        switch phase {
        case .challenge:
            guard value.count == 19, value.prefix(3).elementsEqual([0,1,0]) else { fail("challenge rejected") }
            let fresh = Array(value.dropFirst(3))
            guard previousNonce != fresh else { fail("device reused a challenge") }
            previousNonce = fresh
            do { send(.proof, frame([0,2] + Array(try proof(value.dropFirst(3))))) }
            catch { fail("unable to obtain installation proof") }
        case .proof:
            guard value == [0,2,0] else { fail("App authentication rejected") }
            replay?.authentications += 1
            log("App authentication succeeded")
            if replay?.onRetry == true { send(.finish, Data([3]), ota: true) }
            else { send(.battery, frame([1,2])) }
        case .battery:
            guard value == [1,2,0,80,0] else { fail("unexpected bench battery reply") }
            log("battery=80% charging=false source=bench-fixture")
            send(.grant, approvedManifest, ota: true)
        default: fail("unexpected control reply")
        }
    }
    func sendChunk() {
        pendingEnd = min(acknowledged + maxChunk, image.count)
        let payload = Data([2] + le(UInt32(acknowledged))) + image.subdata(in: acknowledged..<pendingEnd)
        send(.data, payload, ota: true)
    }
    func disconnect() {
        guard let peer else { fail("peripheral missing") }
        enter(.disconnect)
        central.cancelPeripheralConnection(peer)
    }
    func secondsSince(_ start: TimeInterval) -> String {
        String(format: "%.3f", ProcessInfo.processInfo.systemUptime - start)
    }
}

private let args = CommandLine.arguments
if args == [args[0], "--self-test-finish-retry"] {
    var run = FinishRetryEvidence()
    run.connections = 1
    run.authentications = 1
    precondition(run.recordOTA(Data([2,0,0,0,0,42,43])))
    precondition(run.recordOTA(Data([3])) && run.ignoreFinishSuccess())
    precondition(!run.passed(imageBytes: 2))
    run.disconnects += 1
    run.connections += 1
    var unauthenticated = run
    precondition(!unauthenticated.recordOTA(Data([3])))
    run.authentications += 1
    for invalid in [Data([1]), Data([2,0,0,0,0,42]), Data([3,0])] {
        var wrongCommand = run
        precondition(!wrongCommand.recordOTA(invalid))
    }
    precondition(run.recordOTA(Data([3])) && !run.ignoreFinishSuccess())
    run.disconnects += 1
    precondition(run.passed(imageBytes: 2) && !run.passed(imageBytes: 3))
    precondition(!run.recordOTA(Data([3])) && !run.passed(imageBytes: 2))
    log("PASS FINISH replay evidence and single authenticated retry write"); exit(0)
}
if args == [args[0], "--self-test"] {
    precondition(chunkSize(512,20) == 15 && chunkSize(512,62) == 57 && chunkSize(512,244) == 239)
    guard dataPayload(512, 20, cap: 1) == 1, dataPayload(512, 244, cap: 14) == 14,
          dataPayload(512, 20, cap: 239) == 15, dataPayload(512, 19, cap: 1) == nil,
          dataPayload(19, 244, cap: 14) == nil else { fail("OTA DATA cap and ATT limits") }
    precondition(frame([1,2]) == Data([1,2,0x1b]))
    precondition(frame([1,2,0,80,0]) == Data([1,2,0,80,0,0x42]))
    precondition(manifest(Data("123456789".utf8)) == Data([1,9,0,0,0,0x26,0x39,0xf4,0xcb]))
    log("PASS App framing and OTA manifest"); exit(0)
}
private let combined = args.count == 6 && args[1] == "both"
private let retryFinish = args.count == 5 && args[1] == "finish-retry"
guard combined || retryFinish || (args.count == 5 && ["ordinary","upgrade"].contains(args[1])) else {
    fail("use both ORDINARY_APP UPGRADE_APP PROOF_HELPER APPROVED_IMAGE, ordinary|upgrade|finish-retry APP PROOF_HELPER APPROVED_IMAGE, --self-test, or --self-test-finish-retry")
}
private let trial = try Trial(helper: URL(fileURLWithPath: args[args.count - 2]), credential: URL(fileURLWithPath: args[2]),
                              image: Data(contentsOf: URL(fileURLWithPath: args[args.count - 1])), upgrade: args[1] == "upgrade" || retryFinish,
                              next: combined ? URL(fileURLWithPath: args[3]) : nil, retryFinish: retryFinish)
withExtendedLifetime(trial) { RunLoop.main.run() }
