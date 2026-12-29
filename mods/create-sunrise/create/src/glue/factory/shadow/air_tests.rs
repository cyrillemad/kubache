use create_engine::{belt, crusher, kinetics::Dir};
use factory::math::air::{Air, Flight, Segment, Stack};

#[test]
fn belt_and_crusher_share_one_landing_budget() {
    let flat = belt::Segment {
        facing: Dir::South,
        slope: belt::Slope::Horizontal,
        part: belt::Part::Start,
    };
    let launches = [
        crusher::output([0, 8, 7], Dir::Down),
        belt::eject([0, 8, 0], &flat, 7, 16., 7.),
    ];
    // Synthetic clear shaft terminating at a single flat collecting floor.
    let [crusher, belt] = launches.map(|(p, v)| {
        Flight::trace(p, v, 64, |_, q| {
            if q[1] <= 6. {
                Segment::Rest([q[0], 6., q[2]])
            } else {
                Segment::Clear
            }
        })
        .unwrap()
    });
    assert!(crusher.ticks() < belt.ticks());
    let mut area = Air::new(4, 2);
    let stone = |count| Stack {
        key: "stone".into(),
        count,
    };
    area.emit(0, belt, stone(2)).unwrap();
    area.emit(0, crusher, stone(2)).unwrap();
    assert_eq!(area.collect(crusher.ticks(), |_, _| 1), 1);
    assert_eq!(area.emit(crusher.ticks(), belt, stone(1)), Err(stone(1)));
    assert_eq!(area.collect(belt.ticks(), |_, s| s.count), 3);
    assert_eq!(area.held(), 0);
}
