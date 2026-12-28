use k8s_openapi::{
    apimachinery::pkg::apis::meta::v1::{Condition, Time},
    jiff::Timestamp,
};

/// A status condition for `generation`. Keeps the previous transition time
/// when the condition's status did not change, so that an unchanged status
/// compares equal and is not written again.
pub(super) fn condition(
    type_: &str,
    ok: bool,
    reason: &str,
    message: &str,
    generation: Option<i64>,
    previous: &[Condition],
) -> Condition {
    let status = if ok { "True" } else { "False" };
    let last_transition_time = previous
        .iter()
        .find(|condition| condition.type_ == type_ && condition.status == status)
        .map(|condition| condition.last_transition_time.clone())
        .unwrap_or_else(|| Time(Timestamp::now()));

    Condition {
        type_: type_.to_string(),
        status: status.to_string(),
        reason: reason.to_string(),
        message: message.to_string(),
        observed_generation: generation,
        last_transition_time,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unchanged_condition_keeps_its_transition_time() {
        let first = condition("Accepted", true, "Accepted", "", Some(1), &[]);
        let again = condition(
            "Accepted",
            true,
            "Accepted",
            "",
            Some(1),
            ::std::slice::from_ref(&first),
        );
        let flipped = condition(
            "Accepted",
            false,
            "Invalid",
            "",
            Some(1),
            ::std::slice::from_ref(&first),
        );

        assert_eq!(again, first);
        assert_eq!(flipped.status, "False");
    }
}
