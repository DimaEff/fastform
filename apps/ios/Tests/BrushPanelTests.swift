import XCTest
@testable import FastFormDemo

/// Brush params builder, reset, placeholders, missing-brush frame survival,
/// revoked token unmount and T0 label keys (`plan/59` Task 17,
/// `design/48 §4.1–§4.2`, `§3.7`, `§3.9`).
final class BrushPanelTests: XCTestCase {
    private func makeSample(x: Float, y: Float, t: UInt64) -> FfSample {
        var sample = FfSample()
        sample.x = x
        sample.y = y
        sample.pressure = 0.5
        sample.tilt_x = 0
        sample.tilt_y = 0
        sample._reserved = 0
        sample.t_micros = t
        return sample
    }

    @discardableResult
    private func commitStroke(
        bridge: FastForm,
        from: (Float, Float) = (10, 10),
        to: (Float, Float) = (30, 10),
        seed: UInt64 = 7
    ) throws -> [ObjIdRef] {
        let stroke = try bridge.beginStroke(common: .default, seed: seed)
        try bridge.push(
            [
                makeSample(x: from.0, y: from.1, t: 1),
                makeSample(x: to.0, y: to.1, t: 2),
            ],
            into: stroke
        )
        try bridge.flush(stroke)
        let bytes = try bridge.finish(stroke)
        bridge.free(stroke)
        try bridge.apply(bytes)
        return try bridge.children(of: .root)
    }

    // MARK: - 8

    func testChangeBuildsTypedParamsBuilder() throws {
        let catalog = FfBrushCatalog()
        let presenter = BrushPanelPresenter(catalog: catalog)
        XCTAssertEqual(presenter.state, .ready)
        let defaults = try XCTUnwrap(presenter.store.metadata?.defaults)
        XCTAssertEqual(presenter.params.extra, defaults, "seeded from ff_brush_defaults")

        // Common size change goes through ff_brush_params_set_size and keeps
        // the schema defaults in extra.
        let resized = try presenter.handle(
            PanelEvent(nodeId: "panel.brush.size", kind: .change, value: .number(6))
        )
        XCTAssertEqual(resized.size, 6)
        XCTAssertEqual(resized.opacity, 1)
        XCTAssertEqual(resized.color, 0xFF1C1815)
        XCTAssertEqual(resized.extra, defaults)

        // Extra schema parameter goes through ff_brush_params_set_f32 and is
        // encoded by the Rust builder as canonical CBOR.
        let changed = try presenter.handle(
            PanelEvent(nodeId: "panel.brush.w_min_ratio", kind: .change, value: .number(0.25))
        )
        XCTAssertEqual(changed.size, 6, "builder keeps earlier common values")
        XCTAssertFalse(changed.extra.isEmpty)
        XCTAssertNotEqual(changed.extra, defaults)

        // Typed validation rejects out-of-schema values.
        XCTAssertThrowsError(
            try presenter.handle(
                PanelEvent(
                    nodeId: "panel.brush.w_min_ratio",
                    kind: .change,
                    value: .number(2.0)
                )
            )
        ) { error in
            let ffi = error as? FastFormError
            XCTAssertEqual(ffi?.status, 2)
        }
        XCTAssertThrowsError(
            try presenter.handle(
                PanelEvent(nodeId: "panel.brush.nope", kind: .change, value: .number(1))
            )
        )

        // The next ff_stroke_begin receives the active common params and the
        // canonical-CBOR extra bytes.
        let bridge = try FastForm(actor: 1)
        let stroke = try bridge.beginStroke(common: changed.built, seed: 11)
        try bridge.push(
            [
                makeSample(x: 10, y: 10, t: 1),
                makeSample(x: 40, y: 20, t: 2),
            ],
            into: stroke
        )
        try bridge.flush(stroke)
        let bytes = try bridge.finish(stroke)
        bridge.free(stroke)
        try bridge.apply(bytes)
        XCTAssertEqual(bridge.objectCount, 1)
        let frame = try bridge.buildScene(viewport: RectRef(x: 0, y: 0, w: 1024, h: 1366))
        let drawn = try XCTUnwrap(frame.items.first)
        XCTAssertEqual(drawn.kind, 0, "drawn")
        XCTAssertFalse(frame.vertices.isEmpty)

        // Boolean/enum dispatch through the typed builder protocol.
        let schema = """
        {"type":"object","properties":{
          "enabled":{"type":"boolean"},
          "mode":{"type":"string","enum":["fast","slow"]}
        }}
        """
        let fakeID = TestBrushCatalog.identifier("com.example.typed")
        let metadata = TestBrushCatalog.metadata(
            id: fakeID.id,
            name: "Typed",
            schema: schema,
            capabilities: []
        )
        let fakeCatalog = TestBrushCatalog(order: [fakeID], metadata: [fakeID: metadata])
        let builder = TestBrushBuilder()
        fakeCatalog.builders[fakeID] = builder
        let fakePresenter = BrushPanelPresenter(catalog: fakeCatalog)
        XCTAssertEqual(fakePresenter.state, .ready)
        _ = try fakePresenter.handle(
            PanelEvent(nodeId: "panel.brush.enabled", kind: .change, value: .boolean(true))
        )
        _ = try fakePresenter.handle(
            PanelEvent(nodeId: "panel.brush.mode", kind: .change, value: .string("fast"))
        )
        XCTAssertTrue(builder.calls.contains { $0.kind == .bool("enabled", true) })
        XCTAssertTrue(builder.calls.contains { $0.kind == .enum("mode", "fast") })
        XCTAssertTrue(builder.calls.contains { $0.kind == .defaults })
    }

