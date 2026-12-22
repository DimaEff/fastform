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

    /// Live image import is enabled in M5 (D14); pasteboard and drag-and-drop
    /// stay disabled (`design/50 §8.4`).
    static let pasteboardImportAllowed = false
    static let dragDropImportAllowed = false
    static let imageImportAllowed = true

    /// M5 adds the pixel `Split`/`Mask` eraser controls.
    static let eraserPixelControlsAvailable = true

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
            isEnabled: true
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
    /// Active eraser mode (Object/Split/Mask); default Object.
    var eraserMode: EraserMode
    /// Pixel eraser radius in points (0.5...128, default 8).
    var eraserRadius: Float
    var isToolOptionsPresented: Bool
    var isPaletteVisible: Bool
    /// Remaining seconds the transient active-tool label stays visible.
    var activeToolLabelRemaining: TimeInterval

    static let eraserRadiusRange: ClosedRange<Float> = 0.5...128
    static let eraserDefaultRadius: Float = 8

    init(
        activeTool: ToolId = .brush,
        eraserMode: EraserMode = .object,
        eraserRadius: Float = ToolState.eraserDefaultRadius,
        isToolOptionsPresented: Bool = false,
        isPaletteVisible: Bool = true,
        activeToolLabelRemaining: TimeInterval = 0
    ) {
        self.activeTool = activeTool
        self.eraserMode = eraserMode
        self.eraserRadius = min(
            max(eraserRadius, Self.eraserRadiusRange.lowerBound),
            Self.eraserRadiusRange.upperBound
        )
        self.isToolOptionsPresented = isToolOptionsPresented
        self.isPaletteVisible = isPaletteVisible
        self.activeToolLabelRemaining = max(0, activeToolLabelRemaining)
    }

    /// Object is always available; Split/Mask require pixel eraser controls.
    mutating func setEraserMode(_ mode: EraserMode) {
        guard mode.isObjectLevel || Self.eraserPixelControlsAvailable else { return }
        eraserMode = mode
    }

    mutating func setEraserRadius(_ radius: Float) {
        let clamped = min(
            max(radius, Self.eraserRadiusRange.lowerBound),
            Self.eraserRadiusRange.upperBound
        )
        eraserRadius = clamped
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
