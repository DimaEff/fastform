import XCTest
@testable import FastFormDemo

// MARK: - Fixture model

enum FixtureValidationError: Error, CustomStringConvertible {
    case invalid(String)

    var description: String {
        switch self {
        case .invalid(let message): return message
        }
    }
}

enum JSONValue: Decodable, Equatable {
    case null
    case bool(Bool)
    case integer(Int64)
    case number(Double)
    case string(String)
    case array([JSONValue])
    case object([String: JSONValue])

    init(from decoder: Decoder) throws {
        if try decoder.singleValueContainer().decodeNil() {
            self = .null
            return
        }
        if let value = try? decoder.singleValueContainer().decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? decoder.singleValueContainer().decode(Int64.self) {
            self = .integer(value)
        } else if let value = try? decoder.singleValueContainer().decode(Double.self) {
            self = .number(value)
        } else if let value = try? decoder.singleValueContainer().decode(String.self) {
            self = .string(value)
        } else if let value = try? decoder.singleValueContainer().decode([JSONValue].self) {
            self = .array(value)
        } else if let value = try? decoder.singleValueContainer().decode([String: JSONValue].self) {
            self = .object(value)
        } else {
            throw DecodingError.dataCorrupted(
                DecodingError.Context(
                    codingPath: decoder.codingPath,
                    debugDescription: "unsupported JSON value"
                )
            )
        }
    }
}

struct FixtureObjId: Decodable {
    var actor: UInt64
    var counter: UInt64
    var value: ObjIdRef { ObjIdRef(actor: actor, counter: counter) }
}

struct FixturePoint: Decodable {
    var x: Float
    var y: Float
    var value: PointRef { PointRef(x: x, y: y) }
}

struct FixtureRect: Decodable {
    var x: Float
    var y: Float
    var w: Float
    var h: Float
    var value: RectRef { RectRef(x: x, y: y, w: w, h: h) }
}

struct FixtureCamera: Decodable {
    var center: FixturePoint
    var zoom: Float
    var value: CameraState { CameraState(center: center.value, zoom: zoom) }
}

struct FixtureSelection: Decodable {
    var ids: [FixtureObjId]
    var bounds: FixtureRect?
    var value: SelectionSummary {
        SelectionSummary(ids: ids.map(\.value), bounds: bounds?.value)
    }
}

struct FixtureVersion: Decodable {
    var major: UInt16
    var minor: UInt16
    var patch: UInt16
    var value: AbiVersion { AbiVersion(major: major, minor: minor, patch: patch) }
}

struct FixtureToken: Decodable {
    var slot: UInt32
    var generation: UInt32
    var value: CapabilityToken { CapabilityToken(slot: slot, generation: generation) }
}

enum FixtureOrigin: Decodable {
    case host
    case plugin(PluginId, AbiVersion, CapabilityToken?)

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        let kind = try container.decode(String.self, forKey: "kind")
        switch kind {
        case "host":
            try decoder.rejectUnknownKeys(allowed: ["kind"])
            self = .host
        case "plugin":
            try decoder.rejectUnknownKeys(allowed: ["kind", "plugin_id", "version", "cap"])
            let id = try container.decode(PluginId.self, forKey: "plugin_id")
            let version = try container.decode(FixtureVersion.self, forKey: "version").value
            let token = try container.decodeIfPresent(FixtureToken.self, forKey: "cap")?.value
            self = .plugin(id, version, token)
        default:
            throw FixtureValidationError.invalid("unknown origin kind `\(kind)`")
        }
    }

    var slotOrigin: SlotOrigin {
        switch self {
        case .host: return .host
        case .plugin(let id, let version, let token): return .plugin(id, version, token)
        }
    }
}

struct FixtureAuthority: Decodable {
    var tokenValid: Bool
    var grants: [CapabilityNeed]

    enum CodingKeys: String, CodingKey {
        case tokenValid = "token_valid"
        case grants
    }

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: ["token_valid", "grants"])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        tokenValid = try container.decode(Bool.self, forKey: .tokenValid)
        grants = try container.decode([CapabilityNeed].self, forKey: .grants)
        guard Set(grants).count == grants.count else {
            throw FixtureValidationError.invalid("duplicate authority grant")
        }
    }
}

struct FixtureCall: Decodable {
    var slot: SlotId?
    var node: StableID
    var kind: SlotKind
    var inputContract: InputContract
    var outputContract: OutputContract
    var input: JSONValue
    var allowedEffects: [EffectKind]
    var deadlineUs: UInt64
    var diagnostic: SlotDiagnostic?
    var origin: FixtureOrigin

