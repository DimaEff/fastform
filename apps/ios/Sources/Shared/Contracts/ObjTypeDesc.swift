import Foundation

/// One plugin object type descriptor (`design/48 §4.8`, `§3.10`).
///
/// `PluginContributions.objectTypes` is the only source of the
/// `can_edit/can_resize/can_bind/can_receive` flags; the host derives
/// `FfObjInfo.flags` from this value, never from plugin code.
struct ObjTypeDesc: Equatable, Hashable, Sendable {
    var typeId: PluginTypeId
    var canEdit: Bool
    var canResize: Bool
    var canBind: Bool
    var canReceive: [PluginTypeId]

    init(
        typeId: PluginTypeId,
        canEdit: Bool = false,
        canResize: Bool = false,
        canBind: Bool = false,
        canReceive: [PluginTypeId] = []
    ) {
        self.typeId = typeId
        self.canEdit = canEdit
        self.canResize = canResize
        self.canBind = canBind
        self.canReceive = canReceive
    }

    func canReceive(_ incoming: PluginTypeId) -> Bool {
        canReceive.contains(incoming)
    }
}

/// The neutral form of `FfObjInfo.flags` bits 0...5.
struct ObjInfoFlags: OptionSet, Hashable, Equatable, Sendable {
    let rawValue: UInt32

    static let canEdit = ObjInfoFlags(rawValue: 1 << 0)
    static let canResize = ObjInfoFlags(rawValue: 1 << 1)
    static let canBind = ObjInfoFlags(rawValue: 1 << 2)
    static let available = ObjInfoFlags(rawValue: 1 << 3)
    static let missingBrush = ObjInfoFlags(rawValue: 1 << 4)
    static let truncated = ObjInfoFlags(rawValue: 1 << 5)

    static func from(_ descriptor: ObjTypeDesc) -> ObjInfoFlags {
        var flags: ObjInfoFlags = [.available]
        if descriptor.canEdit { flags.insert(.canEdit) }
        if descriptor.canResize { flags.insert(.canResize) }
        if descriptor.canBind { flags.insert(.canBind) }
        return flags
    }
}
