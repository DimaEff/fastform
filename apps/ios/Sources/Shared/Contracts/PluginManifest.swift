import Foundation

/// Why a Swift-side manifest fragment failed strict parsing/validation.
enum PluginManifestError: Error, Equatable, Sendable, CustomStringConvertible {
    case unknownSection(String)
    case unknownKey(section: String, key: String)
    case invalidValue(key: String, value: String)
    case invalidSchema(UInt32)
    case duplicateFeature(String)
    case limitExceeded
    case surfaceMappingMissing

    var description: String {
        switch self {
        case .unknownSection(let name): "unknown section [\(name)]"
        case .unknownKey(let section, let key): "unknown key `\(key)` in [\(section)]"
        case .invalidValue(let key, let value): "invalid value `\(value)` for `\(key)`"
        case .invalidSchema(let schema): "unsupported manifest schema \(schema)"
        case .duplicateFeature(let feature): "duplicate host feature `\(feature)`"
        case .limitExceeded: "host requirements limit exceeded"
        case .surfaceMappingMissing: "surface:embedded requires capabilities.embedded and document.resources = read"
        }
    }
}

/// Strict parser for the host-facing subset of `plugin.toml` (schema 2).
///
/// Covers the closed `[host_requirements].features` vocabulary, exact
/// `api_level`, `[permissions].filesystem`, `[artifact].arch`, and the
/// `surface:embedded` capability/permission mapping; unknown keys and
/// unknown sections are rejected.
struct PluginManifest: Equatable, Sendable {
    var schema: UInt32?
    var apiLevel: AbiVersion?
    var pluginId: PluginId?
    var pluginVersion: String?
    var manifestTier: String?
    var entryKind: String?
    var hostRequirements: PluginRequires
    var filesystem: String?
    var artifactArch: String?
    var documentRead: String?
    var documentWrite: String?
    var documentHistory: Bool?
    var documentResources: String?
    var storageOwn: Bool?
    var uiPanel: String?
    var aiInvoke: Bool?
    var interopOtherPlugin: [String]
    var embeddedMediaTypes: [String]
    var dependencies: [String: String]
    var optionalDependencies: [String: String]

    init(
        schema: UInt32? = nil,
        apiLevel: AbiVersion? = nil,
        pluginId: PluginId? = nil,
        pluginVersion: String? = nil,
        manifestTier: String? = nil,
        entryKind: String? = nil,
        hostRequirements: PluginRequires = PluginRequires(),
        filesystem: String? = nil,
        artifactArch: String? = nil,
        documentRead: String? = nil,
        documentWrite: String? = nil,
        documentHistory: Bool? = nil,
        documentResources: String? = nil,
        storageOwn: Bool? = nil,
        uiPanel: String? = nil,
        aiInvoke: Bool? = nil,
        interopOtherPlugin: [String] = [],
        embeddedMediaTypes: [String] = [],
        dependencies: [String: String] = [:],
        optionalDependencies: [String: String] = [:]
    ) {
        self.schema = schema
        self.apiLevel = apiLevel
        self.pluginId = pluginId
        self.pluginVersion = pluginVersion
        self.manifestTier = manifestTier
        self.entryKind = entryKind
        self.hostRequirements = hostRequirements
        self.filesystem = filesystem
        self.artifactArch = artifactArch
        self.documentRead = documentRead
        self.documentWrite = documentWrite
        self.documentHistory = documentHistory
        self.documentResources = documentResources
        self.storageOwn = storageOwn
        self.uiPanel = uiPanel
        self.aiInvoke = aiInvoke
        self.interopOtherPlugin = interopOtherPlugin
        self.embeddedMediaTypes = embeddedMediaTypes
        self.dependencies = dependencies
        self.optionalDependencies = optionalDependencies
    }