    enum CodingKeys: String, CodingKey {
        case slot, node, kind
        case inputContract = "input_contract"
        case outputContract = "output_contract"
        case input
        case allowedEffects = "allowed_effects"
        case deadlineUs = "deadline_us"
        case diagnostic
        case origin
    }

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: [
            "slot", "node", "kind", "input_contract", "output_contract", "input",
            "allowed_effects", "deadline_us", "diagnostic", "origin",
        ])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        slot = try container.decodeIfPresent(SlotId.self, forKey: .slot)
        node = try container.decode(String.self, forKey: .node)
        kind = try container.decode(SlotKind.self, forKey: .kind)
        inputContract = try container.decode(InputContract.self, forKey: .inputContract)
        outputContract = try container.decode(OutputContract.self, forKey: .outputContract)
        input = try container.decode(JSONValue.self, forKey: .input)
        allowedEffects = try container.decode([EffectKind].self, forKey: .allowedEffects)
        deadlineUs = try container.decode(UInt64.self, forKey: .deadlineUs)
        diagnostic = try container.decodeIfPresent(SlotDiagnostic.self, forKey: .diagnostic)
        origin = try container.decode(FixtureOrigin.self, forKey: .origin)
    }
}

struct FixtureEditIntent: Decodable {
    var value: EditIntent

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        let type = try container.decode(String.self, forKey: "type")
        switch type {
        case "delete":
            try decoder.rejectUnknownKeys(allowed: ["type", "ids"])
            let ids = try container.decode([FixtureObjId].self, forKey: "ids").map(\.value)
            value = .delete(ids)
        case "transform":
            try decoder.rejectUnknownKeys(allowed: [
                "type", "kind", "ids", "dx", "dy", "sx", "sy", "scale", "angle", "pivot",
            ])
            let kindRaw = try container.decode(String.self, forKey: "kind")
            let kind: TransformKind
            switch kindRaw {
            case "translate": kind = .translate
            case "scale": kind = .scale
            case "rotate": kind = .rotate
            case "similarity": kind = .similarity
            default:
                throw FixtureValidationError.invalid("unknown transform kind `\(kindRaw)`")
            }
            let ids = try container.decode([FixtureObjId].self, forKey: "ids").map(\.value)
            let pivot = try container.decodeIfPresent(FixturePoint.self, forKey: "pivot")?.value
            value = .transform(TransformIntent(
                kind: kind,
                ids: ids,
                dx: try container.decode(Float.self, forKey: "dx"),
                dy: try container.decode(Float.self, forKey: "dy"),
                sx: try container.decode(Float.self, forKey: "sx"),
                sy: try container.decode(Float.self, forKey: "sy"),
                scale: try container.decode(Float.self, forKey: "scale"),
                angle: try container.decode(Float.self, forKey: "angle"),
                pivot: pivot
            ))
        case "reorder":
            try decoder.rejectUnknownKeys(allowed: ["type", "ids", "arrange"])
            let ids = try container.decode([FixtureObjId].self, forKey: "ids").map(\.value)
            let arrangeRaw = try container.decode(String.self, forKey: "arrange")
            guard let arrange = ArrangeIntent(rawValue: arrangeRaw) else {
                throw FixtureValidationError.invalid("unknown arrange `\(arrangeRaw)`")
            }
            value = .reorder(ids, arrange)
        case "group":
            try decoder.rejectUnknownKeys(allowed: ["type", "ids"])
            let ids = try container.decode([FixtureObjId].self, forKey: "ids").map(\.value)
            value = .group(ids)
        case "ungroup":
            try decoder.rejectUnknownKeys(allowed: ["type", "id"])
            value = .ungroup(try container.decode(FixtureObjId.self, forKey: "id").value)
        default:
            throw FixtureValidationError.invalid("unknown edit intent `\(type)`")
        }
    }
}