    // MARK: - 9

    func testResetUsesBrushDefaults() throws {
        let catalog = FfBrushCatalog()
        let presenter = BrushPanelPresenter(catalog: catalog)
        XCTAssertEqual(presenter.state, .ready)
        let metadata = try XCTUnwrap(presenter.store.metadata)
        let defaults = presenter.params
        XCTAssertEqual(defaults.extra, metadata.defaults)
        XCTAssertEqual(defaults.size, metadata.defaultSize)
        XCTAssertEqual(defaults.opacity, metadata.defaultOpacity)
        XCTAssertEqual(defaults.color, metadata.defaultColor)

        _ = try presenter.handle(
            PanelEvent(nodeId: "panel.brush.size", kind: .change, value: .number(9))
        )
        _ = try presenter.handle(
            PanelEvent(nodeId: "panel.brush.w_min_ratio", kind: .change, value: .number(0.5))
        )
        XCTAssertNotEqual(presenter.params, defaults)
        XCTAssertNotEqual(presenter.params.extra, metadata.defaults)

        let reset = try presenter.reset()
        XCTAssertEqual(reset, defaults)
        XCTAssertEqual(reset.extra, metadata.defaults, "Reset restores ff_brush_defaults")

        // The host reset press event follows the same defaults path.
        _ = try presenter.handle(
            PanelEvent(nodeId: "panel.brush.w_min_ratio", kind: .change, value: .number(0.5))
        )
        XCTAssertNotEqual(presenter.params, defaults)
        let pressed = try presenter.handle(
            PanelEvent(nodeId: PanelBinding.resetNodeID, kind: .press)
        )
        XCTAssertEqual(pressed, defaults)
    }

    // MARK: - 10

    func testUnknownBrushShowsPlaceholder() throws {
        let presenter = BrushPanelPresenter(
            catalog: FfBrushCatalog(),
            brushId: "com.fastform.brush.gone"
        )
        let expected = PanelStoreState.placeholder(reasonKey: PanelPlaceholderKey.unknownBrush)
        XCTAssertEqual(presenter.state, expected)
        XCTAssertNil(presenter.moreSheet())
        let panel = presenter.panelNode()
        XCTAssertEqual(panel.zone, .toolOptions)
        XCTAssertEqual(panel.root.kind, .placeholder)
        XCTAssertEqual(panel.root.reasonKey, PanelPlaceholderKey.unknownBrush)
        let root = presenter.rootNode()
        XCTAssertNoThrow(try UiNodeValidator.validate(root))
        XCTAssertThrowsError(
            try presenter.handle(
                PanelEvent(nodeId: "panel.brush.size", kind: .change, value: .number(5))
            )
        ) { error in
            XCTAssertEqual(error as? BrushPanelError, .notReady)
        }
        XCTAssertEqual(
            presenter.strokeStart,
            .placeholder(reasonKey: PanelPlaceholderKey.missingBrush)
        )

        // The store itself reports unknown ids as a placeholder, never a
        // partially built panel.
        let store = PanelStore(catalog: FfBrushCatalog(), brushId: "com.fastform.brush.gone")
        XCTAssertEqual(store.state, expected)
        XCTAssertNil(store.metadata)
        XCTAssertEqual(store.panel.root.kind, .placeholder)
        XCTAssertEqual(store.panel.root.reasonKey, PanelPlaceholderKey.unknownBrush)
        XCTAssertEqual(store.placeholderReasonKey, PanelPlaceholderKey.unknownBrush)
    }

    // MARK: - 11

