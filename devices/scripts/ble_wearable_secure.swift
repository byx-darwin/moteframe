// Mac acceptance for the provisioned wearable service. The App receives only its
// installation credential. Its proof helper uses the same Rust KDF as firmware.
import CryptoKit
import Darwin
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
    case scan, connect, discover, subscribe, beforeAuth, beforeResume, challenge, proof, battery, grant, data, finish, maintenanceWrite, rescan, disconnect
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

private func isConnectionLoss(_ error: Error?) -> Bool {
    guard let error = error as NSError?, error.domain == CBErrorDomain else { return false }
    switch CBError.Code(rawValue: error.code) {
    case .notConnected, .operationCancelled, .connectionTimeout, .peripheralDisconnected, .connectionFailed:
        return true
    default: return false
    }
}

// An encryption failure can precede the App authorization check.
private func confirmsAuthorizationDenial(_ error: Error?) -> Bool {
    guard let att = error as NSError? else { return false }
    return att.domain == CBATTErrorDomain && att.code == CBATTError.Code.insufficientAuthorization.rawValue
}

private struct GattIDs {
    let app, input, notify, ota, upload: CBUUID

    static let fr29 = GattIDs(app: id("2F8029F0"), input: id("2F8029F1"), notify: id("2F8029F2"),
                              ota: id("2F8029E0"), upload: id("2F8029E1"))

    static func product(_ data: Data) -> GattIDs? {
        struct Config: Decodable {
            let appService, controlWrite, controlNotify, otaService, otaWrite: UUID
        }
        guard let config = try? JSONDecoder().decode(Config.self, from: data) else { return nil }
        let ids = [config.appService, config.controlWrite, config.controlNotify, config.otaService, config.otaWrite]
        guard Set(ids).count == ids.count, !ids.contains(where: {
            let s = $0.uuidString.replacingOccurrences(of: "-", with: "")
            return s.allSatisfy { $0 == "0" } || s.allSatisfy { $0 == "F" }
        }) else { return nil }
        let values = ids.map { CBUUID(nsuuid: $0) }
        return GattIDs(app: values[0], input: values[1], notify: values[2], ota: values[3], upload: values[4])
    }
}

private struct MaintenanceTarget {
    let ids: GattIDs
    let peripheral: UUID
    var earlyDisconnect = false
    var disconnectAfter: Int?

    func matches(name: String?, identifier: UUID) -> Bool {
        name == "FR26-MAIN" && identifier == peripheral
    }
}

private struct FinishIdentity: Codable, Equatable {
    let peripheral: UUID
    let services: [String]
    let appIdentityDigest, imageDigest: Data

    init(target: MaintenanceTarget, app: Data, image: Data) {
        peripheral = target.peripheral
        let ids = target.ids
        services = [ids.app, ids.input, ids.notify, ids.ota, ids.upload].map(\.uuidString)
        appIdentityDigest = Data(SHA256.hash(data: app))
        imageDigest = Data(SHA256.hash(data: image))
    }
}

// Hold one advisory lock per peripheral, including throughout reconnects. Each
// receipt replacement is atomic so a killed client sees the old or new stage.
private final class FinishJournal {
    enum Stage: String, Codable { case sent, acknowledged, activationAcknowledged }
    enum Issue: Error { case inUse, mismatch, unconfirmed }

