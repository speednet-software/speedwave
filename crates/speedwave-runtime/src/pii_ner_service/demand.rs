/// What the running projects ask of the detector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Demand {
    /// No running project with a PII NER policy needs the detector.
    None,
    /// A project needs it and no running stack has an address for it yet.
    Free,
    /// A running stack already carries the detector address in its proxy config.
    Pinned,
}

pub(super) struct StackNer {
    pub(super) address_rendered: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BindPlan {
    LockPortOnly(u16),
    LockPortThenAny(u16),
    AnyPort,
}

impl Demand {
    pub(super) fn from_stacks(stacks: &[StackNer]) -> Demand {
        if stacks.is_empty() {
            Demand::None
        } else if stacks.iter().any(|s| s.address_rendered) {
            Demand::Pinned
        } else {
            Demand::Free
        }
    }
}

pub(super) fn bind_plan(demand: Demand, lock_port: Option<u16>) -> Option<BindPlan> {
    match (demand, lock_port) {
        (Demand::None, _) => None,
        (Demand::Pinned, Some(port)) => Some(BindPlan::LockPortOnly(port)),
        (Demand::Free, Some(port)) => Some(BindPlan::LockPortThenAny(port)),
        (Demand::Pinned | Demand::Free, None) => Some(BindPlan::AnyPort),
    }
}

pub(super) fn holder_missing(held_here: bool, live_elsewhere: bool) -> bool {
    !held_here && !live_elsewhere
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(address_rendered: bool) -> StackNer {
        StackNer { address_rendered }
    }

    #[test]
    fn no_running_stack_with_a_ner_policy_wants_nothing() {
        assert_eq!(Demand::from_stacks(&[]), Demand::None);
    }

    #[test]
    fn a_stack_without_an_address_leaves_the_port_free() {
        assert_eq!(Demand::from_stacks(&[stack(false)]), Demand::Free);
    }

    #[test]
    fn one_stack_with_an_address_pins_the_port_for_all() {
        assert_eq!(
            Demand::from_stacks(&[stack(false), stack(true)]),
            Demand::Pinned
        );
    }

    #[test]
    fn a_pinned_demand_takes_only_the_port_of_the_lock() {
        assert_eq!(
            bind_plan(Demand::Pinned, Some(50123)),
            Some(BindPlan::LockPortOnly(50123))
        );
    }

    #[test]
    fn a_free_demand_prefers_the_port_of_the_lock_and_may_take_another() {
        assert_eq!(
            bind_plan(Demand::Free, Some(50123)),
            Some(BindPlan::LockPortThenAny(50123))
        );
    }

    #[test]
    fn without_a_port_on_record_any_port_will_do() {
        assert_eq!(bind_plan(Demand::Free, None), Some(BindPlan::AnyPort));
        assert_eq!(bind_plan(Demand::Pinned, None), Some(BindPlan::AnyPort));
    }

    #[test]
    fn no_demand_plans_no_bind() {
        assert_eq!(bind_plan(Demand::None, Some(50123)), None);
    }

    #[test]
    fn a_holder_is_missing_only_when_neither_this_process_nor_another_serves() {
        assert!(holder_missing(false, false));
        assert!(!holder_missing(true, false));
        assert!(!holder_missing(false, true));
    }
}