enum FixtureEffect: Decodable {
    case applyEdit(EditIntent)
    case beginTool(ToolId)
    case commitTool
    case cancelTool
    case select(SelectionSummary)
    case setCamera(CameraState)
    case openDialog(DialogId)
    case focus(StableID)
    case haptic(HapticId)
    case announce(A11yAnnouncementKey)
    case persistPreference(PreferenceKey, PreferenceValue)
    case requestRender

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        let kind = try container.decode(EffectKind.self, forKey: "kind")
        switch kind {
        case .applyEdit:
            try decoder.rejectUnknownKeys(allowed: ["kind", "intent"])
            self = .applyEdit(try container.decode(FixtureEditIntent.self, forKey: "intent").value)
        case .beginTool:
            try decoder.rejectUnknownKeys(allowed: ["kind", "tool"])
            self = .beginTool(try container.decode(ToolId.self, forKey: "tool"))
        case .commitTool:
            try decoder.rejectUnknownKeys(allowed: ["kind"])
            self = .commitTool
        case .cancelTool:
            try decoder.rejectUnknownKeys(allowed: ["kind"])
            self = .cancelTool
        case .select:
            try decoder.rejectUnknownKeys(allowed: ["kind", "selection"])
            let selection = try container.decode(FixtureSelection.self, forKey: "selection").value
            self = .select(selection)
        case .setCamera:
            try decoder.rejectUnknownKeys(allowed: ["kind", "camera"])
            let camera = try container.decode(FixtureCamera.self, forKey: "camera").value
            self = .setCamera(camera)
        case .openDialog:
            try decoder.rejectUnknownKeys(allowed: ["kind", "dialog"])
            self = .openDialog(try container.decode(DialogId.self, forKey: "dialog"))
        case .focus:
            try decoder.rejectUnknownKeys(allowed: ["kind", "node"])
            self = .focus(try container.decode(String.self, forKey: "node"))
        case .haptic:
            try decoder.rejectUnknownKeys(allowed: ["kind", "haptic"])
            self = .haptic(try container.decode(HapticId.self, forKey: "haptic"))
        case .announce:
            try decoder.rejectUnknownKeys(allowed: ["kind", "key"])
            self = .announce(try container.decode(A11yAnnouncementKey.self, forKey: "key"))
        case .persistPreference:
            try decoder.rejectUnknownKeys(allowed: ["kind", "key", "value"])
            let key = try container.decode(PreferenceKey.self, forKey: "key")
            let value = try container.decode(PreferenceValue.self, forKey: "value")
            self = .persistPreference(key, value)
        case .requestRender:
            try decoder.rejectUnknownKeys(allowed: ["kind"])
            self = .requestRender
        }
    }

    var effect: Effect {
        switch self {
        case .applyEdit(let intent): return .applyEdit(intent)
        case .beginTool(let tool): return .beginTool(tool)
        case .commitTool: return .commitTool
        case .cancelTool: return .cancelTool
        case .select(let selection): return .select(selection)
        case .setCamera(let camera): return .setCamera(camera)
        case .openDialog(let dialog): return .openDialog(dialog)
        case .focus(let node): return .focus(node)
        case .haptic(let haptic): return .haptic(haptic)
        case .announce(let key): return .announce(key)
        case .persistPreference(let key, let value): return .persistPreference(key, value)
        case .requestRender: return .requestRender
        }
    }
}

struct FixtureHandlerOutput: Decodable {
    var contract: OutputContract
    var byteCount: Int
    var value: JSONValue
    var effects: [FixtureEffect]
    var diagnostic: SlotDiagnostic?

    enum CodingKeys: String, CodingKey {
        case contract
        case byteCount = "byte_count"
        case value, effects, diagnostic
    }

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: [
            "contract", "byte_count", "value", "effects", "diagnostic",
        ])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        contract = try container.decode(OutputContract.self, forKey: .contract)
        byteCount = try container.decode(Int.self, forKey: .byteCount)
        value = try container.decode(JSONValue.self, forKey: .value)
        effects = try container.decode([FixtureEffect].self, forKey: .effects)
        diagnostic = try container.decodeIfPresent(SlotDiagnostic.self, forKey: .diagnostic)
    }
}

struct FixtureHandler: Decodable {
    enum ResultKind: String, Decodable {
        case ok
        case failure
    }

    var result: ResultKind
    var error: SlotOutcome?
    var output: FixtureHandlerOutput?
    var delayUs: UInt64
    var watchdogFires: Bool

    enum CodingKeys: String, CodingKey {
        case result, error, output
        case delayUs = "delay_us"
        case watchdogFires = "watchdog_fires"
    }

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: [
            "result", "error", "output", "delay_us", "watchdog_fires",
        ])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        result = try container.decode(ResultKind.self, forKey: .result)
        error = try container.decodeIfPresent(SlotOutcome.self, forKey: .error)
        output = try container.decodeIfPresent(FixtureHandlerOutput.self, forKey: .output)
        delayUs = try container.decode(UInt64.self, forKey: .delayUs)
        watchdogFires = try container.decode(Bool.self, forKey: .watchdogFires)
        switch result {
        case .ok:
            guard output != nil, error == nil else {
                throw FixtureValidationError.invalid("ok handler requires output and null error")
            }
        case .failure:
            guard output == nil, let error, error != .ok else {
                throw FixtureValidationError.invalid("failure handler requires a non-ok error")
            }
        }
    }
}

struct FixtureExpectation: Decodable {
    var result: SlotOutcome
    var appliedEffects: Int
    var documentMutated: Bool

    enum CodingKeys: String, CodingKey {
        case result
        case appliedEffects = "applied_effects"
        case documentMutated = "document_mutated"
    }

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: ["result", "applied_effects", "document_mutated"])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        result = try container.decode(SlotOutcome.self, forKey: .result)
        appliedEffects = try container.decode(Int.self, forKey: .appliedEffects)
        documentMutated = try container.decode(Bool.self, forKey: .documentMutated)
    }
}

