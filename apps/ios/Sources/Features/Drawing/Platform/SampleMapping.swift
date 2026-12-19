import UIKit

/// Converts UIKit touches into the `FfSample` record (`design/46 §6.2`).
enum SampleMapping {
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
    ///
    /// The M2 pencil ignores tilt (`tilt_gain = 0`) but the fields are part
    /// of the sample layout. `sin`/`cos` are computed here in Swift, never in
    /// the deterministic Rust core.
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
        camera: CanvasCamera,
        view: UIView,
        origin: TimeInterval,
        previousMicros: inout UInt64
    ) -> FfSample {
        let point = camera.documentPoint(from: touch.location(in: view))
        let candidate = timestampMicros(touch, origin: origin)
        let micros = tMicros(now: candidate, previous: previousMicros)
        previousMicros = micros
        let (tiltX, tiltY) = tilt(for: touch, in: view)

        var sample = FfSample()
        sample.x = Float(point.x)
        sample.y = Float(point.y)
        sample.pressure = pressure(for: touch)
        sample.tilt_x = tiltX
        sample.tilt_y = tiltY
        sample._reserved = 0
        sample.t_micros = micros
        return sample
    }
}
