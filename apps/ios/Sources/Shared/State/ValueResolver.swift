import Foundation

/// Neutral `ValueResolving` implementation over `UiState` (`design/50 §10.1`).
///
/// Deterministic and FFI-free: leaf bindings read `UiState` and never reach
/// FFI directly. Unknown refs fail closed (`nil` value, `false` enabled).
struct StateValueResolver: ValueResolving {
    var state: UiState

    init(state: UiState = UiState()) {
        self.state = state
    }

    func value(for ref: ValueRef) -> ControlValue? {
        if ref.hasPrefix("inspector.style.extra.") {
            let key = String(ref.dropFirst("inspector.style.extra.".count))
            return state.restyleDraft?.style.extra[key]
        }
        switch ref {
        case "export.area":
            return .string(state.exportDialog.area.rawValue)
        case "export.format":
            return .string(state.exportDialog.format)
        case "export.scale":
            return .integer(state.exportDialog.scale)
        case "export.background":
            return .string(state.exportDialog.background)
        case "document.empty":
            return .bool(state.objectCount == 0)
        case "document.hasObjects":
            return .bool(state.objectCount > 0)
        case "exportFrame.custom":
            return .bool(
                state.exportFrame.mode == .custom && state.exportFrame.validFrame != nil
            )
        case "inspector.style.editable":
            return .bool(state.restyleDraft?.style.enabled == true)
        case "inspector.style.size":
            if let style = state.restyleDraft?.style {
                return .number(Double(style.size))
            }
            if let stroke = state.stroke {
                return .number(stroke.size)
            }
            return nil
        case "inspector.style.opacity":
            if let style = state.restyleDraft?.style {
                return .number(Double(style.opacity))
            }
            if let stroke = state.stroke {
                return .number(stroke.opacity)
            }
            return nil
        case "inspector.style.color":
            if let style = state.restyleDraft?.style {
                return .integer(Int(style.color))
            }
            if let stroke = state.stroke {
                return .integer(Int(stroke.color))
            }
            return nil
        case "inspector.restyle.mixed", "inspector.restyle.readonly",
             "inspector.restyle.nonstroke", "inspector.restyle.missing_brush":
            return .bool(true)
        case "selection.nonempty":
            return .bool(!state.selection.isEmpty)
        case "selection.single":
            return .bool(state.selection.isSingle)
        case "selection.multi":
            return .bool(state.selection.isMulti)
        case "tool.brush":
            return .bool(state.tool == .brush)
        case "tool.eraser":
            return .bool(state.tool == .eraser)
        case "tool.select":
            return .bool(state.tool == .select)
        case "history.can_undo":
            return .bool(state.history.canUndo)
        case "history.can_redo":
            return .bool(state.history.canRedo)
        case "document.saved":
            return .bool(state.saveState == .clean)
        case "document.save_failed":
            return .bool(state.saveState == .failed)
        case "library.empty":
            return .bool(false)
        case "recovery.active":
            return .bool(false)
        default:
            return nil
        }
    }

    func isEnabled(_ ref: ValueRef) -> Bool {
        guard case .bool(let enabled) = value(for: ref) else {
            return false
        }
        return enabled
    }

    func isSelected(_ option: SegmentedValue, for ref: ValueRef) -> Bool {
        guard let current = value(for: ref) else {
            return false
        }
        switch (current, option) {
        case (.string(let left), .string(let right)):
            return left == right
        case (.integer(let left), .integer(let right)):
            return left == right
        case (.number(let left), .number(let right)):
            return left == right
        case (.bool(let left), .boolean(let right)):
            return left == right
        case (.number(let left), .integer(let right)):
            return left == Double(right)
        case (.integer(let left), .number(let right)):
            return Double(left) == right
        default:
            return false
        }
    }
}
