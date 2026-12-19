import Foundation

/// One entry of the Insert menu owned by `ToolState` (`design/48 §2.3`,
/// `§3.7`, `§4.6`).
///
/// Unimplemented items stay visible but disabled with an explicit reason.
/// In M4 Image and PDF/File are disabled until the D4/M5 resource-import
/// amendment.
struct InsertMenuItem: Equatable, Hashable, Sendable {
    var id: StableID
    var labelKey: I18nKey
    var iconId: IconId?
    var command: CommandId
    var isEnabled: Bool
    var disabledReasonKey: I18nKey?

    init(
        id: StableID,
        labelKey: I18nKey,
        iconId: IconId? = nil,
        command: CommandId,
        isEnabled: Bool = true,
        disabledReasonKey: I18nKey? = nil
    ) {
        self.id = id
        self.labelKey = labelKey
        self.iconId = iconId
        self.command = command
        self.isEnabled = isEnabled
        self.disabledReasonKey = disabledReasonKey
    }
}

/// Owner of tool palette, active-tool label and tool-options state
/// (`design/48 §2.3`, `§2.5`, `§3.7`).
struct ToolState: Equatable, Sendable {
    /// The active tool label is shown under the capsule for 1.5 seconds.
    static let activeLabelDuration: TimeInterval = 1.5

    /// M4 has no pasteboard, drag-and-drop or image-import data path; Insert
    /// items stay disabled with a reason (`design/48 §3.7`, D4).
    static let pasteboardImportAllowed = false
    static let dragDropImportAllowed = false
    static let imageImportAllowed = false

    /// M4 eraser has no pixel `Mask`/`Split` controls (`design/48 §4.3`);
    /// those belong to M5 and are never rendered.
    static let eraserPixelControlsAvailable = false

    /// Insert menu entries in display order. Image and File are disabled
    /// with a visible "later" reason; nothing imports data in M4.
    static let insertMenuItems: [InsertMenuItem] = [
        InsertMenuItem(
            id: "insert.note",
            labelKey: "tool.insert.note",
            iconId: "icon.insert.note",
            command: .insertNote
        ),
        InsertMenuItem(
            id: "insert.text",
            labelKey: "tool.insert.text",
            iconId: "icon.insert.text",
            command: .insertText
        ),
        InsertMenuItem(
            id: "insert.shape",
            labelKey: "tool.insert.shape",
            iconId: "icon.insert.shape",
            command: .insertShape
        ),
        InsertMenuItem(
            id: "insert.image",
            labelKey: "tool.insert.image",
            iconId: "icon.insert.image",
            command: .insertImage,
            isEnabled: false,
            disabledReasonKey: "insert.disabled.later"
        ),
        InsertMenuItem(
            id: "insert.file",
            labelKey: "tool.insert.file",
            iconId: "icon.insert.file",
            command: .insertFile,
            isEnabled: false,
            disabledReasonKey: "insert.disabled.later"
        ),
        InsertMenuItem(
            id: "insert.drawing",
            labelKey: "tool.insert.drawing",
            iconId: "icon.insert.drawing",
            command: .insertDrawing
        ),
    ]

    var activeTool: ToolId
    /// Active eraser mode; M4 offers only object/stroke-level erasing.
    var eraserMode: EraserMode
    var isToolOptionsPresented: Bool
    var isPaletteVisible: Bool
    /// Remaining seconds the transient active-tool label stays visible.
    var activeToolLabelRemaining: TimeInterval

    init(
        activeTool: ToolId = .brush,
        eraserMode: EraserMode = .object,
        isToolOptionsPresented: Bool = false,
        isPaletteVisible: Bool = true,
        activeToolLabelRemaining: TimeInterval = 0
    ) {
        self.activeTool = activeTool
        self.eraserMode = eraserMode
        self.isToolOptionsPresented = isToolOptionsPresented
        self.isPaletteVisible = isPaletteVisible
        self.activeToolLabelRemaining = max(0, activeToolLabelRemaining)
    }

    /// The eraser only has object/stroke-level mode in M4; pixel `Mask` and
    /// `Split` are M5 and cannot be selected.
    mutating func setEraserMode(_ mode: EraserMode) {
        guard mode.isObjectLevel else { return }
        eraserMode = mode
    }

    /// The label under the capsule is visible only during the 1.5 s window.
    var showsActiveToolLabel: Bool { activeToolLabelRemaining > 0 }

    /// Selecting a tool restarts the 1.5 s active label.
    mutating func select(_ tool: ToolId) {
        activeTool = tool
        activeToolLabelRemaining = Self.activeLabelDuration
    }

    /// Advances the transient label timer by `delta` seconds.
    mutating func tick(by delta: TimeInterval) {
        activeToolLabelRemaining = max(0, activeToolLabelRemaining - max(0, delta))
    }

    static func insertItem(for command: CommandId) -> InsertMenuItem? {
        insertMenuItems.first { $0.command == command }
    }

    static func isInsertEnabled(_ command: CommandId) -> Bool {
        insertItem(for: command)?.isEnabled ?? false
    }

    static func disabledReason(for command: CommandId) -> I18nKey? {
        guard let item = insertItem(for: command), !item.isEnabled else { return nil }
        return item.disabledReasonKey
    }
}
