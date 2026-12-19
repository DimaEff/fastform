import XCTest
@testable import FastFormDemo

/// Test-only brush catalog: proves the panel and store are built from
/// `ff_brush_*`-shaped data rather than Swift constants (`plan/59` Task 17).
final class TestBrushCatalog: BrushCatalogSource {
    var order: [BrushIdentifier]
    var metadataByID: [BrushIdentifier: BrushMetadata]
    var builders: [BrushIdentifier: any BrushParamsBuilding] = [:]

    init(order: [BrushIdentifier], metadata: [BrushIdentifier: BrushMetadata]) {
        self.order = order
        self.metadataByID = metadata
    }

    func listBrushes() throws -> [BrushIdentifier] {
        order
    }

    func brushInfo(_ identifier: BrushIdentifier) throws -> BrushInfoSnapshot? {
        guard let metadata = metadataByID[identifier] else { return nil }
        return BrushInfoSnapshot(
            identifier: metadata.identifier,
            capabilities: metadata.capabilities,
            defaultSize: metadata.defaultSize,
            defaultOpacity: metadata.defaultOpacity,
            defaultColor: metadata.defaultColor,
            apiLevel: metadata.apiLevel,
            nameLength: metadata.name.utf8.count,
            iconLength: metadata.iconPng.count,
            schemaLength: metadata.paramsSchema.count,
            defaultsLength: metadata.defaults.count
        )
    }

    func brushName(_ identifier: BrushIdentifier) throws -> String? {
        metadataByID[identifier]?.name
    }

    func brushIconPng(_ identifier: BrushIdentifier) throws -> [UInt8]? {
        metadataByID[identifier]?.iconPng
    }

    func brushParamsSchema(_ identifier: BrushIdentifier) throws -> [UInt8]? {
        metadataByID[identifier]?.paramsSchema
    }

    func brushDefaults(_ identifier: BrushIdentifier) throws -> [UInt8]? {
        metadataByID[identifier]?.defaults
    }

    func isBundled(_ identifier: BrushIdentifier) -> Bool {
        metadataByID[identifier]?.isBundled ?? false
    }

    func makeParamsBuilder(_ identifier: BrushIdentifier) throws -> (any BrushParamsBuilding)? {
        guard metadataByID[identifier] != nil else { return nil }
        return builders[identifier] ?? TestBrushBuilder()
    }

    static func identifier(_ id: String) -> BrushIdentifier {
        BrushIdentifier(id: id, major: 0, minor: 1, patch: 0)
    }

    static func metadata(
        id: String = "com.example.chalk",
        name: String = "Chalk",
        schema: String,
        capabilities: BrushCapabilities = [.size, .opacity, .color],
        bundled: Bool = true,
        defaults: [UInt8] = []
    ) -> BrushMetadata {
        BrushMetadata(
            identifier: identifier(id),
            name: name,
            iconPng: [],
            paramsSchema: Array(schema.utf8),
            defaults: defaults,
            capabilities: capabilities,
            defaultSize: 4,
            defaultOpacity: 1,
            defaultColor: 0xFF1C1815,
            apiLevel: 1,
            isBundled: bundled
        )
    }
}

/// Recording typed builder used with the fake catalog.
final class TestBrushBuilder: BrushParamsBuilding {
    struct Call: Equatable {
        enum Kind: Equatable {
            case size(Float)
            case opacity(Float)
            case color(UInt32)
            case f32(String, Float)
            case bool(String, Bool)
            case `enum`(String, String)
            case defaults
        }

        let kind: Kind
    }

    var calls: [Call] = []
    var params = BuiltBrushParams.default
    var defaultsExtra: [UInt8] = []

    func setSize(_ value: Float) throws {
        calls.append(Call(kind: .size(value)))
        params.size = value
    }

    func setOpacity(_ value: Float) throws {
        calls.append(Call(kind: .opacity(value)))
        params.opacity = value
    }

    func setColor(_ value: UInt32) throws {
        calls.append(Call(kind: .color(value)))
        params.color = value
    }

    func setF32(key: String, value: Float) throws {
        calls.append(Call(kind: .f32(key, value)))
        params.extra = Array("\(key)=\(value)".utf8)
    }

    func setBool(key: String, value: Bool) throws {
        calls.append(Call(kind: .bool(key, value)))
        params.extra = Array("\(key)=\(value)".utf8)
    }

    func setEnum(key: String, value: String) throws {
        calls.append(Call(kind: .enum(key, value)))
        params.extra = Array("\(key)=\(value)".utf8)
    }