    static let allowedSections: Set<String> = [
        "plugin", "entry", "interfaces", "services", "activation", "capabilities",
        "host_requirements", "permissions", "limits", "dependencies",
        "optional_dependencies", "signature", "assets", "build", "artifact",
    ]

    static func parse(toml: String) throws -> PluginManifest {
        var manifest = PluginManifest()
        var section = ""
        var seenKeys: Set<String> = []
        var manifestApiLevel: AbiVersion?
        var topApiLevel: AbiVersion?

        for rawLine in toml.split(separator: "\n", omittingEmptySubsequences: false) {
            var line = String(rawLine)
            if line.hasSuffix("\r") { line.removeLast() }
            line = stripComment(line).trimmingCharacters(in: .whitespaces)
            if line.isEmpty { continue }

            if line.hasPrefix("[[") {
                throw PluginManifestError.unknownSection(line)
            }
            if line.hasPrefix("[") {
                guard line.hasSuffix("]"), line.count > 2 else {
                    throw PluginManifestError.unknownSection(line)
                }
                var name = String(line.dropFirst().dropLast()).trimmingCharacters(in: .whitespaces)
                if name.hasSuffix(".") { name.removeLast() }
                guard allowedSections.contains(name) else {
                    throw PluginManifestError.unknownSection(name)
                }
                section = name
                continue
            }

            guard let equals = line.firstIndex(of: "=") else {
                throw PluginManifestError.invalidValue(key: "line", value: line)
            }
            let key = line[..<equals].trimmingCharacters(in: .whitespaces)
            let value = line[line.index(after: equals)...].trimmingCharacters(in: .whitespaces)
            let qualified = section.isEmpty ? key : "\(section).\(key)"
            guard seenKeys.insert(qualified).inserted else {
                if section == "host_requirements" && key == "features" {
                    throw PluginManifestError.duplicateFeature("features")
                }
                throw PluginManifestError.invalidValue(key: qualified, value: "duplicate key")
            }

            switch section {
            case "":
                switch key {
                case "schema":
                    let schema = try parseUInt32(value, key: key)
                    guard schema == 2 else { throw PluginManifestError.invalidSchema(schema) }
                    manifest.schema = schema
                case "api_level":
                    let level = try parseAbiLevel(value, key: key)
                    topApiLevel = level
                    manifest.apiLevel = level
                default:
                    throw PluginManifestError.unknownKey(section: "root", key: key)
                }
            case "plugin":
                switch key {
                case "id":
                    let id = try parseString(value, key: key)
                    guard let pluginId = PluginId(rawValue: id) else {
                        throw PluginManifestError.invalidValue(key: key, value: id)
                    }
                    manifest.pluginId = pluginId
                case "version":
                    let version = try parseString(value, key: key)
                    guard PluginRef.isExactVersion(version) else {
                        throw PluginManifestError.invalidValue(key: key, value: version)
                    }
                    manifest.pluginVersion = version
                case "api_level":
                    let level = try parseAbiLevel(value, key: key)
                    manifestApiLevel = level
                    if let topApiLevel, topApiLevel != level {
                        throw PluginManifestError.invalidValue(key: key, value: "conflicting api_level")
                    }
                    manifest.apiLevel = level
                case "tier":
                    let tier = try parseString(value, key: key)
                    guard ["core", "verified", "community", "local"].contains(tier) else {
                        throw PluginManifestError.invalidValue(key: key, value: tier)
                    }
                    manifest.manifestTier = tier
                case "name", "min_host", "license", "description", "homepage":
                    _ = try parseString(value, key: key)
                case "authors":
                    _ = try parseStringArray(value, key: key)
                default:
                    throw PluginManifestError.unknownKey(section: section, key: key)
                }
            case "host_requirements":
                guard key == "features" else {
                    throw PluginManifestError.unknownKey(section: section, key: key)
                }
                let names = try parseStringArray(value, key: key)
                manifest.hostRequirements = try parseFeatures(names)
            case "permissions":
                switch key {
                case "network":
                    _ = try parseStringArray(value, key: key)
                case "clipboard":
                    let clipboard = try parseString(value, key: key)
                    guard ["none", "write", "read"].contains(clipboard) else {
                        throw PluginManifestError.invalidValue(key: key, value: clipboard)
                    }
                case "filesystem":
                    let filesystem = try parseString(value, key: key)
                    guard ["none", "data-dir", "scoped"].contains(filesystem) else {
                        throw PluginManifestError.invalidValue(key: key, value: filesystem)
                    }
                    manifest.filesystem = filesystem
                default:
                    throw PluginManifestError.unknownKey(section: section, key: key)
                }
            case "artifact":
                guard key == "arch" else {
                    throw PluginManifestError.unknownKey(section: section, key: key)
                }
                let arch = try parseString(value, key: key)
                guard ["arm64", "x86_64", "wasm32"].contains(arch) else {
                    throw PluginManifestError.invalidValue(key: key, value: arch)
                }
                manifest.artifactArch = arch
            case "capabilities":
                switch key {
                case "document.read":
                    let read = try parseString(value, key: key)
                    guard ["none", "selection", "page", "all"].contains(read) else {
                        throw PluginManifestError.invalidValue(key: key, value: read)
                    }
                    manifest.documentRead = read
                case "document.write":
                    let write = try parseString(value, key: key)
                    guard ["none", "own-layer", "scene"].contains(write) else {
                        throw PluginManifestError.invalidValue(key: key, value: write)
                    }
                    manifest.documentWrite = write
                case "document.history":
                    manifest.documentHistory = try parseBool(value, key: key)
                case "document.resources":
                    let resources = try parseString(value, key: key)
                    guard ["none", "read"].contains(resources) else {
                        throw PluginManifestError.invalidValue(key: key, value: resources)
                    }
                    manifest.documentResources = resources
                case "storage.own":
                    manifest.storageOwn = try parseBool(value, key: key)
                case "ui.panel":
                    let panel = try parseString(value, key: key)
                    guard ["none", "declarative", "sandboxed-iframe"].contains(panel) else {
                        throw PluginManifestError.invalidValue(key: key, value: panel)
                    }
                    manifest.uiPanel = panel
                case "ai.invoke":
                    manifest.aiInvoke = try parseBool(value, key: key)
                case "interop.other_plugin":
                    manifest.interopOtherPlugin = try parseStringArray(value, key: key)
                case "embedded":
                    manifest.embeddedMediaTypes = try parseStringArray(value, key: key)
                default:
                    throw PluginManifestError.unknownKey(section: section, key: key)
                }
            case "entry":
                switch key {
                case "kind":
                    let kind = try parseString(value, key: key)
                    guard ["wasm-component", "static-rust", "declarative"].contains(kind) else {
                        throw PluginManifestError.invalidValue(key: key, value: kind)
                    }
                    manifest.entryKind = kind
                case "path", "component_hash", "wit_hash", "api_section":
                    _ = try parseString(value, key: key)
                default:
                    throw PluginManifestError.unknownKey(section: section, key: key)
                }
            case "interfaces":
                guard ["provides", "requires"].contains(key) else {
                    throw PluginManifestError.unknownKey(section: section, key: key)
                }
                _ = try parseStringArray(value, key: key)
            case "services":
                guard ["provides", "requires"].contains(key) else {
                    throw PluginManifestError.unknownKey(section: section, key: key)
                }
                _ = try parseArray(value, key: key)
            case "activation":
                guard ["on_tool", "on_selection_kind", "on_uri", "on_media_type"].contains(key) else {
                    throw PluginManifestError.unknownKey(section: section, key: key)
                }
                _ = try parseStringArray(value, key: key)
            case "limits":
                guard ["memory_mb", "frame_budget_us", "cpu_ms_per_sec", "wall_ms_per_op", "storage_mb"].contains(key) else {
                    throw PluginManifestError.unknownKey(section: section, key: key)
                }
                _ = try parseUInt32(value, key: key)
            case "dependencies", "optional_dependencies":
                guard let pluginId = PluginId(rawValue: key) else {
                    throw PluginManifestError.invalidValue(key: key, value: key)
                }
                let version = try parseString(value, key: key)
                guard PluginRef.isExactVersion(version) else {
                    throw PluginManifestError.invalidValue(key: key, value: version)
                }
                if section == "dependencies" {
                    manifest.dependencies[pluginId.rawValue] = version
                } else {
                    manifest.optionalDependencies[pluginId.rawValue] = version
                }
            case "signature":
                guard ["scheme", "public_key", "file"].contains(key) else {
                    throw PluginManifestError.unknownKey(section: section, key: key)
                }
                _ = try parseString(value, key: key)
            case "assets":
                guard ["icons", "params"].contains(key) else {
                    throw PluginManifestError.unknownKey(section: section, key: key)
                }
                _ = try parseString(value, key: key)
            case "build":
                switch key {
                case "reproducible": _ = try parseBool(value, key: key)
                case "toolchain": _ = try parseString(value, key: key)
                default: throw PluginManifestError.unknownKey(section: section, key: key)
                }
            default:
                throw PluginManifestError.unknownSection(section)
            }
        }

        if let topApiLevel, let manifestApiLevel, topApiLevel != manifestApiLevel {
            throw PluginManifestError.invalidValue(key: "api_level", value: "conflicting api_level")
        }
        if let apiLevel = topApiLevel ?? manifestApiLevel {
            manifest.apiLevel = apiLevel
        }
        if !manifest.hostRequirements.isValid {
            throw PluginManifestError.limitExceeded
        }
        return manifest
    }