struct FixtureTelemetry: Decodable {
    var spans: Int
    var outcome: SlotOutcome
    var slot: String
    var kind: SlotKind
    var origin: String
    var pluginID: PluginId?
    var version: AbiVersion?
    var capSlot: UInt32?
    var capGeneration: UInt32?
    var errorCode: SlotOutcome?
    var sampledDebug: Bool
    var sampledRelease: Bool

    enum CodingKeys: String, CodingKey {
        case spans, outcome, slot, kind, origin
        case pluginID = "plugin_id"
        case version
        case capSlot = "cap_slot"
        case capGeneration = "cap_generation"
        case errorCode = "error_code"
        case sampledDebug = "sampled_debug"
        case sampledRelease = "sampled_release"
    }

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: [
            "spans", "outcome", "slot", "kind", "origin", "plugin_id", "version",
            "cap_slot", "cap_generation", "error_code", "sampled_debug", "sampled_release",
        ])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        spans = try container.decode(Int.self, forKey: .spans)
        outcome = try container.decode(SlotOutcome.self, forKey: .outcome)
        slot = try container.decode(String.self, forKey: .slot)
        kind = try container.decode(SlotKind.self, forKey: .kind)
        origin = try container.decode(String.self, forKey: .origin)
        pluginID = try container.decodeIfPresent(PluginId.self, forKey: .pluginID)
        version = try container.decodeIfPresent(FixtureVersion.self, forKey: .version)?.value
        capSlot = try container.decodeIfPresent(UInt32.self, forKey: .capSlot)
        capGeneration = try container.decodeIfPresent(UInt32.self, forKey: .capGeneration)
        errorCode = try container.decodeIfPresent(SlotOutcome.self, forKey: .errorCode)
        sampledDebug = try container.decode(Bool.self, forKey: .sampledDebug)
        sampledRelease = try container.decode(Bool.self, forKey: .sampledRelease)
    }
}

struct InvocationFixture: Decodable {
    var schema: String
    var name: String
    var call: FixtureCall
    var authority: FixtureAuthority
    var handler: FixtureHandler
    var expectation: FixtureExpectation
    var telemetry: FixtureTelemetry

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: [
            "schema", "kind", "name", "call", "authority", "handler", "expectation", "telemetry",
        ])
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        schema = try container.decode(String.self, forKey: "schema")
        name = try container.decode(String.self, forKey: "name")
        guard schema == "fastform.slot-contract/1" else {
            throw FixtureValidationError.invalid("unsupported schema `\(schema)`")
        }
        let kind = try container.decode(String.self, forKey: "kind")
        guard kind == "invocation" else {
            throw FixtureValidationError.invalid("not an invocation fixture")
        }
        call = try container.decode(FixtureCall.self, forKey: "call")
        authority = try container.decode(FixtureAuthority.self, forKey: "authority")
        handler = try container.decode(FixtureHandler.self, forKey: "handler")
        expectation = try container.decode(FixtureExpectation.self, forKey: "expectation")
        telemetry = try container.decode(FixtureTelemetry.self, forKey: "telemetry")
    }
}

struct CommandRouteRegistryFixture: Decodable {
    struct PluginRoute: Decodable {
        var command: CommandId
        var route: String
    }

    struct Expectation: Decodable {
        var unknownRejected: Bool
        var duplicatesRejected: Bool

        enum CodingKeys: String, CodingKey {
            case unknownRejected = "unknown_rejected"
            case duplicatesRejected = "duplicates_rejected"
        }
    }

    var schema: String
    var name: String
    var hostCommands: [CommandId]
    var pluginCommands: [PluginRoute]
    var unknownCommands: [CommandId]
    var expect: Expectation

    enum CodingKeys: String, CodingKey {
        case schema, kind, name
        case hostCommands = "host_commands"
        case pluginCommands = "plugin_commands"
        case unknownCommands = "unknown_commands"
        case expect
    }

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: [
            "schema", "kind", "name", "host_commands", "plugin_commands",
            "unknown_commands", "expect",
        ])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        schema = try container.decode(String.self, forKey: .schema)
        guard schema == "fastform.slot-contract/1" else {
            throw FixtureValidationError.invalid("unsupported schema `\(schema)`")
        }
        let kind = try container.decode(String.self, forKey: .kind)
        guard kind == "command_route_registry" else {
            throw FixtureValidationError.invalid("not a command route registry fixture")
        }
        name = try container.decode(String.self, forKey: .name)
        hostCommands = try container.decode([CommandId].self, forKey: .hostCommands)
        pluginCommands = try container.decode([PluginRoute].self, forKey: .pluginCommands)
        unknownCommands = try container.decode([CommandId].self, forKey: .unknownCommands)
        expect = try container.decode(Expectation.self, forKey: .expect)
    }
}

struct TelemetryMatrixFixture: Decodable {
    struct Sampling: Decodable {
        var errorsPercent: Int
        var okPercentRelease: Int
        var okPercentDebug: Int

