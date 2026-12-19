import Foundation

/// Host-imperative command sink; host commands go directly to
/// `DocumentEditing`/host and never through `SlotRuntime`.
protocol HostCommandSink: AnyObject {
    func perform(_ command: CommandId) -> SlotError?
}

/// Result of one command dispatch.
struct CommandDispatchResult: Equatable, Sendable {
    var route: CommandRoute
    var effects: [Effect]
}

/// Registry and routing errors.
enum CommandRouteError: Error, Equatable, Sendable {
    case duplicateRoute(CommandId)
    case unknownCommand(CommandId)
    case invalidRoute(CommandId, CommandRoute)
}

/// The single-route `CommandId` registry (`design/48 §3.10`).
///
/// Built-in commands map to `.host`; registered plugin commands map to
/// `.slot(.command)`. Every `CommandId` resolves to exactly one route and an
/// unknown id is rejected.
final class CommandRouter {
    private(set) var routes: [CommandId: CommandRoute] = [:]

    init() {
        for command in CommandId.allCases {
            routes[command] = .host
        }
    }

    init(routes: [CommandId: CommandRoute]) throws {
        for command in CommandId.allCases {
            guard let route = routes[command] else {
                throw CommandRouteError.unknownCommand(command)
            }
            try register(command, route: route)
        }
        for (command, route) in routes where !command.isBuiltIn {
            try register(command, route: route)
        }
    }

    func register(_ command: CommandId, route: CommandRoute) throws {
        guard routes[command] == nil else {
            throw CommandRouteError.duplicateRoute(command)
        }
        if command.isPlugin {
            guard route == .slot(.command) else {
                throw CommandRouteError.invalidRoute(command, route)
            }
        } else {
            guard route == .host else {
                throw CommandRouteError.invalidRoute(command, route)
            }
        }
        routes[command] = route
    }

    func registerPluginCommand(_ command: CommandId) throws {
        guard command.isPlugin else {
            throw CommandRouteError.invalidRoute(command, .slot(.command))
        }
        try register(command, route: .slot(.command))
    }

    func route(for command: CommandId) throws -> CommandRoute {
        guard let route = routes[command] else {
            throw CommandRouteError.unknownCommand(command)
        }
        return route
    }

    func dispatch(
        _ command: CommandId,
        host: HostCommandSink,
        slotInvoker: (CommandId) -> Result<[Effect], SlotError>
    ) throws -> Result<CommandDispatchResult, SlotError> {
        let route = try route(for: command)
        switch route {
        case .host:
            if let error = host.perform(command) {
                return .failure(error)
            }
            return .success(CommandDispatchResult(route: .host, effects: []))
        case .slot:
            switch slotInvoker(command) {
            case .success(let effects):
                return .success(CommandDispatchResult(route: route, effects: effects))
            case .failure(let error):
                return .failure(error)
            }
        }
    }
}
