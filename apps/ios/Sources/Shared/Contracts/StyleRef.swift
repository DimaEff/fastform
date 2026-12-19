/// Semantic color tokens; descriptors never carry hex colors.
enum ColorToken: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case colorCanvas = "color.canvas"
    case colorSurface = "color.surface"
    case colorAccent = "color.accent"
    case colorSelection = "color.selection"
    case colorDanger = "color.danger"
    case colorPlugin = "color.plugin"
}

enum RoleToken: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case primary
    case secondary
    case danger
    case ghost
}

enum TypeToken: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case title = "type.title"
    case body = "type.body"
    case caption = "type.caption"
}

enum SpaceToken: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case space1 = "space.1"
    case space2 = "space.2"
    case space3 = "space.3"
    case space4 = "space.4"
    case space5 = "space.5"
    case space6 = "space.6"
}

enum RadiusToken: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case s = "radius.s"
    case m = "radius.m"
    case l = "radius.l"
}

enum PreviewSizeToken: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case s
    case m
    case l
}

/// Semantic style reference attached to every leaf (`design/48 §3.3`).
struct StyleRef: Equatable, Hashable, Sendable {
    var color: ColorToken?
    var role: RoleToken?
    var type: TypeToken?
    var space: SpaceToken?
    var radius: RadiusToken?

    init(
        color: ColorToken? = nil,
        role: RoleToken? = nil,
        type: TypeToken? = nil,
        space: SpaceToken? = nil,
        radius: RadiusToken? = nil
    ) {
        self.color = color
        self.role = role
        self.type = type
        self.space = space
        self.radius = radius
    }
}

extension StyleRef: Codable {
    private enum CodingKeys: String, CodingKey {
        case color
        case role
        case type
        case space
        case radius
    }

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: ["color", "role", "type", "space", "radius"])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        color = try container.decodeIfPresent(ColorToken.self, forKey: .color)
        role = try container.decodeIfPresent(RoleToken.self, forKey: .role)
        type = try container.decodeIfPresent(TypeToken.self, forKey: .type)
        space = try container.decodeIfPresent(SpaceToken.self, forKey: .space)
        radius = try container.decodeIfPresent(RadiusToken.self, forKey: .radius)
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encodeIfPresent(color, forKey: .color)
        try container.encodeIfPresent(role, forKey: .role)
        try container.encodeIfPresent(type, forKey: .type)
        try container.encodeIfPresent(space, forKey: .space)
        try container.encodeIfPresent(radius, forKey: .radius)
    }
}