    func resetDefaults() throws {
        calls.append(Call(kind: .defaults))
        params = BuiltBrushParams(
            size: 4,
            opacity: 1,
            color: 0xFF1C1815,
            extra: defaultsExtra
        )
    }

    func finish() throws -> BuiltBrushParams {
        params
    }
}

/// Panel normalization, capability hiding, 3 + More split, pixel-size
/// rejection, placeholders and bundled-T0 label keys (`plan/59` Task 17,
/// `design/48 §3.9`, `§4.2`, `§4.1`).
final class PanelTests: XCTestCase {
    private func collectElements(_ element: PanelElement) -> [PanelElement] {
        var result = [element]
        for child in element.children ?? [] {
            result.append(contentsOf: collectElements(child))
        }
        return result
    }

    private func childIDs(_ panel: PanelNode) -> [StableID] {
        (panel.root.children ?? []).compactMap(\.id)
    }

    private func allLabelKeys(_ panel: PanelNode) -> [I18nKey] {
        collectElements(panel.root).flatMap { element -> [I18nKey] in
            var keys: [I18nKey] = []
            if let labelKey = element.labelKey { keys.append(labelKey) }
            if let textKey = element.textKey { keys.append(textKey) }
            for option in element.options ?? [] {
                keys.append(option.labelKey)
            }
            for item in element.items ?? [] {
                keys.append(item.labelKey)
            }
            return keys
        }
    }

    // MARK: - 1

    func testPanelIsBuiltFromBrushInfoNotHardcoded() throws {
        // The real wrapper reads every ff_brush_* buffer with a size query.
        let catalog = FfBrushCatalog()
        let identifiers = try catalog.listBrushes()
        let pencil = try XCTUnwrap(identifiers.first { $0.id == "com.fastform.brush.pencil" })
        let info = try XCTUnwrap(try catalog.brushInfo(pencil))
        XCTAssertTrue(info.capabilities.contains(.size))
        XCTAssertTrue(info.capabilities.contains(.opacity))
        XCTAssertTrue(info.capabilities.contains(.color))
        XCTAssertGreaterThan(info.defaultSize, 0)
        XCTAssertGreaterThan(info.defaultOpacity, 0)
        XCTAssertNotEqual(info.defaultColor, 0)
        let name = try XCTUnwrap(try catalog.brushName(pencil))
        XCTAssertFalse(name.isEmpty)
        let icon = try XCTUnwrap(try catalog.brushIconPng(pencil))
        XCTAssertEqual(icon.count, info.iconLength)
        let schema = try XCTUnwrap(try catalog.brushParamsSchema(pencil))
        XCTAssertEqual(schema.count, info.schemaLength)
        let defaults = try XCTUnwrap(try catalog.brushDefaults(pencil))
        XCTAssertEqual(defaults.count, info.defaultsLength)
        let missing = TestBrushCatalog.identifier("com.fastform.brush.missing")
        XCTAssertNil(try catalog.brushInfo(missing))
        XCTAssertNil(try catalog.brushName(missing))
        XCTAssertNil(try catalog.brushParamsSchema(missing))

        let realStore = PanelStore(catalog: catalog, brushId: pencil.id)
        XCTAssertEqual(realStore.state, .ready)
        XCTAssertEqual(realStore.metadata?.name, name)
        XCTAssertTrue(realStore.controls.contains { $0.fieldKey == "w_min_ratio" })
        XCTAssertFalse(realStore.controls.contains { $0.fieldKey == "grain" })

        // A different schema/id/name yields a different panel: nothing about
        // the pencil is baked into Swift.
        let chalkSchema = """
        {"type":"object","properties":{
          "grain":{"type":"number","minimum":0,"maximum":1,"default":0.5}
        }}
        """
        let chalkID = TestBrushCatalog.identifier("com.example.chalk")
        let chalk = TestBrushCatalog.metadata(
            id: chalkID.id,
            name: "Chalk",
            schema: chalkSchema,
            capabilities: []
        )
        let fake = TestBrushCatalog(order: [chalkID], metadata: [chalkID: chalk])
        let builder = TestBrushBuilder()
        fake.builders[chalkID] = builder
        let store = PanelStore(catalog: fake)
        XCTAssertEqual(store.state, .ready)
        XCTAssertEqual(store.metadata?.name, "Chalk")
        let control = try XCTUnwrap(store.controls.first { $0.fieldKey == "grain" })
        XCTAssertEqual(control.element.id, "panel.brush.grain")
        XCTAssertEqual(control.element.labelKey, "panel.brush.grain")
        XCTAssertEqual(control.element.valueRef, "panel.brush.grain")
        XCTAssertEqual(control.element.min, 0)
        XCTAssertEqual(control.element.max, 1)
        XCTAssertFalse(store.controls.contains { $0.fieldKey == "w_min_ratio" })

        let presenter = BrushPanelPresenter(catalog: fake, brushId: chalkID.id)
        XCTAssertEqual(presenter.state, .ready)
        let ids = childIDs(presenter.panelNode())
        XCTAssertTrue(ids.contains("panel.brush.grain"))
        XCTAssertFalse(ids.contains("panel.brush.w_min_ratio"))
    }

