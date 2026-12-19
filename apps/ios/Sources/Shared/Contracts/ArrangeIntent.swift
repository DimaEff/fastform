/// A neutral sibling arrange request.
enum ArrangeIntent: String, Equatable, Hashable, Sendable {
    case forward
    case backward
    case front
    case back
}
