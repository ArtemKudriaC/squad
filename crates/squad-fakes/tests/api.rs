use squad_core::api::{self, Api, ApiError, QueueRequest, SUBCOMMANDS};
use squad_core::Engine;
use squad_fakes::{FakeClock, MemFiles};

const LIST: &str = include_str!("../../../tests/subcommands.txt");

fn engine() -> Engine<MemFiles, FakeClock> {
    Engine {
        store: MemFiles::default(),
        clock: FakeClock::at(0.0, 0.0),
        yaml: |_| unreachable!("these Api calls read no squad.yaml"),
    }
}

#[test]
fn every_listed_subcommand_has_one_engine_method_in_the_same_order() {
    let want: Vec<&str> = LIST.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        SUBCOMMANDS,
        want.as_slice(),
        "tests/subcommands.txt and the api! list differ"
    );
}

#[test]
fn every_engine_method_answers_unimplemented_with_its_own_name() {
    assert_eq!(api::unimplemented(&engine()), SUBCOMMANDS);
}

#[test]
fn a_method_is_called_with_its_typed_request() {
    let e = engine();
    let r = Api::queue(
        &e,
        QueueRequest {
            json: true,
            mv: None,
        },
    );
    assert_eq!(r, Err(ApiError::Unimplemented("queue")));
}