    private static func parseFeatures(_ names: [String]) throws -> PluginRequires {
        guard names.count <= HostFeature.maxFeatures else {
            throw PluginManifestError.limitExceeded
        }
        var features: [HostFeature] = []
        var seen: Set<HostFeature> = []
        for name in names {
            guard let feature = HostFeature(rawValue: name) else {
                throw PluginManifestError.invalidValue(key: "features", value: name)
            }
            guard seen.insert(feature).inserted else {
                throw PluginManifestError.duplicateFeature(name)
            }
            features.append(feature)
        }
        return PluginRequires(hostFeatures: features)
    }

    private static func stripComment(_ line: String) -> String {
        var inString = false
        var escaped = false
        var result = ""
        for character in line {
            if escaped {
                result.append(character)
                escaped = false
                continue
            }
            if character == "\\" && inString {
                result.append(character)
                escaped = true
                continue
            }
            if character == "\"" {
                inString.toggle()
            }
            if character == "#" && !inString {
                break
            }
            result.append(character)
        }
        return result
    }

    private static func parseString(_ value: String, key: String) throws -> String {
        guard value.count >= 2, value.first == "\"", value.last == "\"" else {
            throw PluginManifestError.invalidValue(key: key, value: value)
        }
        let inner = String(value.dropFirst().dropLast())
        var result = ""
        var escaped = false
        for character in inner {
            if escaped {
                switch character {
                case "n": result.append("\n")
                case "t": result.append("\t")
                case "\"": result.append("\"")
                case "\\": result.append("\\")
                default: result.append(character)
                }
                escaped = false
                continue
            }
            if character == "\\" {
                escaped = true
                continue
            }
            if character == "\"" {
                throw PluginManifestError.invalidValue(key: key, value: value)
            }
            result.append(character)
        }
        if escaped { throw PluginManifestError.invalidValue(key: key, value: value) }
        return result
    }