    static func open(_ identity: FinishIdentity) throws -> FinishJournal {
        let support = try FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask,
                                                  appropriateFor: nil, create: true)
        return try FinishJournal(directory: support.appendingPathComponent("MoteFrame/fr26-ota/"), identity: identity)
    }
    private struct Entry: Codable { let identity: FinishIdentity; let stage: Stage }
    private let identity: FinishIdentity
    private let url: URL
    private let lock: FileHandle
    private(set) var stage: Stage?

    init(directory: URL, identity: FinishIdentity) throws {
        let fm = FileManager.default
        try fm.createDirectory(at: directory, withIntermediateDirectories: true,
                               attributes: [.posixPermissions: 0o700])
        let base = directory.appendingPathComponent(identity.peripheral.uuidString)
        let fd = Darwin.open(base.appendingPathExtension("lock").path, O_CREAT | O_RDWR | O_CLOEXEC | O_NOFOLLOW, 0o600)
        guard fd >= 0 else { throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno)) }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        guard flock(fd, LOCK_EX | LOCK_NB) == 0 else { throw Issue.inUse }
        lock = handle
        self.identity = identity
        url = base.appendingPathExtension("json")
        do {
            let entry = try JSONDecoder().decode(Entry.self, from: Data(contentsOf: url))
            guard entry.identity == identity else { throw Issue.mismatch }
            stage = entry.stage
        } catch let error as CocoaError where error.code == .fileReadNoSuchFile {
            stage = nil
        }
    }

    func record(_ next: Stage) throws {
        guard stage != next, stage != .activationAcknowledged else { return }
        try JSONEncoder().encode(Entry(identity: identity, stage: next)).write(to: url, options: .atomic)
        stage = next
    }

    func requireFreshCapture(_ files: [URL]) throws {
        let fm = FileManager.default
        guard stage == .acknowledged || stage == .activationAcknowledged,
              let receiptTime = try fm.attributesOfItem(atPath: url.path)[.modificationDate] as? Date
        else { throw Issue.unconfirmed }
        for file in files {
            let info = try fm.attributesOfItem(atPath: file.path)
            guard info[.type] as? FileAttributeType == .typeRegular,
                  let captured = info[.modificationDate] as? Date, captured > receiptTime
            else { throw Issue.unconfirmed }
        }
    }

    // The board-map verifier emits the public identity (22 B), five little-endian
    // UUIDs and the SHA-256 of the running, confirmed slot. Drop the receipt last.
    func confirmBoot(_ proof: Data) throws {
        guard stage == .acknowledged || stage == .activationAcknowledged,
              proof.count == 134,
              Data(SHA256.hash(data: proof.prefix(22))) == identity.appIdentityDigest,
              proof.suffix(32) == identity.imageDigest else { throw Issue.unconfirmed }
        for (i, uuid) in identity.services.enumerated() {
            let start = 22 + 16 * i
            guard CBUUID(data: Data(proof[start..<start+16].reversed())) == CBUUID(string: uuid)
                else { throw Issue.unconfirmed }
        }
        try clear()
    }

    func clear() throws {
        try FileManager.default.removeItem(at: url)
        stage = nil
    }
}

/// One image across physical links. A new link must prove its installation before any OTA write.
private struct MaintenanceUpload {
    enum Step { case begin, data, resume, finish, activate, closing }
    private(set) var step = Step.begin
    private(set) var offset = 0
    var checkpoint: Int { offset / 4096 * 4096 }
    private var pendingEnd = 0
    private var windowRetries = 0
    private var verifiedBatches = 0
    private var replayFinish = false
    private var finishAcknowledged = false

    mutating func recoverFinish(size: Int, acknowledged: Bool) {
        offset = size
        step = .finish
        finishAcknowledged = acknowledged
        replayFinish = !acknowledged
    }
    var authenticated = false
    private(set) var reconnects = 0

    private func resumeFrame(_ manifest: Data) -> Data {
        Data([4]) + manifest.dropFirst() + Data(le(UInt32(checkpoint)))
    }

    func unauthenticatedResume(_ manifest: Data) -> Data? {
        guard !authenticated, step == .resume else { return nil }
        return resumeFrame(manifest)
    }

    mutating func write(image: Data, manifest: Data, chunk: Int) -> Data? {
        guard authenticated else { return nil }
        switch step {
        case .begin: return manifest
        case .data:
            guard chunk > 0 && offset < image.count else { return nil }
            pendingEnd = min(offset + chunk, image.count)
            return Data([2] + le(UInt32(offset))) + image[offset..<pendingEnd]
        case .resume:
            return resumeFrame(manifest)
        case .finish: return Data([3])
        case .activate: return Data([5])
        case .closing: return nil
        }
    }

    mutating func accept(size: Int) {
        windowRetries = 0
        switch step {
        case .begin: step = .data
        case .data: offset = pendingEnd; step = offset == size ? .finish : .data
        case .resume:
            offset = checkpoint
            step = offset == size ? .finish : .data
        case .finish:
            replayFinish = false
            finishAcknowledged = true
            step = .activate
        case .activate: step = .closing
        case .closing: break
        }
    }