    // MARK: - 2

    func testPanelHidesUnsupportedCapabilities() throws {
        let schema = """
        {"type":"object","properties":{
          "grain":{"type":"number","minimum":0,"maximum":1}
        }}
        """
        let id = TestBrushCatalog.identifier("com.example.size_only")
        let sizeOnly = TestBrushCatalog.metadata(
            id: id.id,
            name: "Size only",
            schema: schema,
            capabilities: [.size]
        )
        let catalog = TestBrushCatalog(order: [id], metadata: [id: sizeOnly])
        let store = PanelStore(catalog: catalog)
        XCTAssertEqual(store.state, .ready)
        let common = store.controls.filter { $0.capability != nil }
        XCTAssertEqual(common.compactMap { $0.element.id }, ["panel.brush.size"])
        let ids = childIDs(try XCTUnwrap(store.panel))
        XCTAssertTrue(ids.contains("panel.brush.size"))
        XCTAssertFalse(ids.contains("panel.brush.opacity"))
        XCTAssertFalse(ids.contains("panel.brush.color"))
        XCTAssertTrue(ids.contains("panel.brush.grain"))

        // No common capability at all: the schema controls fill the visible
        // slots; nothing common is rendered.
        let noneID = TestBrushCatalog.identifier("com.example.no_common")
        let none = TestBrushCatalog.metadata(
            id: noneID.id,
            name: "No common",
            schema: schema,
            capabilities: []
        )
        let noneCatalog = TestBrushCatalog(order: [noneID], metadata: [noneID: none])
        let noneBuilder = TestBrushBuilder()
        noneCatalog.builders[noneID] = noneBuilder
        let presenter = BrushPanelPresenter(catalog: noneCatalog)
        XCTAssertEqual(presenter.state, .ready)
        XCTAssertTrue(presenter.store.controls.allSatisfy { $0.capability == nil })
        XCTAssertEqual(childIDs(presenter.panelNode()), ["panel.brush.grain"])
        XCTAssertNil(presenter.moreSheet())
    }

    // MARK: - 3

