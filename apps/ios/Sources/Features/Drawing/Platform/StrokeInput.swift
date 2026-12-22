import UIKit

/// Converts coalesced UIKit touches into document-space `FfSample` records
/// (`design/46 §6.2`, `design/48 §2.10`).
///
/// The input path maps view points through the current `Camera` and enforces
/// the strictly increasing `t_micros` contract. Coalesced touches are read
/// from the owning `UIEvent` so a stroke consumes every sample the system
/// delivers, not just the last location.
struct StrokeInput {
    let camera: Camera
    let viewSize: CanvasSize
    let origin: TimeInterval
    private(set) var previousMicros: UInt64 = 0

    init(camera: Camera, viewSize: CanvasSize, origin: TimeInterval) {
        self.camera = camera
        self.viewSize = viewSize
        self.origin = origin
    }

    /// Enforces the strictly increasing `t_micros` contract.
    ///
    /// `now <= previous` becomes `previous + 1`; otherwise `now` is kept.
    static func tMicros(now: UInt64, previous: UInt64) -> UInt64 {
        now <= previous ? previous + 1 : now
    }

    /// Pencil pressure in `0.0...1.0`; a finger and the simulator report 1.0.
    static func pressure(for touch: UITouch) -> Float {
        guard touch.type == .pencil else { return 1.0 }
        let maximum = touch.maximumPossibleForce
        guard maximum > 0 else { return 1.0 }
        return Float(min(max(touch.force / maximum, 0), 1))
    }

    /// Tilt from the altitude/azimuth angles, in radians.
    static func tilt(for touch: UITouch, in view: UIView) -> (Float, Float) {
        guard touch.type == .pencil else { return (0, 0) }
        let altitude = touch.altitudeAngle
        let azimuth = touch.azimuthAngle(in: view)
        return (
            Float(sin(altitude) * cos(azimuth)),
            Float(sin(altitude) * sin(azimuth))
        )
    }

    /// Microseconds since the first touch of the stroke.
    static func timestampMicros(_ touch: UITouch, origin: TimeInterval) -> UInt64 {
        let delta = touch.timestamp - origin
        guard delta > 0, delta.isFinite else { return 0 }
        return UInt64(delta * 1_000_000)
    }

    /// Builds one sample and advances the monotonic timestamp cursor.
    static func sample(
        touch: UITouch,
        camera: Camera,
        viewSize: CanvasSize,
        view: UIView,
        origin: TimeInterval,
        previousMicros: inout UInt64
    ) -> FfSample {
        let location = touch.location(in: view)
        let point = camera.documentPoint(
            forScreen: Vec2(x: Float(location.x), y: Float(location.y)),
            viewSize: viewSize
        )
        let candidate = timestampMicros(touch, origin: origin)
        let micros = tMicros(now: candidate, previous: previousMicros)
        previousMicros = micros
        let (tiltX, tiltY) = tilt(for: touch, in: view)

        var sample = FfSample()
        sample.x = point.x
        sample.y = point.y
        sample.pressure = pressure(for: touch)
        sample.tilt_x = tiltX
        sample.tilt_y = tiltY
        sample._reserved = 0
        sample.t_micros = micros
        return sample
    }

    /// Converts predicted touches into neutral samples without advancing the
    /// live timestamp cursor (`design/50 §9.1`). Never pushed into the live
    /// stroke or document.
    func predictedSamples(
        for touch: UITouch,
        event: UIEvent?,
        in view: UIView
    ) -> [SlotSample] {
        let predicted = event?.predictedTouches(for: touch) ?? []
        guard !predicted.isEmpty else { return [] }
        var cursor = previousMicros
        return predicted.map { predictedTouch in
            let sample = Self.sample(
                touch: predictedTouch,
                camera: camera,
                viewSize: viewSize,
                view: view,
                origin: origin,
                previousMicros: &cursor
            )
            return SlotSample(
                x: sample.x,
                y: sample.y,
                pressure: sample.pressure,
                tiltX: sample.tilt_x,
                tiltY: sample.tilt_y,
                tMicros: sample.t_micros
            )
        }
    }

    /// Returns all coalesced samples for `touch`, advancing the timestamp
    /// cursor.
    mutating func samples(for touch: UITouch, event: UIEvent?, in view: UIView) -> [FfSample] {
        let coalesced = event?.coalescedTouches(for: touch) ?? [touch]
        var cursor = previousMicros
        let result = coalesced.map { coalescedTouch in
            Self.sample(
                touch: coalescedTouch,
                camera: camera,
                viewSize: viewSize,
                view: view,
                origin: origin,
                previousMicros: &cursor
            )
        }
        previousMicros = cursor
        return result
    }
}
