//! Spending rules: when to ask first, and when to stop.

use serde::{Deserialize, Serialize};

use crate::cost::{Cost, amount};
use crate::settings::BudgetSettings;

/// What has been spent so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Spent {
    pub today: Cost,
    pub session: Cost,
}

/// The verdict on a planned spend.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "camelCase")]
pub enum BudgetCheck {
    Allowed,
    /// Above the confirmation threshold: ask the user (or pass `confirm: true`).
    NeedsConfirmation {
        reason: String,
    },
    /// Over a hard limit: refuse.
    Blocked {
        reason: String,
    },
}

/// Checks a planned spend of `cost` against the limits.
pub fn check(settings: &BudgetSettings, spent: Spent, cost: Cost) -> BudgetCheck {
    let limits = [
        (settings.daily_credits, spent.today.credits, cost.credits, "today's credit limit"),
        (settings.daily_gems, spent.today.gems, cost.gems, "today's gem limit"),
        (settings.session_credits, spent.session.credits, cost.credits, "this session's credit limit"),
        (settings.session_gems, spent.session.gems, cost.gems, "this session's gem limit"),
    ];
    for (limit, used, planned, name) in limits {
        if let Some(limit) = limit
            && planned > 0.0
            && used + planned > limit + 1e-9
        {
            return BudgetCheck::Blocked {
                reason: format!(
                    "This would exceed {name} ({} of {} used, {} more needed). Raise it in Settings → Costs.",
                    amount(used),
                    amount(limit),
                    amount(planned)
                ),
            };
        }
    }
    let ask_credits = settings.confirm_above_credits > 0.0 && cost.credits > settings.confirm_above_credits + 1e-9;
    let ask_gems = settings.confirm_above_gems > 0.0 && cost.gems > settings.confirm_above_gems + 1e-9;
    if ask_credits || ask_gems {
        return BudgetCheck::NeedsConfirmation { reason: format!("This will cost {}.", cost.describe()) };
    }
    BudgetCheck::Allowed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hard_limit_blocks_before_the_threshold_asks() {
        let settings = BudgetSettings { confirm_above_credits: 5.0, daily_credits: Some(10.0), ..Default::default() };
        let spent = Spent { today: Cost::credits(8.0), session: Cost::credits(8.0) };
        assert!(matches!(check(&settings, spent, Cost::credits(3.0)), BudgetCheck::Blocked { .. }));
        assert!(matches!(check(&settings, Spent::default(), Cost::credits(6.0)), BudgetCheck::NeedsConfirmation { .. }));
        assert_eq!(check(&settings, Spent::default(), Cost::credits(5.0)), BudgetCheck::Allowed);
    }

    #[test]
    fn gems_and_credits_are_judged_separately() {
        let settings = BudgetSettings { confirm_above_credits: 100.0, confirm_above_gems: 50.0, daily_gems: Some(0.0), ..Default::default() };
        // A credit job is not stopped by a zero gem limit.
        assert_eq!(check(&settings, Spent::default(), Cost::credits(3.0)), BudgetCheck::Allowed);
        assert!(matches!(check(&settings, Spent::default(), Cost::gems(10.0)), BudgetCheck::Blocked { .. }));
    }
}