    func testPanelShowsThreeCommonAndMovesExtrasToMore() throws {
        XCTAssertEqual(PanelNode.maxVisibleControls, 3)
        XCTAssertEqual(BrushPanelPresenter.maxVisibleControls, 3)
        XCTAssertEqual((220 - 32 - 16) / 44, 3)

        let presenter = BrushPanelPresenter(catalog: FfBrushCatalog())
        XCTAssertEqual(presenter.state, .ready)
        XCTAssertEqual(presenter.store.controls.count, 14, "3 common + 11 extra")
        XCTAssertEqual(
            childIDs(presenter.panelNode()),
            ["panel.brush.size", "panel.brush.opacity", "panel.brush.color"]
        )
        let sheet = try XCTUnwrap(presenter.moreSheet())
        XCTAssertEqual(sheet.panel.root.children?.count, 11)
        XCTAssertEqual(
            sheet.panel.root.children?.compactMap(\.id),
            [
                "panel.brush.w_min_ratio",
                "panel.brush.spacing_ratio",
                "panel.brush.min_spacing",
                "panel.brush.smooth_min",
                "panel.brush.smooth_max",
                "panel.brush.smooth_speed",
                "panel.brush.taper_in",
                "panel.brush.taper_out",
                "panel.brush.max_width",
                "panel.brush.tilt_gain",
                "panel.brush.cap_segments",
            ]
        )
        let wMin = try XCTUnwrap(
            presenter.store.controls.first { $0.fieldKey == "w_min_ratio" }?.element
        )
        XCTAssertEqual(wMin.kind, .slider)
        XCTAssertEqual(wMin.min, 0)
        XCTAssertEqual(wMin.max, 1)
        XCTAssertEqual(wMin.step, 0.01)
        // Unbounded schema numbers become placeholders, never guessed bounds.
        let tilt = try XCTUnwrap(
            presenter.store.controls.first { $0.fieldKey == "tilt_gain" }?.element
        )
        XCTAssertEqual(tilt.kind, .placeholder)
        XCTAssertEqual(tilt.reasonKey, PanelPlaceholderKey.unknownKind)

        // x-fastform-order sorts ascending, declaration order breaks ties,
        // and x-fastform-advanced always goes to More.
        let orderedSchema = """
        {"type":"object","properties":{
          "zeta":{"type":"number","minimum":0,"maximum":1,"x-fastform-order":2},
          "alpha":{"type":"number","minimum":0,"maximum":1,"x-fastform-order":1},
          "beta":{"type":"number","minimum":0,"maximum":1},
          "gamma":{"type":"number","minimum":0,"maximum":1,"x-fastform-order":0,"x-fastform-advanced":true}
        }}
        """
        let orderedID = TestBrushCatalog.identifier("com.example.ordered")
        let ordered = TestBrushCatalog.metadata(
            id: orderedID.id,
            name: "Ordered",
            schema: orderedSchema,
            capabilities: []
        )
        let orderedCatalog = TestBrushCatalog(order: [orderedID], metadata: [orderedID: ordered])
        let orderedBuilder = TestBrushBuilder()
        orderedCatalog.builders[orderedID] = orderedBuilder
        let orderedPresenter = BrushPanelPresenter(catalog: orderedCatalog)
        XCTAssertEqual(
            childIDs(orderedPresenter.panelNode()),
            ["panel.brush.alpha", "panel.brush.zeta", "panel.brush.beta"]
        )
        let orderedMore = try XCTUnwrap(orderedPresenter.moreSheet())
        XCTAssertEqual(
            orderedMore.panel.root.children?.compactMap(\.id),
            ["panel.brush.gamma"]
        )
    }

    // MARK: - 4

    func testMoreSheetIsHostChromeNotPanelNode() throws {
        let presenter = BrushPanelPresenter(catalog: FfBrushCatalog())
        let visible = presenter.panelNode()
        let encoded = try JSONEncoder().encode(visible)
        let json = String(decoding: encoded, as: UTF8.self)
        XCTAssertFalse(json.contains("more"), "More is host chrome, not a PanelNode widget")
        XCTAssertNil(PanelKind(rawValue: "more"))
        XCTAssertEqual(collectElements(visible.root).filter { $0.id?.contains("more") == true }.count, 0)

        let sheet = try XCTUnwrap(presenter.moreSheet())
        XCTAssertEqual(PanelMoreSheet.width, 320)
        XCTAssertEqual(PanelMoreSheet.height, 480)
        XCTAssertTrue(sheet.isScrollable)
        XCTAssertEqual(sheet.panel.zone, .toolOptions)
        XCTAssertEqual(sheet.panel.root.children?.count, 11)
        XCTAssertEqual(PanelHost.moreSheetSize, SlotSize(width: 320, height: 480))

        let pluginId = try XCTUnwrap(PluginId("com.fastform.brush.pencil"))
        let host = PanelHost()
        let mounted = try host.mount(
            instance: "p1",
            pluginId: pluginId,
            slot: .pluginPanelToolOptions,
            panel: try XCTUnwrap(presenter.store.panel),
            advancedIDs: [],
            token: nil,
            authority: nil
        ).get()
        XCTAssertEqual(mounted.panel?.root.children?.count, 3)
        XCTAssertEqual(mounted.moreSheet?.panel.root.children?.count, 11)
        XCTAssertNil(mounted.placeholderReasonKey)
        XCTAssertNil(mounted.panel?.root.children?.first { $0.id?.contains("more") == true })
    }

    // MARK: - 5

