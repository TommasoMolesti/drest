//! Oracle 1 of milestone 2: `LsmStorage` behaves exactly like a `BTreeMap`,
//! including across clean reopens, with a memtable small enough that data
//! keeps moving to SSTables.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

mod common;

use common::{KEYS, Model, Op, assert_matches, op, options};
use drest_storage::{LsmStorage, MemDisk, Storage};
use proptest::prelude::*;

#[derive(Debug, Clone)]
enum Step {
    Op(Op),
    Reopen,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        30 => op().prop_map(Step::Op),
        1 => Just(Step::Reopen),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1_000))]

    #[test]
    fn matches_a_btreemap(steps in prop::collection::vec(step(), 0..=500)) {
        let mut storage = LsmStorage::open_with(MemDisk::new(), options()).unwrap();
        let mut model = Model::new();

        for step in steps {
            match step {
                Step::Op(Op::Put(key, value)) => {
                    storage.put(KEYS[key].to_vec(), value.clone()).unwrap();
                    model.insert(KEYS[key].to_vec(), value);
                }
                Step::Op(Op::Get(key)) => {
                    prop_assert_eq!(storage.get(KEYS[key]).unwrap(), model.get(KEYS[key]).cloned());
                }
                Step::Op(Op::Delete(key)) => {
                    let existed = model.remove(KEYS[key]).is_some();
                    prop_assert_eq!(storage.delete(KEYS[key]).unwrap(), existed);
                }
                Step::Reopen => storage = LsmStorage::open_with(storage.into_disk(), options()).unwrap(),
            }
        }

        assert_matches(&mut storage, &model);
        let mut storage = LsmStorage::open_with(storage.into_disk(), options()).unwrap();
        assert_matches(&mut storage, &model);
    }
}
