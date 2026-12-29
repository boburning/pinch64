// SPDX-License-Identifier: GPL-3.0-or-later

//! Every bus segment begins on the Fast machine, including a start after
//! restore. Only one timing is possible in this build. Encode the full
//! contract at each start and in the receipt. Check it before accepting
//! the start, even if all the stream hashes were recomputed.

use crate::{Engine, TimingProfile};
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{Error, MapAccess, Visitor},
};
use std::fmt;

/// Proof of the one recording contract supported by this private build.
/// Device-free replay does not run a guest clock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BusTiming;

impl BusTiming {
    pub const DRAWING_PERCENT: u8 = 100;

    pub fn profile(self) -> TimingProfile {
        Engine::Fast.timing_profile()
    }
}

impl Serialize for BusTiming {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Contract {
            timing: TimingProfile,
            drawing_percent: u8,
        }
        Contract {
            timing: self.profile(),
            drawing_percent: Self::DRAWING_PERCENT,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for BusTiming {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Contract {
            timing: Profile,
            drawing_percent: u8,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Profile {
            name: String,
            version: u8,
            #[serde(deserialize_with = "check_costs")]
            costs: (),
        }
        let contract = Contract::deserialize(deserializer)?;
        let expected = Self.profile();
        let Profile {
            name,
            version,
            costs: (),
        } = contract.timing;
        if name != expected.name
            || version != expected.version
            || contract.drawing_percent != Self::DRAWING_PERCENT
        {
            return Err(D::Error::custom("different bus recording timing"));
        }
        Ok(Self)
    }
}

// A map collected before comparison would hide duplicate costs. Remove
// each expected key exactly once, using the same rules for JSON and postcard.
fn check_costs<'de, D: Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
    struct Costs;
    impl<'de> Visitor<'de> for Costs {
        type Value = ();
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("recorded Fast timing costs")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            let mut expected = BusTiming.profile().costs;
            while let Some((key, value)) = map.next_entry::<String, u64>()? {
                if expected.remove(key.as_str()) != Some(value) {
                    return Err(A::Error::custom("different bus recording cost"));
                }
            }
            if !expected.is_empty() {
                return Err(A::Error::custom("missing bus recording cost"));
            }
            Ok(())
        }
    }
    deserializer.deserialize_map(Costs)
}