    mutating func retryable(_ att: Int) -> Bool {
        // FR26 yields a FINISH response only after at least one new 256-byte page.
        if att == 0xfe, step == .finish, verifiedBatches < (offset + 255) / 256 {
            verifiedBatches += 1
            windowRetries = 0
            return true
        }
        if att == CBATTError.Code.insufficientResources.rawValue, windowRetries < 2 {
            windowRetries += 1
            return true
        }
        if att == 0x13, step == .finish, replayFinish {
            // An uncommitted FINISH lost its active transfer on disconnect. Resume its last sector.
            replayFinish = false
            windowRetries = 0
            step = .resume
            return true
        }
        return false
    }

    mutating func lostLink() -> Bool {
        authenticated = false
        guard step != .closing, reconnects < 3 else { return false }
        reconnects += 1
        verifiedBatches = 0
        windowRetries = 0
        switch step {
        case .data, .resume: step = .resume
        case .finish, .activate: step = .finish; replayFinish = !finishAcknowledged
        case .begin, .closing: break
        }
        return true
    }
}

private final class Trial: NSObject, CBCentralManagerDelegate, CBPeripheralDelegate {
    let wearable, input, control, ota, upload: CBUUID
    var target: MaintenanceTarget?
    var maintenance = MaintenanceUpload()
    let journal: FinishJournal?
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
    init(helper: URL, credential: URL, image: Data, upgrade: Bool, next: URL?, retryFinish: Bool,
         target: MaintenanceTarget? = nil) throws {
        if target != nil {
            guard (8...1024*1024).contains(image.count) else { fail("invalid FR26 NOR image length") }
        } else if !(36...232*1024).contains(image.count) { fail("invalid layout-v1 image length") }
        self.target = target
        let ids = target?.ids ?? .fr29
        (wearable, input, control, ota, upload) = (ids.app, ids.input, ids.notify, ids.ota, ids.upload)
        let identity = try Self.identity(credential)
        if let target {
            let file = try FinishJournal.open(FinishIdentity(target: target, app: identity, image: image))
            journal = file
            if let stage = file.stage {
                maintenance.recoverFinish(size: image.count, acknowledged: stage != .sent)
                log("RESTORE_FINISH stage=\(stage.rawValue); checking the board after fresh authentication")
            }
        } else { journal = nil }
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
            if ProcessInfo.processInfo.systemUptime > self.deadline {
                if self.target != nil && ![.scan, .rescan, .disconnect].contains(self.phase),
                   self.maintenance.step != .activate {
                    self.requestRescan()
                } else { fail("timeout at \(self.phase.rawValue)") }
            }
        }
    }
    func enter(_ next: Phase) {
        phase = next
        deadline = ProcessInfo.processInfo.systemUptime + 60
        if next != .data && next != .maintenanceWrite { log("phase=\(next.rawValue)") }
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
        guard phase == .scan else { return }
        if let target {
            guard target.matches(name: a[CBAdvertisementDataLocalNameKey] as? String, identifier: p.identifier) else { return }
        } else if a[CBAdvertisementDataManufacturerDataKey] as? Data != marker { return }
        enter(.connect)
        peer = p
        p.delegate = self
        central.stopScan()
        central.connect(p)
    }
    func centralManager(_ central: CBCentralManager, didConnect p: CBPeripheral) {
        guard p === peer, phase == .connect else { return }
        if target?.earlyDisconnect == true {
            target?.earlyDisconnect = false
            log("EARLY_DISCONNECT before service discovery")
            requestRescan()
            return
        }
        replay?.connections += 1
        if let replay {
            guard replay.connections == replay.disconnects + 1, replay.connections <= 2 else { fail("unexpected connection count") }
            log("connected link=\(replay.connections) peer=\(p.identifier) elapsed_s=\(secondsSince(startedAt))")
        }
        enter(.discover)
        p.discoverServices([wearable, ota])
    }
    func centralManager(_ central: CBCentralManager, didFailToConnect p: CBPeripheral, error: Error?) {
        guard peer === p else { return }
        if target != nil { rescan(); return }
        fail("connect \(String(describing: error))")
    }
    func centralManager(_ central: CBCentralManager, didDisconnectPeripheral p: CBPeripheral, error: Error?) {
        guard peer === p else { return }
        if target != nil {
            if phase == .disconnect && maintenance.step == .closing {
                guard error == nil else { fail("activation disconnect was not clean; verify boot on the board") }
                do { try journal?.clear() } catch { fail("unable to clear the activation receipt") }
                log("PASS FINISH and ACTIVATE acknowledged; local disconnect complete; boot unverified")
                exit(0)
            }
            rescan()
            return
        }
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
        guard peer === p, phase == .discover else { return }
        if recoveringLink(error) { return }
        guard error == nil, let services = p.services, let w = services.first(where: { $0.uuid == wearable }),
              let o = services.first(where: { $0.uuid == ota }) else { fail("secure wearable or OTA service missing") }
        p.discoverCharacteristics([input, control], for: w)
        p.discoverCharacteristics([upload], for: o)
    }
    func peripheral(_ p: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: Error?) {
        guard peer === p, phase == .discover else { return }
        if recoveringLink(error) { return }
        guard error == nil else { fail("characteristic discovery") }
        for ch in service.characteristics ?? [] {
            if (service.uuid == wearable && (ch.uuid == input || ch.uuid == control)) ||
               (service.uuid == ota && ch.uuid == upload) { handles[ch.uuid] = ch }
        }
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
        guard peer === p, handles[control] === ch, ![.disconnect, .rescan].contains(phase) else { return }
        if recoveringLink(error) { return }
        guard phase == .subscribe else {
            if !ch.isNotifying || error != nil { fail("protected subscription lost") }
            return
        }
        if let att = error as NSError?, att.domain == CBATTErrorDomain,
           [CBATTError.Code.insufficientEncryption.rawValue, CBATTError.Code.insufficientAuthentication.rawValue].contains(att.code),
           subscriptionRetries < 2, !ch.isNotifying {
            subscriptionRetries += 1
            log("awaiting system pairing; retrying protected CCCD on same connection")
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in
                if let self, self.phase == .subscribe, self.peer === p, self.handles[self.control] === ch { p.setNotifyValue(true, for: ch) }
            }
            return
        }
        guard ch.isNotifying, error == nil else { fail("control subscription \(String(describing: error))") }
        if target != nil {
            if let probe = maintenance.unauthenticatedResume(approvedManifest) {
                send(.beforeResume, probe, ota: true)
            } else { send(.challenge, frame([0,1] + installation)) }
        } else if replay?.onRetry == true {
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
        guard peer === p, handles[ch.uuid] === ch, ![.rescan, .disconnect].contains(phase) else { return }
        if recoveringLink(error) { return }
        if phase == .maintenanceWrite, ch.uuid == upload {
            maintenanceReply(error)
            return
        }
        if phase == .beforeResume {
            guard ch.uuid == upload, confirmsAuthorizationDenial(error) else {
                fail("pre-auth RESUME requires ATT authorization denial (0x08), received \(String(describing: error))")
            }
            log("PREAUTH_RESUME_DENIED offset=\(maintenance.checkpoint)")
            send(.challenge, frame([0,1] + installation))
            return
        }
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
        guard peer === p, handles[control] === ch, ![.rescan, .disconnect].contains(phase) else { return }
        if recoveringLink(error) { return }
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
            if target != nil {
                maintenance.authenticated = true
                writeMaintenance()
            } else if replay?.onRetry == true { send(.finish, Data([3]), ota: true) }
            else { send(.battery, frame([1,2])) }
        case .battery:
            guard value == [1,2,0,80,0] else { fail("unexpected bench battery reply") }
            log("battery=80% charging=false source=bench-fixture")
            send(.grant, approvedManifest, ota: true)
        default: fail("unexpected control reply")
        }
    }
    // CoreBluetooth may deliver a failed GATT callback before its disconnect notification.
    func recoveringLink(_ error: Error?) -> Bool {
        guard target != nil, isConnectionLoss(error) else { return false }
        if phase != .rescan {
            if maintenance.step == .activate {
                // Only an acknowledged ACTIVATE may trigger a deliberate normal disconnect.
                enter(.rescan)
            } else { requestRescan() }
        }
        return true
    }
    func requestRescan() {
        guard let p = peer else { fail("no selected peripheral to reconnect") }
        enter(.rescan)
        if p.state != .disconnected { central.cancelPeripheralConnection(p) }
    }
    func rescan() {
        guard maintenance.lostLink() else { fail("FR26 reconnect budget exhausted or activation unconfirmed") }
        log("RESCAN attempt=\(maintenance.reconnects) previousAck=\(maintenance.offset)")
        peer?.delegate = nil
        peer = nil
        handles.removeAll()
        subscriptionRetries = 0
        reply = nil
        ack = false
        enter(.scan)
        central.scanForPeripherals(withServices: nil)
    }
    func writeMaintenance() {
        let cap: Int
        if let after = target?.disconnectAfter, after > maintenance.offset {
            cap = min(maxChunk, after - maintenance.offset)
        } else { cap = maxChunk }
        guard let command = maintenance.write(image: image, manifest: approvedManifest, chunk: cap) else {
            fail("no authorised FR26 write pending")
        }
        if maintenance.step == .finish, let journal, journal.stage == nil {
            do { try journal.record(.sent) } catch { fail("cannot save recovery receipt before FINISH") }
        }
        if maintenance.step != .data {
            let offset = maintenance.step == .resume ? maintenance.checkpoint : maintenance.offset
            log("FR26 \(maintenance.step) offset=\(offset)")
        }
        send(.maintenanceWrite, command, ota: true)
    }
    func maintenanceReply(_ error: Error?) {
        if let error = error as NSError? {
            guard error.domain == CBATTErrorDomain, maintenance.retryable(error.code) else {
                fail("FR26 \(maintenance.step) failed: \(error.domain) \(error.code)")
            }
            writeMaintenance()
            return
        }
        let previous = maintenance.step
        maintenance.accept(size: image.count)
        if previous == .resume { log("RESUME_ACK offset=\(maintenance.offset)") }
        if previous == .finish {
            do { try journal?.record(.acknowledged) } catch { fail("unable to persist FINISH acknowledgement") }
            log("FINISH_ACK")
        }
        if previous == .activate {
            do { try journal?.record(.activationAcknowledged) }
            catch { fail("unable to persist ACTIVATE acknowledgement; use fr26-confirm-boot after boot") }
            log("ACTIVATE_ACK; requesting normal disconnect")
            disconnect()
        } else if previous == .data, target?.disconnectAfter == maintenance.offset {
            target?.disconnectAfter = nil
            requestRescan()
        } else { writeMaintenance() }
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

private func testFinishJournal(target: MaintenanceTarget, image: Data, approved: Data) throws {
    // Exercise opening the persisted receipt from a fresh process state.
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let identity = FinishIdentity(target: target, app: Data(repeating: 0x11, count: 22), image: image)
    func openReceipt(_ identity: FinishIdentity) throws -> FinishJournal {
        try FinishJournal(directory: directory, identity: identity)
    }
    do {
        let journal = try openReceipt(identity)
        precondition(journal.stage == nil)
        do { _ = try openReceipt(identity); fail("concurrent OTA accepted") }
        catch FinishJournal.Issue.inUse {}
        try journal.record(.sent)
    }
    var alteredImage = image
    alteredImage[alteredImage.count - 1] ^= 1
    for other in [FinishIdentity(target: target, app: Data(repeating: 0x11, count: 22), image: alteredImage),
                  FinishIdentity(target: target, app: Data(repeating: 0x12, count: 22), image: image)] {
        do { _ = try openReceipt(other); fail("accepted mismatched activation receipt") }
        catch FinishJournal.Issue.mismatch {}
    }
    do {
        let journal = try openReceipt(identity)
        precondition(journal.stage == .sent)
        var reopened = MaintenanceUpload()
        reopened.recoverFinish(size: image.count, acknowledged: false)
        precondition(reopened.write(image: image, manifest: approved, chunk: 15) == nil)
        reopened.authenticated = true
        precondition(reopened.write(image: image, manifest: approved, chunk: 15) == Data([3]))
        var uncommitted = reopened
        precondition(uncommitted.retryable(0x13) && uncommitted.checkpoint == 4096)
        reopened.accept(size: image.count)
        try journal.record(.acknowledged)
        precondition(reopened.write(image: image, manifest: approved, chunk: 15) == Data([5]))
    }
    do {
        let journal = try openReceipt(identity)
        precondition(journal.stage == .acknowledged)
        var reopened = MaintenanceUpload()
        reopened.recoverFinish(size: image.count, acknowledged: true)
        precondition(!reopened.retryable(0x13))
        precondition(reopened.lostLink() && !reopened.retryable(0x13))
        try journal.record(.activationAcknowledged)
    }
    // Simulate termination after the ACTIVATE response but before didDisconnect.
    var evidence = Data(repeating: 0x11, count: 22)
    let ids = target.ids
    for id in [ids.app, ids.input, ids.notify, ids.ota, ids.upload] {
        evidence.append(contentsOf: id.data.reversed())
    }
    evidence.append(identity.imageDigest)
    for stage in [FinishJournal.Stage.activationAcknowledged, .acknowledged, .sent] {
        do {
            let journal = try openReceipt(identity)
            if stage == .activationAcknowledged { precondition(journal.stage == stage) }
            else { try journal.record(stage) }
        }
        do {
            let journal = try openReceipt(identity)
            for offset in [0, 6, 22, 101, 102, 133] {
                var wrong = evidence
                wrong[offset] ^= 1
                do { try journal.confirmBoot(wrong); fail("wrong boot evidence accepted") }
                catch FinishJournal.Issue.unconfirmed {}
                precondition(journal.stage == stage)
            }
            if stage == .activationAcknowledged {
                try journal.record(.acknowledged)
                precondition(journal.stage == stage)
            }
            let capture = directory.appendingPathComponent("capture")
            try Data([0]).write(to: capture)
            try FileManager.default.setAttributes([.modificationDate: Date.distantPast], ofItemAtPath: capture.path)
            do { try journal.requireFreshCapture([capture]); fail("stale capture accepted") }
            catch FinishJournal.Issue.unconfirmed {}
            if stage == .sent {
                do { try journal.confirmBoot(evidence); fail("unacknowledged FINISH accepted") }
                catch FinishJournal.Issue.unconfirmed {}
                precondition(journal.stage == stage)
                break
            }
            try FileManager.default.setAttributes([.modificationDate: Date().addingTimeInterval(1)], ofItemAtPath: capture.path)
            try journal.requireFreshCapture([capture])
            try journal.confirmBoot(evidence)
        }
        let next = try openReceipt(FinishIdentity(target: target, app: Data(repeating: 0x11, count: 22), image: alteredImage))
        precondition(next.stage == nil)
    }
}

private let args = CommandLine.arguments
if args == [args[0], "--self-test-fr26"] {
    let fields = ["appService", "controlWrite", "controlNotify", "otaService", "otaWrite"]
    var config = Dictionary(uniqueKeysWithValues: fields.map { ($0, UUID().uuidString) })
    func decoded() -> GattIDs? { GattIDs.product(try! JSONEncoder().encode(config)) }
    let ids = decoded()!
    precondition(ids.app == CBUUID(string: config["appService"]!) && ids.upload == CBUUID(string: config["otaWrite"]!))
    let selected = UUID()
    precondition(isConnectionLoss(NSError(domain: CBErrorDomain, code: CBError.Code.peripheralDisconnected.rawValue)))
    precondition(!isConnectionLoss(NSError(domain: CBATTErrorDomain, code: CBATTError.Code.insufficientAuthorization.rawValue)))
    let target = MaintenanceTarget(ids: ids, peripheral: selected)
    precondition(target.matches(name: "FR26-MAIN", identifier: selected))
    precondition(!target.matches(name: "FR26-MAIN", identifier: UUID()) && !target.matches(name: nil, identifier: selected))
    for wrong in [config["controlWrite"]!, "00000000-0000-0000-0000-000000000000",
                  "FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF", "FFF0"] {
        config["otaWrite"] = wrong
        precondition(decoded() == nil)
    }
    config.removeValue(forKey: "otaWrite")
    precondition(decoded() == nil)
    let image = Data((0..<4655).map { UInt8(truncatingIfNeeded: $0) })
    let approved = manifest(image)
    try testFinishJournal(target: target, image: image, approved: approved)
    var flow = MaintenanceUpload()
    func next(_ chunk: Int = 239) -> Data? { flow.write(image: image, manifest: approved, chunk: chunk) }
    precondition(next() == nil)
    precondition(flow.lostLink()) // disconnected immediately after connect, prior to authentication
    precondition(next() == nil)
    flow.authenticated = true
    precondition(next() == approved)
    flow.accept(size: image.count)
    while flow.offset < 4200 {
        let start = flow.offset
        let command = next()!
        precondition(command == Data([2] + le(UInt32(start))) + image[start..<start+239])
        flow.accept(size: image.count)
    }
    let unacknowledged = next()!
    precondition(flow.retryable(0x11) && next() == unacknowledged)
    precondition(!flow.retryable(0x08)) // authorization denied
    precondition(flow.lostLink() && next() == nil)
    let deniedFrame = Data([4]) + approved.dropFirst() + Data(le(4096))
    precondition(flow.unauthenticatedResume(approved) == deniedFrame)
    let denied = NSError(domain: CBATTErrorDomain, code: 0x08)
    precondition(confirmsAuthorizationDenial(denied))
    precondition(!confirmsAuthorizationDenial(nil))
    precondition(!confirmsAuthorizationDenial(NSError(domain: CBATTErrorDomain, code: 0x0f)))
    precondition(!confirmsAuthorizationDenial(NSError(domain: CBErrorDomain, code: 0x08)))
    flow.authenticated = true
    precondition(flow.unauthenticatedResume(approved) == nil && next(15) == deniedFrame)
    precondition(flow.offset > 4096 && flow.checkpoint == 4096)
    precondition(next(15) == Data([4]) + approved.dropFirst() + Data(le(4096)))
    flow.accept(size: image.count)
    precondition(flow.offset == 4096)
    while flow.offset < image.count {
        let start = flow.offset
        let end = min(start + 15, image.count)
        precondition(next(15) == Data([2] + le(UInt32(start))) + image[start..<end])
        flow.accept(size: image.count)
    }
    precondition(next() == Data([3]))
    var slowFinish = flow
    for _ in 0..<19 { precondition(slowFinish.retryable(0xfe)) }
    precondition(!slowFinish.retryable(0xfe) && slowFinish.step == .finish)
    precondition(flow.lostLink() && next() == nil)
    flow.authenticated = true
    precondition(next() == Data([3]))
    var suspended = flow
    precondition(suspended.retryable(0x13))
    precondition(suspended.write(image: image, manifest: approved, chunk: 15) == Data([4]) + approved.dropFirst() + Data(le(4096)))
    flow.accept(size: image.count)
    precondition(next() == Data([5]))
    var lostActivate = MaintenanceUpload()
    lostActivate.authenticated = true
    let one = Data([7])
    _ = lostActivate.write(image: one, manifest: manifest(one), chunk: 15)
    lostActivate.accept(size: 1)
    _ = lostActivate.write(image: one, manifest: manifest(one), chunk: 15)
    lostActivate.accept(size: 1)
    lostActivate.accept(size: 1)
    precondition(lostActivate.step == .activate && lostActivate.lostLink() && !lostActivate.authenticated)
    lostActivate.authenticated = true
    precondition(lostActivate.write(image: image, manifest: approved, chunk: 15) == Data([3]))
    flow.accept(size: image.count)
    precondition(flow.step == .closing && next() == nil)
    precondition(!flow.lostLink())
    var early = MaintenanceUpload()
    for _ in 0..<3 { precondition(early.lostLink()) }
    precondition(!early.lostLink())
    var noWindow = MaintenanceUpload()
    noWindow.authenticated = true
    _ = noWindow.write(image: image, manifest: approved, chunk: 239)
    precondition(noWindow.retryable(0x11) && noWindow.retryable(0x11) && !noWindow.retryable(0x11))
    log("PASS FR26 pre-auth RESUME denial, sector resume, bounded FINISH batches, persistent recovery and activation")
    exit(0)
}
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
if args.dropFirst().first == "fr26-confirm-boot" {
    guard args.count == 9, let peripheral = UUID(uuidString: args[3]),
          let config = try? Data(contentsOf: URL(fileURLWithPath: args[2])),
          let ids = GattIDs.product(config) else {
        fail("use fr26-confirm-boot PROFILE.json PERIPHERAL_UUID APP_CREDENTIAL OLD_OTA_IMAGE PACK_TOOL NOR_READBACK VTOR_READBACK")
    }
    do {
        let target = MaintenanceTarget(ids: ids, peripheral: peripheral)
        let app = try Trial.identity(URL(fileURLWithPath: args[4]))
        let image = try Data(contentsOf: URL(fileURLWithPath: args[5]))
        let journal = try FinishJournal.open(FinishIdentity(target: target, app: app, image: image))
        let files = [args[7], args[8]].map { URL(fileURLWithPath: $0) }
        try journal.requireFreshCapture(files)
        let check = Process(), output = Pipe()
        check.executableURL = URL(fileURLWithPath: args[6])
        check.arguments = ["verify-boot", files[0].path, files[1].path]
        check.standardOutput = output
        try check.run()
        let proof = output.fileHandleForReading.readDataToEndOfFile()
        check.waitUntilExit()
        guard check.terminationStatus == 0 else { throw FinishJournal.Issue.unconfirmed }
        try journal.confirmBoot(proof)
        log("PASS previously uploaded image confirmed running; next OTA may start")
    } catch { fail("FR26 boot not verified; recovery receipt retained: \(error)") }
    exit(0)
}
if args.dropFirst().first == "fr26" {
    guard args.count >= 7, let peripheral = UUID(uuidString: args[3]),
          let config = try? Data(contentsOf: URL(fileURLWithPath: args[2])),
          let ids = GattIDs.product(config),
          let image = try? Data(contentsOf: URL(fileURLWithPath: args[6])) else {
        fail("use fr26 PROFILE.json PERIPHERAL_UUID APP_CREDENTIAL PROOF_HELPER IMAGE [--early-disconnect] [--disconnect-after BYTES]; check profile UUIDs")
    }
    var target = MaintenanceTarget(ids: ids, peripheral: peripheral)
    var flags = args.dropFirst(7)
    while let flag = flags.popFirst() {
        switch flag {
        case "--early-disconnect" where !target.earlyDisconnect: target.earlyDisconnect = true
        case "--disconnect-after" where target.disconnectAfter == nil:
            guard let value = flags.popFirst(), let count = Int(value), count > 0, count < image.count
                else { fail("disconnect offset must be inside the image") }
            target.disconnectAfter = count
        default: fail("unknown or repeated fr26 option")
        }
    }
    do {
        let trial = try Trial(helper: URL(fileURLWithPath: args[5]), credential: URL(fileURLWithPath: args[4]),
                              image: image, upgrade: true, next: nil, retryFinish: false, target: target)
        withExtendedLifetime(trial) { RunLoop.main.run() }
    } catch FinishJournal.Issue.mismatch { fail("pending FR26 activation belongs to another image, profile or installation; reconcile the previous upload with fr26-confirm-boot") }
      catch FinishJournal.Issue.inUse { fail("another process holds this peripheral's recovery lock") }
      catch { fail("unable to open FR26 credentials or recovery receipt: \(error.localizedDescription)") }
    exit(1)
}
private let combined = args.count == 6 && args[1] == "both"
private let retryFinish = args.count == 5 && args[1] == "finish-retry"
guard combined || retryFinish || (args.count == 5 && ["ordinary","upgrade"].contains(args[1])) else {
    fail("use both ORDINARY_APP UPGRADE_APP PROOF_HELPER APPROVED_IMAGE, ordinary|upgrade|finish-retry APP PROOF_HELPER APPROVED_IMAGE; fr26 PROFILE.json PERIPHERAL_UUID APP_CREDENTIAL PROOF_HELPER IMAGE [--early-disconnect] [--disconnect-after BYTES]; or --self-test, --self-test-finish-retry, --self-test-fr26")
}
private let trial = try Trial(helper: URL(fileURLWithPath: args[args.count - 2]), credential: URL(fileURLWithPath: args[2]),
                              image: Data(contentsOf: URL(fileURLWithPath: args[args.count - 1])), upgrade: args[1] == "upgrade" || retryFinish,
                              next: combined ? URL(fileURLWithPath: args[3]) : nil, retryFinish: retryFinish)
withExtendedLifetime(trial) { RunLoop.main.run() }