    func testPanelRejectsPixelHeight() throws {
        let pixelPanel = """
        {"schema":"fastform.panel/1","zone":"tool-options","root":{
          "kind":"column","children":[
            {"kind":"slider","label_key":"panel.brush.size","value_ref":"panel.brush.size",
             "min":1,"max":64,"step":1,"height":96}
          ]}}
        """
        XCTAssertThrowsError(
            try JSONDecoder().decode(PanelNode.self, from: Data(pixelPanel.utf8)),
            "height is not part of the frozen PanelNode vocabulary"
        )

        let heightSchema = """
        {"type":"object","properties":{
          "height":{"type":"number","minimum":0,"maximum":100}
        }}
        """
        let heightMetadata = TestBrushCatalog.metadata(
            schema: heightSchema,
            capabilities: []
        )
        XCTAssertThrowsError(try BrushPanelNormalizer.normalize(metadata: heightMetadata)) { error in
            XCTAssertEqual(error as? PanelNormalizationError, .pixelHeightForbidden)
        }

        // Only the preview.size token (s/m/l) passes for canvas-preview.
        let previewSchema = """
        {"type":"object","properties":{
          "preview":{"x-fastform-control":"canvas-preview","default":"s"}
        }}
        """
        let previewMetadata = TestBrushCatalog.metadata(
            schema: previewSchema,
            capabilities: []
        )
        let normalized = try BrushPanelNormalizer.normalize(metadata: previewMetadata)
        let preview = try XCTUnwrap(normalized.controls.first?.element)
        XCTAssertEqual(preview.kind, .canvasPreview)
        XCTAssertEqual(preview.previewRef, "selection")
        XCTAssertEqual(preview.previewSize, .s)

        for badDefault in ["\"96\"", "96", "\"xl\""] {
            let badSchema = """
            {"type":"object","properties":{
              "preview":{"x-fastform-control":"canvas-preview","default":\(badDefault)}
            }}
            """
            let bad = TestBrushCatalog.metadata(schema: badSchema, capabilities: [])
            XCTAssertThrowsError(try BrushPanelNormalizer.normalize(metadata: bad)) { error in
                guard case .invalidPreviewSize = error as? PanelNormalizationError else {
                    return XCTFail("expected invalidPreviewSize, got \(error)")
                }
            }
        }
        let heightPreview = """
        {"type":"object","properties":{
          "preview":{"x-fastform-control":"canvas-preview","default":"s","height":96}
        }}
        """
        XCTAssertThrowsError(
            try BrushPanelNormalizer.normalize(
                metadata: TestBrushCatalog.metadata(schema: heightPreview, capabilities: [])
            )
        ) { error in
            XCTAssertEqual(error as? PanelNormalizationError, .pixelHeightForbidden)
        }

        // A pixel-height schema never mounts a panel: the store falls back
        // to a placeholder panel.
        let heightID = TestBrushCatalog.identifier("com.example.bad_height")
        let badMetadata = TestBrushCatalog.metadata(
            id: heightID.id,
            name: "Bad height",
            schema: heightSchema,
            capabilities: []
        )
        let catalog = TestBrushCatalog(order: [heightID], metadata: [heightID: badMetadata])
        let store = PanelStore(catalog: catalog)
        XCTAssertEqual(store.state, .placeholder(reasonKey: PanelPlaceholderKey.error))
        XCTAssertEqual(store.panel.root.kind, .placeholder)
        XCTAssertEqual(store.panel.root.reasonKey, PanelPlaceholderKey.error)
    }

    // MARK: - 6

    func testPanelUnknownKindRendersPlaceholder() throws {
        let unknownPanel = """
        {"schema":"fastform.panel/1","zone":"tool-options","root":{"kind":"chart"}}
        """
        XCTAssertThrowsError(
            try JSONDecoder().decode(PanelNode.self, from: Data(unknownPanel.utf8))
        )

        let schema = """
        {"type":"object","properties":{
          "mode":{"type":"string"},
          "weird":{"type":"object"},
          "chart":{"type":"function"},
          "iframe":{"x-fastform-control":"sandboxed-iframe","default":"x"}
        }}
        """
        let id = TestBrushCatalog.identifier("com.example.unknown")
        let metadata = TestBrushCatalog.metadata(
            id: id.id,
            name: "Unknown",
            schema: schema,
            capabilities: []
        )
        let catalog = TestBrushCatalog(order: [id], metadata: [id: metadata])
        let builder = TestBrushBuilder()
        catalog.builders[id] = builder
        let normalized = try BrushPanelNormalizer.normalize(metadata: metadata)
        XCTAssertEqual(normalized.controls.count, 4)
        for control in normalized.controls {
            XCTAssertEqual(control.element.kind, .placeholder, "\(control.fieldKey ?? "?")")
            XCTAssertEqual(control.element.reasonKey, PanelPlaceholderKey.unknownKind)
        }

        let presenter = BrushPanelPresenter(catalog: catalog)
        XCTAssertEqual(presenter.state, .ready)
        let panel = presenter.panelNode()
        XCTAssertEqual(panel.root.kind, .column)
        XCTAssertTrue(panel.root.children?.allSatisfy { $0.kind == .placeholder } == true)
        let root = presenter.rootNode()
        XCTAssertNoThrow(try UiNodeValidator.validate(root))

        // A placeholder panel node is a placeholder subtree, never a crash.
        let placeholder = PanelHost.placeholderPanel(
            zone: .toolOptions,
            reasonKey: PanelPlaceholderKey.unknownKind
        )
        XCTAssertEqual(placeholder.root.kind, .placeholder)
        XCTAssertEqual(placeholder.root.reasonKey, PanelPlaceholderKey.unknownKind)
        let split = PanelHost.split(panel: placeholder, advancedIDs: [], maxVisible: 3)
        XCTAssertEqual(split.placeholderReasonKey, PanelPlaceholderKey.unknownKind)
        XCTAssertEqual(split.visible.root.kind, .placeholder)
        XCTAssertNil(split.more)
    }

