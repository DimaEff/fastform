// Grouped reverse edge: `domain -> host` written as a use tree.
use crate::{host::Service};

pub fn run(service: Service) {
    service.call();
}
