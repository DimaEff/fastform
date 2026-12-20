import Foundation

/// Validation errors of the closed built-in command registry.
enum CommandRegistryError: Error, Equatable, Sendable, CustomStringConvertible {
    case unknownCommand(String)
    case notBuiltIn(CommandId)

    var description: String {
        switch self {
        case .unknownCommand(let raw): "unknown CommandId `\(raw)`"
        case .notBuiltIn(let command): "`\(command.rawValue)` is not a built-in CommandId"
        }
    }
}

/// Validation view of the closed `CommandId` registry (`design/48 §3.4`).
///
/// `CommandId` itself lives in `Shared/Contracts/DTOs.swift`; this is a
/// consumer, not a second enum. Built-ins are the 48 declared cases; plugin
/// commands require `CommandRouter.registerPluginCommand`.
enum CommandRegistry {
    static var builtIns: [CommandId] { CommandId.builtInCases }

    static var count: Int { CommandId.builtInCases.count }

    /// Resolves a built-in command; unknown ids and plugin names return `nil`.
    static func resolve(_ rawValue: String) -> CommandId? {
        guard let command = CommandId(rawValue: rawValue), command.isBuiltIn else {
            return nil
        }
        return command
    }

    /// Resolves a raw built-in id or throws a typed registry error.
    static func validate(_ rawValue: String) throws -> CommandId {
        if let command = resolve(rawValue) {
            return command
        }
        if let command = CommandId(rawValue: rawValue), command.isPlugin {
            throw CommandRegistryError.notBuiltIn(command)
        }
        throw CommandRegistryError.unknownCommand(rawValue)
    }

    /// Rejects unknown and plugin commands outside the built-in registry.
    static func requireBuiltIn(_ command: CommandId) throws -> CommandId {
        guard command.isBuiltIn else {
            throw CommandRegistryError.notBuiltIn(command)
        }
        return command
    }
}

/// Validation view of the closed `PredicateId` registry (`design/48 §3.4`).
///
/// Predicates are a closed enum, never expressions; layout and theme are
/// renderer inputs and are not predicates.
enum PredicateRegistry {
    static var all: [PredicateId] { PredicateId.allCases }

    static func resolve(_ rawValue: String) -> PredicateId? {
        PredicateId(rawValue: rawValue)
    }
}
