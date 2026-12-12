// Reverse edge: `domain` must not know about `host`.
use crate::host::Service;

pub fn run(service: Service) {
    service.call();
}