        enum CodingKeys: String, CodingKey {
            case errorsPercent = "errors_percent"
            case okPercentRelease = "ok_percent_release"
            case okPercentDebug = "ok_percent_debug"
        }
    }

    struct Ring: Decodable {
        var maxSpans: Int
        var maxBytes: Int
        var dropPolicy: String
        var network: Bool

        enum CodingKeys: String, CodingKey {
            case maxSpans = "max_spans"
            case maxBytes = "max_bytes"
            case dropPolicy = "drop_policy"
            case network
        }
    }

    struct Redaction: Decodable {
        var hostAuthoritative: Bool
        var pluginCannotDisableOrSpoof: Bool
        var fieldsAreCodesCountsSizesOnly: Bool

        enum CodingKeys: String, CodingKey {
            case hostAuthoritative = "host_authoritative"
            case pluginCannotDisableOrSpoof = "plugin_cannot_disable_or_spoof"
            case fieldsAreCodesCountsSizesOnly = "fields_are_codes_counts_sizes_only"
        }
    }

    var schema: String
    var name: String
    var outcomes: [SlotOutcome]
    var fields: [String]
    var forbidden: [String]
    var sampling: Sampling
    var ring: Ring
    var spanOnEveryPath: Bool
    var redaction: Redaction

    enum CodingKeys: String, CodingKey {
        case schema, kind, name, outcomes, fields, forbidden, sampling, ring
        case spanOnEveryPath = "span_on_every_path"
        case redaction
    }

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: [
            "schema", "kind", "name", "outcomes", "fields", "forbidden",
            "sampling", "ring", "span_on_every_path", "redaction",
        ])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        schema = try container.decode(String.self, forKey: .schema)
        guard schema == "fastform.slot-contract/1" else {
            throw FixtureValidationError.invalid("unsupported schema `\(schema)`")
        }
        let kind = try container.decode(String.self, forKey: .kind)
        guard kind == "telemetry_matrix" else {
            throw FixtureValidationError.invalid("not a telemetry matrix fixture")
        }
        name = try container.decode(String.self, forKey: .name)
        outcomes = try container.decode([SlotOutcome].self, forKey: .outcomes)
        fields = try container.decode([String].self, forKey: .fields)
        forbidden = try container.decode([String].self, forKey: .forbidden)
        sampling = try container.decode(Sampling.self, forKey: .sampling)
        ring = try container.decode(Ring.self, forKey: .ring)
        spanOnEveryPath = try container.decode(Bool.self, forKey: .spanOnEveryPath)
        redaction = try container.decode(Redaction.self, forKey: .redaction)
    }
}

private struct FixtureHeader: Decodable {
    var schema: String
    var kind: String
}

private struct FixtureExecution {
    var outcome: SlotOutcome
    var appliedEffects: Int
    var documentMutated: Bool
    var span: SlotSpan?
}

// MARK: - Slot contract tests

final class SlotContractTests: XCTestCase {
    private static let slotFixturesDirectory = repositoryRoot
        .appendingPathComponent("contracts/ui/fixtures/slot", isDirectory: true)

    func testSlotContractFixturesValidate() throws {
        let files = try Self.jsonFiles(in: Self.slotFixturesDirectory)
        XCTAssertFalse(files.isEmpty, "slot fixture matrix exists")

        let decoder = JSONDecoder()
        var kinds: [String: Int] = [:]
        for url in files {
            let data = try Data(contentsOf: url)
            let header = try decoder.decode(FixtureHeader.self, from: data)
            XCTAssertEqual(header.schema, "fastform.slot-contract/1", url.lastPathComponent)
            kinds[header.kind, default: 0] += 1

            switch header.kind {
            case "invocation":
                let fixture = try decoder.decode(InvocationFixture.self, from: data)
                try Self.validateInvocation(fixture, name: url.lastPathComponent)
                let debugRun = try Self.executeInvocation(fixture, config: .debug, name: url.lastPathComponent)
                XCTAssertEqual(debugRun.outcome, fixture.expectation.result, url.lastPathComponent)
                XCTAssertEqual(debugRun.appliedEffects, fixture.expectation.appliedEffects, url.lastPathComponent)
                XCTAssertEqual(debugRun.documentMutated, fixture.expectation.documentMutated, url.lastPathComponent)
                try Self.assertTelemetry(debugRun, fixture: fixture, sampled: fixture.telemetry.sampledDebug, name: url.lastPathComponent)
                let releaseRun = try Self.executeInvocation(fixture, config: .release, name: url.lastPathComponent)
                XCTAssertEqual(releaseRun.outcome, fixture.expectation.result, url.lastPathComponent)
                try Self.assertTelemetry(releaseRun, fixture: fixture, sampled: fixture.telemetry.sampledRelease, name: url.lastPathComponent)
            case "command_route_registry":
                let fixture = try decoder.decode(CommandRouteRegistryFixture.self, from: data)
                try Self.validateCommandRoutes(fixture)
            case "telemetry_matrix":
                let fixture = try decoder.decode(TelemetryMatrixFixture.self, from: data)
                try Self.validateTelemetryMatrix(fixture)
            default:
                XCTFail("\(url.lastPathComponent): unknown fixture kind `\(header.kind)`")
            }
        }
        XCTAssertEqual(kinds["invocation"], 19, "invocation fixture matrix count")
        XCTAssertEqual(kinds["command_route_registry"], 1)
        XCTAssertEqual(kinds["telemetry_matrix"], 1)
    }