    private static func parseBool(_ value: String, key: String) throws -> Bool {
        switch value {
        case "true": return true
        case "false": return false
        default: throw PluginManifestError.invalidValue(key: key, value: value)
        }
    }

    private static func parseUInt32(_ value: String, key: String) throws -> UInt32 {
        guard !value.isEmpty, value.allSatisfy({ $0.isASCII && $0.isNumber }), let number = UInt32(value) else {
            throw PluginManifestError.invalidValue(key: key, value: value)
        }
        return number
    }

    private static func parseAbiLevel(_ value: String, key: String) throws -> AbiVersion {
        let number = try parseUInt32(value, key: key)
        guard let major = UInt16(exactly: number) else {
            throw PluginManifestError.invalidValue(key: key, value: value)
        }
        return AbiVersion(major: major, minor: 0, patch: 0)
    }

    private static func parseArray(_ value: String, key: String) throws -> [String] {
        guard value.hasPrefix("["), value.hasSuffix("]") else {
            throw PluginManifestError.invalidValue(key: key, value: value)
        }
        let inner = value.dropFirst().dropLast().trimmingCharacters(in: .whitespaces)
        if inner.isEmpty { return [] }
        var elements: [String] = []
        var current = ""
        var inString = false
        var escaped = false
        for character in inner {
            if escaped {
                current.append(character)
                escaped = false
                continue
            }
            if character == "\\" && inString {
                current.append(character)
                escaped = true
                continue
            }
            if character == "\"" {
                inString.toggle()
                current.append(character)
                continue
            }
            if character == "," && !inString {
                elements.append(current.trimmingCharacters(in: .whitespaces))
                current = ""
                continue
            }
            current.append(character)
        }
        if inString { throw PluginManifestError.invalidValue(key: key, value: value) }
        elements.append(current.trimmingCharacters(in: .whitespaces))
        if elements.contains(where: \.isEmpty) {
            throw PluginManifestError.invalidValue(key: key, value: value)
        }
        return elements
    }