    // MARK: - 7

    func testPanelTextUsesLabelKeyForBundledT0() throws {
        let presenter = BrushPanelPresenter(catalog: FfBrushCatalog())
        XCTAssertEqual(presenter.state, .ready)
        let panel = presenter.panelNode()
        XCTAssertEqual(panel.titleKey, "panel.brush.title")
        XCTAssertNil(panel.titleText)
        let more = try XCTUnwrap(presenter.moreSheet()).panel
        for tree in [panel, more] {
            for element in collectElements(tree.root) {
                if element.kind == .placeholder { continue }
                XCTAssertNil(
                    element.labelText,
                    "bundled T0 must not use free label_text: \(element.id ?? "?")"
                )
                if element.kind == .text {
                    XCTAssertNotNil(element.textKey)
                } else if let labelKey = element.labelKey {
                    XCTAssertFalse(labelKey.isEmpty)
                }
            }
        }
        let keys = Set(
            allLabelKeys(panel) + allLabelKeys(more) + [panel.titleKey].compactMap { $0 }
        )
        XCTAssertTrue(keys.contains("panel.brush.size"))
        XCTAssertTrue(keys.contains("panel.brush.opacity"))
        XCTAssertTrue(keys.contains("panel.brush.color"))
        XCTAssertTrue(keys.contains("panel.brush.w_min_ratio"))
        for locale in UiLocale.allCases {
            let catalog = Strings.catalog(locale)
            for key in keys {
                XCTAssertNotNil(catalog[key], "\(locale.rawValue) catalog misses `\(key)`")
            }
        }
        XCTAssertNotEqual(
            Strings.text("panel.brush.w_min_ratio", locale: .en),
            "panel.brush.w_min_ratio"
        )

        // Even a schema with a free-text title cannot inject label_text into
        // a bundled T0 panel.
        let schema = """
        {"type":"object","properties":{
          "grain":{"type":"number","minimum":0,"maximum":1,"title":"<b>Grain</b>"}
        }}
        """
        let id = TestBrushCatalog.identifier("com.example.bundled")
        let bundled = TestBrushCatalog.metadata(
            id: id.id,
            name: "Bundled",
            schema: schema,
            capabilities: [],
            bundled: true
        )
        let bundledCatalog = TestBrushCatalog(order: [id], metadata: [id: bundled])
        let bundledBuilder = TestBrushBuilder()
        bundledCatalog.builders[id] = bundledBuilder
        let bundledPresenter = BrushPanelPresenter(catalog: bundledCatalog)
        let bundledControl = try XCTUnwrap(bundledPresenter.store.controls.first)
        XCTAssertEqual(bundledControl.element.labelKey, "panel.brush.grain")
        XCTAssertNil(bundledControl.element.labelText)

        // M6 third-party fallback is sanitized free text without HTML.
        let loose = TestBrushCatalog.metadata(
            id: "com.example.thirdparty",
            name: "Third party",
            schema: schema,
            capabilities: [],
            bundled: false
        )
        let looseID = loose.identifier
        let looseCatalog = TestBrushCatalog(order: [looseID], metadata: [looseID: loose])
        let looseBuilder = TestBrushBuilder()
        looseCatalog.builders[looseID] = looseBuilder
        let loosePresenter = BrushPanelPresenter(catalog: looseCatalog)
        let looseControl = try XCTUnwrap(loosePresenter.store.controls.first)
        let label = try XCTUnwrap(looseControl.element.labelText)
        XCTAssertFalse(label.contains("<"))
        XCTAssertFalse(label.contains(">"))
        XCTAssertNil(looseControl.element.labelKey)
    }
}