    func testSeedHandlerSpoofRejected() throws {
        let directory = Self.slotFixturesDirectory.appendingPathComponent("invalid", isDirectory: true)
        let files = try Self.jsonFiles(in: directory)
        XCTAssertFalse(files.isEmpty, "seeded invalid slot fixtures exist")

        let decoder = JSONDecoder()
        for url in files {
            let data = try Data(contentsOf: url)
            let header = try decoder.decode(FixtureHeader.self, from: data)
            XCTAssertEqual(header.schema, "fastform.slot-contract/1", url.lastPathComponent)
            XCTAssertThrowsError(
                try {
                    switch header.kind {
                    case "invocation":
                        let fixture = try decoder.decode(InvocationFixture.self, from: data)
                        try Self.validateInvocation(fixture, name: url.lastPathComponent)
                    case "command_route_registry":
                        let fixture = try decoder.decode(CommandRouteRegistryFixture.self, from: data)
                        try Self.validateCommandRoutes(fixture)
                    case "telemetry_matrix":
                        let fixture = try decoder.decode(TelemetryMatrixFixture.self, from: data)
                        try Self.validateTelemetryMatrix(fixture)
                    default:
                        throw FixtureValidationError.invalid("unknown fixture kind")
                    }
                }(),
                "\(url.lastPathComponent) must be rejected"
            )
        }

        let spoof = try Data(contentsOf: directory.appendingPathComponent("handler-spoof-telemetry.json"))
        XCTAssertThrowsError(try decoder.decode(InvocationFixture.self, from: spoof))
        let mutation = try Data(contentsOf: directory.appendingPathComponent("handler-spoof-mutation.json"))
        XCTAssertThrowsError(try decoder.decode(InvocationFixture.self, from: mutation))
    }

    // MARK: - Invocation validation and execution

    private static func validateInvocation(_ fixture: InvocationFixture, name: String) throws {
        let call = fixture.call
        let pairValid = call.kind.accepts(slot: call.slot)
        let contractsValid = call.inputContract == call.kind.inputContract
            && call.outputContract == call.kind.outputContract
        let deadlineValid = call.deadlineUs > 0
        let nodeValid = SlotContractLimits.isValidStableID(call.node)
        let diagnosticValid = call.diagnostic?.isValid ?? true
        let allowedUnique = Set(call.allowedEffects).count == call.allowedEffects.count
        let table = RequiredCapTable()
        let allowedValid = table.validateAllowedEffects(
            Set(call.allowedEffects),
            slot: call.slot,
            kind: call.kind,
            origin: call.origin.slotOrigin
        )
        let callValid = pairValid && contractsValid && deadlineValid && nodeValid
            && diagnosticValid && allowedUnique && allowedValid
        if !callValid {
            guard fixture.expectation.result == .invalidInput else {
                throw FixtureValidationError.invalid(
                    "\(name): invalid call must expect invalid_input"
                )
            }
        } else if fixture.expectation.result == .invalidInput {
            throw FixtureValidationError.invalid(
                "\(name): valid call cannot expect invalid_input"
            )
        }
        if let output = fixture.handler.output {
            if let diagnostic = output.diagnostic, !diagnostic.isValid {
                throw FixtureValidationError.invalid("\(name): invalid output diagnostic")
            }
            if fixture.expectation.result == .ok {
                for effect in output.effects {
                    if table.requiredCap(
                        slot: call.slot,
                        kind: call.kind,
                        effect: effect.effect.kind
                    ).isDenied {
                        throw FixtureValidationError.invalid(
                            "\(name): denied effect \(effect.effect.kind) cannot expect ok"
                        )
                    }
                }
            }
        }
        guard fixture.telemetry.outcome == fixture.expectation.result else {
            throw FixtureValidationError.invalid("\(name): telemetry outcome mismatch")
        }
        guard fixture.telemetry.spans == 1 else {
            throw FixtureValidationError.invalid("\(name): every invoke emits one span")
        }
        guard fixture.telemetry.kind == call.kind else {
            throw FixtureValidationError.invalid("\(name): telemetry kind mismatch")
        }
        let expectedSlot = call.slot?.rawValue ?? "none"
        guard fixture.telemetry.slot == expectedSlot else {
            throw FixtureValidationError.invalid("\(name): telemetry slot mismatch")
        }
        let origin = call.origin.slotOrigin
        guard fixture.telemetry.origin == (origin.isHost ? "host" : "plugin") else {
            throw FixtureValidationError.invalid("\(name): telemetry origin mismatch")
        }
        guard fixture.telemetry.pluginID == origin.pluginId,
              fixture.telemetry.version == origin.version,
              fixture.telemetry.capSlot == origin.capabilityToken?.slot,
              fixture.telemetry.capGeneration == origin.capabilityToken?.generation
        else {
            throw FixtureValidationError.invalid("\(name): telemetry provenance mismatch")
        }
        let expectedErrorCode: SlotOutcome? = fixture.expectation.result == .ok ? nil : fixture.expectation.result
        guard fixture.telemetry.errorCode == expectedErrorCode else {
            throw FixtureValidationError.invalid("\(name): telemetry error_code mismatch")
        }
        if call.origin.slotOrigin.isHost {
            guard fixture.telemetry.pluginID == nil else {
                throw FixtureValidationError.invalid("\(name): host origin cannot carry plugin_id")
            }
        }
    }