    private static func parseStringArray(_ value: String, key: String) throws -> [String] {
        try parseArray(value, key: key).map { try parseString($0, key: key) }
    }

    /// Exact host API equality; ranges are never accepted.
    func accepts(hostApi: AbiVersion) -> Bool {
        apiLevel == hostApi
    }

    /// Semantic checks JSON/TOML syntax cannot express.
    func validateSemantics() throws {
        guard hostRequirements.isValid else { throw PluginManifestError.limitExceeded }
        if hostRequirements.hostFeatures.contains(.surfaceEmbedded) {
            guard !embeddedMediaTypes.isEmpty, documentResources == "read" else {
                throw PluginManifestError.surfaceMappingMissing
            }
        }
    }

    /// Deterministic host-requirements fingerprint for lock/config hashing
    /// (the concrete config/lock hash is `BLAKE3(canonical_cbor)` in the Rust
    /// contract gates; this Swift side proves the input changes).
    var configurationDigest: UInt64 {
        let canonical = [
            "schema=\(schema.map(String.init) ?? "")",
            "api=\(apiLevel.map { "\($0.major).\($0.minor).\($0.patch)" } ?? "")",
            lockRequirementLine,
            "filesystem=\(filesystem ?? "")",
            "arch=\(artifactArch ?? "")",
            "embedded=\(embeddedMediaTypes.sorted().joined(separator: ","))",
            "resources=\(documentResources ?? "")",
        ].joined(separator: "|")
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325
        for byte in canonical.utf8 {
            hash ^= UInt64(byte)
            hash = hash &* 0x0000_0100_0000_01b3
        }
        return hash
    }

    /// Canonical lock line contributed by `[host_requirements]`.
    var lockRequirementLine: String {
        let features = hostRequirements.hostFeatures.map(\.rawValue).sorted().joined(separator: ",")
        return "host_requirements=\(features)"
    }

    func requiresLockRegeneration(comparedTo other: PluginManifest) -> Bool {
        configurationDigest != other.configurationDigest
            || lockRequirementLine != other.lockRequirementLine
    }
}
