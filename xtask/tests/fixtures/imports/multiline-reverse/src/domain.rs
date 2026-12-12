// Multi-line grouped reverse edge: `domain -> host`.
use crate::{
    host::Service,
};

pub fn run(service: Service) {
    service.call();
}