    private static func executeInvocation(
        _ fixture: InvocationFixture,
        config: SlotTelemetryConfig,
        name: String
    ) throws -> FixtureExecution {
        let document = FakeDocumentEditing()
        let ui = RecordingUIApplier()
        let clock = ManualSlotClock()
        let watchdog = ScriptedSlotWatchdog()
        let authority = CapabilityAuthority()
        let origin = fixture.call.origin.slotOrigin
        if case .plugin(_, _, let token) = origin, let token {
            authority.install(
                token: token,
                needs: Set(fixture.authority.grants),
                valid: fixture.authority.tokenValid
            )
        }
        let telemetry = SlotTelemetry(config: config)
        let runtime = SlotRuntime(
            telemetry: telemetry,
            document: document,
            ui: ui,
            authority: authority,
            clock: clock,
            watchdog: watchdog
        )
        watchdog.fireNext = fixture.handler.watchdogFires
        let input = TestInput(inputContract: fixture.call.inputContract)
        let call = SlotCall<TestInput, TestOutput>(
            slot: fixture.call.slot,
            node: fixture.call.node,
            kind: fixture.call.kind,
            input: input,
            output: fixture.call.outputContract,
            allowedEffects: Set(fixture.call.allowedEffects),
            deadline: .microseconds(Int64(fixture.call.deadlineUs)),
            diagnostic: fixture.call.diagnostic,
            origin: origin
        )
        let handler = TestSlotHandler<TestInput, TestOutput> { _ in
            if fixture.handler.delayUs > 0 {
                clock.advanceMicros(fixture.handler.delayUs)
            }
            switch fixture.handler.result {
            case .failure:
                guard let error = fixture.handler.error else {
                    return .failure(.internalError)
                }
                return .failure(Self.slotError(for: error))
            case .ok:
                guard let output = fixture.handler.output else {
                    return .failure(.invalidOutput)
                }
                return .success(SlotOutput(
                    value: TestOutput(outputContract: output.contract, byteCount: output.byteCount),
                    effects: output.effects.map(\.effect),
                    diagnostic: output.diagnostic
                ))
            }
        }
        let result = runtime.invoke(call, using: handler)
        let outcome: SlotOutcome
        let appliedEffects: Int
        switch result {
        case .success(let output):
            outcome = .ok
            appliedEffects = output.effects.count
        case .failure(let error):
            outcome = SlotOutcome(error)
            appliedEffects = 0
        }
        let span = telemetry.spans.last
        _ = name
        return FixtureExecution(
            outcome: outcome,
            appliedEffects: appliedEffects,
            documentMutated: document.generation > 0,
            span: span
        )
    }

    private static func assertTelemetry(
        _ run: FixtureExecution,
        fixture: InvocationFixture,
        sampled: Bool,
        name: String
    ) throws {
        let telemetry = fixture.telemetry
        guard let span = run.span else {
            throw FixtureValidationError.invalid("\(name): missing telemetry span")
        }
        XCTAssertEqual(span.outcome, telemetry.outcome, name)
        XCTAssertEqual(span.slotName, telemetry.slot, name)
        XCTAssertEqual(span.kind, telemetry.kind, name)
        XCTAssertEqual(span.originName, telemetry.origin, name)
        XCTAssertEqual(span.pluginID, telemetry.pluginID, name)
        XCTAssertEqual(span.version, telemetry.version, name)
        XCTAssertEqual(span.capSlot, telemetry.capSlot, name)
        XCTAssertEqual(span.capGeneration, telemetry.capGeneration, name)
        XCTAssertEqual(span.errorCode, telemetry.errorCode?.rawValue, name)
        XCTAssertEqual(span.sampled, sampled, "\(name): sampling mismatch")
        XCTAssertEqual(span.inputBytes, 0, name)
        // The span carries only closed codes, counts and sizes.
        let mirrorStrings = Self.strings(in: span)
        for value in mirrorStrings {
            XCTAssertFalse(value.contains("@"), "\(name): PII in telemetry: \(value)")
            XCTAssertFalse(value.contains("/"), "\(name): path in telemetry: \(value)")
            XCTAssertFalse(value.contains(" "), "\(name): free text in telemetry: \(value)")
        }
    }

