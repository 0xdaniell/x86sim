// Host entry point for packages which register their macros in a CompilerPlugin.
@_spi(PluginMessage) import SwiftCompilerPluginMessageHandling
import SwiftSyntaxMacros

protocol CompilerPlugin: PluginProvider {
    init()
    var providingMacros: [Macro.Type] { get }
}

private struct UnknownMacro: Error {
    let name: String
}

extension CompilerPlugin {
    func resolveMacro(moduleName: String, typeName: String) throws -> Macro.Type {
        let name = "\(moduleName).\(typeName)"
        for macro in providingMacros where String(reflecting: macro) == name {
            return macro
        }
        throw UnknownMacro(name: name)
    }

    static func main() throws {
        let io = try StandardIOMessageConnection()
        try CompilerPluginMessageListener(connection: io, provider: Self()).main()
    }
}