    func testMissingBrushStrokeShowsPlaceholderAndFrameStaysAlive() throws {
        let bridge = try FastForm(actor: 1)
        let children = try commitStroke(bridge: bridge)
        XCTAssertEqual(children.count, 1)
        let generation = bridge.generation
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "brush.panel.tests.\(UUID().uuidString)"))
        let canvas = CanvasPresenter(bridge: bridge, cameraStore: defaults)
        let presenter = BrushPanelPresenter(
            catalog: FfBrushCatalog(),
            brushId: "com.fastform.brush.gone"
        )
        canvas.configureBrush(presenter)

        let start = canvas.brushStrokeStart
        guard case .placeholder(let reasonKey) = start else {
            return XCTFail("missing brush must not start a stroke: \(start)")
        }
        XCTAssertEqual(reasonKey, PanelPlaceholderKey.missingBrush)
        canvas.noteStrokePlaceholder(reasonKey)
        XCTAssertEqual(canvas.strokePlaceholderKey, PanelPlaceholderKey.missingBrush)

        // The missing-brush stroke is a placeholder; the document and the
        // committed frame stay alive.
        let viewport = RectRef(x: 0, y: 0, w: 1024, h: 1366)
        let update = try XCTUnwrap(canvas.syncScene(viewport: viewport))
        XCTAssertEqual(update.frame.items.count, 1)
        XCTAssertEqual(update.frame.items.first?.kind, 0)
        XCTAssertFalse(update.frame.vertices.isEmpty)
        XCTAssertEqual(bridge.generation, generation)
        XCTAssertEqual(try bridge.children(of: .root), children)
        XCTAssertNil(canvas.syncScene(viewport: viewport), "the frame stays cached and alive")

        // Once a registered brush is selected again the stroke path is ready.
        let fallback = BrushPanelPresenter(catalog: FfBrushCatalog())
        canvas.configureBrush(fallback)
        guard case .ready = canvas.brushStrokeStart else {
            return XCTFail("registered brush must start a stroke")
        }
    }

    // MARK: - 12

    func testRevokedTokenUnmountsPanelToPlaceholder() throws {
        let authority = CapabilityAuthority()
        let token = authority.issue(needs: [.uiPanel])
        let presenter = BrushPanelPresenter(catalog: FfBrushCatalog())
        XCTAssertEqual(presenter.state, .ready)
        presenter.attach(token: token, authority: authority)
        XCTAssertEqual(presenter.state, .ready)
        XCTAssertEqual(presenter.refreshToken(), .ready)

        authority.revoke(token)
        XCTAssertEqual(
            presenter.refreshToken(),
            .placeholder(reasonKey: PanelPlaceholderKey.revoked)
        )
        let placeholder = presenter.panelNode()
        XCTAssertEqual(placeholder.root.kind, .placeholder)
        XCTAssertEqual(placeholder.root.reasonKey, PanelPlaceholderKey.revoked)
        XCTAssertNil(presenter.moreSheet())
        XCTAssertNoThrow(try UiNodeValidator.validate(presenter.rootNode()))
        XCTAssertThrowsError(
            try presenter.handle(
                PanelEvent(nodeId: "panel.brush.size", kind: .change, value: .number(5))
            )
        ) { error in
            XCTAssertEqual(error as? BrushPanelError, .revoked)
        }
        XCTAssertThrowsError(try presenter.reset()) { error in
            XCTAssertEqual(error as? BrushPanelError, .revoked)
        }
        XCTAssertEqual(
            presenter.strokeStart,
            .placeholder(reasonKey: PanelPlaceholderKey.missingBrush)
        )

        // The host seam unmounts a revoked mounted panel to a placeholder
        // instead of keeping stale UI.
        let hostAuthority = CapabilityAuthority()
        let hostToken = hostAuthority.issue(needs: [.uiPanel])
        let pluginId = try XCTUnwrap(PluginId("com.fastform.brush.pencil"))
        let fullPanel = try XCTUnwrap(presenter.store.panel)
        let host = PanelHost()
        let mounted = try host.mount(
            instance: "p1",
            pluginId: pluginId,
            slot: .pluginPanelToolOptions,
            panel: fullPanel,
            advancedIDs: [],
            token: hostToken,
            authority: hostAuthority
        ).get()
        XCTAssertEqual(mounted.token, hostToken)
        guard case .panel = try XCTUnwrap(host.renderOutcome(instance: "p1", authority: hostAuthority)) else {
            return XCTFail("valid fixture token must keep the panel mounted")
        }
        hostAuthority.revoke(hostToken)
        XCTAssertEqual(
            host.renderOutcome(instance: "p1", authority: hostAuthority),
            .placeholder(reasonKey: PanelPlaceholderKey.revoked)
        )
        XCTAssertNil(host.panel(instance: "p1")?.panel, "the panel is unmounted")
        XCTAssertNil(host.panel(instance: "p1")?.moreSheet)
        XCTAssertEqual(host.panel(instance: "p1")?.placeholderReasonKey, PanelPlaceholderKey.revoked)

        // Mounting with an already revoked fixture token starts unmounted.
        let revokedAuthority = CapabilityAuthority()
        let deadToken = revokedAuthority.issue(needs: [.uiPanel])
        revokedAuthority.revoke(deadToken)
        let secondHost = PanelHost()
        let dead = try secondHost.mount(
            instance: "p2",
            pluginId: pluginId,
            slot: .pluginPanelToolOptions,
            panel: fullPanel,
            advancedIDs: [],
            token: deadToken,
            authority: revokedAuthority
        ).get()
        XCTAssertNil(dead.panel)
        XCTAssertEqual(
            secondHost.renderOutcome(instance: "p2", authority: revokedAuthority),
            .placeholder(reasonKey: PanelPlaceholderKey.revoked)
        )
    }
}