    private static func validateCommandRoutes(_ fixture: CommandRouteRegistryFixture) throws {
        guard fixture.expect.unknownRejected, fixture.expect.duplicatesRejected else {
            throw FixtureValidationError.invalid("command route expectations must reject")
        }
        guard fixture.hostCommands.count == CommandId.allCases.count,
              Set(fixture.hostCommands) == Set(CommandId.allCases),
              Set(fixture.hostCommands).count == fixture.hostCommands.count
        else {
            throw FixtureValidationError.invalid("host_commands must cover all built-in CommandIds")
        }
        let router = CommandRouter()
        for command in fixture.hostCommands {
            guard route(for: command, in: router) == .host else {
                throw FixtureValidationError.invalid("built-in \(command.rawValue) must be host")
            }
        }
        for entry in fixture.pluginCommands {
            guard entry.route == "slot.command", entry.command.isPlugin else {
                throw FixtureValidationError.invalid("plugin route must be slot.command on a plugin id")
            }
            try router.registerPluginCommand(entry.command)
            guard route(for: entry.command, in: router) == .slot(.command) else {
                throw FixtureValidationError.invalid("plugin command must route to slot.command")
            }
        }
        for unknown in fixture.unknownCommands {
            guard route(for: unknown, in: router) == nil else {
                throw FixtureValidationError.invalid("unknown command \(unknown.rawValue) must fail")
            }
        }
    }

    private static func validateTelemetryMatrix(_ fixture: TelemetryMatrixFixture) throws {
        guard Set(fixture.outcomes) == Set(SlotOutcome.allCases),
              fixture.outcomes.count == SlotOutcome.allCases.count
        else {
            throw FixtureValidationError.invalid("telemetry matrix must cover every outcome")
        }
        guard fixture.fields == SlotSpan.telemetryFieldNames else {
            throw FixtureValidationError.invalid("telemetry fields drift from the span schema")
        }
        guard Set(fixture.fields).isDisjoint(with: Set(fixture.forbidden)) else {
            throw FixtureValidationError.invalid("forbidden payload fields cannot be logged")
        }
        for required in ["payload", "pii", "strings", "obj_ids", "paths", "network"] {
            guard fixture.forbidden.contains(required) else {
                throw FixtureValidationError.invalid("forbidden list must name \(required)")
            }
        }
        guard fixture.sampling.errorsPercent == 100,
              fixture.sampling.okPercentRelease == 1,
              fixture.sampling.okPercentDebug == 100
        else {
            throw FixtureValidationError.invalid("sampling policy drift")
        }
        guard fixture.ring.maxSpans == 1024,
              fixture.ring.maxBytes == 256 * 1024,
              fixture.ring.dropPolicy == "oldest",
              !fixture.ring.network
        else {
            throw FixtureValidationError.invalid("ring policy drift")
        }
        guard fixture.spanOnEveryPath,
              fixture.redaction.hostAuthoritative,
              fixture.redaction.pluginCannotDisableOrSpoof,
              fixture.redaction.fieldsAreCodesCountsSizesOnly
        else {
            throw FixtureValidationError.invalid("telemetry invariants must hold")
        }
    }

    // MARK: - Helpers

    private static var repositoryRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
    }

    private static func jsonFiles(in directory: URL) throws -> [URL] {
        try FileManager.default.contentsOfDirectory(
            at: directory,
            includingPropertiesForKeys: [.isRegularFileKey],
            options: [.skipsHiddenFiles]
        )
        .filter { $0.pathExtension == "json" }
        .filter { (try? $0.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true }
        .sorted { $0.lastPathComponent < $1.lastPathComponent }
    }

    private static func slotError(for outcome: SlotOutcome) -> SlotError {
        switch outcome {
        case .ok: return .internalError
        case .invalidInput: return .invalidInput
        case .invalidOutput: return .invalidOutput
        case .invalidEffect: return .invalidEffect
        case .denied: return .denied
        case .deadlineExceeded: return .deadlineExceeded
        case .unresponsive: return .unresponsive
        case .trap: return .trap
        case .limit: return .limit
        case .internalError: return .internalError
        }
    }

    private static func route(for command: CommandId, in router: CommandRouter) -> CommandRoute? {
        try? router.route(for: command)
    }

    private static func strings(in value: Any) -> [String] {
        var found: [String] = []
        if let string = value as? String {
            found.append(string)
        }
        for child in Mirror(reflecting: value).children {
            found.append(contentsOf: strings(in: child.value))
        }
        return found
    }
}
